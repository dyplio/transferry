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

# UI tests of the desktop app in Chromium, without a server
npx playwright install chromium
npm run test:ui

# Command line client (`get -c` / `put -c` resume an interrupted transfer)
cargo run -p transferry-cli -- ls sftp://user@example.com/var/www

# Unit tests
cargo test --workspace

# SFTP conformance suite against a local test server
docker compose -f docker/compose.yml up -d
TRANSFERRY_TEST_SFTP=1 cargo test -p transferry-sftp
```

## Contributing

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) and our
[Code of Conduct](CODE_OF_CONDUCT.md). Security issues go through [SECURITY.md](SECURITY.md), not public issues.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
