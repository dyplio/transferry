use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::mpsc::UnboundedReceiver;
use transferry_core::RemotePath;
use transferry_transfer::{OnConflict, Transfer, TransferEvent, TransferId};

use crate::activity::{Event, Level, record_all, took};
use crate::error::CommandError;
use crate::sessions::{ConnectionId, SessionId, Sessions};
use crate::settings::SettingsStore;

/// What to do with files that already exist at the destination.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Conflict {
    Overwrite,
    Skip,
    Resume,
    /// Downloads only: save under a free name like `report (1).pdf`.
    KeepBoth,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferRequest {
    direction: Direction,
    local: PathBuf,
    remote: String,
    /// What the list showed before, so the queue's remaining time stays known.
    size: Option<u64>,
}

/// A file to download, with the size its listing showed.
#[derive(Deserialize)]
pub struct RemoteFile {
    path: String,
    size: Option<u64>,
}

#[tauri::command]
pub async fn upload(
    session_id: SessionId,
    local_paths: Vec<PathBuf>,
    remote_dir: String,
    on_conflict: Conflict,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    let on_conflict = match on_conflict {
        Conflict::Overwrite => OnConflict::Overwrite,
        Conflict::Skip => OnConflict::Skip,
        Conflict::Resume => OnConflict::Resume,
        Conflict::KeepBoth => {
            return Err(CommandError::other(
                "keeping both files is only available for downloads",
            ));
        }
    };
    let session = sessions.get(session_id).await?;
    let remote_dir = RemotePath::parse(&remote_dir)?;

    // Check every path before queueing any, so a bad one does not leave half a batch behind.
    let uploads = local_paths
        .into_iter()
        .map(|local| {
            let name = local
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| CommandError::other(format!("{} has no usable file name", local.display())))?;
            let remote = remote_dir.join(name)?;
            // Only for the estimate: a folder or an unreadable file fails when its turn comes.
            let size = std::fs::metadata(&local)
                .ok()
                .filter(|metadata| metadata.is_file())
                .map(|metadata| metadata.len());
            Ok((Transfer::Upload { local, remote }, size))
        })
        .collect::<Result<Vec<_>, CommandError>>()?;
    for (upload, size) in uploads {
        session.connection.transfers.enqueue(upload, on_conflict, size);
    }
    Ok(())
}

/// Downloads into `local_dir`, or the download folder of the settings when it is not given.
#[tauri::command]
pub async fn download(
    session_id: SessionId,
    remote_files: Vec<RemoteFile>,
    local_dir: Option<PathBuf>,
    on_conflict: Conflict,
    app: AppHandle,
    sessions: State<'_, Sessions>,
    settings: State<'_, SettingsStore>,
) -> Result<(), CommandError> {
    let local_dir = match local_dir.or(settings.get().download_folder) {
        Some(dir) if dir.is_dir() => dir,
        Some(dir) => {
            return Err(CommandError::other(format!(
                "The download folder {} does not exist. Choose another one in Settings.",
                dir.display()
            )));
        }
        None => app
            .path()
            .download_dir()
            .map_err(|error| CommandError::other(format!("could not find the Downloads folder: {error}")))?,
    };
    let session = sessions.get(session_id).await?;

    let downloads = remote_files
        .into_iter()
        .map(|RemoteFile { path, size }| {
            let remote = RemotePath::parse(&path)?;
            let name = remote
                .file_name()
                .ok_or_else(|| CommandError::other("the root directory cannot be downloaded"))?;
            let mut local = local_dir.join(safe_file_name(name)?);
            if matches!(on_conflict, Conflict::KeepBoth) {
                local = free_path(local);
            }
            Ok((Transfer::Download { remote, local }, size))
        })
        .collect::<Result<Vec<_>, CommandError>>()?;
    let on_conflict = match on_conflict {
        Conflict::Overwrite | Conflict::KeepBoth => OnConflict::Overwrite,
        Conflict::Skip => OnConflict::Skip,
        Conflict::Resume => OnConflict::Resume,
    };
    for (download, size) in downloads {
        session.connection.transfers.enqueue(download, on_conflict, size);
    }
    Ok(())
}

/// Queues a failed or cancelled transfer again, continuing where it stopped.
#[tauri::command]
pub async fn retry_transfer(
    connection_id: ConnectionId,
    transfer: TransferRequest,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    let TransferRequest {
        direction,
        local,
        remote,
        size,
    } = transfer;
    let remote = RemotePath::parse(&remote)?;
    let transfer = match direction {
        Direction::Upload => Transfer::Upload { local, remote },
        Direction::Download => Transfer::Download { remote, local },
    };
    sessions
        .connection(connection_id)
        .await?
        .transfers
        .enqueue(transfer, OnConflict::Resume, size);
    Ok(())
}

/// Stops a waiting or running transfer until it is resumed. A running one stops after its current chunk.
#[tauri::command]
pub async fn pause_transfer(
    connection_id: ConnectionId,
    id: TransferId,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    sessions.connection(connection_id).await?.transfers.pause(id);
    Ok(())
}

#[tauri::command]
pub async fn resume_transfer(
    connection_id: ConnectionId,
    id: TransferId,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    sessions.connection(connection_id).await?.transfers.resume(id);
    Ok(())
}

#[tauri::command]
pub async fn pause_all_transfers(
    connection_id: ConnectionId,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    sessions.connection(connection_id).await?.transfers.pause_all();
    Ok(())
}

#[tauri::command]
pub async fn resume_all_transfers(
    connection_id: ConnectionId,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    sessions.connection(connection_id).await?.transfers.resume_all();
    Ok(())
}

#[tauri::command]
pub async fn cancel_transfer(
    connection_id: ConnectionId,
    id: TransferId,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    sessions.connection(connection_id).await?.transfers.cancel(id);
    Ok(())
}

/// Stops every waiting, running and paused transfer of the connection. Partial files stay, so each can be resumed.
#[tauri::command]
pub async fn cancel_all_transfers(
    connection_id: ConnectionId,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    sessions.connection(connection_id).await?.transfers.cancel_all();
    Ok(())
}

/// How often a connection's transfers update the frontend at most. A folder of small files finishes
/// hundreds of transfers a second, and an IPC message for each would keep the webview from responding.
const BATCH_INTERVAL: Duration = Duration::from_millis(100);
/// Keeps one message quick to handle, e.g. right after 50,000 files were queued at once.
const MAX_BATCH: usize = 5000;

/// Sends the events of one connection's transfers to the frontend in batches, as `transfers` events,
/// and how each one ended to the activity log.
pub fn forward_events(
    app: AppHandle,
    connection_id: ConnectionId,
    connection: String,
    mut events: UnboundedReceiver<TransferEvent>,
) {
    tauri::async_runtime::spawn(async move {
        let mut running = HashMap::new();
        let mut batch = Vec::new();
        while events.recv_many(&mut batch, MAX_BATCH).await > 0 {
            let mut updates = Vec::with_capacity(batch.len());
            let mut outcomes = Vec::new();
            let mut stopped = Vec::new();
            for event in batch.drain(..) {
                if event.is_final() {
                    let finished = matches!(event, TransferEvent::Finished { .. });
                    crate::edits::transfer_ended(&app, connection_id, event.id(), finished);
                }
                let Some(update) = TransferUpdate::new(connection_id, event) else {
                    continue;
                };
                if let Some(event) = activity(&mut running, &update) {
                    let event = event.connection(&connection);
                    if matches!(update.change, Change::Cancelled) {
                        stopped.push(event);
                    } else {
                        outcomes.push(event);
                    }
                }
                updates.push(update);
            }
            // Cancelling everything stops thousands of waiting transfers at once: one line says it all.
            if stopped.len() > 1 {
                outcomes.push(
                    Event::new(Level::Info, format!("Stopped {} transfers", stopped.len())).connection(&connection),
                );
            } else {
                outcomes.append(&mut stopped);
            }
            record_all(&app, outcomes);
            // Fails only while the window is closing, when nobody is listening anymore.
            let _ = app.emit("transfers", updates);
            // Whatever arrives in the meantime goes out with the next batch.
            tokio::time::sleep(BATCH_INTERVAL).await;
        }
    });
}

/// Remembers each transfer from `Queued` on, so the outcome can name the file and the time it took.
struct Running {
    direction: Direction,
    name: String,
    started: Option<Instant>,
    /// Time spent moving data before the last pause; the pauses themselves do not count.
    before_pause: Duration,
}

fn activity(running: &mut HashMap<TransferId, Running>, update: &TransferUpdate) -> Option<Event> {
    if let Change::Queued { direction, name, .. } = &update.change {
        running.insert(
            update.id,
            Running {
                direction: *direction,
                name: name.clone(),
                started: None,
                before_pause: Duration::ZERO,
            },
        );
        return None;
    }
    match update.change {
        Change::Started { .. } => {
            if let Some(transfer) = running.get_mut(&update.id) {
                transfer.started = Some(Instant::now());
            }
            return None;
        }
        Change::Paused { .. } => {
            if let Some(transfer) = running.get_mut(&update.id)
                && let Some(started) = transfer.started.take()
            {
                transfer.before_pause += started.elapsed();
            }
            return None;
        }
        Change::Progress { .. } | Change::Resumed => return None,
        _ => {}
    }

    let Running {
        direction,
        name,
        started,
        before_pause,
    } = running.remove(&update.id)?;
    let noun = match direction {
        Direction::Upload => "upload",
        Direction::Download => "download",
    };
    Some(match &update.change {
        Change::Finished { transferred } => {
            let verb = match direction {
                Direction::Upload => "Uploaded",
                Direction::Download => "Downloaded",
            };
            let mut event = Event::new(Level::Success, format!("{verb} {name}")).bytes(*transferred);
            let active = before_pause + started.map_or(Duration::ZERO, |started| started.elapsed());
            if !active.is_zero() {
                event = event.detail(format!("in {}", took(active)));
            }
            event
        }
        Change::Skipped => Event::new(Level::Info, format!("Skipped {name}")).detail("It already exists"),
        Change::Failed { error } => {
            Event::new(Level::Error, format!("The {noun} of {name} failed")).detail(error.message())
        }
        Change::Cancelled => Event::new(Level::Info, format!("Stopped the {noun} of {name}")),
        Change::Queued { .. }
        | Change::Started { .. }
        | Change::Progress { .. }
        | Change::Paused { .. }
        | Change::Resumed => unreachable!("handled above"),
    })
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferUpdate {
    connection_id: ConnectionId,
    id: TransferId,
    #[serde(flatten)]
    change: Change,
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Change {
    Queued {
        direction: Direction,
        name: String,
        local: String,
        remote: RemotePath,
        size: Option<u64>,
    },
    Started {
        offset: u64,
        total: Option<u64>,
    },
    Progress {
        transferred: u64,
        total: Option<u64>,
    },
    Finished {
        transferred: u64,
    },
    Skipped,
    Failed {
        error: CommandError,
    },
    Cancelled,
    Paused {
        transferred: Option<u64>,
    },
    Resumed,
}

impl TransferUpdate {
    /// `None` for an entry inside a folder: the list shows a folder as one transfer.
    fn new(connection_id: ConnectionId, event: TransferEvent) -> Option<Self> {
        let id = event.id();
        let change = match event {
            TransferEvent::Queued { transfer, size, .. } => match transfer {
                Transfer::Upload { local, remote } => Change::Queued {
                    direction: Direction::Upload,
                    name: remote.file_name().unwrap_or_default().to_owned(),
                    local: local.to_string_lossy().into_owned(),
                    remote,
                    size,
                },
                Transfer::Download { remote, local } => Change::Queued {
                    direction: Direction::Download,
                    name: local.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    local: local.to_string_lossy().into_owned(),
                    remote,
                    size,
                },
            },
            TransferEvent::Started { offset, total, .. } => Change::Started { offset, total },
            TransferEvent::Progress { transferred, total, .. } => Change::Progress { transferred, total },
            TransferEvent::Item { .. } => return None,
            TransferEvent::Finished { transferred, .. } => Change::Finished { transferred },
            TransferEvent::Incomplete { failed, .. } => Change::Failed {
                error: CommandError::other(format!("Not everything was transferred: {failed} failed")),
            },
            TransferEvent::Skipped { .. } => Change::Skipped,
            TransferEvent::Failed { error, .. } => Change::Failed { error: error.into() },
            TransferEvent::Cancelled { .. } => Change::Cancelled,
            TransferEvent::Paused { transferred, .. } => Change::Paused { transferred },
            TransferEvent::Resumed { .. } => Change::Resumed,
        };
        Some(Self {
            connection_id,
            id,
            change,
        })
    }
}

/// A name from the server has to stay a single file name on this computer.
/// On Windows, `..\evil` or `C:\evil` would otherwise escape the target folder.
pub fn safe_file_name(name: &str) -> Result<&str, CommandError> {
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(name),
        _ => Err(CommandError::other(format!(
            "{name:?} cannot be saved under that name on this computer"
        ))),
    }
}

/// `path` if nothing exists there yet, otherwise the first free `name (n).ext`.
fn free_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let extension = path
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    (1..)
        .map(|n| path.with_file_name(format!("{stem} ({n}){extension}")))
        .find(|candidate| !candidate.exists())
        .expect("one of infinitely many names is free")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_names_must_stay_inside_the_target_folder() {
        assert!(safe_file_name("report.pdf").is_ok());
        assert!(safe_file_name(".env").is_ok());
        assert!(safe_file_name("..").is_err());
        assert!(safe_file_name("").is_err());
        #[cfg(windows)]
        {
            assert!(safe_file_name(r"..\evil.exe").is_err());
            assert!(safe_file_name(r"C:\evil.exe").is_err());
        }
    }

    #[test]
    fn keeping_both_finds_the_next_free_name() {
        let dir = std::env::temp_dir().join(format!("transferry-free-path-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["report.pdf", "report (1).pdf"] {
            std::fs::write(dir.join(name), "").unwrap();
        }

        assert_eq!(free_path(dir.join("new.pdf")), dir.join("new.pdf"));
        assert_eq!(free_path(dir.join("report.pdf")), dir.join("report (2).pdf"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
