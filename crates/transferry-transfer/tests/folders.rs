use std::collections::BTreeMap;
use std::io;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{sleep, timeout};
use transferry_core::{
    Backend, BoxReader, BoxWriter, Capabilities, Entry, EntryKind, Error, Metadata, RemotePath, Result, WriteMode,
};
use transferry_testkit::MemoryBackend;
use transferry_transfer::{ItemOutcome, Limits, OnConflict, RateLimit, Transfer, TransferEvent, TransferId, Transfers};

fn local_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("transferry-folders-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: PathBuf, data: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

fn read(path: PathBuf) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn remote(path: &str) -> RemotePath {
    RemotePath::parse(path).unwrap()
}

fn download(from: &str, to: &Path) -> Transfer {
    Transfer::Download {
        remote: remote(from),
        local: to.to_owned(),
    }
}

fn upload(from: &Path, to: &str) -> Transfer {
    Transfer::Upload {
        local: from.to_owned(),
        remote: remote(to),
    }
}

async fn next(events: &mut UnboundedReceiver<TransferEvent>) -> TransferEvent {
    timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("no transfer event within 5 seconds")
        .expect("event channel closed")
}

/// Waits for the final event of `id`, returning it with the outcomes of the entries by their remote path.
async fn outcome(
    events: &mut UnboundedReceiver<TransferEvent>,
    id: TransferId,
) -> (BTreeMap<String, ItemOutcome>, TransferEvent) {
    let mut items = BTreeMap::new();
    loop {
        let event = next(events).await;
        assert_eq!(event.id(), id, "a folder is one transfer, got {event:?}");
        match event {
            TransferEvent::Item { item, outcome, .. } => {
                let (Transfer::Upload { remote, .. } | Transfer::Download { remote, .. }) = item;
                let before = items.insert(remote.to_string(), outcome);
                assert!(before.is_none(), "{remote} was reported twice");
            }
            event if event.is_final() => return (items, event),
            _ => {}
        }
    }
}

#[tokio::test]
async fn uploads_and_downloads_a_folder_with_everything_inside() {
    let dir = local_dir("roundtrip");
    write(dir.join("site/index.html"), "index");
    write(dir.join("site/css/main.css"), "main");
    write(dir.join("site/css/themes/dark.css"), "dark");
    std::fs::create_dir(dir.join("site/empty")).unwrap();
    let backend = MemoryBackend::new();
    let (transfers, mut events) = Transfers::new(Arc::new(backend.clone()), 3);

    let id = transfers.enqueue_recursive(upload(&dir.join("site"), "/www"), OnConflict::Overwrite, None);
    let (items, event) = outcome(&mut events, id).await;
    assert!(
        matches!(event, TransferEvent::Finished { transferred: 13, .. }),
        "{event:?}"
    );
    assert_eq!(
        items.keys().collect::<Vec<_>>(),
        ["/www/css/main.css", "/www/css/themes/dark.css", "/www/index.html"]
    );
    assert_eq!(backend.get("/www/css/themes/dark.css").as_deref(), Some(&b"dark"[..]));
    assert!(backend.stat(&remote("/www/empty")).await.unwrap().is_dir());

    let id = transfers.enqueue_recursive(download("/www", &dir.join("copy")), OnConflict::Overwrite, None);
    let (_, event) = outcome(&mut events, id).await;
    assert!(
        matches!(event, TransferEvent::Finished { transferred: 13, .. }),
        "{event:?}"
    );
    assert_eq!(read(dir.join("copy/index.html")), "index");
    assert_eq!(read(dir.join("copy/css/themes/dark.css")), "dark");
    assert!(dir.join("copy/empty").is_dir());
}

#[tokio::test]
async fn merges_into_existing_folders_and_applies_the_conflict_rule_to_each_file() {
    let dir = local_dir("merge");
    write(dir.join("site/new.txt"), "new");
    write(dir.join("site/sub/both.txt"), "local");
    let backend = MemoryBackend::new();
    backend.put("/www/sub/both.txt", "remote");
    backend.put("/www/sub/other.txt", "other");
    let (transfers, mut events) = Transfers::new(Arc::new(backend.clone()), 2);
    let site = || upload(&dir.join("site"), "/www");

    let id = transfers.enqueue_recursive(site(), OnConflict::Skip, None);
    let (items, event) = outcome(&mut events, id).await;
    assert!(
        matches!(event, TransferEvent::Finished { transferred: 3, .. }),
        "skipped files do not count: {event:?}"
    );
    assert!(matches!(items["/www/sub/both.txt"], ItemOutcome::Skipped));
    assert_eq!(backend.get("/www/sub/both.txt").as_deref(), Some(&b"remote"[..]));

    let id = transfers.enqueue_recursive(site(), OnConflict::Overwrite, None);
    outcome(&mut events, id).await;
    assert_eq!(backend.get("/www/sub/both.txt").as_deref(), Some(&b"local"[..]));
    assert_eq!(
        backend.get("/www/sub/other.txt").as_deref(),
        Some(&b"other"[..]),
        "merging removes nothing"
    );
}

#[tokio::test]
async fn an_entry_that_fails_does_not_stop_the_others() {
    let dir = local_dir("failures");
    let backend = MemoryBackend::new();
    for path in [
        "/www/a.txt",
        "/www/denied.txt",
        "/www/link",
        "/www/sub/b.txt",
        "/www/z.txt",
    ] {
        backend.put(path, "data");
    }
    // A file where the folder `sub` has to go.
    write(dir.join("www/sub"), "in the way");
    let (transfers, mut events) = Transfers::new(Arc::new(Quirky::new(backend)), 2);

    let id = transfers.enqueue_recursive(download("/www", &dir.join("www")), OnConflict::Overwrite, None);
    let (items, event) = outcome(&mut events, id).await;
    assert!(
        matches!(
            event,
            TransferEvent::Incomplete {
                transferred: 8,
                failed: 2,
                ..
            }
        ),
        "{event:?}"
    );
    assert!(matches!(
        items["/www/denied.txt"],
        ItemOutcome::Failed(Error::PermissionDenied(_))
    ));
    assert!(matches!(items["/www/sub"], ItemOutcome::Failed(Error::Io(_))));
    assert!(matches!(items["/www/link"], ItemOutcome::NotAFile));
    assert!(!dir.join("www/link").exists());
    assert_eq!(read(dir.join("www/sub")), "in the way");
    assert_eq!(read(dir.join("www/z.txt")), "data");
}

#[cfg(unix)]
#[tokio::test]
async fn uploads_leave_out_links_inside_the_folder_but_follow_the_folder_itself() {
    use std::os::unix::fs::symlink;

    let dir = local_dir("links");
    write(dir.join("site/a.txt"), "a");
    write(dir.join("secret.txt"), "secret");
    symlink(dir.join("secret.txt"), dir.join("site/file-link")).unwrap();
    // Following this one would never end.
    symlink(dir.join("site"), dir.join("site/loop")).unwrap();
    symlink(dir.join("site"), dir.join("site-link")).unwrap();
    let backend = MemoryBackend::new();
    let (transfers, mut events) = Transfers::new(Arc::new(backend.clone()), 2);

    let id = transfers.enqueue_recursive(upload(&dir.join("site-link"), "/www"), OnConflict::Overwrite, None);
    let (items, event) = outcome(&mut events, id).await;
    assert!(
        matches!(event, TransferEvent::Finished { transferred: 1, .. }),
        "{event:?}"
    );
    assert!(matches!(items["/www/file-link"], ItemOutcome::NotAFile));
    assert!(matches!(items["/www/loop"], ItemOutcome::NotAFile));
    assert_eq!(backend.list(&remote("/www")).await.unwrap().len(), 1);
}

#[tokio::test]
async fn fails_as_a_whole_without_a_source_or_a_connection() {
    let dir = local_dir("whole");
    let backend = MemoryBackend::new();
    for path in ["/www/a.txt", "/www/offline.txt", "/www/z.txt"] {
        backend.put(path, "data");
    }
    let (transfers, mut events) = Transfers::new(Arc::new(Quirky::new(backend)), 1);

    let id = transfers.enqueue_recursive(download("/missing", &dir.join("missing")), OnConflict::Overwrite, None);
    let (_, event) = outcome(&mut events, id).await;
    assert!(
        matches!(
            event,
            TransferEvent::Failed {
                error: Error::NotFound(_),
                ..
            }
        ),
        "{event:?}"
    );
    assert!(!dir.join("missing").exists());

    let id = transfers.enqueue_recursive(download("/www", &dir.join("www")), OnConflict::Overwrite, None);
    let (items, event) = outcome(&mut events, id).await;
    assert!(
        matches!(
            event,
            TransferEvent::Failed {
                error: Error::Connection(_),
                ..
            }
        ),
        "{event:?}"
    );
    assert_eq!(items.len(), 1, "nothing is tried after the connection is gone");
}

#[tokio::test]
async fn only_a_recursive_transfer_takes_a_folder_and_it_takes_a_file_as_well() {
    let dir = local_dir("opt-in");
    let backend = MemoryBackend::new();
    backend.put("/www/a.txt", "data");
    let (transfers, mut events) = Transfers::new(Arc::new(backend), 1);

    let id = transfers.enqueue(download("/www", &dir.join("www")), OnConflict::Overwrite, None);
    let (_, event) = outcome(&mut events, id).await;
    assert!(
        matches!(
            event,
            TransferEvent::Failed {
                error: Error::Unsupported(_),
                ..
            }
        ),
        "{event:?}"
    );

    let id = transfers.enqueue_recursive(download("/www/a.txt", &dir.join("a.txt")), OnConflict::Overwrite, None);
    let (items, event) = outcome(&mut events, id).await;
    assert!(
        matches!(event, TransferEvent::Finished { transferred: 4, .. }),
        "{event:?}"
    );
    assert!(items.is_empty());
    assert_eq!(read(dir.join("a.txt")), "data");
}

#[tokio::test]
async fn a_folder_uses_idle_slots_and_gives_them_back() {
    let dir = local_dir("slots");
    let backend = MemoryBackend::new();
    for name in ["a", "b", "c", "d", "e"] {
        backend.put(&format!("/www/stalled-{name}"), "data");
    }
    let backend = Quirky::new(backend);
    let reads = backend.reads.clone();
    let (transfers, mut events) = Transfers::new(Arc::new(backend), 3);

    let folder = transfers.enqueue_recursive(download("/www", &dir.join("www")), OnConflict::Overwrite, None);
    timeout(Duration::from_secs(5), async {
        while reads.load(Ordering::SeqCst) < 3 {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the folder moves three files at once");
    sleep(Duration::from_millis(100)).await;
    assert_eq!(reads.load(Ordering::SeqCst), 3, "but never more than the limit");

    transfers.cancel(folder);
    let (_, event) = outcome(&mut events, folder).await;
    assert!(matches!(event, TransferEvent::Cancelled { .. }), "{event:?}");

    for name in ["a", "b", "c", "d"] {
        let file = download(&format!("/www/stalled-{name}"), &dir.join(name));
        transfers.enqueue(file, OnConflict::Overwrite, None);
    }
    let mut started = 0;
    while let Ok(event) = timeout(Duration::from_millis(200), events.recv()).await {
        started += usize::from(matches!(event, Some(TransferEvent::Started { .. })));
    }
    assert_eq!(started, 3, "all slots are free again");
    transfers.cancel_all();
}

#[tokio::test]
async fn a_waiting_transfer_gets_the_next_slot_a_folder_borrowed() {
    let dir = local_dir("handover");
    let backend = MemoryBackend::new();
    for n in 0..10 {
        backend.put(&format!("/www/{n}"), vec![0; 50_000]);
    }
    backend.put("/single.txt", "data");
    // The folder alone takes about a second.
    let limits = Limits {
        download: RateLimit::new(NonZeroU64::new(500_000)),
        upload: RateLimit::default(),
    };
    let (transfers, mut events) = Transfers::with_limits(Arc::new(backend), 2, limits);

    let folder = transfers.enqueue_recursive(download("/www", &dir.join("www")), OnConflict::Overwrite, None);
    while !matches!(next(&mut events).await, TransferEvent::Item { .. }) {}
    let single = transfers.enqueue(
        download("/single.txt", &dir.join("single.txt")),
        OnConflict::Overwrite,
        None,
    );
    let mut finished = Vec::new();
    while finished.len() < 2 {
        let event = next(&mut events).await;
        if event.is_final() {
            assert!(matches!(event, TransferEvent::Finished { .. }), "{event:?}");
            finished.push(event.id());
        }
    }
    assert_eq!(finished, [single, folder]);
}

#[tokio::test]
async fn pauses_and_resumes_a_folder_in_the_middle_of_its_files() {
    let dir = local_dir("pause");
    let backend = MemoryBackend::new();
    let data: Vec<u8> = (0..400_000u32).map(|i| (i % 251) as u8).collect();
    for name in ["a", "b", "c", "sub/d"] {
        backend.put(&format!("/www/{name}"), data.clone());
    }
    backend.put("/www/existing.txt", "remote");
    write(dir.join("www/existing.txt"), "mine");
    let limits = Limits {
        download: RateLimit::new(NonZeroU64::new(1_000_000)),
        upload: RateLimit::default(),
    };
    let (transfers, mut events) = Transfers::with_limits(Arc::new(backend), 2, limits);

    // Files the folder started itself are resumed, while the rule still holds for the others.
    let id = transfers.enqueue_recursive(download("/www", &dir.join("www")), OnConflict::Skip, None);
    let mut pauses = 0;
    let mut paused_at = 0;
    loop {
        match next(&mut events).await {
            TransferEvent::Progress { transferred, total, .. } => {
                assert!(total.is_none_or(|total| transferred <= total));
                if pauses < 2 && transferred > paused_at + 100_000 {
                    transfers.pause(id);
                }
            }
            TransferEvent::Paused { transferred, .. } => {
                pauses += 1;
                paused_at = transferred.expect("it was running");
                assert!(paused_at < 1_600_000, "paused at {paused_at}");
                assert!(
                    timeout(Duration::from_millis(150), events.recv()).await.is_err(),
                    "a paused folder stays quiet"
                );
                transfers.resume(id);
            }
            TransferEvent::Started { offset, .. } => assert_eq!(offset, paused_at),
            TransferEvent::Finished { transferred, .. } => {
                assert_eq!(transferred, 1_600_000);
                break;
            }
            event => assert!(!event.is_final(), "{event:?}"),
        }
    }
    assert_eq!(pauses, 2);
    for name in ["a", "b", "c", "sub/d"] {
        assert_eq!(std::fs::read(dir.join("www").join(name)).unwrap(), data, "{name}");
    }
    assert_eq!(read(dir.join("www/existing.txt")), "mine");
}

/// Delegates to a [`MemoryBackend`], except for files whose names ask for trouble.
struct Quirky {
    inner: MemoryBackend,
    /// Files opened for reading so far.
    reads: Arc<AtomicUsize>,
}

impl Quirky {
    fn new(inner: MemoryBackend) -> Self {
        Self {
            inner,
            reads: Arc::default(),
        }
    }
}

struct Stalled;

impl AsyncRead for Stalled {
    fn poll_read(self: Pin<&mut Self>, _: &mut Context<'_>, _: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Poll::Pending
    }
}

#[async_trait]
impl Backend for Quirky {
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    async fn list(&self, path: &RemotePath) -> Result<Vec<Entry>> {
        let mut entries = self.inner.list(path).await?;
        for entry in entries.iter_mut().filter(|entry| entry.name == "link") {
            entry.metadata.kind = EntryKind::Symlink;
        }
        Ok(entries)
    }

    async fn stat(&self, path: &RemotePath) -> Result<Metadata> {
        self.inner.stat(path).await
    }

    async fn symlink_metadata(&self, path: &RemotePath) -> Result<Metadata> {
        self.inner.symlink_metadata(path).await
    }

    async fn open_read(&self, path: &RemotePath, offset: u64) -> Result<BoxReader> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        match path.file_name().unwrap_or_default() {
            "denied.txt" => Err(Error::PermissionDenied(path.clone())),
            "offline.txt" => Err(Error::Connection("gone".into())),
            name if name.starts_with("stalled") => Ok(Box::pin(Stalled)),
            _ => self.inner.open_read(path, offset).await,
        }
    }

    async fn open_write(&self, path: &RemotePath, mode: WriteMode) -> Result<BoxWriter> {
        self.inner.open_write(path, mode).await
    }

    async fn create_dir(&self, path: &RemotePath) -> Result<()> {
        self.inner.create_dir(path).await
    }

    async fn remove_file(&self, path: &RemotePath) -> Result<()> {
        self.inner.remove_file(path).await
    }

    async fn remove_dir(&self, path: &RemotePath) -> Result<()> {
        self.inner.remove_dir(path).await
    }

    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<()> {
        self.inner.rename(from, to).await
    }
}
