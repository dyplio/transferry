//! Signs in through an SSH agent and through a `~/.ssh/config` alias, end to
//! end through the `transferry` binary. The SSH server and the agent run in
//! this process, so neither Docker nor OpenSSH is needed.
#![cfg(unix)]

mod common;

use std::process::Output;

use common::{Fixture, USER, ed25519, output, write};
use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::{EcdsaKeypair, RsaKeypair};
use russh::keys::ssh_key::{EcdsaCurve, LineEnding};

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
