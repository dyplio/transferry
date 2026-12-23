//! Runs the shared conformance suite and the checks for what is special about S3 against a real server.
//!
//! Start one with `docker compose -f docker/compose.yml up -d s3`, then run
//! `TRANSFERRY_TEST_S3=1 cargo test -p transferry-s3`. Without the variable the tests are skipped so `cargo test`
//! works offline. The variables below point them at any other S3-compatible service.

use std::env;
use std::time::Duration;

use aws_sdk_s3::Client;
use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use aws_sdk_s3::primitives::ByteStream;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use transferry_core::{Backend, Error, RemotePath, WriteMode};
use transferry_s3::{S3Backend, S3Config};

fn var(name: &str, default: &str) -> String {
    env::var(name).unwrap_or_else(|_| default.into())
}

fn config() -> Option<S3Config> {
    if env::var_os("TRANSFERRY_TEST_S3").is_none() {
        eprintln!("skipped: set TRANSFERRY_TEST_S3=1 to run against a test server");
        return None;
    }
    Some(S3Config {
        endpoint: Some(var("TRANSFERRY_TEST_S3_ENDPOINT", "http://127.0.0.1:7070")),
        region: var("TRANSFERRY_TEST_S3_REGION", "us-east-1"),
        access_key_id: var("TRANSFERRY_TEST_S3_ACCESS_KEY", "transferry"),
        secret_access_key: var("TRANSFERRY_TEST_S3_SECRET_KEY", "transferry-secret"),
        session_token: None,
        bucket: Some(var("TRANSFERRY_TEST_S3_BUCKET", "transferry")),
        path_style: true,
    })
}

/// Talks to the server without the backend, to set up what only other clients create.
fn client(config: &S3Config) -> Client {
    let credentials = Credentials::new(&config.access_key_id, &config.secret_access_key, None, None, "test");
    Client::from_conf(
        aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .endpoint_url(config.endpoint.clone().unwrap())
            .region(Region::new(config.region.clone()))
            .credentials_provider(credentials)
            .force_path_style(true)
            .build(),
    )
}

/// Connects and creates an empty directory for one test.
async fn connect(config: &S3Config, name: &str) -> (S3Backend, RemotePath) {
    // Fails if the bucket is already there.
    let _ = client(config)
        .create_bucket()
        .bucket(config.bucket.clone().unwrap())
        .send()
        .await;
    let backend = S3Backend::connect(config.clone()).await.expect("connect");
    let scratch = backend.home().await.unwrap().join(name).unwrap();
    match backend.remove_all(&scratch).await {
        Ok(()) | Err(Error::NotFound(_)) => {}
        Err(error) => panic!("clean up {scratch}: {error}"),
    }
    backend
        .create_dir(&scratch)
        .await
        .expect("create the scratch directory");
    (backend, scratch)
}

async fn write(backend: &S3Backend, path: &RemotePath, data: &[u8]) {
    let mut writer = backend
        .open_write(path, WriteMode::Overwrite)
        .await
        .expect("open_write");
    writer.write_all(data).await.expect("write");
    writer.shutdown().await.expect("shutdown");
}

async fn read(backend: &S3Backend, path: &RemotePath, offset: u64) -> Vec<u8> {
    let mut data = Vec::new();
    let mut reader = backend.open_read(path, offset).await.expect("open_read");
    reader.read_to_end(&mut data).await.expect("read");
    data
}

async fn names(backend: &S3Backend, path: &RemotePath) -> Vec<String> {
    let mut names: Vec<_> = backend
        .list(path)
        .await
        .expect("list")
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    names.sort();
    names
}

fn join(directory: &RemotePath, path: &str) -> RemotePath {
    RemotePath::parse(&format!("{directory}/{path}")).unwrap()
}

#[tokio::test]
async fn passes_the_conformance_suite() {
    let Some(config) = config() else { return };
    let (backend, scratch) = connect(&config, "conformance").await;
    transferry_testkit::run_conformance(&backend, &scratch).await;
    backend.remove_all(&scratch).await.unwrap();
}

#[tokio::test]
async fn rejects_wrong_credentials_and_unknown_buckets() {
    let Some(config) = config() else { return };
    // Creates the bucket if necessary.
    let (backend, scratch) = connect(&config, "credentials").await;
    backend.remove_all(&scratch).await.unwrap();

    let wrong_secret = S3Config {
        secret_access_key: "wrong".into(),
        ..config.clone()
    };
    assert!(matches!(
        S3Backend::connect(wrong_secret).await,
        Err(Error::Authentication(_))
    ));

    let wrong_bucket = S3Config {
        bucket: Some("transferry-no-such-bucket".into()),
        ..config.clone()
    };
    assert!(matches!(
        S3Backend::connect(wrong_bucket).await,
        Err(Error::NotFound(_))
    ));

    let nobody_there = S3Config {
        endpoint: Some("http://127.0.0.1:9".into()),
        ..config
    };
    assert!(matches!(
        S3Backend::connect(nobody_there).await,
        Err(Error::Connection(_))
    ));
}

#[tokio::test]
async fn buckets_are_the_top_level_and_cannot_be_changed() {
    let Some(config) = config() else { return };
    let (backend, scratch) = connect(&config, "buckets").await;
    let bucket = scratch.parent().unwrap();

    assert!(
        names(&backend, &RemotePath::root())
            .await
            .contains(config.bucket.as_ref().unwrap())
    );
    assert!(backend.stat(&bucket).await.unwrap().is_dir());
    let other = RemotePath::parse("/transferry-other").unwrap();
    for result in [
        backend.remove_all(&bucket).await,
        backend.remove_dir(&bucket).await,
        backend.rename(&bucket, &other).await,
        backend.create_dir(&other).await,
    ] {
        assert!(matches!(result, Err(Error::Unsupported(_))), "{result:?}");
    }
    backend.remove_all(&scratch).await.unwrap();
}

#[tokio::test]
async fn directories_without_a_marker_work_like_any_other() {
    let Some(config) = config() else { return };
    let (backend, scratch) = connect(&config, "implicit").await;
    let client = client(&config);
    let bucket = config.bucket.clone().unwrap();
    for key in [
        "implicit/photos/2026/a.jpg",
        "implicit/photos/2026/raw/b.dng",
        "implicit/photos/c.jpg",
    ] {
        let body = ByteStream::from_static(b"data");
        client
            .put_object()
            .bucket(&bucket)
            .key(key)
            .body(body)
            .send()
            .await
            .unwrap();
    }

    let photos = join(&scratch, "photos");
    assert!(backend.stat(&photos).await.unwrap().is_dir());
    assert_eq!(names(&backend, &photos).await, ["2026", "c.jpg"]);
    assert!(matches!(
        backend.create_dir(&photos).await,
        Err(Error::AlreadyExists(_))
    ));
    assert!(matches!(
        backend.open_write(&photos, WriteMode::CreateNew).await.map(drop),
        Err(Error::AlreadyExists(_))
    ));
    assert!(backend.remove_dir(&photos).await.is_err(), "it is not empty");
    assert!(matches!(
        backend.list(&join(&scratch, "missing")).await,
        Err(Error::NotFound(_))
    ));

    let renamed = join(&scratch, "pictures");
    backend.rename(&photos, &renamed).await.unwrap();
    assert!(matches!(backend.stat(&photos).await, Err(Error::NotFound(_))));
    assert_eq!(read(&backend, &join(&renamed, "2026/raw/b.dng"), 0).await, b"data");

    // Its last file is gone, but the directory stays until it is deleted itself.
    backend.remove_file(&join(&renamed, "2026/raw/b.dng")).await.unwrap();
    assert!(names(&backend, &join(&renamed, "2026/raw")).await.is_empty());

    let mut removed = Vec::new();
    backend
        .remove_all_reporting(&renamed, &mut |path| {
            removed.push(path.to_string()[scratch.as_str().len()..].to_owned())
        })
        .await
        .unwrap();
    let position = |path: &str| {
        removed
            .iter()
            .position(|removed| removed == path)
            .unwrap_or_else(|| panic!("{path}"))
    };
    assert_eq!(removed.len(), 5, "{removed:?}");
    assert!(position("/pictures/2026/a.jpg") < position("/pictures/2026"));
    assert!(position("/pictures/2026/raw") < position("/pictures/2026"));
    assert_eq!(removed.last().unwrap(), "/pictures");
    assert!(names(&backend, &scratch).await.is_empty(), "the parent is still there");
    backend.remove_all(&scratch).await.unwrap();
}

#[tokio::test]
async fn unusual_names_survive_a_round_trip() {
    let Some(config) = config() else { return };
    let (backend, scratch) = connect(&config, "names").await;
    let mut expected = ["Größe & Maß.txt", "a+b c%20d.txt", "日本語.md", "what?#=.txt"];
    for name in expected {
        let path = scratch.join(name).unwrap();
        write(&backend, &path, name.as_bytes()).await;
        let copy = scratch.join(&format!("{name}.copy")).unwrap();
        backend.rename(&path, &copy).await.unwrap();
        backend.rename(&copy, &path).await.unwrap();
        assert_eq!(read(&backend, &path, 0).await, name.as_bytes());
    }
    expected.sort();
    assert_eq!(names(&backend, &scratch).await, expected);
    backend.remove_all(&scratch).await.unwrap();
}

/// Larger than what is sent at the same time, and not a multiple of the part size.
#[tokio::test]
async fn large_files_are_sent_in_parts() {
    let Some(config) = config() else { return };
    let (backend, scratch) = connect(&config, "parts").await;
    let file = scratch.join("large.bin").unwrap();
    let data: Vec<u8> = (0..100 * 1024 * 1024 + 7_u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();

    let mut writer = backend.open_write(&file, WriteMode::CreateNew).await.unwrap();
    writer.write_all(&data).await.unwrap();
    assert!(
        matches!(backend.stat(&file).await, Err(Error::NotFound(_))),
        "appears only as a whole"
    );
    writer.shutdown().await.unwrap();
    drop(writer);

    assert_eq!(backend.stat(&file).await.unwrap().size, Some(data.len() as u64));
    assert!(read(&backend, &file, 0).await == data, "the content is the same");
    let offset = data.len() - 5;
    assert_eq!(read(&backend, &file, offset as u64).await, data[offset..]);
    assert!(
        read(&backend, &file, data.len() as u64).await.is_empty(),
        "nothing after the end"
    );
    backend.remove_all(&scratch).await.unwrap();
}

#[tokio::test]
async fn an_abandoned_upload_leaves_nothing_behind() {
    let Some(config) = config() else { return };
    let (backend, scratch) = connect(&config, "abandoned").await;
    let file = scratch.join("file.bin").unwrap();
    write(&backend, &file, b"untouched").await;

    for size in [1000, 40 * 1024 * 1024] {
        let mut writer = backend.open_write(&file, WriteMode::Overwrite).await.unwrap();
        writer.write_all(&vec![1; size]).await.unwrap();
        drop(writer);
    }
    assert_eq!(read(&backend, &file, 0).await, b"untouched");

    let client = client(&config);
    let mut open = usize::MAX;
    for _ in 0..50 {
        let uploads = client
            .list_multipart_uploads()
            .bucket(config.bucket.clone().unwrap())
            .prefix("abandoned/")
            .send()
            .await
            .unwrap();
        open = uploads.uploads().len();
        if open == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(open, 0, "the unfinished parts are deleted");
    backend.remove_all(&scratch).await.unwrap();
}

/// Somebody else creates the file after the upload has started.
#[tokio::test]
async fn a_new_file_never_replaces_one_that_appeared_meanwhile() {
    let Some(config) = config() else { return };
    let (backend, scratch) = connect(&config, "race").await;
    for (name, size) in [("small.bin", 10), ("large.bin", 20 * 1024 * 1024)] {
        let file = scratch.join(name).unwrap();
        let mut writer = backend.open_write(&file, WriteMode::CreateNew).await.unwrap();
        writer.write_all(&vec![1; size]).await.unwrap();
        write(&backend, &file, b"first").await;
        let error = writer.shutdown().await.expect_err("the file exists by now");
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(read(&backend, &file, 0).await, b"first");
    }
    backend.remove_all(&scratch).await.unwrap();
}
