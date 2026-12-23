use std::fmt;

use aws_sdk_s3::Client;
use aws_sdk_s3::config::{
    BehaviorVersion, Builder, Credentials, Region, RequestChecksumCalculation, ResponseChecksumValidation,
};
use transferry_core::{Backend, RemotePath, Result};

use crate::S3Backend;

#[derive(Clone)]
pub struct S3Config {
    /// The URL of an S3-compatible service, e.g. `https://fsn1.your-objectstorage.com`. `None` for Amazon S3.
    pub endpoint: Option<String>,
    /// Part of every signature. Services without regions usually accept `us-east-1` or `auto`.
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    /// Only for temporary credentials.
    pub session_token: Option<String>,
    /// The bucket to start in. Required for keys that may not list all buckets.
    pub bucket: Option<String>,
    /// Asks for `host/bucket` instead of `bucket.host`. Most self-hosted services need it.
    pub path_style: bool,
}

impl fmt::Debug for S3Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("access_key_id", &self.access_key_id)
            .field("bucket", &self.bucket)
            .field("path_style", &self.path_style)
            .finish_non_exhaustive()
    }
}

impl S3Config {
    pub(crate) fn builder(&self) -> Builder {
        let credentials = Credentials::new(
            &self.access_key_id,
            &self.secret_access_key,
            self.session_token.clone(),
            None,
            "transferry",
        );
        let builder = Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(self.region.clone()))
            .credentials_provider(credentials)
            .force_path_style(self.path_style)
            // Many compatible services reject the additional checksums that Amazon S3 introduced in 2025. Uploads are
            // still protected, because every signature covers a hash of the data.
            .request_checksum_calculation(RequestChecksumCalculation::WhenRequired)
            .response_checksum_validation(ResponseChecksumValidation::WhenRequired);
        match &self.endpoint {
            Some(endpoint) => builder.endpoint_url(endpoint),
            None => builder,
        }
    }
}

impl S3Backend {
    /// S3 has no connection to open, so this lists the start directory to find out whether the server can be reached
    /// and accepts the credentials.
    pub async fn connect(config: S3Config) -> Result<Self> {
        let backend = Self::new(Client::from_conf(config.builder().build()), config.bucket);
        let home = backend.home().await?;
        if home.is_root() {
            backend.list(&RemotePath::root()).await?;
        } else {
            backend.check_bucket(&home).await?;
        }
        Ok(backend)
    }
}
