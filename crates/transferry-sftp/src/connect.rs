use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use russh::MethodSet;
use russh::client::{self, AuthResult};
use russh::keys::agent::AgentIdentity;
use russh::keys::{HashAlg, PrivateKeyWithHashAlg};
use russh_sftp::client::{self as sftp, SftpSession};
use transferry_core::{Error, Result};

use crate::host_key::HostKeyVerifier;
use crate::key::load_key;
use crate::{SftpBackend, agent};

#[derive(Debug, Clone)]
pub struct SftpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: Auth,
    /// The OpenSSH `known_hosts` file used to verify the server.
    pub known_hosts: PathBuf,
    /// Fingerprint (`SHA256:...`) of an unknown host key the user confirmed.
    pub trusted_fingerprint: Option<String>,
    /// Fingerprint of a changed host key the user confirmed. Its old
    /// `known_hosts` entries are replaced; any other new key is still rejected.
    pub replace_fingerprint: Option<String>,
    /// How often an idle connection is pinged so that routers and the server keep it open; `None` never.
    pub keepalive: Option<Duration>,
}

#[derive(Clone)]
pub enum Auth {
    Password(String),
    PrivateKey {
        path: PathBuf,
        passphrase: Option<String>,
    },
    /// Tries every key the SSH agent holds, like `ssh` does: the agent at
    /// `socket`, or the one `SSH_AUTH_SOCK` names.
    Agent {
        socket: Option<PathBuf>,
    },
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Password(_) => f.write_str("Password(..)"),
            Self::PrivateKey { path, .. } => f.debug_struct("PrivateKey").field("path", path).finish_non_exhaustive(),
            Self::Agent { socket } => f.debug_struct("Agent").field("socket", socket).finish(),
        }
    }
}

impl SftpConfig {
    pub const DEFAULT_KEEPALIVE: Duration = Duration::from_secs(30);

    /// `~/.ssh/known_hosts`, shared with the OpenSSH command line tools.
    pub fn default_known_hosts() -> Option<PathBuf> {
        std::env::home_dir().map(|home| home.join(".ssh").join("known_hosts"))
    }
}

impl SftpBackend {
    pub async fn connect(config: SftpConfig) -> Result<Self> {
        let ssh_config = Arc::new(client::Config {
            inactivity_timeout: None,
            keepalive_interval: config.keepalive,
            window_size: WINDOW_SIZE,
            ..Default::default()
        });
        let verifier = HostKeyVerifier {
            host: config.host.clone(),
            port: config.port,
            known_hosts: config.known_hosts.clone(),
            trusted_fingerprint: config.trusted_fingerprint.clone(),
            replace_fingerprint: config.replace_fingerprint.clone(),
        };

        let mut handle = client::connect(ssh_config, (config.host.as_str(), config.port), verifier).await?;
        authenticate(&mut handle, &config).await?;
        let sftp = open_sftp(&handle).await?;

        Ok(Self::new(handle, sftp))
    }
}

/// Starts an SFTP session on a channel of its own.
pub(crate) async fn open_sftp(handle: &client::Handle<HostKeyVerifier>) -> Result<SftpSession> {
    let channel = handle.channel_open_session().await.map_err(|error| match error {
        // OpenSSH refuses channels beyond `MaxSessions` (10 by default, 1 on some hardened servers).
        russh::Error::ChannelOpenFailure(_) => Error::Unsupported("another session on this connection"),
        error => connection_error(error),
    })?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(connection_error)?;
    SftpSession::new_with_config(channel.into_stream(), sftp_config())
        .await
        .map_err(|error| Error::Protocol(error.to_string()))
}

/// How much the server may send before we acknowledge it. Downloads cannot go
/// faster than this per round trip: the default 2 MiB caps a 50 ms connection
/// at about 20 MB/s. Larger windows made OpenSSH servers slower on fast LANs
/// in our measurements, so this stays at 8 MiB.
const WINDOW_SIZE: u32 = 8 * 1024 * 1024;

/// Requests kept in flight per open file. 64 reads of up to 255 KiB fill the
/// window above; 64 writes of 32 KiB match the 2 MiB window OpenSSH servers
/// grant for uploads, like the `sftp` command line tool does.
fn sftp_config() -> sftp::Config {
    sftp::Config {
        max_concurrent_reads: 64,
        max_concurrent_writes: 64,
        ..Default::default()
    }
}

async fn authenticate(handle: &mut client::Handle<HostKeyVerifier>, config: &SftpConfig) -> Result<()> {
    let result = match &config.auth {
        Auth::Password(password) => handle
            .authenticate_password(&config.username, password)
            .await
            .map_err(connection_error)?,
        Auth::PrivateKey { path, passphrase } => {
            let key = load_key(path, passphrase.as_deref())?;
            let hash_alg = rsa_hash(handle).await?;
            handle
                .authenticate_publickey(&config.username, PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg))
                .await
                .map_err(connection_error)?
        }
        Auth::Agent { socket } => authenticate_with_agent(handle, &config.username, socket.as_deref()).await?,
    };

    match result {
        AuthResult::Success => Ok(()),
        AuthResult::Failure { .. } => Err(Error::Authentication(format!(
            "the server rejected the credentials for {}",
            config.username
        ))),
    }
}

async fn authenticate_with_agent(
    handle: &mut client::Handle<HostKeyVerifier>,
    username: &str,
    socket: Option<&Path>,
) -> Result<AuthResult> {
    let mut agent = agent::connect(socket).await?;
    let identities = agent.request_identities().await.map_err(agent::error)?;
    if identities.is_empty() {
        return Err(Error::Authentication(
            "the SSH agent holds no keys; add one with ssh-add".into(),
        ));
    }
    let hash_alg = rsa_hash(handle).await?;
    let mut result = AuthResult::Failure {
        remaining_methods: MethodSet::empty(),
        partial_success: false,
    };
    for identity in identities {
        result = match identity {
            AgentIdentity::PublicKey { key, .. } => {
                handle
                    .authenticate_publickey_with(username, key, hash_alg, &mut agent)
                    .await
            }
            AgentIdentity::Certificate { certificate, .. } => {
                handle
                    .authenticate_certificate_with(username, certificate, hash_alg, &mut agent)
                    .await
            }
        }
        .map_err(|error| Error::Authentication(format!("the SSH agent could not sign in: {error}")))?;
        if matches!(result, AuthResult::Success) {
            break;
        }
    }
    Ok(result)
}

async fn rsa_hash(handle: &client::Handle<HostKeyVerifier>) -> Result<Option<HashAlg>> {
    Ok(handle
        .best_supported_rsa_hash()
        .await
        .map_err(connection_error)?
        .flatten())
}

fn connection_error(error: russh::Error) -> Error {
    Error::Connection(error.to_string())
}
