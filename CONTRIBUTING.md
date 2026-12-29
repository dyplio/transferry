# Contributing to Transferry

Thanks for your interest in Transferry! This guide explains how to get a change merged.

## Before you start

- **Bugs:** open an issue with the bug report template. Include your OS, Transferry version and the protocol.
- **Features:** open an issue or discussion first, especially for larger changes or new protocols, so we can agree on
  the approach before you invest time.
- **Security issues:** never in public issues. See [SECURITY.md](SECURITY.md).
- Issues labeled `good first issue` are a good entry point.

## Development setup

See the [README](README.md#development). In short:

```bash
cargo test --workspace
cd apps/desktop && npm install && npm run tauri dev
```

## Making a change

1. Fork the repository and create a branch from `main`.
2. Keep pull requests focused: one bug fix or feature per PR.
3. Add tests. Backend changes must keep the conformance suite (`transferry-testkit`) green.
4. Run the checks CI runs:

   ```bash
   cargo fmt --all
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   cd apps/desktop && npm run check && npm run types:check
   npx playwright install chromium # once
   npm run test:ui
   ```

5. Open a pull request and fill in the template.

## Commit messages

We use [Conventional Commits](https://www.conventionalcommits.org) so changelogs can be generated automatically:

```
feat(sftp): resume interrupted uploads
fix(desktop): keep the selection after refreshing a directory
docs: explain how to run the FTP conformance suite
```

Common types: `feat`, `fix`, `docs`, `refactor`, `test`, `chore`, `ci`. The scope is the crate or app you changed.

## Code guidelines

- **Rust:** idiomatic, `cargo fmt` formatted, no `unsafe`. Prefer clear names and small functions over layers of
  abstraction. Comment the *why*, not the *what*.
- **Errors:** map protocol errors onto `transferry_core::Error` so the apps can handle them without knowing the
  protocol.
- **Security:** never log passwords, keys or file contents. Never accept an unknown or changed host key without the
  user's explicit confirmation.
- **Frontend:** TypeScript strict mode, formatted and linted with Biome.
- **Decisions:** architectural changes get a short record in [docs/adr](docs/adr).

## Adding a new protocol

Read [docs/writing-a-backend.md](docs/writing-a-backend.md). In short: create a `transferry-<protocol>` crate,
implement `Backend`, add a test server to `docker/compose.yml` and pass the conformance suite.

## License

Transferry is licensed under the [Apache License 2.0](LICENSE). As stated in section 5 of the license, any
contribution you submit for inclusion is licensed under the same terms. There is no separate contributor license
agreement. Please only submit code you have the right to contribute.
