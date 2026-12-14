use std::io;
use std::num::NonZeroU64;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::timeout;
use transferry_core::{
    Backend, BoxReader, BoxWriter, Capabilities, Entry, Error, Metadata, RemotePath, Result, WriteMode,
};
use transferry_testkit::MemoryBackend;
use transferry_transfer::{Limits, OnConflict, RateLimit, Transfer, TransferEvent, TransferId, Transfers};

/// Larger than one copy chunk, with a pattern that catches misplaced bytes.
fn sample() -> Vec<u8> {
    (0..600_000u32).map(|i| (i % 251) as u8).collect()
}

fn local_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("transferry-transfer-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn remote(path: &str) -> RemotePath {
    RemotePath::parse(path).unwrap()
}

async fn next(events: &mut UnboundedReceiver<TransferEvent>) -> TransferEvent {
    timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("no transfer event within 5 seconds")
        .expect("event channel closed")
}

/// Like [`next`], but skips `Queued` events.
async fn next_change(events: &mut UnboundedReceiver<TransferEvent>) -> TransferEvent {
    loop {
        match next(events).await {
            TransferEvent::Queued { .. } => {}
            event => return event,
        }
    }
}

/// Waits for the final event of `id`, returning it with the `Started` offset if there was one.
async fn outcome(events: &mut UnboundedReceiver<TransferEvent>, id: TransferId) -> (Option<u64>, TransferEvent) {
    let queued = next(events).await;
    assert!(
        matches!(&queued, TransferEvent::Queued { id: queued_id, .. } if *queued_id == id),
        "every transfer is announced first, got {queued:?}"
    );
    let mut offset = None;
    loop {
        let event = next(events).await;
        assert_eq!(event.id(), id, "unexpected event {event:?}");
        match event {
            TransferEvent::Started { offset: start, .. } => offset = Some(start),
            event if event.is_final() => return (offset, event),
            _ => {}
        }
    }
}

#[tokio::test]
async fn uploads_and_downloads_files_larger_than_one_chunk() {
    let dir = local_dir("roundtrip");
    let backend = MemoryBackend::new();
    let (transfers, mut events) = Transfers::new(Arc::new(backend.clone()), 2);
    let data = sample();
    std::fs::write(dir.join("source.bin"), &data).unwrap();

    let upload = transfers.enqueue(
        Transfer::Upload {
            local: dir.join("source.bin"),
            remote: remote("/uploaded.bin"),
        },
        OnConflict::Overwrite,
        None,
    );
    let (offset, event) = outcome(&mut events, upload).await;
    assert_eq!(offset, Some(0));
    assert!(
        matches!(
            event,
            TransferEvent::Finished {
                transferred: 600_000,
                ..
            }
        ),
        "{event:?}"
    );
    assert_eq!(backend.get("/uploaded.bin"), Some(data.clone()));

    let download = transfers.enqueue(
        Transfer::Download {
            remote: remote("/uploaded.bin"),
            local: dir.join("downloaded.bin"),
        },
        OnConflict::Overwrite,
        None,
    );
    let (_, event) = outcome(&mut events, download).await;
    assert!(matches!(event, TransferEvent::Finished { .. }), "{event:?}");
    assert_eq!(std::fs::read(dir.join("downloaded.bin")).unwrap(), data);
}

#[tokio::test]
async fn resumes_an_interrupted_download() {
    let dir = local_dir("resume-download");
    let backend = MemoryBackend::new();
    let data = sample();
    backend.put("/file.bin", data.clone());
    std::fs::write(dir.join("file.bin"), &data[..1000]).unwrap();

    let (transfers, mut events) = Transfers::new(Arc::new(backend), 1);
    let id = transfers.enqueue(
        Transfer::Download {
            remote: remote("/file.bin"),
            local: dir.join("file.bin"),
        },
        OnConflict::Resume,
        None,
    );

    let (offset, event) = outcome(&mut events, id).await;
    assert_eq!(offset, Some(1000));
    assert!(
        matches!(
            event,
            TransferEvent::Finished {
                transferred: 600_000,
                ..
            }
        ),
        "{event:?}"
    );
    assert_eq!(std::fs::read(dir.join("file.bin")).unwrap(), data);
}

#[tokio::test]
async fn resumes_an_interrupted_upload() {
    let dir = local_dir("resume-upload");
    let backend = MemoryBackend::new();
    let data = sample();
    std::fs::write(dir.join("file.bin"), &data).unwrap();
    backend.put("/file.bin", &data[..1000]);

    let (transfers, mut events) = Transfers::new(Arc::new(backend.clone()), 1);
    let id = transfers.enqueue(
        Transfer::Upload {
            local: dir.join("file.bin"),
            remote: remote("/file.bin"),
        },
        OnConflict::Resume,
        None,
    );

    let (offset, event) = outcome(&mut events, id).await;
    assert_eq!(offset, Some(1000));
    assert!(matches!(event, TransferEvent::Finished { .. }), "{event:?}");
    assert_eq!(backend.get("/file.bin"), Some(data));
}

#[tokio::test]
async fn starts_over_when_the_destination_is_larger_than_the_source() {
    let dir = local_dir("resume-larger");
    let backend = MemoryBackend::new();
    backend.put("/file.txt", "new");
    std::fs::write(dir.join("file.txt"), "an older, longer file").unwrap();

    let (transfers, mut events) = Transfers::new(Arc::new(backend), 1);
    let id = transfers.enqueue(
        Transfer::Download {
            remote: remote("/file.txt"),
            local: dir.join("file.txt"),
        },
        OnConflict::Resume,
        None,
    );

    let (offset, _) = outcome(&mut events, id).await;
    assert_eq!(offset, Some(0));
    assert_eq!(std::fs::read_to_string(dir.join("file.txt")).unwrap(), "new");
}

#[tokio::test]
async fn skips_existing_destinations_when_asked() {
    let dir = local_dir("skip");
    let backend = MemoryBackend::new();
    backend.put("/file.txt", "remote");
    std::fs::write(dir.join("file.txt"), "local").unwrap();

    let (transfers, mut events) = Transfers::new(Arc::new(backend.clone()), 1);
    let transfers_both_ways = [
        Transfer::Download {
            remote: remote("/file.txt"),
            local: dir.join("file.txt"),
        },
        Transfer::Upload {
            local: dir.join("file.txt"),
            remote: remote("/file.txt"),
        },
    ];
    for transfer in transfers_both_ways {
        let id = transfers.enqueue(transfer, OnConflict::Skip, None);
        let (offset, event) = outcome(&mut events, id).await;
        assert_eq!(offset, None, "a skipped transfer never starts");
        assert!(matches!(event, TransferEvent::Skipped { .. }), "{event:?}");
    }
    assert_eq!(std::fs::read_to_string(dir.join("file.txt")).unwrap(), "local");
    assert_eq!(backend.get("/file.txt").as_deref(), Some(&b"remote"[..]));
}

#[tokio::test]
async fn limits_the_bandwidth_of_each_direction() {
    let dir = local_dir("limit");
    let backend = MemoryBackend::new();
    let data = sample();
    backend.put("/file.bin", data.clone());
    let limits = Limits {
        download: RateLimit::new(NonZeroU64::new(1_000_000)),
        upload: RateLimit::default(),
    };

    let (transfers, mut events) = Transfers::with_limits(Arc::new(backend.clone()), 1, limits);
    let started = Instant::now();
    let id = transfers.enqueue(
        Transfer::Download {
            remote: remote("/file.bin"),
            local: dir.join("file.bin"),
        },
        OnConflict::Overwrite,
        None,
    );
    let (_, event) = outcome(&mut events, id).await;
    assert!(matches!(event, TransferEvent::Finished { .. }), "{event:?}");
    assert!(
        started.elapsed() >= Duration::from_millis(400),
        "600 kB at 1 MB/s took {:?}",
        started.elapsed()
    );
    assert_eq!(std::fs::read(dir.join("file.bin")).unwrap(), data);

    let started = Instant::now();
    let id = transfers.enqueue(
        Transfer::Upload {
            local: dir.join("file.bin"),
            remote: remote("/copy.bin"),
        },
        OnConflict::Overwrite,
        None,
    );
    let (_, event) = outcome(&mut events, id).await;
    assert!(matches!(event, TransferEvent::Finished { .. }), "{event:?}");
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "uploads are not limited"
    );
    assert_eq!(backend.get("/copy.bin"), Some(data));
}

/// Pauses `id` once data flows, then resumes it, and checks that it went on from where it stopped.
async fn pause_and_resume(transfers: &Transfers, events: &mut UnboundedReceiver<TransferEvent>, id: TransferId) -> u64 {
    loop {
        match next(events).await {
            TransferEvent::Progress { transferred, .. } if transferred > 0 => break,
            event => assert!(!event.is_final(), "{event:?}"),
        }
    }
    transfers.pause(id);
    let paused_at = loop {
        match next(events).await {
            TransferEvent::Paused { transferred, .. } => break transferred.expect("it was running"),
            event => assert!(!event.is_final(), "{event:?}"),
        }
    };
    assert!(
        timeout(Duration::from_millis(200), events.recv()).await.is_err(),
        "a paused transfer stays quiet"
    );

    transfers.resume(id);
    assert!(matches!(next(events).await, TransferEvent::Resumed { id: resumed } if resumed == id));
    match next(events).await {
        TransferEvent::Started { offset, .. } => assert_eq!(offset, paused_at, "continues where it stopped"),
        event => panic!("expected the start, got {event:?}"),
    }
    loop {
        match next(events).await {
            TransferEvent::Finished { transferred, .. } => assert_eq!(transferred, 600_000),
            event if event.is_final() => panic!("{event:?}"),
            _ => continue,
        }
        return paused_at;
    }
}

#[tokio::test]
async fn pauses_in_the_middle_of_a_file_and_resumes_there() {
    let dir = local_dir("pause");
    let backend = MemoryBackend::new();
    let data = sample();
    backend.put("/file.bin", data.clone());
    std::fs::write(dir.join("upload.bin"), &data).unwrap();
    // Slow enough to pause after a few chunks.
    let limit = RateLimit::new(NonZeroU64::new(1_000_000));
    let limits = Limits {
        download: limit.clone(),
        upload: limit,
    };
    let (transfers, mut events) = Transfers::with_limits(Arc::new(backend.clone()), 1, limits);

    let download = transfers.enqueue(
        Transfer::Download {
            remote: remote("/file.bin"),
            local: dir.join("file.bin"),
        },
        // Resuming must not skip the file it started itself.
        OnConflict::Skip,
        None,
    );
    assert!(matches!(next(&mut events).await, TransferEvent::Queued { .. }));
    let paused_at = pause_and_resume(&transfers, &mut events, download).await;
    assert!(paused_at > 0 && paused_at < 600_000, "paused at {paused_at}");
    assert_eq!(std::fs::read(dir.join("file.bin")).unwrap(), data);

    let upload = transfers.enqueue(
        Transfer::Upload {
            local: dir.join("upload.bin"),
            remote: remote("/upload.bin"),
        },
        OnConflict::Overwrite,
        None,
    );
    assert!(matches!(next(&mut events).await, TransferEvent::Queued { .. }));
    let paused_at = pause_and_resume(&transfers, &mut events, upload).await;
    assert!(paused_at > 0 && paused_at < 600_000, "paused at {paused_at}");
    assert_eq!(backend.get("/upload.bin"), Some(data));
}

#[tokio::test]
async fn uploads_replace_existing_files_but_never_directories() {
    let dir = local_dir("upload-overwrite");
    let backend = MemoryBackend::new();
    backend.put("/file.txt", "an older, longer file");
    backend.create_dir(&remote("/folder")).await.unwrap();
    std::fs::write(dir.join("file.txt"), "new").unwrap();

    let (transfers, mut events) = Transfers::new(Arc::new(backend.clone()), 1);
    let id = transfers.enqueue(
        Transfer::Upload {
            local: dir.join("file.txt"),
            remote: remote("/file.txt"),
        },
        OnConflict::Overwrite,
        None,
    );
    let (offset, event) = outcome(&mut events, id).await;
    assert_eq!(offset, Some(0));
    assert!(
        matches!(event, TransferEvent::Finished { transferred: 3, .. }),
        "{event:?}"
    );
    assert_eq!(backend.get("/file.txt").as_deref(), Some(&b"new"[..]));

    let id = transfers.enqueue(
        Transfer::Upload {
            local: dir.join("file.txt"),
            remote: remote("/folder"),
        },
        OnConflict::Overwrite,
        None,
    );
    let (_, event) = outcome(&mut events, id).await;
    assert!(
        matches!(&event, TransferEvent::Failed { error: Error::AlreadyExists(path), .. } if path.as_str() == "/folder"),
        "{event:?}"
    );
    assert!(backend.stat(&remote("/folder")).await.unwrap().is_dir());
}

#[tokio::test]
async fn a_missing_source_fails_without_touching_the_destination() {
    let dir = local_dir("missing");
    let (transfers, mut events) = Transfers::new(Arc::new(MemoryBackend::new()), 1);
    let id = transfers.enqueue(
        Transfer::Download {
            remote: remote("/missing.txt"),
            local: dir.join("missing.txt"),
        },
        OnConflict::Overwrite,
        None,
    );

    let (_, event) = outcome(&mut events, id).await;
    assert!(
        matches!(&event, TransferEvent::Failed { error: Error::NotFound(path), .. } if path.as_str() == "/missing.txt"),
        "{event:?}"
    );
    assert!(!dir.join("missing.txt").exists());
}

#[tokio::test]
async fn runs_in_order_within_the_concurrency_limit_and_cancels() {
    let dir = local_dir("queue");
    let backend = MemoryBackend::new();
    for name in ["a", "b", "c", "d", "e"] {
        backend.put(&format!("/{name}"), "data");
    }
    let (transfers, mut events) = Transfers::new(Arc::new(StalledReads(backend)), 2);
    let download = |name: &str| {
        transfers.enqueue(
            Transfer::Download {
                remote: remote(&format!("/{name}")),
                local: dir.join(name),
            },
            OnConflict::Overwrite,
            None,
        )
    };
    let [a, b, c] = [download("a"), download("b"), download("c")];

    let mut started = [next_change(&mut events).await.id(), next_change(&mut events).await.id()];
    started.sort();
    assert_eq!(started, [a, b], "the first two start");
    assert!(
        timeout(Duration::from_millis(200), events.recv()).await.is_err(),
        "the third waits for a free slot"
    );

    transfers.cancel(c);
    assert!(matches!(next_change(&mut events).await, TransferEvent::Cancelled { id } if id == c));

    let d = download("d");
    transfers.cancel(a);
    assert!(matches!(next_change(&mut events).await, TransferEvent::Cancelled { id } if id == a));
    assert!(matches!(next_change(&mut events).await, TransferEvent::Started { id, .. } if id == d));

    let e = download("e");
    transfers.cancel_all();
    let mut cancelled = Vec::new();
    for _ in 0..3 {
        match next_change(&mut events).await {
            TransferEvent::Cancelled { id } => cancelled.push(id),
            other => panic!("expected a cancellation, got {other:?}"),
        }
    }
    cancelled.sort();
    assert_eq!(cancelled, [b, d, e], "cancel_all stops waiting and running transfers");
}

#[tokio::test]
async fn paused_transfers_free_their_slot_and_keep_their_place() {
    let dir = local_dir("pause-queue");
    let backend = MemoryBackend::new();
    for name in ["a", "b", "c", "d"] {
        backend.put(&format!("/{name}"), "data");
    }
    let (transfers, mut events) = Transfers::new(Arc::new(StalledReads(backend)), 1);
    let download = |name: &str| {
        transfers.enqueue(
            Transfer::Download {
                remote: remote(&format!("/{name}")),
                local: dir.join(name),
            },
            OnConflict::Overwrite,
            None,
        )
    };
    let [a, b, c] = [download("a"), download("b"), download("c")];
    assert!(matches!(next_change(&mut events).await, TransferEvent::Started { id, .. } if id == a));

    transfers.pause(b);
    assert!(matches!(next_change(&mut events).await, TransferEvent::Paused { id, transferred: None } if id == b));
    transfers.pause(a);
    assert!(matches!(next_change(&mut events).await, TransferEvent::Paused { id, transferred: Some(0) } if id == a));
    assert!(
        matches!(next_change(&mut events).await, TransferEvent::Started { id, .. } if id == c),
        "the next waiting transfer takes the slot"
    );

    let d = download("d");
    transfers.resume(b);
    assert!(matches!(next_change(&mut events).await, TransferEvent::Resumed { id } if id == b));
    transfers.pause_all();
    let mut paused = Vec::new();
    for _ in 0..3 {
        match next_change(&mut events).await {
            TransferEvent::Paused { id, .. } => paused.push(id),
            other => panic!("expected a pause, got {other:?}"),
        }
    }
    paused.sort();
    assert_eq!(paused, [b, c, d], "pause_all stops waiting and running transfers");
    assert!(
        timeout(Duration::from_millis(200), events.recv()).await.is_err(),
        "nothing starts while everything is paused"
    );

    transfers.cancel(d);
    assert!(matches!(next_change(&mut events).await, TransferEvent::Cancelled { id } if id == d));
    transfers.resume_all();
    for expected in [a, b, c] {
        assert!(matches!(next_change(&mut events).await, TransferEvent::Resumed { id } if id == expected));
    }
    assert!(
        matches!(next_change(&mut events).await, TransferEvent::Started { id, .. } if id == a),
        "resumed transfers run in the order they were added"
    );

    transfers.pause(b);
    assert!(matches!(next_change(&mut events).await, TransferEvent::Paused { id, .. } if id == b));
    transfers.cancel_all();
    let mut cancelled = Vec::new();
    for _ in 0..3 {
        match next_change(&mut events).await {
            TransferEvent::Cancelled { id } => cancelled.push(id),
            other => panic!("expected a cancellation, got {other:?}"),
        }
    }
    cancelled.sort();
    assert_eq!(cancelled, [a, b, c], "cancel_all stops paused transfers too");
}

/// Delegates to a [`MemoryBackend`], but reads never deliver any data, so
/// downloads stay running until they are cancelled.
struct StalledReads(MemoryBackend);

struct Stalled;

impl AsyncRead for Stalled {
    fn poll_read(self: Pin<&mut Self>, _: &mut Context<'_>, _: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Poll::Pending
    }
}

#[async_trait]
impl Backend for StalledReads {
    fn capabilities(&self) -> Capabilities {
        self.0.capabilities()
    }

    async fn list(&self, path: &RemotePath) -> Result<Vec<Entry>> {
        self.0.list(path).await
    }

    async fn stat(&self, path: &RemotePath) -> Result<Metadata> {
        self.0.stat(path).await
    }

    async fn symlink_metadata(&self, path: &RemotePath) -> Result<Metadata> {
        self.0.symlink_metadata(path).await
    }

    async fn open_read(&self, _: &RemotePath, _: u64) -> Result<BoxReader> {
        Ok(Box::pin(Stalled))
    }

    async fn open_write(&self, path: &RemotePath, mode: WriteMode) -> Result<BoxWriter> {
        self.0.open_write(path, mode).await
    }

    async fn create_dir(&self, path: &RemotePath) -> Result<()> {
        self.0.create_dir(path).await
    }

    async fn remove_file(&self, path: &RemotePath) -> Result<()> {
        self.0.remove_file(path).await
    }

    async fn remove_dir(&self, path: &RemotePath) -> Result<()> {
        self.0.remove_dir(path).await
    }

    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<()> {
        self.0.rename(from, to).await
    }
}

#[tokio::test]
async fn announces_the_expected_size_before_starting() {
    let dir = local_dir("expected-size");
    let backend = MemoryBackend::new();
    backend.put("/file.txt", "data");
    let (transfers, mut events) = Transfers::new(Arc::new(backend), 1);

    let id = transfers.enqueue(
        Transfer::Download {
            remote: remote("/file.txt"),
            local: dir.join("file.txt"),
        },
        OnConflict::Overwrite,
        Some(4),
    );
    let queued = next(&mut events).await;
    assert!(
        matches!(queued, TransferEvent::Queued { id: queued_id, size: Some(4), .. } if queued_id == id),
        "{queued:?}"
    );
}
