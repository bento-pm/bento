//! Files on a disk or in an S3 bucket, behind one port.

use std::path::Path as DiskPath;
use std::time::Duration;

use async_trait::async_trait;
use bento_domain::ports::{BlobStore, ByteStream, Result, StoreError};
use bytes::Bytes;
use futures_util::{StreamExt, TryStreamExt};
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::local::LocalFileSystem;
use object_store::path::Path;
use object_store::signer::{Method, SignedUrlOptions, Signer};
use object_store::{Error, ObjectStore, ObjectStoreExt, WriteMultipart};

pub struct S3 {
    pub bucket: String,
    pub region: String,
    /// `None` is AWS itself.
    pub endpoint: Option<String>,
    pub access_key_id: String,
    pub secret_access_key: String,
    /// Downloads go straight from the bucket, by a signed link. The bucket must be reachable from
    /// where people are, not only from the server.
    pub direct_downloads: bool,
}

/// How long a signed download link works: enough to start it, not to pass it around.
pub const DOWNLOAD_LINK: Duration = Duration::from_secs(5 * 60);

pub struct Blobs {
    store: Box<dyn ObjectStore>,
    /// The bucket, when it signs download links.
    signer: Option<AmazonS3>,
}

impl Blobs {
    /// Creates the folder when it is missing.
    pub fn on_disk(root: &DiskPath) -> Result<Self> {
        std::fs::create_dir_all(root).map_err(StoreError::backend)?;
        let store = LocalFileSystem::new_with_prefix(root).map_err(StoreError::backend)?;
        Ok(Self { store: Box::new(store.with_automatic_cleanup(true).with_fsync(true)), signer: None })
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
        let bucket = builder.build().map_err(StoreError::backend)?;
        Ok(Self { signer: s3.direct_downloads.then(|| bucket.clone()), store: Box::new(bucket) })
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
        self.store.put(&Path::from(key), data.into()).await.map_err(error)?;
        Ok(())
    }

    async fn get(&self, key: &str) -> Result<Bytes> {
        self.store.get(&Path::from(key)).await.map_err(error)?.bytes().await.map_err(error)
    }

    async fn put_stream(&self, key: &str, mut data: ByteStream) -> Result<()> {
        let mut upload = WriteMultipart::new(self.store.put_multipart(&Path::from(key)).await.map_err(error)?);
        while let Some(piece) = data.next().await {
            let written = match piece {
                Ok(piece) => upload.wait_for_capacity(4).await.map_err(error).map(|()| upload.put(piece)),
                Err(e) => Err(e),
            };
            if let Err(e) = written {
                drop(upload.abort().await);
                return Err(e);
            }
        }
        upload.finish().await.map_err(error)?;
        Ok(())
    }

    async fn get_stream(&self, key: &str) -> Result<ByteStream> {
        Ok(self.store.get(&Path::from(key)).await.map_err(error)?.into_stream().map_err(error).boxed())
    }

    async fn delete(&self, key: &str) -> Result<()> {
        match self.store.delete(&Path::from(key)).await.map_err(error) {
            Err(StoreError::NotFound) => Ok(()),
            other => other,
        }
    }

    async fn download_url(&self, key: &str, disposition: &str) -> Result<Option<String>> {
        let Some(bucket) = &self.signer else { return Ok(None) };
        // Signed with the link: the bucket answers with these headers, and nobody can change them.
        let headers = SignedUrlOptions::new().with_query([
            ("response-content-disposition", disposition),
            ("response-content-type", "application/octet-stream"),
            ("response-cache-control", "private, no-store"),
        ]);
        let url =
            bucket.signed_url_opts(Method::GET, &Path::from(key), DOWNLOAD_LINK, &headers).await.map_err(error)?;
        Ok(Some(url.to_string()))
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

        let pieces: Vec<Result<Bytes>> = vec![Ok(Bytes::from_static(b"big ")), Ok(Bytes::from_static(b"file"))];
        blobs.put_stream(key, futures_util::stream::iter(pieces).boxed()).await.unwrap();
        let read: Vec<Bytes> = blobs.get_stream(key).await.unwrap().try_collect().await.unwrap();
        assert_eq!(read.concat(), b"big file");
        let broken = vec![Ok(Bytes::from_static(b"half")), Err(StoreError::Conflict(String::new()))];
        let other = "workspaces/a/attachments/x";
        assert!(blobs.put_stream(other, futures_util::stream::iter(broken).boxed()).await.is_err());
        assert!(matches!(blobs.get(other).await, Err(StoreError::NotFound)), "nothing is left of a broken upload");
        blobs.delete(key).await.unwrap();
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

    #[tokio::test]
    async fn a_bucket_signs_a_download_only_when_asked() {
        let bucket = |direct_downloads| {
            Blobs::on_s3(S3 {
                bucket: "bento".into(),
                region: "us-east-1".into(),
                endpoint: Some("http://localhost:9000".into()),
                access_key_id: "key".into(),
                secret_access_key: "secret".into(),
                direct_downloads,
            })
            .unwrap()
        };
        let key = "workspaces/a/attachments/b";
        let disposition = "attachment; filename*=UTF-8''plan.csv";
        assert_eq!(bucket(false).download_url(key, disposition).await.unwrap(), None);
        let url = bucket(true).download_url(key, disposition).await.unwrap().unwrap();
        assert!(url.starts_with("http://localhost:9000/bento/workspaces/a/attachments/b?"), "{url}");
        for part in [
            "response-content-disposition=attachment%3B%20filename%2A%3DUTF-8%27%27plan.csv",
            "response-content-type=application%2Foctet-stream",
            "X-Amz-Expires=300",
            "X-Amz-Signature=",
        ] {
            assert!(url.contains(part), "{part} in {url}");
        }
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Blobs::on_disk(dir.path()).unwrap().download_url(key, disposition).await.unwrap(), None);
    }

    /// `task test:s3` starts a server and runs this.
    #[tokio::test]
    #[ignore = "needs an S3 server"]
    async fn s3() {
        let var = |name| std::env::var(name).unwrap();
        let bucket = |direct_downloads| {
            Blobs::on_s3(S3 {
                bucket: var("TEST_S3_BUCKET"),
                region: "us-east-1".into(),
                endpoint: Some(var("TEST_S3_ENDPOINT")),
                access_key_id: var("TEST_S3_KEY"),
                secret_access_key: var("TEST_S3_SECRET"),
                direct_downloads,
            })
            .unwrap()
        };
        check(bucket(false)).await;

        let blobs = bucket(true);
        let key = "workspaces/a/attachments/signed";
        blobs.put(key, Bytes::from_static(b"a,b")).await.unwrap();
        let url = blobs.download_url(key, "attachment; filename*=UTF-8''plan%20v2.csv").await.unwrap().unwrap();
        let mut answer = ureq::get(&url).call().unwrap();
        let header = |name| answer.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
        assert_eq!(header("content-disposition").as_deref(), Some("attachment; filename*=UTF-8''plan%20v2.csv"));
        assert_eq!(header("content-type").as_deref(), Some("application/octet-stream"));
        assert_eq!(answer.body_mut().read_to_string().unwrap(), "a,b");
        let changed = url.replace("plan%2520v2.csv", "evil.html");
        assert_ne!(changed, url);
        assert_eq!(ureq::get(&changed).config().http_status_as_error(false).build().call().unwrap().status(), 403);
        blobs.delete(key).await.unwrap();
    }
}
