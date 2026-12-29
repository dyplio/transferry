//! What an agent may see: the folders the user shared, and only for reading.

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;

use tokio::io::AsyncReadExt;
use tokio::sync::Mutex;
use transferry_core::{Backend, Entry, EntryKind, Error, Metadata, RemotePath};

type Connecting = Pin<Box<dyn Future<Output = anyhow::Result<Arc<dyn Backend>>> + Send>>;
pub type Connector = Box<dyn Fn() -> Connecting + Send + Sync>;

/// A server with the folders shared on it. This is all the agent's tools get to work with, so whatever is
/// missing here, such as writing, is out of their reach.
pub struct SharedServer {
    name: String,
    folders: Vec<RemotePath>,
    connector: Connector,
    /// Opened by the first request, and again after the connection was lost.
    session: Mutex<Option<Arc<dyn Backend>>>,
}

#[derive(Debug)]
pub enum AccessError {
    /// The agent asked for something that is not shared.
    Refused(String),
    Failed(String),
}

impl fmt::Display for AccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Refused(message) | Self::Failed(message)) = self;
        f.write_str(message)
    }
}

impl From<Error> for AccessError {
    fn from(error: Error) -> Self {
        Self::Failed(error.to_string())
    }
}

/// Part of a file.
#[derive(Debug)]
pub struct Chunk {
    pub data: Vec<u8>,
    /// Size of the whole file, if the server tells.
    pub size: Option<u64>,
}

impl SharedServer {
    pub fn new(name: String, connector: Connector) -> Self {
        Self {
            name,
            folders: Vec::new(),
            connector,
            session: Mutex::new(None),
        }
    }

    pub fn share(&mut self, folder: RemotePath) {
        if !self.folders.contains(&folder) {
            self.folders.push(folder);
        }
    }

    pub fn set_connector(&mut self, connector: Connector) {
        self.connector = connector;
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn folders(&self) -> &[RemotePath] {
        &self.folders
    }

    pub async fn list(&self, path: &str) -> Result<Vec<Entry>, AccessError> {
        let (backend, path, metadata) = self.open(path).await?;
        if !metadata.is_dir() {
            return Err(AccessError::Failed(format!("{path} is not a directory")));
        }
        let mut entries = backend.list(&path).await?;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    pub async fn metadata(&self, path: &str) -> Result<Metadata, AccessError> {
        let (_, _, metadata) = self.open(path).await?;
        Ok(metadata)
    }

    pub async fn read(&self, path: &str, offset: u64, length: u64) -> Result<Chunk, AccessError> {
        let (backend, path, metadata) = self.open(path).await?;
        // Also keeps an agent from waiting on a pipe or reading a device without end.
        if !metadata.is_file() {
            return Err(AccessError::Failed(format!("{path} is not a file")));
        }
        let mut data = Vec::new();
        backend
            .open_read(&path, offset)
            .await?
            .take(length)
            .read_to_end(&mut data)
            .await
            .map_err(Error::from)?;
        Ok(Chunk {
            data,
            size: metadata.size,
        })
    }

    pub async fn close(&self) {
        if let Some(backend) = self.session.lock().await.take() {
            // The process ends anyway.
            let _ = backend.close().await;
        }
    }

    /// Checks that the agent may see `path`, and that something is there.
    async fn open(&self, path: &str) -> Result<(Arc<dyn Backend>, RemotePath, Metadata), AccessError> {
        let path = parse(path)?;
        // The innermost one: a link inside a shared folder may be shared itself.
        let folder = self
            .folders
            .iter()
            .filter(|folder| path == **folder || path.is_inside(folder))
            .max_by_key(|folder| folder.as_str().len())
            .ok_or_else(|| {
                let folders: Vec<&str> = self.folders.iter().map(RemotePath::as_str).collect();
                AccessError::Refused(format!("{path} is not shared; shared are: {}", folders.join(", ")))
            })?;

        let (backend, reused) = self.connect().await?;
        match look_up(&*backend, folder, &path).await {
            // The connection may have gone since the last request, for example while the computer slept.
            Err(LookUpError::Backend(Error::Connection(_) | Error::Protocol(_) | Error::Io(_))) if reused => {
                self.forget(&backend).await;
                let (backend, _) = self.connect().await?;
                let metadata = look_up(&*backend, folder, &path).await?;
                Ok((backend, path, metadata))
            }
            result => Ok((backend, path, result?)),
        }
    }

    /// The session, and whether it was open already.
    async fn connect(&self) -> Result<(Arc<dyn Backend>, bool), AccessError> {
        let mut session = self.session.lock().await;
        if let Some(backend) = &*session {
            return Ok((backend.clone(), true));
        }
        let backend = (self.connector)()
            .await
            .map_err(|error| AccessError::Failed(format!("{error:#}")))?;
        *session = Some(backend.clone());
        Ok((backend, false))
    }

    /// Another request may have replaced the lost session already.
    async fn forget(&self, lost: &Arc<dyn Backend>) {
        let mut session = self.session.lock().await;
        if session.as_ref().is_some_and(|current| Arc::ptr_eq(current, lost)) {
            *session = None;
        }
    }
}

/// Refuses names that a server may read differently than [`RemotePath`] does. Windows servers take `\` for a
/// separator and drop dots and spaces at the end of a name, so `..\..\secret` or `.. ` could leave the folder.
fn parse(path: &str) -> Result<RemotePath, AccessError> {
    let path = RemotePath::parse(path).map_err(|error| AccessError::Refused(error.to_string()))?;
    let ambiguous = |name: &str| name.contains('\\') || name.trim_end_matches(['.', ' ']).is_empty();
    if path
        .as_str()
        .split('/')
        .skip(1)
        .any(|name| !name.is_empty() && ambiguous(name))
    {
        return Err(AccessError::Refused(format!(
            "{path} has a name that some servers would take for another folder"
        )));
    }
    Ok(path)
}

enum LookUpError {
    Link(RemotePath),
    Backend(Error),
}

impl From<Error> for LookUpError {
    fn from(error: Error) -> Self {
        Self::Backend(error)
    }
}

impl From<LookUpError> for AccessError {
    fn from(error: LookUpError) -> Self {
        match error {
            LookUpError::Link(link) => Self::Refused(format!(
                "{link} is a symbolic link, which may lead out of the shared folder; the user can share its target"
            )),
            LookUpError::Backend(error) => error.into(),
        }
    }
}

/// Describes `path` without following any link on the way down from `folder`, as one could lead anywhere on the
/// server. The folder itself may be a link: the user picked it.
async fn look_up(backend: &dyn Backend, folder: &RemotePath, path: &RemotePath) -> Result<Metadata, LookUpError> {
    if path == folder || !backend.capabilities().symlinks {
        return Ok(backend.stat(path).await?);
    }
    let mut steps = vec![path.clone()];
    while let Some(parent) = steps
        .last()
        .and_then(RemotePath::parent)
        .filter(|parent| parent != folder)
    {
        steps.push(parent);
    }
    let mut metadata = None;
    for step in steps.into_iter().rev() {
        let found = backend.symlink_metadata(&step).await?;
        if found.kind == EntryKind::Symlink {
            return Err(LookUpError::Link(step));
        }
        metadata = Some(found);
    }
    Ok(metadata.expect("`steps` starts with the path itself"))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use transferry_testkit::MemoryBackend;

    use super::*;

    fn path(path: &str) -> RemotePath {
        RemotePath::parse(path).unwrap()
    }

    fn shared(folders: &[&str]) -> SharedServer {
        let backend = MemoryBackend::new();
        backend.put("/srv/site/index.html", "hello");
        backend.put("/srv/site/css/main.css", "body {}");
        backend.put("/srv/site-private/key", "secret");
        backend.put("/etc/passwd", "root");
        let mut server = SharedServer::new(
            "web".into(),
            Box::new(move || {
                let backend: Arc<dyn Backend> = Arc::new(backend.clone());
                Box::pin(async move { Ok(backend) })
            }),
        );
        for folder in folders {
            server.share(path(folder));
        }
        server
    }

    #[tokio::test]
    async fn lists_and_reads_inside_a_shared_folder() {
        let server = shared(&["/srv/site"]);
        let names: Vec<String> = server
            .list("/srv/site/")
            .await
            .unwrap()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, ["css", "index.html"]);

        let chunk = server.read("/srv/site/index.html", 1, 3).await.unwrap();
        assert_eq!((chunk.data.as_slice(), chunk.size), (b"ell".as_slice(), Some(5)));
        assert!(server.metadata("/srv/site/css").await.unwrap().is_dir());
    }

    #[tokio::test]
    async fn refuses_everything_else() {
        let server = shared(&["/srv/site"]);
        for path in [
            "/",
            "/srv",
            "/etc/passwd",
            "/srv/site-private/key",
            "/srv/site/../site-private/key",
            "/srv/site/css/../../../etc/passwd",
            "srv/site/index.html",
            "",
            r"/srv/site/..\site-private\key",
            "/srv/site/.. /site-private/key",
            "/srv/site/... /key",
        ] {
            let refused = server.read(path, 0, 10).await;
            assert!(matches!(refused, Err(AccessError::Refused(_))), "{path:?}: {refused:?}");
            assert!(
                matches!(server.list(path).await, Err(AccessError::Refused(_))),
                "{path:?}"
            );
            assert!(
                matches!(server.metadata(path).await, Err(AccessError::Refused(_))),
                "{path:?}"
            );
        }
    }

    #[tokio::test]
    async fn tells_missing_files_and_wrong_kinds_from_refusals() {
        let server = shared(&["/srv/site"]);
        for (path, message) in [
            ("/srv/site/missing", "does not exist"),
            ("/srv/site/css", "is not a file"),
        ] {
            match server.read(path, 0, 10).await {
                Err(AccessError::Failed(error)) => assert!(error.contains(message), "{error}"),
                other => panic!("{path}: {other:?}"),
            }
        }
        assert!(matches!(
            server.list("/srv/site/index.html").await,
            Err(AccessError::Failed(_))
        ));
    }

    #[tokio::test]
    async fn connects_with_the_first_allowed_request_and_only_once() {
        let connected = Arc::new(AtomicUsize::new(0));
        let count = connected.clone();
        let backend = MemoryBackend::new();
        backend.put("/srv/a", "a");
        let mut server = SharedServer::new(
            "web".into(),
            Box::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
                let backend: Arc<dyn Backend> = Arc::new(backend.clone());
                Box::pin(async move { Ok(backend) })
            }),
        );
        server.share(path("/srv"));

        server.list("/etc").await.unwrap_err();
        assert_eq!(connected.load(Ordering::SeqCst), 0);
        server.list("/srv").await.unwrap();
        server.list("/srv").await.unwrap();
        assert_eq!(connected.load(Ordering::SeqCst), 1);
    }
}
