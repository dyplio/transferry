//! Remote files opened in a local app: each is downloaded into a folder of its own in the app's cache,
//! watched there, and uploaded again whenever the app saves it.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use notify_debouncer_mini::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::{DebounceEventResult, Debouncer, new_debouncer};
use tauri::{AppHandle, Manager, State};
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

impl Edits {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Downloads a remote file and opens it in the app the system opens such files with. Saving it there uploads
/// it again. A file that is already open is opened again as it is, without downloading it once more.
#[tauri::command]
pub async fn open_remote_file(
    session_id: SessionId,
    path: String,
    app: AppHandle,
    sessions: State<'_, Sessions>,
    edits: State<'_, Edits>,
) -> Result<(), CommandError> {
    let session = sessions.get(session_id).await?;
    let connection = session.connection.clone();
    let remote = RemotePath::parse(&path)?;

    let already_open = edits
        .lock()
        .open
        .values()
        .find(|edit| edit.connection_id == connection.id && edit.remote == remote)
        .map(|edit| (edit.local.clone(), edit.stage));
    match already_open {
        // It opens once the download is done.
        Some((_, Stage::Downloading)) => return Ok(()),
        Some((local, _)) => return open_in_app(&app, &local),
        None => {}
    }

    let metadata = session.backend.stat(&remote).await?;
    if !metadata.is_file() {
        return Err(CommandError::other("Only files can be opened in another app."));
    }
    let name = remote
        .file_name()
        .ok_or_else(|| CommandError::other("the root directory cannot be opened"))?;
    let name = safe_file_name(name)?;
    let folder = edit_folder(&app)?;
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
            _watcher: None,
        },
    );
    Ok(())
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

/// Called with the end of every transfer; acts on those an opened file waits for.
pub fn transfer_ended(app: &AppHandle, connection_id: ConnectionId, transfer: TransferId, finished: bool) {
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
                tauri::async_runtime::spawn(async move { saved(&app, id).await });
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
            if finished {
                edit.synced = Some(uploading);
            }
            edit.stage = Stage::Idle;
            let (remote, connection_id) = (edit.remote.clone(), edit.connection_id);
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
                if again {
                    saved(&app, id).await;
                }
            });
        }
        Stage::Idle => {}
    }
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

/// Something changed in the folder of an opened file: upload the file if it was saved, unless the server's
/// copy changed since it was downloaded.
async fn saved(app: &AppHandle, id: EditId) {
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
            Stage::Downloading => return,
            Stage::Uploading { uploading, again } => {
                *again |= *uploading != current;
                return;
            }
            Stage::Idle if edit.synced == Some(current) => return,
            Stage::Idle => {}
        }
        edit.stage = Stage::Uploading {
            uploading: current,
            again: false,
        };
        (
            edit.connection_id,
            edit.remote.clone(),
            edit.local.clone(),
            edit.server,
            current,
        )
    };

    let upload = async {
        let connection = app.state::<Sessions>().connection(connection_id).await?;
        let metadata = connection.backend().stat(&remote).await?;
        if Stamp::from(&metadata) != server {
            return Err(CommandError::other(
                "It changed on the server since you opened it. Open it again to edit the server's version.",
            ));
        }
        Ok(enqueue_upload(&connection, local, remote.clone(), uploading.size))
    }
    .await;

    let edits = app.state::<Edits>();
    let mut inner = edits.lock();
    match upload {
        Ok(transfer) => {
            inner.transfers.insert((connection_id, transfer), id);
        }
        Err(error) => {
            if let Some(edit) = inner.open.get_mut(&id) {
                edit.stage = Stage::Idle;
                Event::new(Level::Error, format!("Did not upload {}", edit.remote))
                    .connection(&edit.connection)
                    .detail(error.message())
                    .record(app);
            }
        }
    }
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
        if edit.stage == Stage::Downloading || edit.synced.is_some() && edit.synced == Stamp::local(&edit.local) {
            remove_folder(&edit.local);
        } else {
            Event::new(Level::Warning, format!("Kept the unsaved changes to {}", edit.remote))
                .connection(&edit.connection)
                .detail(format!(
                    "They were not uploaded. The file is at {}",
                    edit.local.display()
                ))
                .record(app);
        }
    }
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
