//! Creating, renaming, moving and deleting files, on the server and on this computer.
//!
//! New names always arrive as a single name plus the folder they belong in, so a
//! name like `../x` cannot reach outside that folder.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;
use transferry_core::{RemotePath, WriteMode};

use crate::activity::{Event, Level, took};
use crate::error::CommandError;
use crate::sessions::{Session, SessionId, Sessions};
use crate::transfers::safe_file_name;

/// Returns the path of the new directory.
#[tauri::command]
pub async fn create_remote_directory(
    session_id: SessionId,
    directory: String,
    name: String,
    app: AppHandle,
    sessions: State<'_, Sessions>,
) -> Result<String, CommandError> {
    let session = sessions.get(session_id).await?;
    let result = async {
        let path = RemotePath::parse(&directory)?.join(&name)?;
        session.backend.create_dir(&path).await?;
        Ok(path.to_string())
    }
    .await;
    record(
        &app,
        Some(&session.label),
        &result,
        |path| format!("Created folder {path}"),
        || format!("Could not create folder {name} in {directory}"),
    );
    result
}

/// Creates an empty file and returns its path. Never touches an existing file.
#[tauri::command]
pub async fn create_remote_file(
    session_id: SessionId,
    directory: String,
    name: String,
    app: AppHandle,
    sessions: State<'_, Sessions>,
) -> Result<String, CommandError> {
    let session = sessions.get(session_id).await?;
    let result = async {
        let path = RemotePath::parse(&directory)?.join(&name)?;
        let mut writer = session.backend.open_write(&path, WriteMode::CreateNew).await?;
        writer
            .shutdown()
            .await
            .map_err(|error| CommandError::other(format!("{path}: {error}")))?;
        Ok(path.to_string())
    }
    .await;
    record(
        &app,
        Some(&session.label),
        &result,
        |path| format!("Created file {path}"),
        || format!("Could not create file {name} in {directory}"),
    );
    result
}

/// Gives a file or directory a new name in the same directory and returns its new path.
#[tauri::command]
pub async fn rename_remote(
    session_id: SessionId,
    path: String,
    new_name: String,
    app: AppHandle,
    sessions: State<'_, Sessions>,
) -> Result<String, CommandError> {
    let session = sessions.get(session_id).await?;
    let result = async {
        let from = RemotePath::parse(&path)?;
        let parent = from
            .parent()
            .ok_or_else(|| CommandError::other("the root directory cannot be renamed"))?;
        let to = parent.join(&new_name)?;
        if to != from {
            session.backend.rename(&from, &to).await?;
        }
        Ok(to.to_string())
    }
    .await;
    record(
        &app,
        Some(&session.label),
        &result,
        |to| format!("Renamed {path} to {to}"),
        || format!("Could not rename {path}"),
    );
    result
}

/// Moves files and directories into `directory`, keeping their names. Stops
/// at the first one that fails; the ones before it stay moved.
#[tauri::command]
pub async fn move_remote(
    session_id: SessionId,
    paths: Vec<String>,
    directory: String,
    app: AppHandle,
    sessions: State<'_, Sessions>,
) -> Result<(), CommandError> {
    let session = sessions.get(session_id).await?;
    let target = RemotePath::parse(&directory)?;
    for path in paths {
        let result = async {
            let from = RemotePath::parse(&path)?;
            let Some(name) = from.file_name() else {
                return Err(CommandError::other("the root directory cannot be moved"));
            };
            if from.parent().as_ref() == Some(&target) {
                return Ok(());
            }
            if target == from || target.is_inside(&from) {
                return Err(CommandError::other(format!("{from} cannot be moved into itself")));
            }
            session.backend.rename(&from, &target.join(name)?).await?;
            Ok(())
        }
        .await;
        record(
            &app,
            Some(&session.label),
            &result,
            |()| format!("Moved {path} to {directory}"),
            || format!("Could not move {path}"),
        );
        result?;
    }
    Ok(())
}

/// Deletions on the server that are still running, so they can be stopped.
#[derive(Default)]
pub struct Deletions(Mutex<HashMap<DeletionId, oneshot::Sender<()>>>);

/// Chosen by the frontend, so it can match progress events before the command returns.
pub type DeletionId = u64;

/// How often a running deletion reports how far it got; folders can hold many thousands of entries.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeletionProgress {
    id: DeletionId,
    /// Files, links and folders removed so far, over all paths of the deletion.
    removed: u64,
}

/// Deletes files and directories with everything inside them, permanently.
/// Sends `deletion` events as it goes, and stops at the first failure or when
/// [`cancel_deletion`] is called; what is gone by then stays gone.
#[tauri::command]
pub async fn delete_remote(
    session_id: SessionId,
    paths: Vec<String>,
    deletion_id: DeletionId,
    app: AppHandle,
    sessions: State<'_, Sessions>,
    deletions: State<'_, Deletions>,
) -> Result<(), CommandError> {
    let session = sessions.get(session_id).await?;
    let (cancel, cancelled) = oneshot::channel();
    deletions.lock().insert(deletion_id, cancel);
    let result = delete_remote_paths(&app, &session, &paths, deletion_id, cancelled).await;
    deletions.lock().remove(&deletion_id);
    result
}

async fn delete_remote_paths(
    app: &AppHandle,
    session: &Session,
    paths: &[String],
    id: DeletionId,
    mut cancelled: oneshot::Receiver<()>,
) -> Result<(), CommandError> {
    let mut removed = 0;
    let mut reported = Instant::now();
    for (index, path) in paths.iter().enumerate() {
        let started = Instant::now();
        let before = removed;
        let mut report = |_: &RemotePath| {
            removed += 1;
            if reported.elapsed() >= PROGRESS_INTERVAL {
                reported = Instant::now();
                let _ = app.emit("deletion", DeletionProgress { id, removed });
            }
        };
        let outcome = async {
            let path = RemotePath::parse(path)?;
            tokio::select! {
                result = session.backend.remove_all_reporting(&path, &mut report) => {
                    result.map(|()| true).map_err(CommandError::from)
                }
                _ = &mut cancelled => Ok(false),
            }
        }
        .await;
        let count = items(removed - before);
        match outcome {
            Ok(true) => Event::new(
                Level::Success,
                format!("Deleted {path} ({count}) in {}", took(started.elapsed())),
            ),
            Ok(false) => {
                let mut event = Event::new(Level::Warning, format!("Stopped deleting {path} after {count}"));
                let left = paths.len() - index - 1;
                if left > 0 {
                    event = event.detail(format!("Did not start on the remaining {}", items(left as u64)));
                }
                event.connection(&session.label).record(app);
                return Ok(());
            }
            Err(ref error) if removed == before => {
                Event::new(Level::Error, format!("Could not delete {path}")).detail(error.message())
            }
            Err(ref error) => Event::new(Level::Error, format!("Could not delete all of {path}"))
                .detail(format!("{} ({count} deleted before that)", error.message())),
        }
        .connection(&session.label)
        .record(app);
        outcome?;
    }
    Ok(())
}

/// Stops a running deletion between two entries. Does nothing when it has already finished.
#[tauri::command]
pub fn cancel_deletion(deletion_id: DeletionId, deletions: State<'_, Deletions>) {
    if let Some(cancel) = deletions.lock().remove(&deletion_id) {
        let _ = cancel.send(());
    }
}

impl Deletions {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<DeletionId, oneshot::Sender<()>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn items(count: u64) -> String {
    if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{count} items")
    }
}

#[tauri::command]
pub async fn create_local_directory(directory: PathBuf, name: String, app: AppHandle) -> Result<String, CommandError> {
    let path = directory.join(&name);
    let result = blocking(move || {
        let path = directory.join(safe_file_name(&name)?);
        fs::create_dir(&path).map_err(|error| CommandError::local(&path, &error))?;
        Ok(path.to_string_lossy().into_owned())
    })
    .await;
    record(
        &app,
        None,
        &result,
        |path| format!("Created folder {path}"),
        || format!("Could not create folder {}", path.display()),
    );
    result
}

#[tauri::command]
pub async fn create_local_file(directory: PathBuf, name: String, app: AppHandle) -> Result<String, CommandError> {
    let path = directory.join(&name);
    let result = blocking(move || {
        let path = directory.join(safe_file_name(&name)?);
        File::create_new(&path).map_err(|error| CommandError::local(&path, &error))?;
        Ok(path.to_string_lossy().into_owned())
    })
    .await;
    record(
        &app,
        None,
        &result,
        |path| format!("Created file {path}"),
        || format!("Could not create file {}", path.display()),
    );
    result
}

#[tauri::command]
pub async fn rename_local(path: PathBuf, new_name: String, app: AppHandle) -> Result<String, CommandError> {
    let from = path.clone();
    let result =
        blocking(move || rename_local_blocking(&path, &new_name).map(|to| to.to_string_lossy().into_owned())).await;
    record(
        &app,
        None,
        &result,
        |to| format!("Renamed {} to {to}", from.display()),
        || format!("Could not rename {}", from.display()),
    );
    result
}

#[tauri::command]
pub async fn move_local(paths: Vec<PathBuf>, directory: PathBuf, app: AppHandle) -> Result<(), CommandError> {
    for path in paths {
        let (from, target) = (path.clone(), directory.clone());
        let result = blocking(move || move_local_blocking(&from, &target)).await;
        record(
            &app,
            None,
            &result,
            |()| format!("Moved {} to {}", path.display(), directory.display()),
            || format!("Could not move {}", path.display()),
        );
        result?;
    }
    Ok(())
}

/// Moves files and folders to the Trash or Recycle Bin, so a slip can be undone there.
#[tauri::command]
pub async fn trash_local(paths: Vec<PathBuf>, app: AppHandle) -> Result<(), CommandError> {
    let names = paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let result =
        blocking(move || trash::delete_all(&paths).map_err(|error| CommandError::other(error.to_string()))).await;
    record(
        &app,
        None,
        &result,
        |()| format!("Moved {names} to the Trash"),
        || format!("Could not move {names} to the Trash"),
    );
    result
}

/// Deletes files and folders for good, without the Trash. The UI asks first.
#[tauri::command]
pub async fn delete_local(paths: Vec<PathBuf>, app: AppHandle) -> Result<(), CommandError> {
    for path in paths {
        let target = path.clone();
        let result = blocking(move || delete_local_blocking(&target)).await;
        record(
            &app,
            None,
            &result,
            |()| format!("Deleted {}", path.display()),
            || format!("Could not delete {}", path.display()),
        );
        result?;
    }
    Ok(())
}

/// Adds the outcome of a file operation to the activity log.
fn record<T>(
    app: &AppHandle,
    connection: Option<&str>,
    result: &Result<T, CommandError>,
    done: impl FnOnce(&T) -> String,
    failed: impl FnOnce() -> String,
) {
    let mut event = match result {
        Ok(value) => Event::new(Level::Success, done(value)),
        Err(error) => Event::new(Level::Error, failed()).detail(error.message()),
    };
    if let Some(connection) = connection {
        event = event.connection(connection);
    }
    event.record(app);
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CommandError> + Send + 'static,
) -> Result<T, CommandError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| CommandError::other(error.to_string()))?
}

fn rename_local_blocking(from: &Path, new_name: &str) -> Result<PathBuf, CommandError> {
    let parent = from
        .parent()
        .ok_or_else(|| CommandError::other(format!("{} cannot be renamed", from.display())))?;
    let to = parent.join(safe_file_name(new_name)?);
    if to == from {
        return Ok(to);
    }
    // On case-insensitive file systems, the default on macOS and Windows, a
    // change of case alone finds the file itself at the new name.
    let case_change = from
        .file_name()
        .is_some_and(|old| old.to_string_lossy().to_lowercase() == new_name.to_lowercase());
    if !case_change {
        refuse_existing(&to)?;
    }
    fs::rename(from, &to).map_err(|error| CommandError::local(from, &error))?;
    Ok(to)
}

fn move_local_blocking(from: &Path, directory: &Path) -> Result<(), CommandError> {
    let name = from
        .file_name()
        .ok_or_else(|| CommandError::other(format!("{} cannot be moved", from.display())))?;
    if from.parent() == Some(directory) {
        return Ok(());
    }
    if directory.starts_with(from) {
        return Err(CommandError::other(format!(
            "{} cannot be moved into itself",
            from.display()
        )));
    }
    let to = directory.join(name);
    refuse_existing(&to)?;
    fs::rename(from, &to).map_err(|error| match error.kind() {
        io::ErrorKind::CrossesDevices => CommandError::other(format!(
            "{} is on another drive. Moving between drives is not supported yet.",
            from.display()
        )),
        _ => CommandError::local(from, &error),
    })
}

/// A link is removed itself, never what it points to.
fn delete_local_blocking(path: &Path) -> Result<(), CommandError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| CommandError::local(path, &error))?;
    let result = if is_directory_entry(&metadata) {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    result.map_err(|error| CommandError::local(path, &error))
}

/// Links to folders count as folders on Windows, where `remove_file` cannot remove them.
#[cfg(windows)]
fn is_directory_entry(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0
}

#[cfg(not(windows))]
fn is_directory_entry(metadata: &fs::Metadata) -> bool {
    metadata.is_dir()
}

/// `fs::rename` silently replaces files on Unix, which a rename in the UI must never do.
fn refuse_existing(path: &Path) -> Result<(), CommandError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(CommandError::local(
            path,
            &io::Error::new(io::ErrorKind::AlreadyExists, "already exists"),
        )),
        Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("transferry-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn renaming_never_replaces_an_existing_file() {
        let dir = scratch("rename");
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::write(dir.join("b.txt"), "b").unwrap();

        assert!(rename_local_blocking(&dir.join("a.txt"), "b.txt").is_err());
        assert_eq!(fs::read_to_string(dir.join("b.txt")).unwrap(), "b");
        assert!(rename_local_blocking(&dir.join("a.txt"), "../escaped.txt").is_err());

        let renamed = rename_local_blocking(&dir.join("a.txt"), "c.txt").unwrap();
        assert_eq!(renamed, dir.join("c.txt"));
        assert_eq!(fs::read_to_string(&renamed).unwrap(), "a");

        let recased = rename_local_blocking(&renamed, "C.txt").unwrap();
        assert_eq!(fs::read_to_string(recased).unwrap(), "a");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn moving_keeps_names_and_refuses_to_move_a_folder_into_itself() {
        let dir = scratch("move");
        fs::create_dir_all(dir.join("folder/inner")).unwrap();
        fs::create_dir(dir.join("target")).unwrap();
        fs::write(dir.join("file.txt"), "data").unwrap();

        move_local_blocking(&dir.join("file.txt"), &dir.join("target")).unwrap();
        assert_eq!(fs::read_to_string(dir.join("target/file.txt")).unwrap(), "data");

        assert!(move_local_blocking(&dir.join("folder"), &dir.join("folder/inner")).is_err());
        assert!(move_local_blocking(&dir.join("folder"), &dir.join("folder")).is_err());

        fs::write(dir.join("file.txt"), "other").unwrap();
        assert!(move_local_blocking(&dir.join("file.txt"), &dir.join("target")).is_err());
        assert_eq!(fs::read_to_string(dir.join("target/file.txt")).unwrap(), "data");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deleting_removes_folders_with_their_contents_and_files() {
        let dir = scratch("delete");
        fs::create_dir_all(dir.join("folder/inner")).unwrap();
        fs::write(dir.join("folder/inner/file.txt"), "data").unwrap();
        fs::write(dir.join("file.txt"), "data").unwrap();

        delete_local_blocking(&dir.join("folder")).unwrap();
        delete_local_blocking(&dir.join("file.txt")).unwrap();
        assert!(!dir.join("folder").exists());
        assert!(!dir.join("file.txt").exists());

        assert!(delete_local_blocking(&dir.join("file.txt")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn deleting_a_link_keeps_what_it_points_to() {
        let dir = scratch("delete-link");
        fs::create_dir(dir.join("target")).unwrap();
        fs::write(dir.join("target/file.txt"), "data").unwrap();
        std::os::unix::fs::symlink(dir.join("target"), dir.join("link")).unwrap();

        delete_local_blocking(&dir.join("link")).unwrap();
        assert!(fs::symlink_metadata(dir.join("link")).is_err());
        assert_eq!(fs::read_to_string(dir.join("target/file.txt")).unwrap(), "data");
        fs::remove_dir_all(dir).unwrap();
    }
}
