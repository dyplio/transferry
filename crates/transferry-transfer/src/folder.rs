use std::collections::VecDeque;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use tokio::fs;
use tokio::task::spawn_blocking;
use tokio_util::sync::CancellationToken;
use transferry_core::{Backend, EntryKind, Error, RemotePath, Result};

use crate::job::{self, Outcome, PROGRESS_INTERVAL, local_error};
use crate::{ItemOutcome, OnConflict, Shared, Transfer, TransferEvent, TransferId};

/// What is left to do of a folder transfer. A paused one continues from here.
pub(crate) struct Folder {
    on_conflict: OnConflict,
    /// Go before the files, so the total is known early.
    directories: Vec<Transfer>,
    files: VecDeque<FileItem>,
    /// Entries that only have to be reported.
    settled: Vec<(Transfer, ItemOutcome)>,
    failed: usize,
    tally: Arc<Tally>,
}

struct FileItem {
    transfer: Transfer,
    on_conflict: OnConflict,
    /// Its share of [`Totals::total`].
    size: u64,
    /// Its share of [`Totals::transferred`].
    transferred: AtomicU64,
}

/// The entries of one directory.
#[derive(Default)]
struct Content {
    directories: Vec<Transfer>,
    files: Vec<(Transfer, u64)>,
    settled: Vec<(Transfer, ItemOutcome)>,
}

enum Step {
    Directory(Transfer),
    File(FileItem),
}

enum Done {
    Directory(Transfer, Result<Content>),
    File(FileItem, Result<Outcome>),
}

impl Folder {
    /// Creates the destination folder and lists the source.
    pub async fn open(backend: &dyn Backend, transfer: Transfer, on_conflict: OnConflict) -> Result<Self> {
        let content = open_directory(backend, &transfer).await?;
        let mut folder = Self {
            on_conflict,
            directories: Vec::new(),
            files: VecDeque::new(),
            settled: Vec::new(),
            failed: 0,
            tally: Arc::new(Tally(Mutex::new(Totals {
                transferred: 0,
                total: 0,
                unlisted: 0,
                last_report: Instant::now(),
            }))),
        };
        folder.add(content);
        Ok(folder)
    }

    /// Works through the folder in the slot of its own worker, plus those of
    /// idle ones, until nothing is left or it is paused.
    pub async fn run(&mut self, shared: &Arc<Shared>, id: TransferId, pause: &CancellationToken) -> Result<Outcome> {
        let (offset, total) = self.tally.read();
        shared.emit(TransferEvent::Started { id, offset, total });

        let mut running = FuturesUnordered::new();
        loop {
            for (item, outcome) in std::mem::take(&mut self.settled) {
                self.report(shared, id, item, outcome);
            }
            // Created before looking for a slot, so one that is freed right after is not missed.
            let slot_freed = shared.slot_freed.notified();
            while self.has_next() && !pause.is_cancelled() && (running.is_empty() || shared.borrow_slot(id)) {
                let step = self.next().expect("checked above");
                running.push(execute(shared, id, step, self.tally.clone(), pause));
            }
            let done = tokio::select! {
                done = running.next() => done,
                () = slot_freed, if self.has_next() && !pause.is_cancelled() => continue,
            };
            let Some(done) = done else { break };
            if !running.is_empty() {
                shared.return_slot(id);
            }
            self.finish(shared, id, done)?;
        }

        let (transferred, _) = self.tally.read();
        Ok(if self.has_next() {
            Outcome::Paused { transferred }
        } else if self.failed > 0 {
            Outcome::Incomplete {
                transferred,
                failed: self.failed,
            }
        } else {
            Outcome::Finished { transferred }
        })
    }

    fn has_next(&self) -> bool {
        !self.directories.is_empty() || !self.files.is_empty()
    }

    fn next(&mut self) -> Option<Step> {
        self.directories
            .pop()
            .map(Step::Directory)
            .or_else(|| self.files.pop_front().map(Step::File))
    }

    fn add(&mut self, content: Content) {
        let mut totals = self.tally.lock();
        totals.unlisted += content.directories.len();
        totals.total += content.files.iter().map(|(_, size)| size).sum::<u64>();
        drop(totals);

        self.directories.extend(content.directories);
        let on_conflict = self.on_conflict;
        self.files
            .extend(content.files.into_iter().map(|(transfer, size)| FileItem {
                transfer,
                on_conflict,
                size,
                transferred: AtomicU64::new(0),
            }));
        self.settled.extend(content.settled);
    }

    /// Takes in the result of a step. An error ends the whole transfer.
    fn finish(&mut self, shared: &Shared, id: TransferId, done: Done) -> Result<()> {
        match done {
            // Nothing else would get through either.
            Done::Directory(_, Err(error @ Error::Connection(_)))
            | Done::File(_, Err(error @ Error::Connection(_))) => {
                return Err(error);
            }
            Done::Directory(directory, content) => {
                match content {
                    Ok(content) => self.add(content),
                    Err(error) => self.settled.push((directory, ItemOutcome::Failed(error))),
                }
                self.tally.lock().unlisted -= 1;
            }
            Done::File(mut file, Ok(Outcome::Paused { transferred })) => {
                self.tally.advance(&file, transferred);
                // What is at the destination now came from this transfer.
                file.on_conflict = OnConflict::Resume;
                self.files.push_front(file);
            }
            Done::File(file, result) => {
                let (transferred, outcome) = match result {
                    Ok(Outcome::Finished { transferred }) => (transferred, ItemOutcome::Finished { transferred }),
                    Ok(_) => (0, ItemOutcome::Skipped),
                    Err(error) => (0, ItemOutcome::Failed(error)),
                };
                self.tally.settle(&file, transferred);
                self.report(shared, id, file.transfer, outcome);
            }
        }
        self.tally.emit_progress(shared, id);
        Ok(())
    }

    fn report(&mut self, shared: &Shared, id: TransferId, item: Transfer, outcome: ItemOutcome) {
        if matches!(outcome, ItemOutcome::Failed(_)) {
            self.failed += 1;
        }
        shared.emit(TransferEvent::Item { id, item, outcome });
    }
}

async fn execute(shared: &Shared, id: TransferId, step: Step, tally: Arc<Tally>, pause: &CancellationToken) -> Done {
    let backend = shared.backend.as_ref();
    match step {
        Step::Directory(directory) => {
            let content = open_directory(backend, &directory).await;
            Done::Directory(directory, content)
        }
        Step::File(file) => {
            let emit = |event| {
                if let TransferEvent::Started { offset: now, .. } | TransferEvent::Progress { transferred: now, .. } =
                    event
                {
                    tally.advance(&file, now);
                    tally.emit_progress(shared, id);
                }
            };
            let result = job::run(
                backend,
                &shared.limits,
                id,
                &file.transfer,
                file.on_conflict,
                pause,
                emit,
            )
            .await;
            Done::File(file, result)
        }
    }
}

/// The sums over all files of a folder, updated by those that are running.
struct Tally(Mutex<Totals>);

struct Totals {
    transferred: u64,
    total: u64,
    /// Directories whose files are not part of `total` yet.
    unlisted: usize,
    last_report: Instant,
}

impl Totals {
    fn known_total(&self) -> Option<u64> {
        (self.unlisted == 0).then_some(self.total)
    }
}

impl Tally {
    fn lock(&self) -> MutexGuard<'_, Totals> {
        self.0.lock().expect("tally lock poisoned")
    }

    fn read(&self) -> (u64, Option<u64>) {
        let totals = self.lock();
        (totals.transferred, totals.known_total())
    }

    fn advance(&self, file: &FileItem, transferred: u64) {
        let mut totals = self.lock();
        let before = file.transferred.swap(transferred, Ordering::Relaxed);
        totals.transferred = totals.transferred - before + transferred;
    }

    /// Replaces the listed size of a file with what really arrived, so
    /// both sums meet at the end even if files were skipped or have changed.
    fn settle(&self, file: &FileItem, transferred: u64) {
        self.advance(file, transferred);
        let mut totals = self.lock();
        totals.total = totals.total - file.size + transferred;
    }

    fn emit_progress(&self, shared: &Shared, id: TransferId) {
        let mut totals = self.lock();
        if totals.last_report.elapsed() >= PROGRESS_INTERVAL {
            totals.last_report = Instant::now();
            shared.emit(TransferEvent::Progress {
                id,
                transferred: totals.transferred,
                total: totals.known_total(),
            });
        }
    }
}

/// Follows symlinks: a link the user picked stands for its target.
pub(crate) async fn is_folder(backend: &dyn Backend, transfer: &Transfer) -> Result<bool> {
    match transfer {
        Transfer::Download { remote, .. } => Ok(backend.stat(remote).await?.is_dir()),
        Transfer::Upload { local, .. } => match fs::metadata(local).await {
            Ok(metadata) => Ok(metadata.is_dir()),
            Err(error) => Err(local_error(local, error)),
        },
    }
}

/// Lists a source directory and makes sure that its destination exists, in
/// this order, so an unreadable one leaves nothing behind.
async fn open_directory(backend: &dyn Backend, directory: &Transfer) -> Result<Content> {
    match directory {
        Transfer::Download { remote, local } => {
            let content = list_remote(backend, remote, local).await?;
            if let Err(error) = fs::create_dir(local).await
                && !fs::metadata(local).await.is_ok_and(|metadata| metadata.is_dir())
            {
                return Err(local_error(local, error));
            }
            Ok(content)
        }
        Transfer::Upload { local, remote } => {
            let (source, destination) = (local.clone(), remote.clone());
            let content = spawn_blocking(move || list_local(&source, &destination))
                .await
                .map_err(io::Error::other)?
                .map_err(|error| local_error(local, error))?;
            // Servers disagree on the error for an existing directory, so look instead of matching on it.
            if let Err(error) = backend.create_dir(remote).await
                && !backend.stat(remote).await.is_ok_and(|metadata| metadata.is_dir())
            {
                return Err(error);
            }
            Ok(content)
        }
    }
}

async fn list_remote(backend: &dyn Backend, remote: &RemotePath, local: &Path) -> Result<Content> {
    let mut content = Content::default();
    for entry in backend.list(remote).await? {
        let Some(path) = join_local(local, &entry.name) else {
            let error = Error::InvalidPath {
                path: entry.name,
                reason: "not a usable file name on this computer",
            };
            let item = Transfer::Download {
                remote: entry.path,
                local: local.to_owned(),
            };
            content.settled.push((item, ItemOutcome::Failed(error)));
            continue;
        };
        let item = Transfer::Download {
            remote: entry.path,
            local: path,
        };
        match entry.metadata.kind {
            EntryKind::Directory => content.directories.push(item),
            EntryKind::File => content.files.push((item, entry.metadata.size.unwrap_or(0))),
            EntryKind::Symlink | EntryKind::Other => content.settled.push((item, ItemOutcome::NotAFile)),
        }
    }
    Ok(content)
}

fn list_local(local: &Path, remote: &RemotePath) -> io::Result<Content> {
    let mut content = Content::default();
    for entry in std::fs::read_dir(local)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let target = name.to_str().and_then(|name| remote.join(name).ok());
        let Some(target) = target else {
            let error = Error::InvalidPath {
                path: path.to_string_lossy().into_owned(),
                reason: "the name is not valid Unicode",
            };
            let item = Transfer::Upload {
                local: path,
                remote: remote.clone(),
            };
            content.settled.push((item, ItemOutcome::Failed(error)));
            continue;
        };
        // Describes a symlink itself, not its target.
        let metadata = entry.metadata().map_err(|error| local_error(&path, error));
        let item = Transfer::Upload {
            local: path,
            remote: target,
        };
        match metadata {
            Ok(metadata) if metadata.is_dir() => content.directories.push(item),
            Ok(metadata) if metadata.is_file() => content.files.push((item, metadata.len())),
            Ok(_) => content.settled.push((item, ItemOutcome::NotAFile)),
            Err(error) => content.settled.push((item, ItemOutcome::Failed(error))),
        }
    }
    Ok(content)
}

/// `None` unless a name from the server stays a single name inside `directory`.
/// On Windows, `..\evil` or `C:\evil` would otherwise escape it, and `12:30.log`
/// would end up in an invisible stream of a file named `12`.
fn join_local(directory: &Path, name: &str) -> Option<PathBuf> {
    if cfg!(windows) && name.contains(':') {
        return None;
    }
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Some(directory.join(name)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_names_stay_inside_the_folder() {
        let directory = Path::new("downloads");
        assert_eq!(join_local(directory, ".env"), Some(directory.join(".env")));
        for name in ["", ".", "..", "/etc/passwd", "../evil"] {
            assert_eq!(join_local(directory, name), None, "{name:?}");
        }
        #[cfg(windows)]
        for name in [r"..\evil.exe", r"C:\evil.exe", "C:evil.exe", "12:30.log"] {
            assert_eq!(join_local(directory, name), None, "{name:?}");
        }
    }
}
