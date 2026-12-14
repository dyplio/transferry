//! Test support for Transferry crates.
//!
//! - [`run_conformance`]: the suite every backend crate runs against a real
//!   (usually dockerized) server. Passing it is the definition of "this
//!   protocol works".
//! - [`MemoryBackend`]: an in-memory backend for testing code above the
//!   protocol layer without a server.

mod memory;

use std::time::{SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use transferry_core::{Backend, EntryKind, Error, RemotePath, WriteMode};

pub use memory::MemoryBackend;

/// Runs every check inside a fresh directory below `scratch` and removes it
/// again. Panics with a descriptive message on the first failing check.
pub async fn run_conformance(backend: &dyn Backend, scratch: &RemotePath) {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = scratch.join(&format!("transferry-conformance-{nanos}")).unwrap();
    let capabilities = backend.capabilities();

    backend.create_dir(&root).await.expect("create_dir");
    assert!(backend.stat(&root).await.expect("stat directory").is_dir());

    let file = root.join("hello.txt").unwrap();
    write(backend, &file, WriteMode::Overwrite, b"hello transferry").await;

    let metadata = backend.stat(&file).await.expect("stat file");
    assert_eq!(metadata.kind, EntryKind::File);
    assert_eq!(metadata.size, Some(16));
    let metadata = backend.symlink_metadata(&file).await.expect("symlink_metadata");
    assert_eq!(metadata.kind, EntryKind::File);

    assert_already_exists(
        backend.create_dir(&root).await,
        &root,
        "create_dir on an existing directory",
    );
    assert_already_exists(
        backend.open_write(&file, WriteMode::CreateNew).await.map(drop),
        &file,
        "CreateNew on an existing file",
    );
    assert_eq!(
        read(backend, &file, 0).await,
        b"hello transferry",
        "CreateNew leaves the file alone"
    );

    let entries = backend.list(&root).await.expect("list");
    assert_eq!(entries.len(), 1, "list returns exactly the new file: {entries:?}");
    assert_eq!(entries[0].name, "hello.txt");
    assert_eq!(entries[0].path, file);
    assert_eq!(entries[0].metadata.kind, EntryKind::File);

    assert_eq!(read(backend, &file, 0).await, b"hello transferry");
    if capabilities.resume_download {
        assert_eq!(read(backend, &file, 6).await, b"transferry", "read from offset");
    }

    write(backend, &file, WriteMode::Overwrite, b"short").await;
    assert_eq!(read(backend, &file, 0).await, b"short", "overwrite truncates");

    if capabilities.resume_upload {
        write(backend, &file, WriteMode::Append, b" and more").await;
        assert_eq!(read(backend, &file, 0).await, b"short and more", "append");
    }

    let empty = root.join("empty.txt").unwrap();
    write(backend, &empty, WriteMode::CreateNew, b"").await;
    assert_eq!(backend.stat(&empty).await.expect("stat new file").size, Some(0));
    assert_already_exists(
        backend.rename(&file, &empty).await,
        &empty,
        "rename onto an existing file",
    );
    assert!(
        !read(backend, &file, 0).await.is_empty(),
        "a refused rename keeps the source"
    );
    backend.remove_file(&empty).await.expect("remove new file");

    let renamed = root.join("renamed.txt").unwrap();
    backend.rename(&file, &renamed).await.expect("rename");
    assert_not_found(backend, &file).await;
    assert!(backend.stat(&renamed).await.expect("stat renamed").is_file());

    let child = root.join("child").unwrap();
    backend.create_dir(&child).await.expect("create nested dir");
    let entries = backend.list(&root).await.expect("list after mkdir");
    assert!(
        entries
            .iter()
            .any(|entry| entry.name == "child" && entry.metadata.is_dir()),
        "list shows the nested directory: {entries:?}"
    );

    assert_not_found(backend, &root.join("missing.txt").unwrap()).await;

    let tree = root.join("tree").unwrap();
    let deeper = tree.join("sub").unwrap().join("deeper").unwrap();
    backend.create_dir(&tree).await.expect("create tree");
    backend
        .create_dir(&deeper.parent().unwrap())
        .await
        .expect("create tree/sub");
    backend.create_dir(&deeper).await.expect("create tree/sub/deeper");
    write(backend, &tree.join("a.txt").unwrap(), WriteMode::Overwrite, b"a").await;
    write(backend, &deeper.join("b.txt").unwrap(), WriteMode::Overwrite, b"b").await;
    backend.remove_all(&tree).await.expect("remove_all on a directory tree");
    assert_not_found(backend, &tree).await;

    second_session(backend, &renamed).await;

    backend.remove_all(&renamed).await.expect("remove_all on a file");
    assert_not_found(backend, &renamed).await;
    backend.remove_dir(&child).await.expect("remove nested dir");
    backend.remove_dir(&root).await.expect("remove_dir");
    assert_not_found(backend, &root).await;
}

/// A second session sees what the first one wrote, and closing it leaves the first one working.
async fn second_session(backend: &dyn Backend, file: &RemotePath) {
    let second = match backend.open_session().await {
        Ok(second) => second,
        Err(Error::Unsupported(_)) => return,
        Err(error) => panic!("open_session: {error}"),
    };
    assert_eq!(
        read(second.as_ref(), file, 0).await,
        read(backend, file, 0).await,
        "both sessions see the same file"
    );
    let other = file.parent().unwrap().join("from-second-session.txt").unwrap();
    write(second.as_ref(), &other, WriteMode::CreateNew, b"second").await;
    second.close().await.expect("close the second session");
    assert_eq!(
        read(backend, &other, 0).await,
        b"second",
        "the first session works after the second closed"
    );
    backend
        .remove_file(&other)
        .await
        .expect("remove the second session's file");
}

async fn write(backend: &dyn Backend, path: &RemotePath, mode: WriteMode, data: &[u8]) {
    let mut writer = backend.open_write(path, mode).await.expect("open_write");
    writer.write_all(data).await.expect("write");
    writer.shutdown().await.expect("shutdown writer");
}

async fn read(backend: &dyn Backend, path: &RemotePath, offset: u64) -> Vec<u8> {
    let mut reader = backend.open_read(path, offset).await.expect("open_read");
    let mut data = Vec::new();
    reader.read_to_end(&mut data).await.expect("read");
    data
}

fn assert_already_exists(result: transferry_core::Result<()>, path: &RemotePath, check: &str) {
    match result {
        Err(Error::AlreadyExists(existing)) => assert_eq!(&existing, path, "{check}"),
        other => panic!("{check}: expected AlreadyExists for {path}, got {other:?}"),
    }
}

async fn assert_not_found(backend: &dyn Backend, path: &RemotePath) {
    match backend.stat(path).await {
        Err(Error::NotFound(missing)) => assert_eq!(&missing, path),
        other => panic!("expected NotFound for {path}, got {other:?}"),
    }
}
