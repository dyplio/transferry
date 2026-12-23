<p align="center">
  <img src="apps/desktop/src-tauri/icons/128x128@2x.png" width="128" alt="Transferry logo">
</p>

<h1 align="center">Transferry</h1>

<p align="center">
  A fast, open-source file transfer client for macOS and Windows, written in Rust.
</p>

> [!WARNING]
> 🚧 Transferry is in early development and not usable yet. Watch the repository to follow along.

## Why

Transferry aims to be a file transfer client that is:

- **Fast**: a Rust core that keeps up with large transfers and huge directories.
- **Native-feeling**: follows the conventions of macOS and Windows instead of its own.
- **Free and open source**: Apache-2.0 licensed, no ads, no telemetry.
- **Extensible**: new protocols plug in through a single Rust trait.

## Features

| | Status |
|---|---|
| SFTP (password and private key, `known_hosts` verification) | 🚧 in progress |
| Transfer queue with pause, resume and drag & drop | 🚧 in progress |
| Folder transfers | 📋 planned |
| Saved connections with passwords in the system keychain | 🚧 in progress |
| FTP / FTPS | 📋 planned |
| S3 and S3-compatible storage | 📋 planned |
| Edit remote files in your local editor | 🚧 in progress |
| Read-only access for AI agents (MCP server) | 🚧 in progress |
| Finder integration (File Provider) | 💭 idea |

## Architecture

```
apps/
  desktop/              Tauri 2 app: Rust backend + React/TypeScript UI
  cli/                  `transferry` command line client
crates/
  transferry-core/      Backend trait, paths, entries, errors, capabilities
  transferry-sftp/      SFTP backend (pure Rust: russh + russh-sftp)
  transferry-testkit/   Conformance suite every backend must pass, in-memory backend for tests
  transferry-transfer/  Transfer queue: concurrency, progress, cancel, resume
  transferry-agent-log/ Log of what AI agents did, written by the CLI and shown in the app
docker/                 Test servers for the conformance suites
docs/                   Architecture decisions and contributor guides
```

Every protocol implements the `Backend` trait from `transferry-core`. The apps only talk to that trait, so adding a
protocol never touches the UI. See [docs/writing-a-backend.md](docs/writing-a-backend.md).

## Development

Requirements: [Rust](https://rustup.rs) (stable), [Node.js](https://nodejs.org) 22+, the
[Tauri prerequisites](https://tauri.app/start/prerequisites/) for your OS, and Docker for integration tests.

```bash
# Desktop app with hot reload
cd apps/desktop
npm install
npm run tauri dev

# Command line client (`get -c` / `put -c` resume an interrupted transfer)
cargo run -p transferry-cli -- ls sftp://user@example.com/var/www

# Unit tests
cargo test --workspace

# SFTP conformance suite against a local test server
docker compose -f docker/compose.yml up -d
TRANSFERRY_TEST_SFTP=1 cargo test -p transferry-sftp
```

## Access for AI agents

`transferry mcp` is an [MCP](https://modelcontextprotocol.io) server that lets an AI agent list folders and read text
files in the folders you name, and nothing else. For example, with Claude Code:

```bash
transferry ls sftp://me@example.com/var/www   # once, to check and trust the host key
claude mcp add my-server -- transferry --agent mcp sftp://me@example.com/var/www
```

It signs in with your SSH agent (`--agent`), a key without a passphrase (`--identity`) or what `~/.ssh/config` names
for the host. Everything the agent asks for shows up in the desktop app's activity log.

Share only folders whose contents the agent may see, as configuration files often hold passwords. The limits do not
apply to an agent that can also run commands on your computer. See
[ADR 0008](docs/adr/0008-read-only-mcp-server-for-agents.md) for the details.

## Contributing

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) and our
[Code of Conduct](CODE_OF_CONDUCT.md). Security issues go through [SECURITY.md](SECURITY.md), not public issues.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
