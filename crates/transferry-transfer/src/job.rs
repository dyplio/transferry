use std::io::{self, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant};

use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;
use transferry_core::{Backend, Error, RemotePath, Result, WriteMode};

use crate::{Limits, OnConflict, RateLimit, Transfer, TransferEvent, TransferId};

const CHUNK_SIZE: usize = 256 * 1024;
pub(crate) const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

pub(crate) enum Outcome {
    Finished {
        transferred: u64,
    },
    /// Folders only: `failed` entries failed, the rest was transferred.
    Incomplete {
        transferred: u64,
        failed: usize,
    },
    Skipped,
    /// The destination holds the first `transferred` bytes of the source.
    Paused {
        transferred: u64,
    },
}

pub(crate) async fn run(
    backend: &dyn Backend,
    limits: &Limits,
    id: TransferId,
    transfer: &Transfer,
    on_conflict: OnConflict,
    pause: &CancellationToken,
    emit: impl Fn(TransferEvent),
) -> Result<Outcome> {
    match transfer {
        Transfer::Download { remote, local } => {
            let progress = Progress::new(id, &limits.download, pause, emit);
            download(backend, remote, local, on_conflict, progress).await
        }
        Transfer::Upload { local, remote } => {
            let progress = Progress::new(id, &limits.upload, pause, emit);
            upload(backend, local, remote, on_conflict, progress).await
        }
    }
}

async fn download(
    backend: &dyn Backend,
    remote: &RemotePath,
    local: &Path,
    on_conflict: OnConflict,
    progress: Progress<'_, impl Fn(TransferEvent)>,
) -> Result<Outcome> {
    let source = backend.stat(remote).await?;
    if source.is_dir() {
        return Err(Error::Unsupported("transferring directories"));
    }
    let existing = match fs::metadata(local).await {
        Ok(metadata) if metadata.is_dir() => return Err(local_error(local, io::ErrorKind::IsADirectory.into())),
        Ok(metadata) => Some(metadata.len()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(local_error(local, error)),
    };
    let Some(offset) = start_offset(
        existing,
        source.size,
        on_conflict,
        backend.capabilities().resume_download,
    ) else {
        return Ok(Outcome::Skipped);
    };

    // Open the source first: a failure there must not truncate the local file.
    let source_reader = backend.open_read(remote, offset).await?;
    // Stopping at the known size saves the round trip that would only report
    // the end of the file, a large share of the time a small file takes.
    let mut source_reader = source_reader.take(source.size.map_or(u64::MAX, |size| size.saturating_sub(offset)));
    let mut destination = if offset > 0 {
        OpenOptions::new().append(true).open(local).await
    } else {
        File::create(local).await
    }
    .map_err(|error| local_error(local, error))?;
    copy(&mut source_reader, &mut destination, offset, source.size, progress).await
}

async fn upload(
    backend: &dyn Backend,
    local: &Path,
    remote: &RemotePath,
    on_conflict: OnConflict,
    progress: Progress<'_, impl Fn(TransferEvent)>,
) -> Result<Outcome> {
    let mut source = File::open(local).await.map_err(|error| local_error(local, error))?;
    let source_metadata = source.metadata().await.map_err(|error| local_error(local, error))?;
    if source_metadata.is_dir() {
        return Err(Error::Unsupported("transferring directories"));
    }
    let total = source_metadata.len();

    // Most uploads create a new file, so try that first: looking at the
    // destination only when something is there saves a round trip per file.
    let (mut destination, offset) = match backend.open_write(remote, WriteMode::CreateNew).await {
        Ok(destination) => (destination, 0),
        Err(Error::AlreadyExists(_)) => {
            let existing = match backend.stat(remote).await {
                Ok(metadata) if metadata.is_dir() => return Err(Error::AlreadyExists(remote.clone())),
                // A size the server does not report cannot be resumed from.
                Ok(metadata) => Some(metadata.size.unwrap_or(u64::MAX)),
                // A dangling symlink: writing creates its target, as before.
                Err(Error::NotFound(_)) => None,
                Err(error) => return Err(error),
            };
            let resume = backend.capabilities().resume_upload;
            let Some(offset) = start_offset(existing, Some(total), on_conflict, resume) else {
                return Ok(Outcome::Skipped);
            };
            let mode = if offset > 0 {
                source
                    .seek(SeekFrom::Start(offset))
                    .await
                    .map_err(|error| local_error(local, error))?;
                WriteMode::Append
            } else {
                WriteMode::Overwrite
            };
            (backend.open_write(remote, mode).await?, offset)
        }
        Err(error) => return Err(error),
    };
    copy(&mut source, &mut destination, offset, Some(total), progress).await
}

/// Where to start copying, or `None` to skip the transfer.
fn start_offset(existing: Option<u64>, total: Option<u64>, on_conflict: OnConflict, can_resume: bool) -> Option<u64> {
    let Some(existing) = existing else {
        return Some(0);
    };
    match on_conflict {
        OnConflict::Skip => None,
        OnConflict::Overwrite => Some(0),
        OnConflict::Resume => match total {
            Some(total) if can_resume && existing <= total => Some(existing),
            _ => Some(0),
        },
    }
}

async fn copy<R, W>(
    reader: &mut R,
    writer: &mut W,
    offset: u64,
    total: Option<u64>,
    progress: Progress<'_, impl Fn(TransferEvent)>,
) -> Result<Outcome>
where
    R: AsyncRead + Unpin + ?Sized,
    W: AsyncWrite + Unpin + ?Sized,
{
    progress.started(offset, total);
    let mut buffer = vec![0; CHUNK_SIZE];
    let mut transferred = offset;
    let mut last_report = Instant::now();
    let paused = loop {
        let chunk = progress.limit.chunk_size(CHUNK_SIZE);
        // Pausing only between writes keeps the destination a clean start of the source.
        let read = tokio::select! {
            biased;
            () = progress.pause.cancelled() => break true,
            read = reader.read(&mut buffer[..chunk]) => read?,
        };
        if read == 0 {
            break false;
        }
        writer.write_all(&buffer[..read]).await?;
        transferred += read as u64;
        tokio::select! {
            biased;
            // The next round stops before reading.
            () = progress.pause.cancelled() => {}
            () = progress.limit.take(read) => {}
        }
        if last_report.elapsed() >= PROGRESS_INTERVAL {
            progress.advanced(transferred, total);
            last_report = Instant::now();
        }
    };
    // Also when pausing: resuming starts from the size of the destination, so
    // writes still in flight have to land first.
    writer.shutdown().await?;
    Ok(if paused {
        Outcome::Paused { transferred }
    } else {
        Outcome::Finished { transferred }
    })
}

struct Progress<'a, F> {
    id: TransferId,
    limit: &'a RateLimit,
    pause: &'a CancellationToken,
    emit: F,
}

impl<'a, F: Fn(TransferEvent)> Progress<'a, F> {
    fn new(id: TransferId, limit: &'a RateLimit, pause: &'a CancellationToken, emit: F) -> Self {
        Self { id, limit, pause, emit }
    }

    fn started(&self, offset: u64, total: Option<u64>) {
        (self.emit)(TransferEvent::Started {
            id: self.id,
            offset,
            total,
        });
    }

    fn advanced(&self, transferred: u64, total: Option<u64>) {
        (self.emit)(TransferEvent::Progress {
            id: self.id,
            transferred,
            total,
        });
    }
}

/// Local IO errors do not name the file on their own.
pub(crate) fn local_error(path: &Path, error: io::Error) -> Error {
    Error::Io(io::Error::new(error.kind(), format!("{}: {error}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_from_the_beginning_without_a_destination() {
        for on_conflict in [OnConflict::Overwrite, OnConflict::Skip, OnConflict::Resume] {
            assert_eq!(start_offset(None, Some(10), on_conflict, true), Some(0));
        }
    }

    #[test]
    fn resumes_only_when_the_destination_can_be_a_prefix() {
        assert_eq!(start_offset(Some(4), Some(10), OnConflict::Resume, true), Some(4));
        assert_eq!(start_offset(Some(10), Some(10), OnConflict::Resume, true), Some(10));
        assert_eq!(start_offset(Some(12), Some(10), OnConflict::Resume, true), Some(0));
        assert_eq!(start_offset(Some(4), None, OnConflict::Resume, true), Some(0));
        assert_eq!(start_offset(Some(4), Some(10), OnConflict::Resume, false), Some(0));
    }

    #[test]
    fn skips_or_overwrites_an_existing_destination() {
        assert_eq!(start_offset(Some(4), Some(10), OnConflict::Skip, true), None);
        assert_eq!(start_offset(Some(4), Some(10), OnConflict::Overwrite, true), Some(0));
    }
}
