use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use transferry_sftp::{SshHost, default_ssh_config, read_ssh_config};

use crate::error::CommandError;

const FILE_NAME: &str = "servers.json";
const FILE_VERSION: u32 = 1;

/// A server in the server manager. Secrets never go in here, only whether the keychain holds one; see ADR 0003
/// and ADR 0004.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedServer {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub auth: AuthMethod,
    /// The private key, kept while another method is picked so switching back does not lose it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_file: Option<String>,
    /// The agent for `AuthMethod::Agent`, like `IdentityAgent`; `None` follows `~/.ssh/config`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_socket: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub password_saved: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub passphrase_saved: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuthMethod {
    #[default]
    Password,
    KeyFile,
    /// The keys of the running SSH agent.
    Agent,
}

/// A `Host` of `~/.ssh/config`, offered in the server manager as a server to add.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConfigHost {
    alias: String,
    host_name: Option<String>,
    user: Option<String>,
    port: Option<u16>,
    identity_file: Option<String>,
    identity_agent: Option<String>,
}

/// Services whose SSH servers only speak Git. They are often in `~/.ssh/config`, but there are no files to browse.
const GIT_HOSTS: [&str; 10] = [
    "github.com",
    "ssh.github.com",
    "gitlab.com",
    "altssh.gitlab.com",
    "bitbucket.org",
    "altssh.bitbucket.org",
    "ssh.dev.azure.com",
    "vs-ssh.visualstudio.com",
    "codeberg.org",
    "git.sr.ht",
];

/// Goes by the host that is connected to, as aliases like `github-work` are common for a second account.
fn is_git_host(host: &SshHost) -> bool {
    let name = host.host_name.as_deref().unwrap_or(&host.alias);
    GIT_HOSTS.iter().any(|git_host| name.eq_ignore_ascii_case(git_host))
}

/// The hosts of `~/.ssh/config` that may serve files; none when there is no such file.
#[tauri::command]
pub async fn list_ssh_config_hosts() -> Result<Vec<SshConfigHost>, CommandError> {
    let Some(path) = default_ssh_config() else {
        return Ok(Vec::new());
    };
    let hosts =
        tauri::async_runtime::spawn_blocking(move || read_ssh_config(&path).map_err(|error| file_error(&path, error)))
            .await
            .map_err(|error| CommandError::other(error.to_string()))??;
    Ok(hosts
        .into_iter()
        .filter(|host| !is_git_host(host))
        .map(|host| SshConfigHost {
            alias: host.alias,
            host_name: host.host_name,
            user: host.user,
            port: host.port,
            identity_file: host.identity_file,
            identity_agent: host.identity_agent,
        })
        .collect())
}

#[derive(Serialize, Deserialize)]
struct ServersFile {
    version: u32,
    servers: Vec<SavedServer>,
}

#[tauri::command]
pub async fn list_servers(app: AppHandle) -> Result<Vec<SavedServer>, CommandError> {
    let path = servers_file(&app)?;
    tauri::async_runtime::spawn_blocking(move || read_servers(&path))
        .await
        .map_err(|error| CommandError::other(error.to_string()))?
}

/// Replaces the whole list, so the order the frontend keeps is the order on disk.
#[tauri::command]
pub async fn save_servers(servers: Vec<SavedServer>, app: AppHandle) -> Result<(), CommandError> {
    let path = servers_file(&app)?;
    tauri::async_runtime::spawn_blocking(move || write_servers(&path, servers))
        .await
        .map_err(|error| CommandError::other(error.to_string()))?
}

fn servers_file(app: &AppHandle) -> Result<PathBuf, CommandError> {
    config_file(app, FILE_NAME)
}

/// A file in the app's config folder, e.g. `~/Library/Application Support/app.transferry.desktop/`.
pub(crate) fn config_file(app: &AppHandle, name: &str) -> Result<PathBuf, CommandError> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|error| CommandError::other(format!("could not find the settings folder: {error}")))?;
    Ok(dir.join(name))
}

fn read_servers(path: &Path) -> Result<Vec<SavedServer>, CommandError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(file_error(path, error)),
    };
    let file: ServersFile = serde_json::from_str(&text).map_err(|error| file_error(path, error))?;
    if file.version > FILE_VERSION {
        return Err(CommandError::other(format!(
            "{} was written by a newer version of Transferry",
            path.display()
        )));
    }
    Ok(file.servers)
}

fn write_servers(path: &Path, servers: Vec<SavedServer>) -> Result<(), CommandError> {
    let file = ServersFile {
        version: FILE_VERSION,
        servers,
    };
    let text = serde_json::to_string_pretty(&file).map_err(|error| file_error(path, error))?;
    write_atomically(path, &text)
}

/// Writes next to the file and renames, so a crash mid-write cannot leave a truncated file behind.
pub(crate) fn write_atomically(path: &Path, text: &str) -> Result<(), CommandError> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| file_error(dir, error))?;
    }
    let partial = path.with_extension("json.partial");
    fs::write(&partial, text).map_err(|error| file_error(&partial, error))?;
    fs::rename(&partial, path).map_err(|error| file_error(path, error))
}

pub(crate) fn file_error(path: &Path, error: impl std::fmt::Display) -> CommandError {
    CommandError::other(format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("transferry-servers-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn server(id: &str) -> SavedServer {
        SavedServer {
            id: id.into(),
            name: format!("Server {id}"),
            host: "example.com".into(),
            port: 22,
            username: "alice".into(),
            auth: if id == "c" {
                AuthMethod::KeyFile
            } else {
                AuthMethod::Password
            },
            key_file: (id == "c").then(|| "~/.ssh/id_ed25519".into()),
            agent_socket: None,
            password_saved: id == "a",
            passphrase_saved: id == "c",
        }
    }

    #[test]
    fn git_hosts_are_told_by_the_host_name_they_resolve_to() {
        let host = |alias: &str, host_name: Option<&str>| SshHost {
            alias: alias.into(),
            host_name: host_name.map(Into::into),
            ..SshHost::default()
        };
        assert!(is_git_host(&host("gitlab.com", None)));
        assert!(is_git_host(&host("github-work", Some("GitHub.com"))));
        assert!(is_git_host(&host("github.com", Some("ssh.github.com"))));

        assert!(!is_git_host(&host("web", None)));
        assert!(!is_git_host(&host("gitlab.example.com", None)));
        assert!(!is_git_host(&host("github.com", Some("files.example.com"))));
    }

    #[test]
    fn missing_file_means_no_servers() {
        let dir = scratch_dir("missing");
        assert_eq!(read_servers(&dir.join(FILE_NAME)).unwrap(), Vec::new());
    }

    #[test]
    fn round_trips_and_creates_the_folder() {
        let dir = scratch_dir("round-trip");
        let path = dir.join("nested").join(FILE_NAME);
        let servers = vec![server("b"), server("a")];

        write_servers(&path, servers.clone()).unwrap();
        assert_eq!(read_servers(&path).unwrap(), servers);

        write_servers(&path, vec![server("c")]).unwrap();
        assert_eq!(read_servers(&path).unwrap(), vec![server("c")]);
        assert!(!path.with_extension("json.partial").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_servers_saved_before_passwords_were_kept() {
        let dir = scratch_dir("older");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        fs::write(
            &path,
            r#"{"version": 1, "servers": [{"id": "b", "name": "Server b", "host": "example.com", "port": 22, "username": "alice"}]}"#,
        )
        .unwrap();

        assert_eq!(read_servers(&path).unwrap(), vec![server("b")]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_a_file_from_a_newer_version() {
        let dir = scratch_dir("newer");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        fs::write(&path, r#"{"version": 99, "servers": []}"#).unwrap();

        assert!(read_servers(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
