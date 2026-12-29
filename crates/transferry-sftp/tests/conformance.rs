//! Runs the shared conformance suite against a real SFTP server.
//!
//! Start one with `docker compose -f docker/compose.yml up -d sftp`, then run
//! `TRANSFERRY_TEST_SFTP=1 cargo test -p transferry-sftp`. Without the
//! variable the tests are skipped so `cargo test` works offline.

use std::env;
use std::path::PathBuf;
use std::sync::Arc;

use transferry_core::{Backend, Error, RemotePath};
use transferry_sftp::{Auth, SftpBackend, SftpConfig};
use transferry_transfer::{OnConflict, Transfer, TransferEvent, Transfers};

fn config(known_hosts: PathBuf) -> Option<SftpConfig> {
    env::var_os("TRANSFERRY_TEST_SFTP")?;
    let var = |name: &str, default: &str| env::var(name).unwrap_or_else(|_| default.into());

    Some(SftpConfig {
        host: var("TRANSFERRY_TEST_SFTP_HOST", "127.0.0.1"),
        port: var("TRANSFERRY_TEST_SFTP_PORT", "2222").parse().unwrap(),
        username: var("TRANSFERRY_TEST_SFTP_USER", "transferry"),
        auth: Auth::Password(var("TRANSFERRY_TEST_SFTP_PASSWORD", "transferry")),
        known_hosts,
        trusted_fingerprint: None,
        replace_fingerprint: None,
        keepalive: Some(SftpConfig::DEFAULT_KEEPALIVE),
    })
}

fn temp_known_hosts() -> PathBuf {
    let dir = env::temp_dir().join(format!("transferry-known-hosts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("known_hosts");
    let _ = std::fs::remove_file(&path);
    path
}

/// Connects the way the desktop app does on first contact: the unknown host
/// is rejected, the user confirms the fingerprint, the key is remembered.
async fn connect_trusting_first_use(config: SftpConfig) -> SftpBackend {
    let fingerprint = match SftpBackend::connect(config.clone()).await {
        Err(Error::UnknownHostKey { fingerprint }) => fingerprint,
        Err(other) => panic!("expected an unknown host key, got {other}"),
        Ok(_) => panic!("an unknown host must not be trusted silently"),
    };
    assert!(fingerprint.starts_with("SHA256:"));

    SftpBackend::connect(SftpConfig {
        trusted_fingerprint: Some(fingerprint),
        ..config
    })
    .await
    .expect("connect with the confirmed fingerprint")
}

#[tokio::test]
async fn passes_the_conformance_suite() {
    let Some(config) = config(temp_known_hosts()) else {
        eprintln!("skipped: set TRANSFERRY_TEST_SFTP=1 to run against a test server");
        return;
    };
    let backend = connect_trusting_first_use(config).await;

    let scratch = RemotePath::parse(&env::var("TRANSFERRY_TEST_SFTP_DIR").unwrap_or("/upload".into())).unwrap();
    transferry_testkit::run_conformance(&backend, &scratch).await;
    backend.close().await.unwrap();
}

/// The transfer crate tests its logic in memory. This covers what a real server does differently, such as
/// its answer to creating a folder that already exists.
#[tokio::test]
async fn transfers_a_folder_and_merges_it() {
    let known_hosts = temp_known_hosts().with_file_name("known_hosts_folder");
    let _ = std::fs::remove_file(&known_hosts);
    let Some(config) = config(known_hosts) else {
        return;
    };
    let backend: Arc<dyn Backend> = Arc::new(connect_trusting_first_use(config).await);
    let upload_dir = env::var("TRANSFERRY_TEST_SFTP_DIR").unwrap_or("/upload".into());
    let remote = RemotePath::parse(&format!("{upload_dir}/folder-{}", std::process::id())).unwrap();
    let local = env::temp_dir().join(format!("transferry-sftp-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(local.join("source/sub/empty")).unwrap();
    let mut size = 0;
    for n in 0..20 {
        let data = vec![n as u8; n * 10_000];
        size += data.len() as u64;
        std::fs::write(local.join(format!("source/sub/{n}.bin")), data).unwrap();
    }

    let (transfers, mut events) = Transfers::new(backend.clone(), 3);
    let upload = Transfer::Upload {
        local: local.join("source"),
        remote: remote.clone(),
    };
    let download = Transfer::Download {
        remote: remote.clone(),
        local: local.join("copy"),
    };
    // The second upload finds everything in place already.
    for transfer in [upload.clone(), upload, download] {
        transfers.enqueue_recursive(transfer, OnConflict::Overwrite, None);
        let last = loop {
            let event = events.recv().await.unwrap();
            if event.is_final() {
                break event;
            }
        };
        assert!(
            matches!(last, TransferEvent::Finished { transferred, .. } if transferred == size),
            "{last:?}"
        );
    }
    for n in 0..20 {
        let copy = std::fs::read(local.join(format!("copy/sub/{n}.bin"))).unwrap();
        assert!(copy == vec![n as u8; n * 10_000], "{n}.bin differs");
    }
    assert!(local.join("copy/sub/empty").is_dir());

    backend.remove_all(&remote).await.unwrap();
    backend.close().await.unwrap();
    std::fs::remove_dir_all(local).unwrap();
}

#[tokio::test]
async fn remembers_trusted_hosts_and_rejects_wrong_passwords() {
    let known_hosts = temp_known_hosts().with_file_name("known_hosts_auth");
    let _ = std::fs::remove_file(&known_hosts);
    let Some(config) = config(known_hosts) else {
        return;
    };
    connect_trusting_first_use(config.clone()).await.close().await.unwrap();

    let reconnected = SftpBackend::connect(config.clone())
        .await
        .expect("known host connects without prompt");
    reconnected.close().await.unwrap();

    let wrong_password = SftpConfig {
        auth: Auth::Password("wrong".into()),
        ..config
    };
    assert!(matches!(
        SftpBackend::connect(wrong_password).await,
        Err(Error::Authentication(_))
    ));
}

/// A key the test server never presents, standing in for the key of a
/// container that has since been recreated.
const STALE_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBCtwGuhIUnI0TENv6c1XLVCemvURckZwqwvzY7Dm/O3";

#[tokio::test]
async fn replaces_a_changed_host_key_only_when_confirmed() {
    let known_hosts = temp_known_hosts().with_file_name("known_hosts_changed");
    let Some(config) = config(known_hosts.clone()) else {
        return;
    };
    let host = match config.port {
        22 => config.host.clone(),
        port => format!("[{}]:{port}", config.host),
    };
    std::fs::write(&known_hosts, format!("# kept as is\n{host} {STALE_KEY}\n")).unwrap();

    let fingerprint = match SftpBackend::connect(config.clone()).await {
        Err(Error::HostKeyChanged {
            fingerprint,
            trusted_at,
        }) => {
            assert!(
                trusted_at.ends_with("line 2"),
                "points at the stale entry: {trusted_at}"
            );
            fingerprint
        }
        Err(other) => panic!("expected a changed host key, got {other}"),
        Ok(_) => panic!("a changed host key must not be accepted silently"),
    };

    let trusted_as_new = SftpConfig {
        trusted_fingerprint: Some(fingerprint.clone()),
        ..config.clone()
    };
    let other_key_confirmed = SftpConfig {
        replace_fingerprint: Some("SHA256:not-the-servers-key".into()),
        ..config.clone()
    };
    for attempt in [trusted_as_new, other_key_confirmed] {
        assert!(matches!(
            SftpBackend::connect(attempt).await,
            Err(Error::HostKeyChanged { .. })
        ));
    }
    assert!(std::fs::read_to_string(&known_hosts).unwrap().contains(STALE_KEY));

    SftpBackend::connect(SftpConfig {
        replace_fingerprint: Some(fingerprint),
        ..config.clone()
    })
    .await
    .expect("connect after confirming the new key")
    .close()
    .await
    .unwrap();

    let updated = std::fs::read_to_string(&known_hosts).unwrap();
    assert!(updated.starts_with("# kept as is\n"));
    assert!(!updated.contains(STALE_KEY), "the stale key is gone: {updated}");

    SftpBackend::connect(config)
        .await
        .expect("the new key is trusted from now on")
        .close()
        .await
        .unwrap();
}
