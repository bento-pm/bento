//! Files on a disk or in an S3 bucket, behind one port.

use std::path::Path as DiskPath;

use async_trait::async_trait;
use bento_domain::ports::{BlobStore, Result, StoreError};
use bytes::Bytes;
use object_store::aws::AmazonS3Builder;
use object_store::local::LocalFileSystem;
use object_store::path::Path;
use object_store::{Error, ObjectStore, ObjectStoreExt};

pub struct S3 {
    pub bucket: String,
    pub region: String,
    /// `None` is AWS itself.
    pub endpoint: Option<String>,
    pub access_key_id: String,
    pub secret_access_key: String,
}

// shortcut: a blob is held in memory whole, stream it once uploads may pass ~50 MiB
pub struct Blobs(Box<dyn ObjectStore>);

impl Blobs {
    /// Creates the folder when it is missing.
    pub fn on_disk(root: &DiskPath) -> Result<Self> {
        std::fs::create_dir_all(root).map_err(StoreError::backend)?;
        let store = LocalFileSystem::new_with_prefix(root).map_err(StoreError::backend)?;
        Ok(Self(Box::new(store.with_automatic_cleanup(true).with_fsync(true))))
    }

    pub fn on_s3(s3: S3) -> Result<Self> {
        let mut builder = AmazonS3Builder::new()
            .with_bucket_name(s3.bucket)
            .with_region(s3.region)
            .with_access_key_id(s3.access_key_id)
            .with_secret_access_key(s3.secret_access_key);
        if let Some(endpoint) = s3.endpoint {
            builder = builder.with_allow_http(endpoint.starts_with("http://")).with_endpoint(endpoint);
        }
        Ok(Self(Box::new(builder.build().map_err(StoreError::backend)?)))
    }
}

fn error(e: Error) -> StoreError {
    match e {
        Error::NotFound { .. } => StoreError::NotFound,
        e => StoreError::backend(e),
    }
}

#[async_trait]
impl BlobStore for Blobs {
    async fn put(&self, key: &str, data: Bytes) -> Result<()> {
        self.0.put(&Path::from(key), data.into()).await.map_err(error)?;
        Ok(())
    }

    async fn get(&self, key: &str) -> Result<Bytes> {
        self.0.get(&Path::from(key)).await.map_err(error)?.bytes().await.map_err(error)
    }

    async fn delete(&self, key: &str) -> Result<()> {
        match self.0.delete(&Path::from(key)).await.map_err(error) {
            Err(StoreError::NotFound) => Ok(()),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn check(blobs: Blobs) {
        let key = "workspaces/a/logo.png";
        blobs.put(key, Bytes::from_static(b"old")).await.unwrap();
        blobs.put(key, Bytes::from_static(b"hello")).await.unwrap();
        assert_eq!(blobs.get(key).await.unwrap(), "hello");
        assert!(matches!(blobs.get("workspaces/b/logo.png").await, Err(StoreError::NotFound)));
        blobs.delete(key).await.unwrap();
        blobs.delete(key).await.unwrap();
        assert!(matches!(blobs.get(key).await, Err(StoreError::NotFound)));
    }

    #[tokio::test]
    async fn a_key_stays_inside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = Blobs::on_disk(&dir.path().join("in")).unwrap();
        blobs.put("../out", Bytes::from_static(b"x")).await.unwrap();
        assert!(!dir.path().join("out").exists());
    }

    #[tokio::test]
    async fn disk() {
        let dir = tempfile::tempdir().unwrap();
        check(Blobs::on_disk(&dir.path().join("new")).unwrap()).await;
    }

    /// `task test:s3` starts a server and runs this.
    #[tokio::test]
    #[ignore = "needs an S3 server"]
    async fn s3() {
        let var = |name| std::env::var(name).unwrap();
        check(
            Blobs::on_s3(S3 {
                bucket: var("TEST_S3_BUCKET"),
                region: "us-east-1".into(),
                endpoint: Some(var("TEST_S3_ENDPOINT")),
                access_key_id: var("TEST_S3_KEY"),
                secret_access_key: var("TEST_S3_SECRET"),
            })
            .unwrap(),
        )
        .await;
    }
}
