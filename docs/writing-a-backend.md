# Writing a backend

A backend connects Transferry to one protocol. The apps never know which protocol they talk to; they only use the
`Backend` trait from `transferry-core`.

## 1. Create the crate

```
crates/transferry-<protocol>/
  Cargo.toml
  src/lib.rs
  tests/conformance.rs
```

Add it to `members` and `[workspace.dependencies]` in the root `Cargo.toml`, and use the workspace fields
(`version.workspace = true`, `license.workspace = true`, ...).

## 2. Implement `Backend`

```rust
#[async_trait]
impl Backend for MyBackend {
    fn capabilities(&self) -> Capabilities { /* ... */ }
    async fn list(&self, path: &RemotePath) -> Result<Vec<Entry>> { /* ... */ }
    async fn stat(&self, path: &RemotePath) -> Result<Metadata> { /* ... */ }
    async fn symlink_metadata(&self, path: &RemotePath) -> Result<Metadata> { /* ... */ }
    async fn open_read(&self, path: &RemotePath, offset: u64) -> Result<BoxReader> { /* ... */ }
    async fn open_write(&self, path: &RemotePath, mode: WriteMode) -> Result<BoxWriter> { /* ... */ }
    async fn create_dir(&self, path: &RemotePath) -> Result<()> { /* ... */ }
    async fn remove_file(&self, path: &RemotePath) -> Result<()> { /* ... */ }
    async fn remove_dir(&self, path: &RemotePath) -> Result<()> { /* ... */ }
    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<()> { /* ... */ }
}
```

Guidelines:

- **Capabilities must be honest.** If the protocol cannot append, set `resume_upload: false` instead of emulating it
  badly. The conformance suite skips checks for missing capabilities.
- **Map errors precisely.** A missing file must become `Error::NotFound(path)`, a denied operation
  `Error::PermissionDenied(path)`. The apps rely on these to show the right message.
- **Never replace by accident.** `create_dir`, `rename` and `open_write` with `WriteMode::CreateNew` fail with
  `Error::AlreadyExists(path)` when something is in the way, even where the protocol would silently overwrite.
- **Don't follow symlinks when deleting.** `list` and `symlink_metadata` describe a link itself, so the default
  `remove_all` deletes a link to a directory without touching what it points to.
- **Writers persist on shutdown.** Data only has to be durable after `AsyncWriteExt::shutdown` returns, which lets
  object stores upload on close.
- **Security first.** Verify server identities (host keys, TLS certificates) and surface unknown ones as errors the
  user can confirm. Never log credentials.

See `crates/transferry-sftp` for a complete example.

## 3. Add a test server

Add a service to `docker/compose.yml` (e.g. `vsftpd` for FTP) and a job to
`.github/workflows/ci.yml` that runs your conformance test against it.

## 4. Pass the conformance suite

```rust
#[tokio::test]
async fn passes_the_conformance_suite() {
    let Some(backend) = connect_from_env().await else { return };
    let scratch = RemotePath::parse("/upload").unwrap();
    transferry_testkit::run_conformance(&backend, &scratch).await;
}
```

Skip the test when the server's environment variable is not set, so `cargo test` keeps working offline.

When the suite passes locally and in CI, open a pull request. 🎉
