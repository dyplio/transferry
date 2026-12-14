use std::collections::BTreeMap;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};

use async_trait::async_trait;
use tokio::io::AsyncWrite;
use transferry_core::{
    Backend, BoxReader, BoxWriter, Capabilities, Entry, EntryKind, Error, Metadata, RemotePath, Result, WriteMode,
};

/// A backend that keeps everything in memory.
///
/// Lets crates above the protocol layer test against the `Backend` trait
/// without a server. It passes the conformance suite, so it behaves like a
/// real backend where it matters.
#[derive(Clone)]
pub struct MemoryBackend {
    tree: Arc<Mutex<BTreeMap<RemotePath, Node>>>,
}

enum Node {
    Directory,
    File(Vec<u8>),
}

impl Default for MemoryBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryBackend {
    pub fn new() -> Self {
        let tree = BTreeMap::from([(RemotePath::root(), Node::Directory)]);
        Self {
            tree: Arc::new(Mutex::new(tree)),
        }
    }

    /// Creates or replaces a file, creating missing parent directories.
    pub fn put(&self, path: &str, data: impl Into<Vec<u8>>) {
        let path = RemotePath::parse(path).expect("valid path");
        let mut tree = self.lock();
        let mut ancestor = path.parent();
        while let Some(directory) = ancestor {
            ancestor = directory.parent();
            tree.entry(directory).or_insert(Node::Directory);
        }
        tree.insert(path, Node::File(data.into()));
    }

    /// The content of a file, or `None` if there is no file at `path`.
    pub fn get(&self, path: &str) -> Option<Vec<u8>> {
        match self.lock().get(&RemotePath::parse(path).ok()?) {
            Some(Node::File(data)) => Some(data.clone()),
            _ => None,
        }
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<RemotePath, Node>> {
        self.tree.lock().expect("memory backend lock poisoned")
    }
}

fn metadata(node: &Node) -> Metadata {
    let (kind, size) = match node {
        Node::Directory => (EntryKind::Directory, None),
        Node::File(data) => (EntryKind::File, Some(data.len() as u64)),
    };
    Metadata {
        kind,
        size,
        modified: None,
        permissions: None,
    }
}

fn require_directory(tree: &BTreeMap<RemotePath, Node>, path: &RemotePath) -> Result<()> {
    match tree.get(path) {
        Some(Node::Directory) => Ok(()),
        Some(Node::File(_)) => Err(Error::Protocol(format!("{path} is not a directory"))),
        None => Err(Error::NotFound(path.clone())),
    }
}

fn require_parent(tree: &BTreeMap<RemotePath, Node>, path: &RemotePath) -> Result<()> {
    match path.parent() {
        Some(parent) => require_directory(tree, &parent),
        None => Err(Error::AlreadyExists(path.clone())),
    }
}

#[async_trait]
impl Backend for MemoryBackend {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            real_directories: true,
            permissions: false,
            symlinks: false,
            atomic_rename: true,
            resume_download: true,
            resume_upload: true,
        }
    }

    async fn open_session(&self) -> Result<Box<dyn Backend>> {
        Ok(Box::new(self.clone()))
    }

    async fn list(&self, path: &RemotePath) -> Result<Vec<Entry>> {
        let tree = self.lock();
        require_directory(&tree, path)?;
        Ok(tree
            .iter()
            .filter(|(child, _)| child.parent().as_ref() == Some(path))
            .map(|(child, node)| Entry {
                name: child.file_name().unwrap_or_default().to_owned(),
                path: child.clone(),
                metadata: metadata(node),
            })
            .collect())
    }

    async fn stat(&self, path: &RemotePath) -> Result<Metadata> {
        self.lock()
            .get(path)
            .map(metadata)
            .ok_or_else(|| Error::NotFound(path.clone()))
    }

    async fn symlink_metadata(&self, path: &RemotePath) -> Result<Metadata> {
        self.stat(path).await
    }

    async fn open_read(&self, path: &RemotePath, offset: u64) -> Result<BoxReader> {
        match self.lock().get(path) {
            Some(Node::File(data)) => {
                let start = usize::try_from(offset).unwrap_or(usize::MAX).min(data.len());
                Ok(Box::pin(io::Cursor::new(data[start..].to_vec())))
            }
            Some(Node::Directory) => Err(Error::Protocol(format!("{path} is a directory"))),
            None => Err(Error::NotFound(path.clone())),
        }
    }

    async fn open_write(&self, path: &RemotePath, mode: WriteMode) -> Result<BoxWriter> {
        let mut tree = self.lock();
        require_parent(&tree, path)?;
        match tree.get_mut(path) {
            Some(_) if mode == WriteMode::CreateNew => return Err(Error::AlreadyExists(path.clone())),
            Some(Node::Directory) => return Err(Error::Protocol(format!("{path} is a directory"))),
            Some(Node::File(data)) if mode == WriteMode::Overwrite => data.clear(),
            Some(Node::File(_)) => {}
            None => {
                tree.insert(path.clone(), Node::File(Vec::new()));
            }
        }
        Ok(Box::pin(MemoryWriter {
            backend: self.clone(),
            path: path.clone(),
        }))
    }

    async fn create_dir(&self, path: &RemotePath) -> Result<()> {
        let mut tree = self.lock();
        require_parent(&tree, path)?;
        if tree.contains_key(path) {
            return Err(Error::AlreadyExists(path.clone()));
        }
        tree.insert(path.clone(), Node::Directory);
        Ok(())
    }

    async fn remove_file(&self, path: &RemotePath) -> Result<()> {
        let mut tree = self.lock();
        match tree.get(path) {
            Some(Node::File(_)) => {
                tree.remove(path);
                Ok(())
            }
            Some(Node::Directory) => Err(Error::Protocol(format!("{path} is a directory"))),
            None => Err(Error::NotFound(path.clone())),
        }
    }

    async fn remove_dir(&self, path: &RemotePath) -> Result<()> {
        let mut tree = self.lock();
        require_directory(&tree, path)?;
        if path.is_root() || tree.keys().any(|other| other.is_inside(path)) {
            return Err(Error::Protocol(format!("{path} is not empty")));
        }
        tree.remove(path);
        Ok(())
    }

    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<()> {
        let mut tree = self.lock();
        if !tree.contains_key(from) {
            return Err(Error::NotFound(from.clone()));
        }
        require_parent(&tree, to)?;
        if tree.contains_key(to) {
            return Err(Error::AlreadyExists(to.clone()));
        }
        if to.is_inside(from) {
            return Err(Error::Protocol(format!("cannot move {from} into itself")));
        }

        let moved: Vec<RemotePath> = tree
            .keys()
            .filter(|path| *path == from || path.is_inside(from))
            .cloned()
            .collect();
        for old in moved {
            let node = tree.remove(&old).expect("listed above");
            let new = RemotePath::parse(&format!("{to}{}", &old.as_str()[from.as_str().len()..]))?;
            tree.insert(new, node);
        }
        Ok(())
    }
}

/// Appends straight into the tree, so readers see data as soon as it is written.
struct MemoryWriter {
    backend: MemoryBackend,
    path: RemotePath,
}

impl AsyncWrite for MemoryWriter {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        match self.backend.lock().get_mut(&self.path) {
            Some(Node::File(data)) => {
                data.extend_from_slice(buf);
                Poll::Ready(Ok(buf.len()))
            }
            _ => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} was removed while writing", self.path),
            ))),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn passes_the_conformance_suite() {
        let backend = MemoryBackend::new();
        backend
            .create_dir(&RemotePath::parse("/scratch").unwrap())
            .await
            .unwrap();
        crate::run_conformance(&backend, &RemotePath::parse("/scratch").unwrap()).await;
    }

    #[tokio::test]
    async fn removing_a_tree_reports_every_entry_once_it_is_gone() {
        let backend = MemoryBackend::new();
        backend.put("/tree/a.txt", "a");
        backend.put("/tree/sub/b.txt", "b");
        backend.put("/single.txt", "c");

        let mut removed = Vec::new();
        let path = |path: &str| RemotePath::parse(path).unwrap();
        backend
            .remove_all_reporting(&path("/tree"), &mut |gone| removed.push(gone.to_string()))
            .await
            .unwrap();
        removed.sort();
        assert_eq!(removed, ["/tree", "/tree/a.txt", "/tree/sub", "/tree/sub/b.txt"]);

        removed.clear();
        backend
            .remove_all_reporting(&path("/single.txt"), &mut |gone| removed.push(gone.to_string()))
            .await
            .unwrap();
        assert_eq!(removed, ["/single.txt"]);
    }

    #[tokio::test]
    async fn renaming_a_directory_moves_its_contents() {
        let backend = MemoryBackend::new();
        backend.put("/a/b/file.txt", "data");

        let path = |path: &str| RemotePath::parse(path).unwrap();
        backend.rename(&path("/a"), &path("/c")).await.unwrap();

        assert_eq!(backend.get("/c/b/file.txt").as_deref(), Some(&b"data"[..]));
        assert!(matches!(backend.stat(&path("/a")).await, Err(Error::NotFound(_))));
        assert!(matches!(
            backend.rename(&path("/c"), &path("/c/b/inside")).await,
            Err(Error::Protocol(_))
        ));
    }
}
