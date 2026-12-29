//! Talks to `transferry mcp` the way an agent's app does: JSON-RPC lines on its standard input and output. The
//! SSH server and the agent with the key run in this process.
#![cfg(unix)]

mod common;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use common::{Fixture, USER, ed25519};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// A server that shares `/site` out of what [`Fixture`] serves.
async fn fixture(name: &str) -> Fixture {
    let key = ed25519(1);
    let fixture = Fixture::start(name, key.public_key().clone(), &[key]).await;
    let site = fixture.remote.join("site");
    std::fs::create_dir_all(site.join("css")).unwrap();
    std::fs::write(site.join("index.html"), "<h1>Grüße</h1>").unwrap();
    std::fs::write(site.join("css/main.css"), "body {}").unwrap();
    std::fs::write(site.join("logo.png"), b"\x89PNG\0\0").unwrap();
    std::fs::create_dir(fixture.remote.join("private")).unwrap();
    std::fs::write(fixture.remote.join("private/key"), "secret").unwrap();
    fixture
}

fn server_name(fixture: &Fixture) -> String {
    format!("{USER}@127.0.0.1:{}", fixture.port)
}

fn log_path(fixture: &Fixture) -> PathBuf {
    let config = if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else {
        ".config"
    };
    fixture
        .home
        .join(config)
        .join("app.transferry.desktop/agent-activity.jsonl")
}

fn log(fixture: &Fixture) -> Vec<Value> {
    std::fs::read_to_string(log_path(fixture))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

struct Agent {
    process: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    server: String,
    next_id: u64,
}

impl Agent {
    async fn start(fixture: &Fixture, folders: &[&str]) -> Self {
        let urls: Vec<String> = folders
            .iter()
            .map(|folder| format!("sftp://{}{folder}", server_name(fixture)))
            .collect();
        let mut args = vec!["--agent", "mcp"];
        args.extend(urls.iter().map(String::as_str));
        let mut process = Command::from(fixture.command(&args))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut agent = Self {
            input: process.stdin.take().unwrap(),
            output: BufReader::new(process.stdout.take().unwrap()).lines(),
            process,
            server: server_name(fixture),
            next_id: 0,
        };
        let hello = agent
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "1" },
                }),
            )
            .await;
        assert_eq!(hello["serverInfo"]["name"], "transferry");
        agent
            .send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        agent
    }

    async fn send(&mut self, message: Value) {
        self.input.write_all(format!("{message}\n").as_bytes()).await.unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await;
        let answer = tokio::time::timeout(Duration::from_secs(20), self.output.next_line())
            .await
            .expect("an answer in time")
            .unwrap()
            .expect("the server to stay");
        let answer: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(answer["id"], id, "{answer}");
        answer["result"].clone()
    }

    async fn call(&mut self, tool: &str, path: &str) -> Value {
        let arguments = json!({ "server": self.server, "path": path });
        self.request("tools/call", json!({ "name": tool, "arguments": arguments }))
            .await
    }

    async fn assert_fails(&mut self, tool: &str, path: &str, message: &str) {
        let result = self.call(tool, path).await;
        assert_eq!(result["isError"], true, "{tool} {path}: {result}");
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(message), "expected {message:?} in: {text}");
        assert!(!result.to_string().contains("secret"));
    }
}

#[tokio::test]
async fn an_agent_can_only_look_at_the_shared_folder() {
    let fixture = fixture("mcp-read").await;
    let mut agent = Agent::start(&fixture, &["/site"]).await;

    let tools = agent.request("tools/list", json!({})).await;
    let mut names: Vec<&str> = Vec::new();
    for tool in tools["tools"].as_array().unwrap() {
        assert_eq!(tool["annotations"]["readOnlyHint"], true, "{tool}");
        names.push(tool["name"].as_str().unwrap());
    }
    names.sort_unstable();
    assert_eq!(names, ["file_info", "list_folder", "list_shared_folders", "read_file"]);

    let shared = agent
        .request("tools/call", json!({ "name": "list_shared_folders", "arguments": {} }))
        .await;
    assert_eq!(
        shared["structuredContent"],
        json!({ "servers": [{ "server": agent.server, "folders": ["/site"] }] })
    );

    let listing = agent.call("list_folder", "/site").await["structuredContent"].clone();
    let names: Vec<&str> = listing["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["css", "index.html", "logo.png"]);
    assert_eq!(listing["entries"][0]["kind"], "directory");
    assert_eq!(listing["next_offset"], Value::Null);

    let page = agent.call("read_file", "/site/index.html").await;
    assert_eq!(page["content"][1]["text"], "<h1>Grüße</h1>");
    let info = agent.call("file_info", "/site/css/main.css").await;
    assert_eq!(info["structuredContent"]["size"], 7);

    agent.assert_fails("read_file", "/site/logo.png", "binary").await;
    agent.assert_fails("read_file", "/site/missing", "does not exist").await;
    agent.assert_fails("read_file", "/private/key", "not shared").await;
    agent
        .assert_fails("read_file", "/site/../private/key", "not shared")
        .await;
    agent.assert_fails("list_folder", "/", "not shared").await;
}

#[tokio::test]
async fn links_do_not_lead_out_of_the_shared_folder() {
    let fixture = fixture("mcp-links").await;
    symlink("../private", fixture.remote.join("site/folder")).unwrap();
    symlink("../private/key", fixture.remote.join("site/file")).unwrap();
    symlink("site", fixture.remote.join("current")).unwrap();

    let mut agent = Agent::start(&fixture, &["/site"]).await;
    let listing = agent.call("list_folder", "/site").await;
    assert!(listing.to_string().contains("symlink"));
    for (tool, path) in [
        ("read_file", "/site/file"),
        ("read_file", "/site/folder/key"),
        ("list_folder", "/site/folder"),
        ("file_info", "/site/folder/key"),
    ] {
        agent.assert_fails(tool, path, "symbolic link").await;
    }

    // The user may pick a link as the shared folder, like the `current` release of a site.
    let mut agent = Agent::start(&fixture, &["/current"]).await;
    let page = agent.call("read_file", "/current/css/main.css").await;
    assert_eq!(page["content"][1]["text"], "body {}");
    agent
        .assert_fails("read_file", "/current/folder/key", "symbolic link")
        .await;
}

#[tokio::test]
async fn every_request_is_logged_without_contents() {
    let fixture = fixture("mcp-log").await;
    let mut agent = Agent::start(&fixture, &["/site"]).await;
    agent.call("list_folder", "/site").await;
    agent.call("read_file", "/site/css/main.css").await;
    agent.call("read_file", "/private/key").await;
    agent.call("file_info", "/site/missing").await;

    let entries = log(&fixture);
    let summary: Vec<[&str; 3]> = entries
        .iter()
        .map(|entry| ["request", "path", "outcome"].map(|key| entry[key].as_str().unwrap()))
        .collect();
    assert_eq!(
        summary,
        [
            ["list", "/site", "done"],
            ["read", "/site/css/main.css", "done"],
            ["read", "/private/key", "refused"],
            ["inspect", "/site/missing", "failed"],
        ]
    );
    assert_eq!(entries[1]["bytes"], 7);
    assert!(entries.iter().all(|entry| entry["server"] == agent.server.as_str()));
    let text = std::fs::read_to_string(log_path(&fixture)).unwrap();
    assert!(!text.contains("body {}"));
    let mode = std::fs::metadata(log_path(&fixture)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test]
async fn nothing_is_answered_when_it_cannot_be_logged() {
    let fixture = fixture("mcp-no-log").await;
    let mut agent = Agent::start(&fixture, &["/site"]).await;
    std::fs::remove_file(log_path(&fixture)).unwrap();
    std::fs::create_dir(log_path(&fixture)).unwrap();
    let result = agent.call("read_file", "/site/index.html").await;
    assert_eq!(result["isError"], true);
    assert!(!result.to_string().contains("<h1>"));
}

#[tokio::test]
async fn an_unknown_host_is_not_trusted() {
    let fixture = fixture("mcp-unknown-host").await;
    let known_hosts = fixture.home.join(".ssh/known_hosts");
    std::fs::write(&known_hosts, "").unwrap();
    let mut agent = Agent::start(&fixture, &["/site"]).await;
    agent.assert_fails("list_folder", "/site", "unknown host key").await;
    assert_eq!(std::fs::read_to_string(known_hosts).unwrap(), "");
}

#[tokio::test]
async fn a_lost_connection_is_opened_again() {
    let fixture = fixture("mcp-reconnect").await;
    let mut agent = Agent::start(&fixture, &["/site"]).await;
    agent.call("list_folder", "/site").await;
    agent.call("list_folder", "/site").await;
    assert_eq!(fixture.disconnect_all().await, 1);

    let page = agent.call("read_file", "/site/index.html").await;
    assert_eq!(page["isError"], false, "{page}");
    assert_eq!(fixture.disconnect_all().await, 1);
}

#[tokio::test]
async fn it_ends_with_its_input_and_never_waits_for_a_prompt() {
    let fixture = fixture("mcp-end").await;
    let agent = Agent::start(&fixture, &["/site"]).await;
    let Agent { mut process, input, .. } = agent;
    drop(input);
    let status = tokio::time::timeout(Duration::from_secs(10), process.wait())
        .await
        .expect("to end with its input")
        .unwrap();
    assert!(status.success());

    // Without --agent only a password would do, which nobody can type here.
    let url = format!("sftp://{}/site", server_name(&fixture));
    let mut process = Command::from(fixture.command(&["mcp", &url]))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut agent = Agent {
        input: process.stdin.take().unwrap(),
        output: BufReader::new(process.stdout.take().unwrap()).lines(),
        process,
        server: server_name(&fixture),
        next_id: 0,
    };
    agent
        .request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" },
            }),
        )
        .await;
    agent.assert_fails("list_folder", "/site", "needs a password").await;
}
