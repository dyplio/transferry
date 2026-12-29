use transferry_core::{Error, RemotePath, Result};

/// What a remote path stands for: `/` lists the buckets, `/bucket/key` is an object or a directory of objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Location {
    Root,
    Bucket(String),
    Key(Key),
}

/// A place inside a bucket. `key` never starts or ends with a slash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Key {
    pub bucket: String,
    pub key: String,
}

impl Location {
    pub fn of(path: &RemotePath) -> Self {
        match path.as_str()[1..].split_once('/') {
            Some((bucket, key)) => Self::Key(Key {
                bucket: bucket.into(),
                key: key.into(),
            }),
            None if path.is_root() => Self::Root,
            None => Self::Bucket(path.as_str()[1..].into()),
        }
    }
}

impl Key {
    /// `unsupported` names the operation that only works inside a bucket.
    pub fn of(path: &RemotePath, unsupported: &'static str) -> Result<Self> {
        match Location::of(path) {
            Location::Key(key) => Ok(key),
            Location::Root | Location::Bucket(_) => Err(Error::Unsupported(unsupported)),
        }
    }

    /// What the keys of everything inside this directory start with, and the key of its marker object.
    pub fn directory(&self) -> String {
        format!("{}/", self.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn location(path: &str) -> Location {
        Location::of(&RemotePath::parse(path).unwrap())
    }

    #[test]
    fn splits_paths_into_bucket_and_key() {
        assert_eq!(location("/"), Location::Root);
        assert_eq!(location("/photos"), Location::Bucket("photos".into()));
        let key = Key {
            bucket: "photos".into(),
            key: "2026/a b.jpg".into(),
        };
        assert_eq!(key.directory(), "2026/a b.jpg/");
        assert_eq!(location("/photos/2026/a b.jpg"), Location::Key(key));
    }
}
