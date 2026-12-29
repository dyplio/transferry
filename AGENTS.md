# Transferry

Open-source file transfer client (SFTP first; FTP/FTPS, S3 and more later) for macOS and Windows. Rust workspace with a
Tauri 2 desktop app (React + TypeScript + Tailwind) and a CLI.

## Layout

- `crates/transferry-core/` — `Backend` trait, `RemotePath`, `Entry`/`Metadata`, `Error`, `Capabilities`. No protocol
  code here.
- `crates/transferry-<protocol>/` — one crate per protocol implementing `Backend`.
- `crates/transferry-testkit/` — conformance suite every backend runs against a real server, plus `MemoryBackend` for
  testing code above the protocol layer without a server.
- `crates/transferry-transfer/` — transfer queue per connection (concurrency, progress events, cancel, resume). Only
  talks to `Backend`.
- `apps/cli/` — `transferry` binary.
- `apps/desktop/` — Tauri app. Rust commands in `src-tauri/src/`, React UI in `src/`, UI tests in `tests/`: Playwright
  runs the UI in Chromium against `tests/backend.ts`, which stands in for the Rust side.
- `docker/compose.yml` — test servers. `docs/adr/` — architecture decision records.

## Commands

- Rust: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`
- Conformance: `docker compose -f docker/compose.yml up -d`, then `TRANSFERRY_TEST_SFTP=1 cargo test -p transferry-sftp`
- Frontend (in `apps/desktop`): `npm run check`, `npm run types:check`, `npm run build`
- UI tests (in `apps/desktop`): `npm run test:ui`, once before that `npx playwright install chromium`. Without that
  download, point `TRANSFERRY_TEST_CHROMIUM` at an installed Chromium. Screenshots land in `test-results/screens/`.
- Desktop app: `cd apps/desktop && npm run tauri dev`

## Rules

- Apps and the transfer logic only use the `Backend` trait. Never branch on the protocol; use `Capabilities`.
- Remote paths are `RemotePath`, never `std::path::Path` (Windows separators would leak into remote paths).
- Map protocol errors onto `transferry_core::Error` variants; `NotFound` and `PermissionDenied` must be precise.
- Never accept unknown or changed host keys without explicit user confirmation. Never log secrets or file contents.
- A new backend is done when it passes `transferry_testkit::run_conformance` against a server in `docker/compose.yml`.
- A new or changed command in `src/lib/api.ts` also goes into `tests/backend.ts`, and new UI gets a UI test.
- Idiomatic, direct Rust: no `unsafe`, no speculative abstraction layers, comments only for a non-obvious *why*.
- Commits follow Conventional Commits.
- Architectural decisions get an ADR in `docs/adr/`.
