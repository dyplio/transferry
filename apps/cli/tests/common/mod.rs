//! An SSH server with SFTP and an SSH agent for tests that run the `transferry` binary.
#![allow(dead_code)] // Every test file uses its own part of this.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::stream;
use russh::keys::agent::client::AgentClient;
use russh::keys::{Algorithm, PrivateKey, PublicKey, known_hosts};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, Disconnect};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode, Version,
};
use tokio::net::{TcpListener, UnixListener};

pub const USER: &str = "tester";

/// A home folder, an SSH server that accepts only `allowed`, and an agent holding `agent_keys`.
pub struct Fixture {
    pub home: PathBuf,
    /// What the server serves as `/`. Holds `hello.txt`.
    pub remote: PathBuf,
    pub port: u16,
    pub agent_socket: PathBuf,
    connections: Arc<Mutex<Vec<server::Handle>>>,
}

impl Fixture {
    pub async fn start(name: &str, allowed: PublicKey, agent_keys: &[PrivateKey]) -> Self {
        let home = std::env::temp_dir().join(format!("transferry-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let remote = home.join("remote");
        std::fs::create_dir_all(&remote).unwrap();
        std::fs::write(remote.join("hello.txt"), "hello").unwrap();

        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        known_hosts::learn_known_hosts_path("127.0.0.1", port, host_key.public_key(), home.join(".ssh/known_hosts"))
            .unwrap();
        let mut config = server::Config::default();
        config.auth_rejection_time = Duration::ZERO;
        config.auth_rejection_time_initial = Some(Duration::ZERO);
        config.keys = vec![host_key];
        let config = Arc::new(config);
        let connections = Arc::new(Mutex::new(Vec::new()));
        let (accepted, root) = (connections.clone(), remote.clone());
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let handler = SshSession {
                    allowed: allowed.clone(),
                    channels: HashMap::new(),
                    root: root.clone(),
                };
                let session = server::run_stream(config.clone(), socket, handler).await.unwrap();
                accepted.lock().unwrap().push(session.handle());
                tokio::spawn(session);
            }
        });

        // Unix socket paths are short on macOS, so the agent does not live in the home folder.
        let agent_socket = std::env::temp_dir().join(format!("tr-agent-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&agent_socket);
        let agent_listener = UnixListener::bind(&agent_socket).unwrap();
        let clients = stream::unfold(agent_listener, |listener| async move {
            let accepted = listener.accept().await.map(|(socket, _)| socket);
            Some((accepted, listener))
        });
        tokio::spawn(russh::keys::agent::server::serve(Box::pin(clients), ()));
        let mut agent = AgentClient::connect_uds(&agent_socket).await.unwrap();
        for key in agent_keys {
            agent.add_identity(key, &[]).await.unwrap();
        }

        Self {
            home,
            remote,
            port,
            agent_socket,
            connections,
        }
    }

    /// `transferry` with this fixture's home folder and agent.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_transferry"));
        command
            .args(args)
            .env("HOME", &self.home)
            .env("SSH_AUTH_SOCK", &self.agent_socket)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("TRANSFERRY_PASSWORD");
        command
    }

    pub async fn run(&self, args: &[&str]) -> Output {
        output(self.command(args)).await
    }

    /// Ends every connection, like a server that restarts. Returns how many there have been.
    pub async fn disconnect_all(&self) -> usize {
        let connections = std::mem::take(&mut *self.connections.lock().unwrap());
        for connection in &connections {
            // Fails for those that have ended already.
            let _ = connection
                .disconnect(Disconnect::ByApplication, String::new(), String::new())
                .await;
        }
        connections.len()
    }

    pub fn url(&self) -> String {
        format!("sftp://{USER}@127.0.0.1:{}/", self.port)
    }
}

pub async fn output(mut command: Command) -> Output {
    tokio::task::spawn_blocking(move || command.output())
        .await
        .unwrap()
        .unwrap()
}

pub fn ed25519(seed: u8) -> PrivateKey {
    PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[seed; 32]))
}

pub fn write(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
}

struct SshSession {
    allowed: PublicKey,
    channels: HashMap<ChannelId, Channel<Msg>>,
    root: PathBuf,
}

impl server::Handler for SshSession {
    type Error = russh::Error;

    async fn auth_publickey(&mut self, user: &str, key: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        if user == USER && key.public_key.key_data() == self.allowed.key_data() {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel_id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        match self.channels.remove(&channel_id) {
            Some(channel) if name == "sftp" => {
                session.channel_success(channel_id)?;
                let sftp = Sftp {
                    root: self.root.clone(),
                    listed: false,
                };
                russh_sftp::server::run(channel.into_stream(), sftp).await;
            }
            _ => session.channel_failure(channel_id)?,
        }
        Ok(())
    }
}

/// Serves `root` as `/`, for reading only.
struct Sftp {
    root: PathBuf,
    listed: bool,
}

impl Sftp {
    fn local(&self, path: impl AsRef<[u8]>) -> PathBuf {
        self.root
            .join(String::from_utf8_lossy(path.as_ref()).trim_start_matches('/'))
    }
}

fn status(error: std::io::Error) -> StatusCode {
    match error.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

impl russh_sftp::server::Handler for Sftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _version: u32, _extensions: HashMap<String, String>) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn realpath(&mut self, id: u32, _path: SftpString) -> Result<Name, Self::Error> {
        Ok(Name {
            id,
            files: vec![File::dummy("/")],
        })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        let metadata = fs::metadata(self.local(&path)).map_err(status)?;
        Ok(Attrs {
            id,
            attrs: FileAttributes::from(&metadata),
        })
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        let metadata = fs::symlink_metadata(self.local(&path)).map_err(status)?;
        Ok(Attrs {
            id,
            attrs: FileAttributes::from(&metadata),
        })
    }

    async fn open(
        &mut self,
        id: u32,
        filename: SftpString,
        flags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        if flags.bits() != OpenFlags::READ.bits() {
            return Err(StatusCode::PermissionDenied);
        }
        fs::File::open(self.local(&filename)).map_err(status)?;
        Ok(Handle {
            id,
            handle: filename.into(),
        })
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, Self::Error> {
        let file = fs::File::open(self.local(handle.as_bytes())).map_err(status)?;
        let mut data = vec![0; len.min(32 * 1024) as usize];
        let read = file.read_at(&mut data, offset).map_err(status)?;
        if read == 0 {
            return Err(StatusCode::Eof);
        }
        data.truncate(read);
        Ok(Data { id, data })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
        self.listed = false;
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        if std::mem::replace(&mut self.listed, true) {
            return Err(StatusCode::Eof);
        }
        let files = fs::read_dir(self.local(handle.as_bytes()))
            .map_err(status)?
            .map(|entry| {
                let entry = entry?;
                let attributes = FileAttributes::from(&entry.metadata()?);
                Ok(File::new(entry.file_name().to_string_lossy().into_owned(), attributes))
            })
            .collect::<std::io::Result<_>>()
            .map_err(status)?;
        Ok(Name { id, files })
    }

    async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, Self::Error> {
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: "Ok".into(),
            language_tag: "en-US".into(),
        })
    }
}
