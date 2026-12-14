use std::pin::Pin;

use async_trait::async_trait;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::{Entry, Error, Metadata, RemotePath, Result};

pub type BoxReader = Pin<Box<dyn AsyncRead + Send>>;
pub type BoxWriter = Pin<Box<dyn AsyncWrite + Send>>;

/// A connected remote file system.
///
/// Implementations map protocol errors onto [`crate::Error`] so callers can
/// react to `NotFound` or `PermissionDenied` without knowing the protocol.
#[async_trait]
pub trait Backend: Send + Sync {
    /// What this backend can do. Callers adapt to it instead of matching on
    /// the protocol.
    fn capabilities(&self) -> Capabilities;

    /// The directory a session starts in, e.g. the user's home on SFTP.
    async fn home(&self) -> Result<RemotePath> {
        Ok(RemotePath::root())
    }

    /// Entries describe symlinks themselves, not their targets.
    async fn list(&self, path: &RemotePath) -> Result<Vec<Entry>>;

    /// Follows symlinks, like `stat(2)`.
    async fn stat(&self, path: &RemotePath) -> Result<Metadata>;

    /// Like [`Backend::stat`], but describes a symlink itself instead of its target.
    async fn symlink_metadata(&self, path: &RemotePath) -> Result<Metadata>;

    /// Opens a file for reading, starting at `offset` bytes.
    async fn open_read(&self, path: &RemotePath, offset: u64) -> Result<BoxReader>;

    /// Opens a file for writing. Data is only guaranteed to be persisted once
    /// the writer has been shut down.
    async fn open_write(&self, path: &RemotePath, mode: WriteMode) -> Result<BoxWriter>;

    /// Fails with [`crate::Error::AlreadyExists`] if anything exists at `path`.
    async fn create_dir(&self, path: &RemotePath) -> Result<()>;

    async fn remove_file(&self, path: &RemotePath) -> Result<()>;

    /// Removes an empty directory.
    async fn remove_dir(&self, path: &RemotePath) -> Result<()>;

    /// Renames or moves a file or directory. Never replaces an existing entry
    /// at `to`, but fails with [`crate::Error::AlreadyExists`] instead.
    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<()>;

    /// Removes a file, a symlink or a directory with everything inside it.
    /// Symlinks are removed, never followed, so a link to a directory does
    /// not take the directory's contents with it.
    async fn remove_all(&self, path: &RemotePath) -> Result<()> {
        self.remove_all_reporting(path, &mut |_| {}).await
    }

    /// Like [`Backend::remove_all`], but calls `removed` with each file, link
    /// and directory once it is gone. Dropping the future stops between two
    /// removals and leaves the rest in place.
    async fn remove_all_reporting(
        &self,
        path: &RemotePath,
        // Spelled out, because `async_trait` would otherwise tie the path to one fixed lifetime.
        removed: &mut (dyn for<'a> FnMut(&'a RemotePath) + Send),
    ) -> Result<()> {
        if path.is_root() {
            return Err(Error::InvalidPath {
                path: path.to_string(),
                reason: "the root directory cannot be removed",
            });
        }
        if !self.symlink_metadata(path).await?.is_dir() {
            self.remove_file(path).await?;
            removed(path);
            return Ok(());
        }

        // Depth-first with an explicit stack, because recursive async functions need boxing.
        // `true` marks a directory whose contents are already gone.
        let mut pending = vec![(path.clone(), false)];
        while let Some((directory, emptied)) = pending.pop() {
            if emptied {
                self.remove_dir(&directory).await?;
                removed(&directory);
                continue;
            }
            pending.push((directory.clone(), true));
            // Listings describe symlinks themselves, so links are removed like files.
            for entry in self.list(&directory).await? {
                if entry.metadata.is_dir() {
                    pending.push((entry.path, false));
                } else {
                    self.remove_file(&entry.path).await?;
                    removed(&entry.path);
                }
            }
        }
        Ok(())
    }

    /// Opens another session on this one's connection and login, such as another SFTP channel over the same SSH
    /// connection. Each session works on its own, so a second folder or the transfers can go on in parallel
    /// without signing in again. Each session is closed on its own; the connection ends with the last one.
    ///
    /// [`Error::Unsupported`] means that this backend, or the server, allows no further session on the connection.
    async fn open_session(&self) -> Result<Box<dyn Backend>> {
        Err(Error::Unsupported("another session on the same connection"))
    }

    /// Ends the session gracefully. Dropping a backend also closes it.
    async fn close(&self) -> Result<()> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    /// Create the file or replace its contents.
    Overwrite,
    /// Append to an existing file, used to resume interrupted uploads.
    Append,
    /// Create a new, empty file. Fails with [`crate::Error::AlreadyExists`]
    /// instead of touching anything that is already there.
    CreateNew,
}

/// Feature flags of a backend.
///
/// Object stores like S3 have no real directories, no permissions and no
/// atomic rename, so the UI and transfer engine must not assume them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Capabilities {
    pub real_directories: bool,
    pub permissions: bool,
    pub symlinks: bool,
    pub atomic_rename: bool,
    pub resume_download: bool,
    pub resume_upload: bool,
}
