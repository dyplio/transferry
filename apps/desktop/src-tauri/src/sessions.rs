use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tokio::sync::RwLock;
use transferry_core::{Backend, EntryKind, Error, Metadata, RemotePath};
use transferry_sftp::{
    Auth, SftpBackend, SftpConfig, agent_socket, default_ssh_config, expand_home, key_needs_passphrase, ssh_config_for,
};
use transferry_transfer::Transfers;

use crate::activity::{Event, Level, took};
use crate::error::CommandError;
use crate::secrets::{Secret, Secrets};
use crate::servers::AuthMethod;
use crate::settings::SettingsStore;

/// One tab: a session of its own on a connection, with its own folder.
pub type SessionId = u32;
pub type ConnectionId = u32;

/// Open connections and their sessions, keyed by ids the frontend holds on to.
#[derive(Default)]
pub struct Sessions {
    next_id: AtomicU32,
    open: RwLock<HashMap<SessionId, Arc<Session>>>,
    connections: RwLock<HashMap<ConnectionId, Arc<Connection>>>,
}

/// A connection to a server, shared by all of its tabs, with the one transfer queue they share.
pub struct Connection {
    pub id: ConnectionId,
    /// `user@host`, as the activity log names the connection.
    pub label: String,
    pub transfers: Transfers,
    /// The transfers' own session on the connection, or the first tab's if the server allows no second one.
    transfer_backend: Arc<dyn Backend>,
    /// Signs in again for a tab when the server allows no further session on this connection.
    config: SftpConfig,
}

impl Connection {
    /// The transfers' session, for the few requests that belong with them.
    pub fn backend(&self) -> &Arc<dyn Backend> {
        &self.transfer_backend
    }
}

pub struct Session {
    pub label: String,
    pub backend: Arc<dyn Backend>,
    pub connection: Arc<Connection>,
}

impl Sessions {
    pub async fn get(&self, id: SessionId) -> Result<Arc<Session>, CommandError> {
        self.open
            .read()
            .await
            .get(&id)
            .cloned()
            .ok_or_else(|| CommandError::other("this connection has been closed"))
    }

    pub async fn connection(&self, id: ConnectionId) -> Result<Arc<Connection>, CommandError> {
        self.connections
            .read()
            .await
            .get(&id)
            .cloned()
            .ok_or_else(|| CommandError::other("this connection has been closed"))
    }

    async fn insert(&self, backend: Arc<dyn Backend>, connection: Arc<Connection>) -> SessionId {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let session = Session {
            label: connection.label.clone(),
            backend,
            connection,
        };
        self.open.write().await.insert(id, Arc::new(session));
        id
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectRequest {
    host: String,
    port: u16,
    username: String,
    #[serde(default)]
    auth: AuthMethod,
    /// `None` to use the password the keychain holds for `server_id`.
    password: Option<String>,
    /// The private key for `AuthMethod::KeyFile`. `~/` stands for the home folder.
    key_file: Option<String>,
    /// The agent for `AuthMethod::Agent`, written like `IdentityAgent`. `None` takes the one
    /// `~/.ssh/config` names for the host, else `SSH_AUTH_SOCK`.
    agent_socket: Option<String>,
    /// `None` to use the passphrase the keychain holds for `server_id`, if the key is encrypted.
    passphrase: Option<String>,
    server_id: Option<String>,
    trusted_fingerprint: Option<String>,
    replace_fingerprint: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    id: SessionId,
    connection_id: ConnectionId,
    label: String,
    home: RemotePath,
}

/// A file or directory as the frontend lists it, local or remote.
#[derive(Serialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub kind: EntryKind,
    pub size: Option<u64>,
    /// Unix timestamp in seconds.
    pub modified: Option<u64>,
    pub permissions: Option<u32>,
}

impl DirEntry {
    pub fn new(name: String, path: String, metadata: &Metadata) -> Self {
        Self {
            name,
            path,
            kind: metadata.kind,
            size: metadata.size,
            modified: metadata.modified.and_then(unix_seconds),
            permissions: metadata.permissions,
        }
    }
}

fn unix_seconds(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH).ok().map(|duration| duration.as_secs())
}

#[tauri::command]
pub async fn connect(
    request: ConnectRequest,
    app: AppHandle,
    sessions: State<'_, Sessions>,
    store: State<'_, SettingsStore>,
) -> Result<SessionInfo, CommandError> {
    let settings = store.get();
    let limits = store.limits();
    let known_hosts =
        SftpConfig::default_known_hosts().ok_or_else(|| CommandError::other("could not find the home directory"))?;
    let label = format!("{}@{}", request.username, request.host);
    let address = format!("{}:{}", request.host, request.port);
    let trusted = request
        .trusted_fingerprint
        .clone()
        .or(request.replace_fingerprint.clone());

    Event::new(Level::Info, format!("Connecting to {address}"))
        .connection(&label)
        .record(&app);
    let started = Instant::now();
    let connected = async {
        let auth = match request.auth {
            AuthMethod::KeyFile => {
                let key_file = request
                    .key_file
                    .ok_or_else(|| CommandError::other("Choose a key file to connect."))?;
                let path =
                    expand_home(&key_file).ok_or_else(|| CommandError::other("could not find the home directory"))?;
                let passphrase = match request.passphrase {
                    Some(passphrase) => Some(passphrase),
                    None => saved_passphrase(&app, request.server_id, &path).await?,
                };
                Auth::PrivateKey { path, passphrase }
            }
            AuthMethod::Agent => {
                let identity_agent = match request.agent_socket.filter(|socket| !socket.trim().is_empty()) {
                    Some(socket) => Some(socket),
                    None => configured_identity_agent(&request.host).await?,
                };
                Auth::Agent {
                    socket: identity_agent.as_deref().map(agent_socket).transpose()?.flatten(),
                }
            }
            AuthMethod::Password => Auth::Password(match request.password {
                Some(password) => password,
                None => saved_secret(&app, request.server_id, Secret::Password)
                    .await?
                    .ok_or_else(|| CommandError::password_required("Enter the password to connect."))?,
            }),
        };
        let config = SftpConfig {
            host: request.host,
            port: request.port,
            username: request.username,
            auth,
            known_hosts,
            trusted_fingerprint: request.trusted_fingerprint,
            replace_fingerprint: request.replace_fingerprint,
            keepalive: settings.keep_alive(),
        };
        let backend = SftpBackend::connect(config.clone()).await?;
        let home = backend.home().await?;
        Ok::<_, CommandError>((backend, home, config))
    }
    .await;
    let (backend, home, mut config) = match connected {
        Ok(connected) => connected,
        Err(error) => {
            let event = if error.awaits_confirmation() {
                Event::new(
                    Level::Warning,
                    format!("The host key of {address} needs your confirmation"),
                )
            } else {
                Event::new(Level::Error, format!("Could not connect to {address}"))
            };
            event.connection(&label).detail(error.message()).record(&app);
            return Err(error);
        }
    };

    let mut event = Event::new(Level::Success, format!("Connected in {}", took(started.elapsed()))).connection(&label);
    if let Some(fingerprint) = trusted {
        event = event.detail(format!("Now trusting host key {fingerprint}"));
    }
    event.record(&app);

    let connection_id = sessions.next_id.fetch_add(1, Ordering::Relaxed);
    let backend: Arc<dyn Backend> = Arc::new(backend);
    // A session of their own on the same connection, so that browsing does not wait behind the transfers.
    let transfer_backend: Arc<dyn Backend> = match backend.open_session().await {
        Ok(session) => Arc::from(session),
        Err(error) => {
            Event::new(Level::Info, "Transfers share the session used for browsing")
                .connection(&label)
                .detail(error.to_string())
                .record(&app);
            backend.clone()
        }
    };
    let (transfers, events) = Transfers::with_limits(transfer_backend.clone(), settings.concurrent_transfers, limits);
    crate::transfers::forward_events(app, connection_id, label.clone(), events);

    // The key is in known_hosts by now: signing in again must not trust anything new.
    config.trusted_fingerprint = None;
    config.replace_fingerprint = None;
    let connection = Arc::new(Connection {
        id: connection_id,
        label: label.clone(),
        transfers,
        transfer_backend,
        config,
    });
    sessions
        .connections
        .write()
        .await
        .insert(connection_id, connection.clone());
    let id = sessions.insert(backend, connection).await;
    Ok(SessionInfo {
        id,
        connection_id,
        label,
        home,
    })
}

/// Opens another tab on the connection of `session_id`: a session of its own on the same connection, so
/// nobody signs in again. If the server allows no further session, the tab signs in on a connection of its
/// own with the same credentials, and still shares the connection's transfer queue.
#[tauri::command]
pub async fn open_tab(
    session_id: SessionId,
    app: AppHandle,
    sessions: State<'_, Sessions>,
) -> Result<SessionInfo, CommandError> {
    let session = sessions.get(session_id).await?;
    let connection = session.connection.clone();
    let backend: Arc<dyn Backend> = match session.backend.open_session().await {
        Ok(backend) => Arc::from(backend),
        Err(Error::Unsupported(_)) => {
            let backend = SftpBackend::connect(connection.config.clone()).await?;
            Event::new(Level::Info, "Opened a second connection for the new tab")
                .connection(&connection.label)
                .detail("The server allows no further session on one connection")
                .record(&app);
            Arc::new(backend)
        }
        Err(error) => return Err(error.into()),
    };
    let home = backend.home().await?;
    let label = connection.label.clone();
    let connection_id = connection.id;
    let id = sessions.insert(backend, connection).await;
    Ok(SessionInfo {
        id,
        connection_id,
        label,
        home,
    })
}

/// Closes a tab. The last tab of a connection disconnects it, which stops its transfers.
#[tauri::command]
pub async fn close_tab(
    session_id: SessionId,
    app: AppHandle,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    let Some(session) = sessions.open.write().await.remove(&session_id) else {
        return Ok(());
    };
    let connection = session.connection.clone();
    let others = sessions
        .open
        .read()
        .await
        .values()
        .any(|other| other.connection.id == connection.id);
    if !others {
        return end_connection(&app, &sessions, connection, vec![session]).await;
    }
    // Without a second session, the transfers run on this tab's, which has to stay open for them.
    if !Arc::ptr_eq(&session.backend, &connection.transfer_backend) {
        let _ = session.backend.close().await;
    }
    Ok(())
}

/// `None` when the key needs no passphrase; reads the keychain only for an encrypted key.
async fn saved_passphrase(
    app: &AppHandle,
    server_id: Option<String>,
    key_file: &Path,
) -> Result<Option<String>, CommandError> {
    if !key_needs_passphrase(key_file)? {
        return Ok(None);
    }
    let passphrase = saved_secret(app, server_id, Secret::Passphrase).await?.ok_or_else(|| {
        CommandError::passphrase_required(format!("Enter the passphrase of {} to connect.", key_file.display()))
    })?;
    Ok(Some(passphrase))
}

/// The `IdentityAgent` that `~/.ssh/config` sets for `host`, e.g. under `Host *`. Apps started from
/// the Finder only see the system agent in `SSH_AUTH_SOCK`, so this is how a password manager's
/// agent is found.
async fn configured_identity_agent(host: &str) -> Result<Option<String>, CommandError> {
    let Some(path) = default_ssh_config() else {
        return Ok(None);
    };
    let host = host.to_owned();
    let resolved = tauri::async_runtime::spawn_blocking(move || {
        ssh_config_for(&path, &host).map_err(|error| CommandError::other(format!("{}: {error}", path.display())))
    })
    .await
    .map_err(|error| CommandError::other(error.to_string()))??;
    Ok(resolved.identity_agent)
}

/// A connection without a saved server has nothing stored, which is `None` as well.
async fn saved_secret(
    app: &AppHandle,
    server_id: Option<String>,
    secret: Secret,
) -> Result<Option<String>, CommandError> {
    let Some(server_id) = server_id else {
        return Ok(None);
    };
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || app.state::<Secrets>().get(&server_id, secret))
        .await
        .map_err(|error| CommandError::other(error.to_string()))?
}

/// Closes a connection with all of its tabs and stops its transfers.
#[tauri::command]
pub async fn disconnect(
    connection_id: ConnectionId,
    app: AppHandle,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    let Ok(connection) = sessions.connection(connection_id).await else {
        return Ok(());
    };
    let mut tabs = Vec::new();
    sessions.open.write().await.retain(|_, session| {
        let keep = session.connection.id != connection_id;
        if !keep {
            tabs.push(session.clone());
        }
        keep
    });
    end_connection(&app, &sessions, connection, tabs).await
}

async fn end_connection(
    app: &AppHandle,
    sessions: &Sessions,
    connection: Arc<Connection>,
    tabs: Vec<Arc<Session>>,
) -> Result<(), CommandError> {
    sessions.connections.write().await.remove(&connection.id);
    connection.transfers.cancel_all();
    crate::edits::connection_closed(app, connection.id);
    // Each session counts on its connection, which ends with the last of them.
    let _ = connection.transfer_backend.close().await;
    let mut closed = Ok(());
    for tab in tabs {
        if let Err(error) = tab.backend.close().await {
            closed = Err(error);
        }
    }
    let event = match &closed {
        Ok(()) => Event::new(Level::Info, "Disconnected"),
        Err(error) => {
            Event::new(Level::Warning, "Disconnected, but closing the connection failed").detail(error.to_string())
        }
    };
    event.connection(&connection.label).record(app);
    Ok(closed?)
}

#[tauri::command]
pub async fn list_directory(
    session_id: SessionId,
    path: String,
    app: AppHandle,
    sessions: State<'_, Sessions>,
) -> Result<Vec<DirEntry>, CommandError> {
    let session = sessions.get(session_id).await?;
    let started = Instant::now();
    let entries = match session.backend.list(&RemotePath::parse(&path)?).await {
        Ok(entries) => entries,
        Err(error) => {
            let error = CommandError::from(error);
            Event::new(Level::Error, format!("Could not open {path}"))
                .connection(&session.label)
                .detail(error.message())
                .record(&app);
            return Err(error);
        }
    };
    Event::new(Level::Info, format!("Listed {path}"))
        .connection(&session.label)
        .detail(format!(
            "{} {} in {}",
            entries.len(),
            if entries.len() == 1 { "item" } else { "items" },
            took(started.elapsed())
        ))
        .record(&app);

    Ok(entries
        .into_iter()
        .map(|entry| DirEntry::new(entry.name, entry.path.to_string(), &entry.metadata))
        .collect())
}
