//! Signs in through an SSH agent and through a `~/.ssh/config` alias, end to
//! end through the `transferry` binary. The SSH server and the agent run in
//! this process, so neither Docker nor OpenSSH is needed.
#![cfg(unix)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Duration;

use futures::stream;
use russh::keys::agent::client::AgentClient;
use russh::keys::ssh_key::private::{EcdsaKeypair, RsaKeypair};
use russh::keys::ssh_key::{EcdsaCurve, LineEnding};
use russh::keys::{Algorithm, PrivateKey, PublicKey, known_hosts};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{File, FileAttributes, Handle, Name, SftpHandle, SftpString, Status, StatusCode, Version};
use tokio::net::{TcpListener, UnixListener};

const USER: &str = "tester";

/// A home folder, an SSH server that accepts only `allowed`, and an agent holding `agent_keys`.
struct Fixture {
    home: PathBuf,
    port: u16,
    agent_socket: PathBuf,
}

impl Fixture {
    async fn start(name: &str, allowed: PublicKey, agent_keys: &[PrivateKey]) -> Self {
        let home = std::env::temp_dir().join(format!("transferry-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".ssh")).unwrap();

        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        known_hosts::learn_known_hosts_path("127.0.0.1", port, host_key.public_key(), home.join(".ssh/known_hosts"))
            .unwrap();
        let mut config = server::Config::default();
        config.auth_rejection_time = Duration::ZERO;
        config.auth_rejection_time_initial = Some(Duration::ZERO);
        config.keys = vec![host_key];
        let config = Arc::new(config);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let handler = SshSession {
                    allowed: allowed.clone(),
                    channels: HashMap::new(),
                };
                let session = server::run_stream(config.clone(), socket, handler).await.unwrap();
                tokio::spawn(session);
            }
        });

        // Unix socket paths are short on macOS, so the agent does not live in the home folder.
        let agent_socket = std::env::temp_dir().join(format!("tr-agent-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&agent_socket);
        let agent_listener = UnixListener::bind(&agent_socket).unwrap();
        let connections = stream::unfold(agent_listener, |listener| async move {
            let accepted = listener.accept().await.map(|(socket, _)| socket);
            Some((accepted, listener))
        });
        tokio::spawn(russh::keys::agent::server::serve(Box::pin(connections), ()));
        let mut agent = AgentClient::connect_uds(&agent_socket).await.unwrap();
        for key in agent_keys {
            agent.add_identity(key, &[]).await.unwrap();
        }

        Self {
            home,
            port,
            agent_socket,
        }
    }

    /// `transferry` with this fixture's home folder and agent.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_transferry"));
        command
            .args(args)
            .env("HOME", &self.home)
            .env("SSH_AUTH_SOCK", &self.agent_socket)
            .env_remove("TRANSFERRY_PASSWORD");
        command
    }

    async fn run(&self, args: &[&str]) -> Output {
        output(self.command(args)).await
    }

    fn url(&self) -> String {
        format!("sftp://{USER}@127.0.0.1:{}/", self.port)
    }
}

async fn output(mut command: Command) -> Output {
    tokio::task::spawn_blocking(move || command.output())
        .await
        .unwrap()
        .unwrap()
}

fn ed25519(seed: u8) -> PrivateKey {
    PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[seed; 32]))
}

fn assert_listed(output: &Output) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "transferry failed: {stderr}");
    assert!(stdout.contains("hello.txt"), "unexpected listing: {stdout}");
}

fn assert_failed_with(output: &Output, message: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "transferry should have failed");
    assert!(stderr.contains(message), "expected {message:?} in: {stderr}");
}

#[tokio::test]
async fn the_agent_signs_in_with_ed25519_rsa_and_ecdsa_keys() {
    let mut rng = rand::rng();
    let keys = [
        ("ed25519", ed25519(1)),
        ("rsa", PrivateKey::from(RsaKeypair::random(&mut rng, 2048).unwrap())),
        (
            "ecdsa",
            PrivateKey::from(EcdsaKeypair::random(&mut rng, EcdsaCurve::NistP256).unwrap()),
        ),
    ];
    for (name, key) in keys {
        // A key the server does not accept comes first, so the agent's keys are tried in turn.
        let fixture = Fixture::start(name, key.public_key().clone(), &[ed25519(9), key.clone()]).await;
        assert_listed(&fixture.run(&["--agent", "ls", &fixture.url()]).await);
    }
}

#[tokio::test]
async fn the_agent_reports_rejected_and_missing_keys() {
    let fixture = Fixture::start("rejected", ed25519(1).public_key().clone(), &[ed25519(2)]).await;
    assert_failed_with(&fixture.run(&["--agent", "ls", &fixture.url()]).await, "rejected");

    let fixture = Fixture::start("empty", ed25519(1).public_key().clone(), &[]).await;
    assert_failed_with(&fixture.run(&["--agent", "ls", &fixture.url()]).await, "ssh-add");
}

#[tokio::test]
async fn an_ssh_config_alias_supplies_host_port_user_and_key() {
    let key = ed25519(3);
    let fixture = Fixture::start("alias", key.public_key().clone(), &[]).await;
    write(
        &fixture.home.join(".ssh/id_test"),
        &key.to_openssh(LineEnding::LF).unwrap(),
    );
    write(
        &fixture.home.join(".ssh/config"),
        &format!(
            "Host testbox\n  HostName 127.0.0.1\n  Port {}\n  User {USER}\n  IdentityFile ~/.ssh/id_test\n",
            fixture.port
        ),
    );

    assert_listed(&fixture.run(&["ls", "sftp://testbox/"]).await);
}

#[tokio::test]
async fn identity_agent_in_the_config_wins_over_ssh_auth_sock() {
    let key = ed25519(4);
    let fixture = Fixture::start("identity-agent", key.public_key().clone(), &[key]).await;
    write(
        &fixture.home.join(".ssh/config"),
        &format!("Host *\n  IdentityAgent {}\n", fixture.agent_socket.display()),
    );

    // Like an app started from the Finder: SSH_AUTH_SOCK names another agent.
    let mut command = fixture.command(&["--agent", "ls", &fixture.url()]);
    command.env("SSH_AUTH_SOCK", "/nonexistent/system-agent.sock");
    assert_listed(&output(command).await);
}

fn write(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
}

struct SshSession {
    allowed: PublicKey,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

impl server::Handler for SshSession {
    type Error = russh::Error;

    async fn auth_publickey(&mut self, user: &str, key: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        if user == USER && key.public_key.key_data() == self.allowed.key_data() {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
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
                russh_sftp::server::run(channel.into_stream(), Sftp::default()).await;
            }
            _ => session.channel_failure(channel_id)?,
        }
        Ok(())
    }
}

/// A server whose only folder `/` holds `hello.txt`.
#[derive(Default)]
struct Sftp {
    listed: bool,
}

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
            files: vec![File::dummy("/")],
        })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
        self.listed = false;
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn readdir(&mut self, id: u32, _handle: SftpHandle) -> Result<Name, Self::Error> {
        if std::mem::replace(&mut self.listed, true) {
            return Err(StatusCode::Eof);
        }
        Ok(Name {
            id,
            files: vec![File::new("hello.txt", FileAttributes::dummy())],
        })
    }

    async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, Self::Error> {
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: "Ok".into(),
            language_tag: "en-US".into(),
        })
    }
}
