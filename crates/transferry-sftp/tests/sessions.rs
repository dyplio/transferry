//! Several SFTP sessions over one SSH connection, against an SSH server that runs in this process and,
//! like OpenSSH's `MaxSessions`, accepts only a few channels per connection.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use russh::keys::{Algorithm, PrivateKey, known_hosts};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{File, Name, SftpString, StatusCode, Version};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use transferry_core::{Backend, Error};
use transferry_sftp::{Auth as SignIn, SftpBackend, SftpConfig};

const USER: &str = "tester";
const PASSWORD: &str = "secret";

/// What the test server has seen.
#[derive(Default)]
struct Seen {
    connections: AtomicUsize,
    open_channels: AtomicUsize,
    disconnected: Notify,
}

/// Starts a server that allows `max_sessions` channels per connection.
async fn start_server(name: &str, max_sessions: usize) -> (SftpConfig, Arc<Seen>) {
    let dir = std::env::temp_dir().join(format!("transferry-sessions-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let known_hosts: PathBuf = dir.join("known_hosts");

    let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    known_hosts::learn_known_hosts_path("127.0.0.1", port, host_key.public_key(), &known_hosts).unwrap();
    let mut config = server::Config::default();
    config.auth_rejection_time = Duration::ZERO;
    config.auth_rejection_time_initial = Some(Duration::ZERO);
    config.keys = vec![host_key];
    let config = Arc::new(config);

    let seen = Arc::new(Seen::default());
    let server_seen = seen.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            server_seen.connections.fetch_add(1, Ordering::SeqCst);
            let handler = SshSession {
                max_sessions,
                seen: server_seen.clone(),
                channels: HashMap::new(),
            };
            let session = server::run_stream(config.clone(), socket, handler).await.unwrap();
            let seen = server_seen.clone();
            tokio::spawn(async move {
                let _ = session.await;
                seen.disconnected.notify_one();
            });
        }
    });

    let config = SftpConfig {
        host: "127.0.0.1".into(),
        port,
        username: USER.into(),
        auth: SignIn::Password(PASSWORD.into()),
        known_hosts,
        trusted_fingerprint: None,
        replace_fingerprint: None,
        keepalive: None,
    };
    (config, seen)
}

#[tokio::test]
async fn sessions_share_one_connection_until_the_last_is_closed() {
    let (config, seen) = start_server("share", 10).await;
    let first = SftpBackend::connect(config).await.expect("connect");
    let second = first.open_session().await.expect("open a second session");
    let third = second
        .open_session()
        .await
        .expect("open a third session from the second");

    assert_eq!(
        seen.connections.load(Ordering::SeqCst),
        1,
        "all sessions share one connection"
    );
    assert_eq!(seen.open_channels.load(Ordering::SeqCst), 3);
    for backend in [&first as &dyn Backend, second.as_ref(), third.as_ref()] {
        assert_eq!(backend.home().await.expect("home").as_str(), "/home/tester");
    }

    first.close().await.expect("close the first session");
    second.close().await.expect("close the second session");
    assert_eq!(
        third.home().await.expect("the last session still works").as_str(),
        "/home/tester"
    );

    third.close().await.expect("close the last session");
    tokio::time::timeout(Duration::from_secs(5), seen.disconnected.notified())
        .await
        .expect("closing the last session ends the connection");
}

#[tokio::test]
async fn a_refused_session_is_unsupported_and_leaves_the_others_alone() {
    let (config, seen) = start_server("refused", 1).await;
    let first = SftpBackend::connect(config).await.expect("connect");

    match first.open_session().await {
        Err(Error::Unsupported(_)) => {}
        Err(other) => panic!("expected Unsupported, got {other}"),
        Ok(_) => panic!("the server allows only one session"),
    }
    assert_eq!(
        seen.connections.load(Ordering::SeqCst),
        1,
        "no second connection behind the caller's back"
    );
    assert_eq!(
        first.home().await.expect("the first session still works").as_str(),
        "/home/tester"
    );
}

struct SshSession {
    max_sessions: usize,
    seen: Arc<Seen>,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

impl server::Handler for SshSession {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == USER && password == PASSWORD {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.seen.open_channels.load(Ordering::SeqCst) >= self.max_sessions {
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        }
        self.seen.open_channels.fetch_add(1, Ordering::SeqCst);
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_close(&mut self, _channel: ChannelId, _session: &mut Session) -> Result<(), Self::Error> {
        self.seen.open_channels.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel_id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        match self.channels.remove(&channel_id) {
            Some(channel) if name == "sftp" => {
                session.channel_success(channel_id)?;
                russh_sftp::server::run(channel.into_stream(), Sftp).await;
            }
            _ => session.channel_failure(channel_id)?,
        }
        Ok(())
    }
}

/// Knows nothing but the home folder.
struct Sftp;

impl russh_sftp::server::Handler for Sftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _version: u32, _extensions: HashMap<String, String>) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn realpath(&mut self, id: u32, _path: SftpString) -> Result<Name, Self::Error> {
        Ok(Name {
            id,
            files: vec![File::dummy("/home/tester")],
        })
    }
}
