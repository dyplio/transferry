use std::collections::BTreeSet;
use std::time::SystemTime;

use async_trait::async_trait;
use aws_sdk_s3::Client;
use aws_sdk_s3::primitives::DateTime;
use aws_sdk_s3::types::StorageClass;
use futures_util::future::{join, join_all, try_join_all};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::io::empty;
use transferry_core::{
    Backend, BoxReader, BoxWriter, Capabilities, Entry, EntryKind, Error, Metadata, RemotePath, Result, WriteMode,
};

use crate::error::{s3_error, status};
use crate::location::{Key, Location};
use crate::upload::{Target, Upload};

/// Requests in flight while deleting or copying many objects.
const CONCURRENT_REQUESTS: usize = 16;

/// The largest object S3 copies in one request.
const MAX_COPY_SIZE: u64 = 5 * 1024 * 1024 * 1024;

/// What `x-amz-copy-source` has to escape.
const COPY_SOURCE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

const DIRECTORY: Metadata = Metadata {
    kind: EntryKind::Directory,
    size: None,
    modified: None,
    permissions: None,
};

#[derive(Clone)]
pub struct S3Backend {
    client: Client,
    /// The bucket the session starts in, if the credentials are meant for one.
    bucket: Option<String>,
}

/// An object as copying needs to know it.
struct Object {
    key: String,
    size: u64,
    storage_class: Option<StorageClass>,
}

impl S3Backend {
    pub(crate) fn new(client: Client, bucket: Option<String>) -> Self {
        Self { client, bucket }
    }

    /// Lists instead of using `HeadBucket`, whose answer has no body to tell wrong credentials from a denied access.
    pub(crate) async fn check_bucket(&self, path: &RemotePath) -> Result<()> {
        let Location::Bucket(bucket) = Location::of(path) else {
            return Err(Error::InvalidPath {
                path: path.to_string(),
                reason: "expected the name of a bucket",
            });
        };
        self.any_key(path, &bucket, "").await.map(drop)
    }

    async fn list_buckets(&self) -> Result<Vec<Entry>> {
        let root = RemotePath::root();
        let error = match self.client.list_buckets().send().await {
            Ok(output) => {
                return output
                    .buckets()
                    .iter()
                    .filter_map(|bucket| Some((bucket.name()?, bucket.creation_date())))
                    .map(|(name, created)| directory(&root, name, created))
                    .collect();
            }
            Err(error) => s3_error(&root, error),
        };
        match (&self.bucket, error) {
            // Keys for a single bucket usually may not list the others.
            (Some(bucket), Error::PermissionDenied(_)) => Ok(vec![directory(&root, bucket, None)?]),
            (_, error) => Err(error),
        }
    }

    /// Everything directly inside the directory whose keys start with `prefix`.
    async fn list_directory(&self, path: &RemotePath, bucket: &str, prefix: &str) -> Result<Vec<Entry>> {
        let mut pages = self
            .client
            .list_objects_v2()
            .bucket(bucket)
            .prefix(prefix)
            .delimiter("/")
            .into_paginator()
            .send();
        let mut exists = prefix.is_empty();
        let mut entries = Vec::new();
        while let Some(page) = pages.next().await {
            let page = page.map_err(|error| s3_error(path, error))?;
            exists |= !page.contents().is_empty() || !page.common_prefixes().is_empty();
            for directory_prefix in page.common_prefixes().iter().filter_map(|common| common.prefix()) {
                let name = directory_prefix[prefix.len()..].trim_end_matches('/');
                // Keys like `a//b` or `a/../b` have no place in a tree of directories, so they are left out.
                entries.extend(directory(path, name, None));
            }
            for object in page.contents() {
                let name = &object.key().unwrap_or_default()[prefix.len()..];
                // The object without a name is the marker of the directory itself.
                let Ok(path) = path.join(name) else { continue };
                entries.push(Entry {
                    name: name.into(),
                    path,
                    metadata: file(object.size(), object.last_modified()),
                });
            }
        }
        if exists {
            Ok(entries)
        } else {
            Err(Error::NotFound(path.clone()))
        }
    }

    /// The first key that starts with `prefix`.
    async fn any_key(&self, path: &RemotePath, bucket: &str, prefix: &str) -> Result<Option<String>> {
        let output = self
            .client
            .list_objects_v2()
            .bucket(bucket)
            .prefix(prefix)
            .max_keys(1)
            .send()
            .await
            .map_err(|error| s3_error(path, error))?;
        Ok(output
            .contents()
            .first()
            .and_then(|object| object.key())
            .map(Into::into))
    }

    /// Every object whose key starts with `prefix`, however deep.
    async fn objects(&self, path: &RemotePath, bucket: &str, prefix: &str) -> Result<Vec<Object>> {
        let mut pages = self
            .client
            .list_objects_v2()
            .bucket(bucket)
            .prefix(prefix)
            .into_paginator()
            .send();
        let mut objects = Vec::new();
        while let Some(page) = pages.next().await {
            let page = page.map_err(|error| s3_error(path, error))?;
            objects.extend(page.contents().iter().filter_map(|object| {
                Some(Object {
                    key: object.key()?.into(),
                    size: size(object.size()).unwrap_or_default(),
                    storage_class: object.storage_class().map(|class| class.as_str().into()),
                })
            }));
        }
        Ok(objects)
    }

    /// The object at `path` itself, not a directory of the same name.
    async fn object(&self, path: &RemotePath, at: &Key) -> Result<(Object, Metadata)> {
        let output = self
            .client
            .head_object()
            .bucket(&at.bucket)
            .key(&at.key)
            .send()
            .await
            .map_err(|error| s3_error(path, error))?;
        let metadata = file(output.content_length(), output.last_modified());
        let object = Object {
            key: at.key.clone(),
            size: metadata.size.unwrap_or_default(),
            storage_class: output.storage_class().cloned(),
        };
        Ok((object, metadata))
    }

    async fn require_absent(&self, path: &RemotePath) -> Result<()> {
        match self.stat(path).await {
            Ok(_) => Err(Error::AlreadyExists(path.clone())),
            Err(Error::NotFound(_)) => Ok(()),
            Err(error) => Err(error),
        }
    }

    async fn delete(&self, path: &RemotePath, bucket: &str, key: &str) -> Result<()> {
        self.client
            .delete_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
            .map_err(|error| s3_error(path, error))?;
        Ok(())
    }

    async fn copy(&self, path: &RemotePath, from: &str, object: &Object, to: &str, key: &str) -> Result<()> {
        let source = format!("{from}/{}", object.key);
        self.client
            .copy_object()
            .copy_source(utf8_percent_encode(&source, COPY_SOURCE).to_string())
            .bucket(to)
            .key(key)
            // Would fall back to the standard class otherwise.
            .set_storage_class(object.storage_class.clone())
            .send()
            .await
            .map_err(|error| s3_error(path, error))?;
        Ok(())
    }

    async fn create_marker(&self, path: &RemotePath, at: &Key) -> Result<()> {
        let marker = Target {
            path: path.clone(),
            bucket: at.bucket.clone(),
            key: at.directory(),
            create_new: true,
        };
        marker.put(&self.client, Default::default()).await
    }

    /// A directory without a marker only exists as long as there is something inside. Taking out the last object must
    /// not make the directory around it disappear, so it gets a marker then.
    async fn keep_parent(&self, path: &RemotePath) {
        let Some(parent) = path.parent() else { return };
        let Location::Key(at) = Location::of(&parent) else {
            return;
        };
        // Best effort: what was asked for has already happened.
        if let Ok(None) = self.any_key(&parent, &at.bucket, &at.directory()).await {
            let _ = self.create_marker(&parent, &at).await;
        }
    }
}

#[async_trait]
impl Backend for S3Backend {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            real_directories: false,
            permissions: false,
            symlinks: false,
            atomic_rename: false,
            resume_download: true,
            resume_upload: false,
        }
    }

    async fn home(&self) -> Result<RemotePath> {
        match &self.bucket {
            Some(bucket) => RemotePath::root().join(bucket),
            None => Ok(RemotePath::root()),
        }
    }

    async fn list(&self, path: &RemotePath) -> Result<Vec<Entry>> {
        match Location::of(path) {
            Location::Root => self.list_buckets().await,
            Location::Bucket(bucket) => self.list_directory(path, &bucket, "").await,
            Location::Key(at) => self.list_directory(path, &at.bucket, &at.directory()).await,
        }
    }

    async fn stat(&self, path: &RemotePath) -> Result<Metadata> {
        let at = match Location::of(path) {
            Location::Root => return Ok(DIRECTORY),
            Location::Bucket(bucket) => {
                self.any_key(path, &bucket, "").await?;
                return Ok(DIRECTORY);
            }
            Location::Key(at) => at,
        };
        // Both at once, because a missing object may still be a directory.
        let prefix = at.directory();
        match join(self.object(path, &at), self.any_key(path, &at.bucket, &prefix)).await {
            (Ok((_, metadata)), _) => Ok(metadata),
            (Err(Error::NotFound(_)), Ok(Some(_))) => Ok(DIRECTORY),
            (Err(Error::NotFound(_)), Err(error)) => Err(error),
            (Err(error), _) => Err(error),
        }
    }

    async fn symlink_metadata(&self, path: &RemotePath) -> Result<Metadata> {
        self.stat(path).await
    }

    async fn open_read(&self, path: &RemotePath, offset: u64) -> Result<BoxReader> {
        let at = Key::of(path, "reading a bucket as a file")?;
        let request = self.client.get_object().bucket(at.bucket).key(at.key);
        let request = if offset > 0 {
            request.range(format!("bytes={offset}-"))
        } else {
            request
        };
        match request.send().await {
            Ok(output) => Ok(Box::pin(output.body.into_async_read())),
            // Nothing is left to read from the end of the file on.
            Err(error) if offset > 0 && status(&error) == Some(416) => Ok(Box::pin(empty())),
            Err(error) => Err(s3_error(path, error)),
        }
    }

    async fn open_write(&self, path: &RemotePath, mode: WriteMode) -> Result<BoxWriter> {
        let at = Key::of(path, "creating files outside of a bucket")?;
        match mode {
            WriteMode::Overwrite => {}
            WriteMode::CreateNew => self.require_absent(path).await?,
            WriteMode::Append => return Err(Error::Unsupported("appending to an object")),
        }
        let target = Target {
            path: path.clone(),
            bucket: at.bucket,
            key: at.key,
            create_new: mode == WriteMode::CreateNew,
        };
        Ok(Box::pin(Upload::start(self.client.clone(), target)))
    }

    async fn create_dir(&self, path: &RemotePath) -> Result<()> {
        let at = Key::of(path, "creating buckets")?;
        self.require_absent(path).await?;
        self.create_marker(path, &at).await
    }

    async fn remove_file(&self, path: &RemotePath) -> Result<()> {
        let at = Key::of(path, "deleting buckets")?;
        // S3 reports success for objects that never existed.
        self.object(path, &at).await?;
        self.delete(path, &at.bucket, &at.key).await?;
        self.keep_parent(path).await;
        Ok(())
    }

    async fn remove_dir(&self, path: &RemotePath) -> Result<()> {
        let at = Key::of(path, "deleting buckets")?;
        let marker = at.directory();
        let output = self
            .client
            .list_objects_v2()
            .bucket(&at.bucket)
            .prefix(&marker)
            .max_keys(2)
            .send()
            .await
            .map_err(|error| s3_error(path, error))?;
        if output.contents().is_empty() {
            return Err(Error::NotFound(path.clone()));
        }
        if output.contents().iter().any(|object| object.key() != Some(&marker)) {
            return Err(Error::Protocol(format!("{path} is not empty")));
        }
        self.delete(path, &at.bucket, &marker).await?;
        self.keep_parent(path).await;
        Ok(())
    }

    /// Copies every object to its new key and deletes the old ones once all copies are there.
    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<()> {
        let source = Key::of(from, "renaming buckets")?;
        let target = Key::of(to, "moving something out of a bucket")?;
        if to.is_inside(from) {
            return Err(Error::Protocol(format!("cannot move {from} into itself")));
        }
        self.require_absent(to).await?;

        let objects = match self.object(from, &source).await {
            Ok((object, _)) => vec![object],
            Err(Error::NotFound(_)) => self.objects(from, &source.bucket, &source.directory()).await?,
            Err(error) => return Err(error),
        };
        if objects.is_empty() {
            return Err(Error::NotFound(from.clone()));
        }
        if objects.iter().any(|object| object.size > MAX_COPY_SIZE) {
            return Err(Error::Unsupported("renaming or moving objects larger than 5 GiB"));
        }

        let new_key = |object: &Object| format!("{}{}", target.key, &object.key[source.key.len()..]);
        let mut copied = Vec::new();
        for batch in objects.chunks(CONCURRENT_REQUESTS) {
            let copies = batch.iter().map(async |object| {
                let key = new_key(object);
                self.copy(from, &source.bucket, object, &target.bucket, &key).await?;
                Ok(key)
            });
            let mut failure = None;
            for copy in join_all(copies).await {
                match copy {
                    Ok(key) => copied.push(key),
                    Err(error) => failure = Some(error),
                }
            }
            if let Some(error) = failure {
                // Best effort: the originals are untouched, and half a copy would block the next attempt.
                for batch in copied.chunks(CONCURRENT_REQUESTS) {
                    join_all(batch.iter().map(|key| self.delete(to, &target.bucket, key))).await;
                }
                return Err(error);
            }
        }
        for batch in objects.chunks(CONCURRENT_REQUESTS) {
            try_join_all(
                batch
                    .iter()
                    .map(|object| self.delete(from, &source.bucket, &object.key)),
            )
            .await?;
        }
        self.keep_parent(from).await;
        Ok(())
    }

    /// Deletes by prefix, which needs no walk through the directories. It also takes the objects that a listing leaves
    /// out because their keys make no valid path.
    async fn remove_all_reporting(
        &self,
        path: &RemotePath,
        removed: &mut (dyn for<'a> FnMut(&'a RemotePath) + Send),
    ) -> Result<()> {
        let at = Key::of(path, "deleting buckets")?;
        match self.object(path, &at).await {
            Ok(_) => {
                self.delete(path, &at.bucket, &at.key).await?;
                removed(path);
                self.keep_parent(path).await;
                return Ok(());
            }
            Err(Error::NotFound(_)) => {}
            Err(error) => return Err(error),
        }

        let objects = self.objects(path, &at.bucket, &at.directory()).await?;
        if objects.is_empty() {
            return Err(Error::NotFound(path.clone()));
        }
        // Directories are gone with their last object, so they are reported at the end.
        let mut directories = BTreeSet::from([path.clone()]);
        for batch in objects.chunks(CONCURRENT_REQUESTS) {
            try_join_all(batch.iter().map(|object| self.delete(path, &at.bucket, &object.key))).await?;
            for object in batch {
                let object_path = RemotePath::parse(&format!("/{}/{}", at.bucket, object.key))?;
                let mut directory = object_path.parent();
                while let Some(inside) = directory.filter(|directory| directory.is_inside(path)) {
                    directory = inside.parent();
                    directories.insert(inside);
                }
                if !object.key.ends_with('/') {
                    removed(&object_path);
                } else if object_path.is_inside(path) {
                    directories.insert(object_path);
                }
            }
        }
        for directory in directories.iter().rev() {
            removed(directory);
        }
        self.keep_parent(path).await;
        Ok(())
    }

    /// Requests are independent of each other, so sessions only share the client with its pool of connections.
    async fn open_session(&self) -> Result<Box<dyn Backend>> {
        Ok(Box::new(self.clone()))
    }
}

fn directory(parent: &RemotePath, name: &str, created: Option<&DateTime>) -> Result<Entry> {
    Ok(Entry {
        name: name.into(),
        path: parent.join(name)?,
        metadata: Metadata {
            modified: time(created),
            ..DIRECTORY
        },
    })
}

fn file(length: Option<i64>, modified: Option<&DateTime>) -> Metadata {
    Metadata {
        kind: EntryKind::File,
        size: size(length),
        modified: time(modified),
        permissions: None,
    }
}

fn size(length: Option<i64>) -> Option<u64> {
    length.and_then(|length| u64::try_from(length).ok())
}

fn time(time: Option<&DateTime>) -> Option<SystemTime> {
    time.and_then(|time| SystemTime::try_from(*time).ok())
}

/// How services answer that no test server imitates.
#[cfg(test)]
mod tests {
    use aws_sdk_s3::primitives::SdkBody;
    use aws_smithy_http_client::test_util::infallible_client_fn;
    use http::{Method, Request, Response};
    use tokio::io::AsyncWriteExt;

    use super::*;
    use crate::S3Config;

    fn backend(answer: impl Fn(Request<SdkBody>) -> Response<String> + Send + Sync + 'static) -> S3Backend {
        let config = S3Config {
            endpoint: Some("http://s3.test".into()),
            region: "us-east-1".into(),
            access_key_id: "key".into(),
            secret_access_key: "secret".into(),
            session_token: None,
            bucket: Some("photos".into()),
            path_style: true,
        };
        let config = config.builder().http_client(infallible_client_fn(answer)).build();
        S3Backend::new(Client::from_conf(config), Some("photos".into()))
    }

    fn answer(status: u16, body: &str) -> Response<String> {
        Response::builder().status(status).body(body.into()).unwrap()
    }

    fn error(status: u16, code: &str) -> Response<String> {
        answer(
            status,
            &format!("<Error><Code>{code}</Code><Message>{code}</Message></Error>"),
        )
    }

    fn path(path: &str) -> RemotePath {
        RemotePath::parse(path).unwrap()
    }

    #[tokio::test]
    async fn uploads_where_conditional_writes_are_unknown() {
        let backend = backend(|request| match *request.method() {
            Method::HEAD => answer(404, ""),
            Method::PUT if request.headers().contains_key("if-none-match") => error(501, "NotImplemented"),
            Method::PUT => answer(200, ""),
            _ => answer(200, "<ListBucketResult></ListBucketResult>"),
        });
        let mut writer = backend
            .open_write(&path("/photos/a.jpg"), WriteMode::CreateNew)
            .await
            .unwrap();
        writer.write_all(b"data").await.unwrap();
        writer.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn shows_the_configured_bucket_when_listing_all_is_denied() {
        let backend = backend(|_| error(403, "AccessDenied"));
        let entries = backend.list(&RemotePath::root()).await.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, path("/photos"));
        assert!(matches!(
            backend.list(&path("/photos")).await,
            Err(Error::PermissionDenied(_))
        ));
    }

    #[tokio::test]
    async fn says_which_region_a_bucket_is_in() {
        let backend = backend(|_| {
            let mut response = error(301, "PermanentRedirect");
            let region = "eu-central-1".parse().unwrap();
            response.headers_mut().insert("x-amz-bucket-region", region);
            response
        });
        let error = backend.list(&path("/photos")).await.unwrap_err();
        assert!(error.to_string().contains("eu-central-1"), "{error}");
    }

    #[tokio::test]
    async fn leaves_out_keys_that_make_no_path() {
        let backend = backend(|_| {
            answer(
                200,
                "<ListBucketResult>
                    <Contents><Key>a.txt</Key><Size>1</Size></Contents>
                    <CommonPrefixes><Prefix>/</Prefix></CommonPrefixes>
                    <CommonPrefixes><Prefix>../</Prefix></CommonPrefixes>
                    <CommonPrefixes><Prefix>b/</Prefix></CommonPrefixes>
                </ListBucketResult>",
            )
        });
        let entries = backend.list(&path("/photos")).await.unwrap();
        let mut names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["a.txt", "b"]);
    }

    #[tokio::test]
    async fn a_failed_copy_keeps_the_originals_and_removes_the_copies() {
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = requests.clone();
        let backend = backend(move |request| {
            let url = request.uri().path_and_query().unwrap().to_string();
            match *request.method() {
                Method::HEAD => answer(404, ""),
                Method::PUT if url.contains("2.jpg") => error(403, "AccessDenied"),
                Method::PUT => answer(200, "<CopyObjectResult></CopyObjectResult>"),
                Method::DELETE => {
                    log.lock().unwrap().push(request.uri().path().to_owned());
                    answer(204, "")
                }
                _ if url.contains("prefix=new") => answer(200, "<ListBucketResult></ListBucketResult>"),
                _ => answer(
                    200,
                    "<ListBucketResult>
                        <Contents><Key>old/1.jpg</Key><Size>1</Size></Contents>
                        <Contents><Key>old/2.jpg</Key><Size>1</Size></Contents>
                    </ListBucketResult>",
                ),
            }
        });
        let result = backend.rename(&path("/photos/old"), &path("/photos/new")).await;
        assert!(matches!(result, Err(Error::PermissionDenied(_))), "{result:?}");
        assert_eq!(*requests.lock().unwrap(), ["/photos/new/1.jpg"]);
    }
}
