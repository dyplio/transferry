//! Remote files opened in a local app: each is downloaded into a folder of its own in the app's cache,
//! watched there, and uploaded again whenever the app saves it.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use notify_debouncer_mini::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::{DebounceEventResult, Debouncer, new_debouncer};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State, UserAttentionType};
use tauri_plugin_opener::OpenerExt;
use transferry_core::{Metadata, RemotePath};
use transferry_transfer::{OnConflict, Transfer, TransferId};

use crate::activity::{Event, Level};
use crate::error::CommandError;
use crate::sessions::{Connection, ConnectionId, SessionId, Sessions};
use crate::transfers::safe_file_name;

/// Editors often save in several steps (write a temporary file, rename it over the old one): wait until they
/// are done before uploading.
const SETTLE: Duration = Duration::from_millis(500);

type EditId = u64;

#[derive(Default)]
pub struct Edits(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    next_id: EditId,
    open: HashMap<EditId, Edit>,
    /// The download or upload each edit waits for.
    transfers: HashMap<(ConnectionId, TransferId), EditId>,
}

struct Edit {
    connection_id: ConnectionId,
    connection: String,
    remote: RemotePath,
    local: PathBuf,
    /// What the server held when the file was downloaded or last uploaded. A save is only uploaded while the
    /// server still holds exactly that, so nobody else's change is overwritten unseen.
    server: Stamp,
    /// The local copy as it was when it last matched the server.
    synced: Option<Stamp>,
    stage: Stage,
    /// Why the last upload failed, until one succeeds.
    failure: Option<String>,
    uploaded: Option<SystemTime>,
    _watcher: Option<Debouncer<RecommendedWatcher>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Downloading,
    Idle,
    /// Checking the server or uploading the copy as `uploading` describes it. `again` means it was saved once
    /// more in the meantime.
    Uploading {
        uploading: Stamp,
        again: bool,
    },
    /// The server's copy changed since it was opened or last uploaded, to what `server` describes. Saves are
    /// not uploaded until the user decides.
    Conflict {
        server: Stamp,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    size: Option<u64>,
    modified: Option<SystemTime>,
}

impl From<&Metadata> for Stamp {
    fn from(metadata: &Metadata) -> Self {
        Self {
            size: metadata.size,
            modified: metadata.modified,
        }
    }
}

impl Stamp {
    fn local(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            size: Some(metadata.len()),
            modified: metadata.modified().ok(),
        })
    }
}

impl Edit {
    /// Whether the copy holds changes the server does not have.
    fn unsaved(&self) -> bool {
        self.stage != Stage::Downloading && (self.synced.is_none() || self.synced != Stamp::local(&self.local))
    }
}

impl Edits {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// An opened file as the frontend shows it.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditInfo {
    id: EditId,
    connection_id: ConnectionId,
    remote: RemotePath,
    name: String,
    local: String,
    state: EditState,
    /// The copy holds changes that are not on the server yet.
    unsaved: bool,
    /// Unix seconds of the last upload.
    uploaded: Option<u64>,
    failure: Option<String>,
    /// For a conflict: what the server holds now, and the copy that was saved.
    server_size: Option<u64>,
    server_modified: Option<u64>,
    local_size: Option<u64>,
    local_modified: Option<u64>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
enum EditState {
    Downloading,
    Editing,
    Uploading,
    Conflict,
    Failed,
}

fn unix_seconds(time: Option<SystemTime>) -> Option<u64> {
    time?.duration_since(UNIX_EPOCH).ok().map(|duration| duration.as_secs())
}

impl Inner {
    fn list(&self) -> Vec<EditInfo> {
        let mut list: Vec<EditInfo> = self
            .open
            .iter()
            .map(|(id, edit)| {
                let state = match edit.stage {
                    Stage::Downloading => EditState::Downloading,
                    Stage::Uploading { .. } => EditState::Uploading,
                    Stage::Conflict { .. } => EditState::Conflict,
                    Stage::Idle if edit.failure.is_some() => EditState::Failed,
                    Stage::Idle => EditState::Editing,
                };
                let server = match edit.stage {
                    Stage::Conflict { server } => Some(server),
                    _ => None,
                };
                let local = Stamp::local(&edit.local);
                EditInfo {
                    id: *id,
                    connection_id: edit.connection_id,
                    remote: edit.remote.clone(),
                    name: edit.remote.file_name().unwrap_or_default().to_owned(),
                    local: edit.local.to_string_lossy().into_owned(),
                    state,
                    unsaved: edit.unsaved(),
                    uploaded: unix_seconds(edit.uploaded),
                    failure: edit.failure.clone(),
                    server_size: server.and_then(|server| server.size),
                    server_modified: unix_seconds(server.and_then(|server| server.modified)),
                    local_size: local.and_then(|local| local.size),
                    local_modified: unix_seconds(local.and_then(|local| local.modified)),
                }
            })
            .collect();
        list.sort_by_key(|edit| edit.id);
        list
    }
}

/// Tells the frontend which files are open, after every change.
fn publish(app: &AppHandle, inner: &Inner) {
    let _ = app.emit("edits", inner.list());
}

#[tauri::command]
pub fn list_edits(edits: State<'_, Edits>) -> Vec<EditInfo> {
    edits.lock().list()
}

/// Downloads a remote file and opens it in the app the system opens such files with. Saving it there uploads
/// it again. A file that is already open is opened again as it is, without downloading it once more.
#[tauri::command]
pub async fn open_remote_file(
    session_id: SessionId,
    path: String,
    app: AppHandle,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    let session = sessions.get(session_id).await?;
    open(&app, &session.connection, RemotePath::parse(&path)?).await
}

async fn open(app: &AppHandle, connection: &Arc<Connection>, remote: RemotePath) -> Result<(), CommandError> {
    let edits = app.state::<Edits>();
    let already_open = edits
        .lock()
        .open
        .values()
        .find(|edit| edit.connection_id == connection.id && edit.remote == remote)
        .map(|edit| (edit.local.clone(), edit.stage));
    match already_open {
        // It opens once the download is done.
        Some((_, Stage::Downloading)) => return Ok(()),
        Some((local, _)) => return open_in_app(app, &local),
        None => {}
    }

    let metadata = connection.backend().stat(&remote).await?;
    if !metadata.is_file() {
        return Err(CommandError::other("Only files can be edited in another app."));
    }
    let name = remote
        .file_name()
        .ok_or_else(|| CommandError::other("the root directory cannot be opened"))?;
    let name = safe_file_name(name)?;
    let folder = edit_folder(app)?;
    fs::create_dir_all(&folder)
        .map_err(|error| CommandError::other(format!("could not create {}: {error}", folder.display())))?;
    let local = folder.join(name);

    let mut inner = edits.lock();
    let id = inner.next_id;
    inner.next_id += 1;
    let transfer = connection.transfers.enqueue(
        Transfer::Download {
            remote: remote.clone(),
            local: local.clone(),
        },
        OnConflict::Overwrite,
        metadata.size,
    );
    inner.transfers.insert((connection.id, transfer), id);
    inner.open.insert(
        id,
        Edit {
            connection_id: connection.id,
            connection: connection.label.clone(),
            remote,
            local,
            server: Stamp::from(&metadata),
            synced: None,
            stage: Stage::Downloading,
            failure: None,
            uploaded: None,
            _watcher: None,
        },
    );
    publish(app, &inner);
    Ok(())
}

/// What to do with a save when the server's copy changed since the file was opened.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Resolution {
    /// Upload the saved copy over the server's.
    Replace,
    /// Leave both as they are. The next save asks again.
    Keep,
    /// Stop editing this copy, keeping it on disk, and open the server's version instead.
    OpenServerVersion,
}

#[tauri::command]
pub async fn resolve_edit_conflict(
    id: EditId,
    resolution: Resolution,
    app: AppHandle,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    let (connection_id, remote) = {
        let edits = app.state::<Edits>();
        let mut inner = edits.lock();
        let edit = inner
            .open
            .get_mut(&id)
            .ok_or_else(|| CommandError::other("this file is no longer open"))?;
        let Stage::Conflict { server } = edit.stage else {
            return Ok(());
        };
        edit.stage = Stage::Idle;
        if matches!(resolution, Resolution::Replace) {
            // What the user now knows the server holds, and chose to replace.
            edit.server = server;
        }
        let found = (edit.connection_id, edit.remote.clone());
        publish(&app, &inner);
        found
    };
    match resolution {
        Resolution::Replace => {
            upload(&app, id, true).await;
            Ok(())
        }
        Resolution::Keep => Ok(()),
        Resolution::OpenServerVersion => {
            stop(&app, id);
            let connection = sessions.connection(connection_id).await?;
            open(&app, &connection, remote).await
        }
    }
}

/// Uploads the last save again after an upload failed.
#[tauri::command]
pub async fn retry_edit_upload(id: EditId, app: AppHandle) {
    upload(&app, id, true).await;
}

/// Stops watching an opened file. Its copy is deleted unless it holds changes the server does not have.
#[tauri::command]
pub fn stop_editing(id: EditId, app: AppHandle) {
    stop(&app, id);
}

fn stop(app: &AppHandle, id: EditId) {
    let edits = app.state::<Edits>();
    let mut inner = edits.lock();
    inner.transfers.retain(|_, edit| *edit != id);
    if let Some(edit) = inner.open.remove(&id) {
        discard(app, edit);
    }
    publish(app, &inner);
}

/// Deletes the copy of a file that is no longer watched, unless that would lose changes.
fn discard(app: &AppHandle, edit: Edit) {
    if edit.unsaved() {
        Event::new(Level::Warning, format!("Kept the unsaved changes to {}", edit.remote))
            .connection(&edit.connection)
            .detail(format!(
                "They were not uploaded. The file is at {}",
                edit.local.display()
            ))
            .record(app);
    } else {
        remove_folder(&edit.local);
    }
}

/// A folder of its own for each opened file, so the file keeps its name (apps pick their mode by it) and
/// its watcher sees nothing else. Named by the time, so it never clashes with one left from an earlier run.
fn edit_folder(app: &AppHandle) -> Result<PathBuf, CommandError> {
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|error| CommandError::other(format!("could not find the cache folder: {error}")))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    Ok(cache.join("edits").join(format!("{now:x}")))
}

/// Files without an extension, or with one no app claims, are common on servers (config files, logs, exports).
/// The system has no app for them, so they open in its text editor instead.
#[cfg(target_os = "macos")]
const TEXT_EDITOR: Option<&str> = Some("TextEdit");
#[cfg(target_os = "windows")]
const TEXT_EDITOR: Option<&str> = Some("notepad");
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const TEXT_EDITOR: Option<&str> = None;

fn open_in_app(app: &AppHandle, local: &Path) -> Result<(), CommandError> {
    let path = local.to_string_lossy();
    let opener = app.opener();
    opener
        .open_path(path.clone(), None::<&str>)
        .or_else(|error| match TEXT_EDITOR {
            Some(editor) => opener.open_path(path, Some(editor)),
            None => Err(error),
        })
        .map_err(|error| CommandError::other(format!("could not open {}: {error}", local.display())))
}

/// Called with the end of every transfer; acts on those an opened file waits for. `failure` says why it failed.
pub fn transfer_ended(
    app: &AppHandle,
    connection_id: ConnectionId,
    transfer: TransferId,
    finished: bool,
    failure: Option<String>,
) {
    let edits = app.state::<Edits>();
    let mut inner = edits.lock();
    let Some(id) = inner.transfers.remove(&(connection_id, transfer)) else {
        return;
    };
    let Some(edit) = inner.open.get_mut(&id) else {
        return;
    };
    match edit.stage {
        Stage::Downloading if finished => {
            edit.synced = Stamp::local(&edit.local);
            edit.stage = Stage::Idle;
            let saved_by = app.clone();
            let on_change = move || {
                let app = saved_by.clone();
                tauri::async_runtime::spawn(async move { upload(&app, id, false).await });
            };
            match watch(&edit.local, on_change) {
                Ok(watcher) => edit._watcher = Some(watcher),
                Err(error) => {
                    Event::new(Level::Warning, format!("Saving {} will not upload it", edit.remote))
                        .connection(&edit.connection)
                        .detail(error.message())
                        .record(app);
                }
            }
            let opened = open_in_app(app, &edit.local);
            let event = match &opened {
                Ok(()) => {
                    Event::new(Level::Info, format!("Opened {}", edit.remote)).detail("Saving it uploads it again")
                }
                Err(error) => {
                    Event::new(Level::Error, format!("Could not open {}", edit.remote)).detail(error.message())
                }
            };
            event.connection(&edit.connection).record(app);
            if opened.is_err() {
                let edit = inner.open.remove(&id).expect("looked up above");
                remove_folder(&edit.local);
            }
        }
        // The transfer list and activity log already show why the download failed.
        Stage::Downloading => {
            let edit = inner.open.remove(&id).expect("looked up above");
            remove_folder(&edit.local);
        }
        Stage::Uploading { uploading, again } => {
            edit.stage = Stage::Idle;
            if finished {
                edit.synced = Some(uploading);
                edit.failure = None;
                edit.uploaded = Some(SystemTime::now());
            } else {
                edit.failure = Some(failure.unwrap_or_else(|| "The upload was stopped.".to_owned()));
            }
            let (remote, connection_id) = (edit.remote.clone(), edit.connection_id);
            publish(app, &inner);
            drop(inner);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if finished {
                    // The server's own time for what it now holds, for the next comparison.
                    if let Ok(connection) = app.state::<Sessions>().connection(connection_id).await
                        && let Ok(metadata) = connection.backend().stat(&remote).await
                        && let Some(edit) = app.state::<Edits>().lock().open.get_mut(&id)
                    {
                        edit.server = Stamp::from(&metadata);
                    }
                }
                if again && finished {
                    upload(&app, id, false).await;
                }
            });
            return;
        }
        Stage::Idle | Stage::Conflict { .. } => {}
    }
    publish(app, &inner);
}

fn watch(local: &Path, on_change: impl Fn() + Send + 'static) -> Result<Debouncer<RecommendedWatcher>, CommandError> {
    let mut debouncer = new_debouncer(SETTLE, move |result: DebounceEventResult| {
        if result.is_ok() {
            on_change();
        }
    })
    .map_err(|error| CommandError::other(error.to_string()))?;
    // The folder, not the file: an app that saves by renaming a new file over the old one replaces what a
    // watcher on the file itself would follow.
    let folder = local.parent().unwrap_or(local);
    debouncer
        .watcher()
        .watch(folder, RecursiveMode::NonRecursive)
        .map_err(|error| CommandError::other(error.to_string()))?;
    Ok(debouncer)
}

/// Uploads the copy of an opened file if it changed since it last matched the server, or with `again` even if
/// not (after a failed upload). Never over a server copy that changed meanwhile: that waits for the user.
async fn upload(app: &AppHandle, id: EditId, again: bool) {
    let (connection_id, remote, local, server, uploading) = {
        let edits = app.state::<Edits>();
        let mut inner = edits.lock();
        let Some(edit) = inner.open.get_mut(&id) else {
            return;
        };
        let Some(current) = Stamp::local(&edit.local) else {
            // Removed, or halfway through being replaced: the next event tells.
            return;
        };
        match &mut edit.stage {
            Stage::Downloading | Stage::Conflict { .. } => return,
            Stage::Uploading { uploading, again } => {
                *again |= *uploading != current;
                return;
            }
            Stage::Idle if !again && edit.synced == Some(current) => return,
            Stage::Idle => {}
        }
        edit.stage = Stage::Uploading {
            uploading: current,
            again: false,
        };
        let found = (
            edit.connection_id,
            edit.remote.clone(),
            edit.local.clone(),
            edit.server,
            current,
        );
        publish(app, &inner);
        found
    };

    let checked = async {
        let connection = app.state::<Sessions>().connection(connection_id).await?;
        let metadata = connection.backend().stat(&remote).await?;
        let now = Stamp::from(&metadata);
        if now != server {
            return Ok(Err(now));
        }
        Ok(Ok(enqueue_upload(&connection, local, remote.clone(), uploading.size)))
    }
    .await;

    let edits = app.state::<Edits>();
    let mut inner = edits.lock();
    let Some(edit) = inner.open.get_mut(&id) else {
        return;
    };
    match checked {
        Ok(Ok(transfer)) => {
            inner.transfers.insert((connection_id, transfer), id);
        }
        Ok(Err(server)) => {
            edit.stage = Stage::Conflict { server };
            Event::new(Level::Warning, format!("{} changed on the server", edit.remote))
                .connection(&edit.connection)
                .detail("Your save was not uploaded. Choose what to do in Transferry.")
                .record(app);
            // The user is in the editor: draw their attention to the question waiting here.
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.request_user_attention(Some(UserAttentionType::Informational));
            }
        }
        Err::<_, CommandError>(error) => {
            edit.stage = Stage::Idle;
            edit.failure = Some(error.message().to_owned());
            Event::new(Level::Error, format!("Could not upload {}", edit.remote))
                .connection(&edit.connection)
                .detail(error.message())
                .record(app);
        }
    }
    publish(app, &inner);
}

fn enqueue_upload(connection: &Connection, local: PathBuf, remote: RemotePath, size: Option<u64>) -> TransferId {
    connection
        .transfers
        .enqueue(Transfer::Upload { local, remote }, OnConflict::Overwrite, size)
}

/// Stops watching the files opened from a connection that closed. A copy is only deleted when the server holds
/// what it holds, so no saved change is lost.
pub fn connection_closed(app: &AppHandle, connection_id: ConnectionId) {
    let edits = app.state::<Edits>();
    let mut inner = edits.lock();
    inner
        .transfers
        .retain(|(connection, _), _| *connection != connection_id);
    let closed: Vec<EditId> = inner
        .open
        .iter()
        .filter(|(_, edit)| edit.connection_id == connection_id)
        .map(|(id, _)| *id)
        .collect();
    for id in closed {
        let edit = inner.open.remove(&id).expect("listed above");
        discard(app, edit);
    }
    publish(app, &inner);
}

fn remove_folder(local: &Path) {
    if let Some(folder) = local.parent() {
        let _ = fs::remove_dir_all(folder);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn edit(local: PathBuf, synced: Option<Stamp>, stage: Stage) -> Edit {
        Edit {
            connection_id: 1,
            connection: "deploy@web-01".to_owned(),
            remote: RemotePath::parse("/etc/nginx/nginx.conf").unwrap(),
            local,
            server: Stamp {
                size: Some(3),
                modified: None,
            },
            synced,
            stage,
            failure: None,
            uploaded: None,
            _watcher: None,
        }
    }

    #[test]
    fn a_copy_counts_as_unsaved_until_the_server_has_what_it_holds() {
        let folder = std::env::temp_dir().join(format!("transferry-unsaved-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("nginx.conf");
        fs::write(&file, "old").unwrap();
        let synced = Stamp::local(&file);

        assert!(!edit(file.clone(), synced, Stage::Idle).unsaved());
        assert!(!edit(file.clone(), None, Stage::Downloading).unsaved());
        fs::write(&file, "new, longer").unwrap();
        assert!(edit(file.clone(), synced, Stage::Idle).unsaved());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_frontend_sees_conflicts_and_failed_uploads() {
        let server = Stamp {
            size: Some(9),
            modified: Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        };
        let mut failed = edit(PathBuf::from("/missing/a"), None, Stage::Idle);
        failed.failure = Some("Permission denied".to_owned());
        let inner = Inner {
            next_id: 2,
            open: HashMap::from([
                (0, edit(PathBuf::from("/missing/b"), None, Stage::Conflict { server })),
                (1, failed),
            ]),
            transfers: HashMap::new(),
        };
        let list = serde_json::to_value(inner.list()).unwrap();
        assert_eq!(list[0]["state"], "conflict");
        assert_eq!(list[0]["name"], "nginx.conf");
        assert_eq!(list[0]["serverSize"], 9);
        assert_eq!(list[0]["serverModified"], 1_700_000_000);
        assert_eq!(list[1]["state"], "failed");
        assert_eq!(list[1]["failure"], "Permission denied");
        assert_eq!(list[1]["unsaved"], true);
    }

    #[test]
    fn a_save_by_renaming_a_new_file_over_the_old_one_is_noticed() {
        let folder = std::env::temp_dir().join(format!("transferry-edits-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("nginx.conf");
        fs::write(&file, "old").unwrap();
        let before = Stamp::local(&file);

        let (changed, changes) = mpsc::channel();
        let _watcher = watch(&file, move || {
            let _ = changed.send(());
        })
        .unwrap();
        let temporary = folder.join(".nginx.conf.swp");
        fs::write(&temporary, "new, longer").unwrap();
        fs::rename(&temporary, &file).unwrap();

        changes
            .recv_timeout(Duration::from_secs(5))
            .expect("no change reported");
        assert_ne!(Stamp::local(&file), before);
        fs::remove_dir_all(&folder).unwrap();
    }
}
