//! Uploaded files (profile photos, workspace logos) live in one storage: a local
//! folder or an S3-compatible bucket, never both. Each setting comes from its
//! environment variable when set, else from Settings → Storage (instance_settings).

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use actix_multipart::form::bytes::Bytes as UploadedFile;
use object_store::aws::AmazonS3Builder;
use object_store::local::LocalFileSystem;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload};
use sqlx::PgPool;
use uuid::Uuid;

pub const IMAGE_MAX: usize = 512 * 1024;

/// (setting key, environment variable, default). The secret is never shown back.
pub const FIELDS: [(&str, &str, &str); 7] = [
    ("backend", "STORAGE_BACKEND", "fs"),
    ("fs_path", "STORAGE_FS_PATH", "./data/uploads"),
    ("s3_endpoint", "S3_ENDPOINT", ""),
    ("s3_region", "S3_REGION", "us-east-1"),
    ("s3_bucket", "S3_BUCKET", ""),
    ("s3_access_key_id", "S3_ACCESS_KEY_ID", ""),
    ("s3_secret_access_key", "S3_SECRET_ACCESS_KEY", ""),
];

/// Resolved settings: key → (value, env var name when the environment set it).
#[derive(Clone, PartialEq)]
pub struct Config(pub HashMap<&'static str, (String, Option<&'static str>)>);

impl Config {
    pub fn get(&self, key: &str) -> &str {
        self.0.get(key).map_or("", |(v, _)| v.as_str())
    }

    pub fn env_var(&self, key: &str) -> Option<&'static str> {
        self.0.get(key).and_then(|(_, e)| *e)
    }

    /// Environment first, then `saved` (the database or a submitted form), then the default.
    pub fn resolve(saved: &HashMap<String, String>) -> Config {
        Config(FIELDS.iter().map(|&(key, env, default)| {
            let value = match std::env::var(env) {
                Ok(v) if !v.is_empty() => (v, Some(env)),
                _ => (saved.get(key).cloned().filter(|v| !v.is_empty()).unwrap_or_else(|| default.into()), None),
            };
            (key, value)
        }).collect())
    }

    pub async fn load(pool: &PgPool) -> Config {
        let saved: HashMap<String, String> = sqlx::query_as("SELECT key, value FROM instance_settings")
            .fetch_all(pool).await.expect("read instance_settings").into_iter().collect();
        Config::resolve(&saved)
    }

    pub fn is_s3(&self) -> bool {
        self.get("backend") == "s3"
    }

    /// One line for the admin page, e.g. "S3 · bento on http://localhost:9000".
    pub fn describe(&self) -> String {
        if self.is_s3() {
            let at = match self.get("s3_endpoint") { "" => "AWS", e => e };
            format!("S3 · bucket {} on {at}", self.get("s3_bucket"))
        } else {
            format!("Local disk · {}", self.get("fs_path"))
        }
    }

    pub fn build(&self) -> Result<Arc<dyn ObjectStore>, String> {
        match self.get("backend") {
            "fs" => {
                let path = self.get("fs_path");
                std::fs::create_dir_all(path).map_err(|e| format!("Cannot create {path}: {e}"))?;
                Ok(Arc::new(LocalFileSystem::new_with_prefix(path).map_err(|e| e.to_string())?))
            }
            "s3" => {
                for (key, label) in [("s3_bucket", "Bucket"), ("s3_access_key_id", "Access key ID"), ("s3_secret_access_key", "Secret access key")] {
                    if self.get(key).is_empty() {
                        return Err(format!("{label} is required for S3."));
                    }
                }
                let mut b = AmazonS3Builder::new()
                    .with_bucket_name(self.get("s3_bucket"))
                    .with_region(self.get("s3_region"))
                    .with_access_key_id(self.get("s3_access_key_id"))
                    .with_secret_access_key(self.get("s3_secret_access_key"));
                // A custom endpoint (Silo, MinIO, Garage, R2…) uses path-style URLs, the default here.
                let endpoint = self.get("s3_endpoint");
                if !endpoint.is_empty() {
                    b = b.with_endpoint(endpoint).with_allow_http(endpoint.starts_with("http://"));
                }
                Ok(Arc::new(b.build().map_err(|e| e.to_string())?))
            }
            other => Err(format!("Unknown storage backend \"{other}\": use fs or s3.")),
        }
    }
}

/// Writes, reads back and deletes a small object: proves the storage really works.
pub async fn probe(store: &dyn ObjectStore) -> Result<(), String> {
    let path = Path::from(format!(".bento-probe-{}", Uuid::new_v4().simple()));
    let check = async {
        store.put(&path, PutPayload::from_static(b"ok")).await?;
        store.get(&path).await?.bytes().await?;
        store.delete(&path).await
    };
    match tokio::time::timeout(Duration::from_secs(8), check).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(short_error(&e.to_string())),
        Err(_) => Err("No answer within 8 seconds.".into()),
    }
}

/// object_store errors carry the whole request; the first line is what an admin needs.
fn short_error(e: &str) -> String {
    let line = e.lines().next().unwrap_or(e);
    // Drop the request dump and the raw XML body: "… for path X: Error performing PUT …".
    let line = line.split(": Error performing").next().unwrap_or(line);
    let status = e.split("status code: ").nth(1).and_then(|r| r.split(':').next());
    let msg: String = line.chars().take(200).collect();
    match status {
        Some(code) => format!("{msg} ({code})"),
        None => msg,
    }
}

/// The live storage. Swapped in place when an admin saves new settings.
pub struct Storage {
    active: RwLock<(Config, Arc<dyn ObjectStore>)>,
}

impl Storage {
    /// Boot: a storage that cannot be built is a configuration error, so stop here.
    pub async fn start(pool: &PgPool) -> Storage {
        let config = Config::load(pool).await;
        let store = config.build().unwrap_or_else(|e| panic!("file storage: {e}"));
        tracing::info!("file storage: {}", config.describe());
        Storage { active: RwLock::new((config, store)) }
    }

    pub fn config(&self) -> Config {
        self.active.read().unwrap().0.clone()
    }

    pub fn store(&self) -> Arc<dyn ObjectStore> {
        self.active.read().unwrap().1.clone()
    }

    pub fn replace(&self, config: Config, store: Arc<dyn ObjectStore>) {
        *self.active.write().unwrap() = (config, store);
    }

    pub async fn put(&self, key: &str, data: Vec<u8>) -> Result<(), String> {
        self.store().put(&Path::from(key), PutPayload::from(data)).await.map(|_| ()).map_err(|e| short_error(&e.to_string()))
    }

    pub async fn get(&self, key: &str) -> Option<actix_web::web::Bytes> {
        let got = async { self.store().get(&Path::from(key)).await?.bytes().await };
        got.await.inspect_err(|e| tracing::warn!("storage get {key}: {}", short_error(&e.to_string()))).ok()
    }

    /// Best effort: a leftover file is not worth failing the user's action.
    pub async fn delete(&self, key: &str) {
        if let Err(e) = self.store().delete(&Path::from(key)).await {
            tracing::warn!("storage delete {key}: {}", short_error(&e.to_string()));
        }
    }
}

/// Every stored file, for copying them when the storage changes.
pub async fn all_keys(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT avatar_key FROM users WHERE avatar_key IS NOT NULL
         UNION ALL SELECT icon_key FROM workspaces WHERE icon_key IS NOT NULL",
    )
    .fetch_all(pool).await.unwrap_or_default()
}

/// Copies each file from the old storage to the new one; stops at the first failure.
pub async fn copy_all(keys: &[String], from: &dyn ObjectStore, to: &dyn ObjectStore) -> Result<usize, String> {
    for key in keys {
        let path = Path::from(key.as_str());
        let data = async { from.get(&path).await?.bytes().await }.await
            .map_err(|e| format!("Could not read {key} from the current storage: {}", short_error(&e.to_string())))?;
        to.put(&path, PutPayload::from(data)).await
            .map_err(|e| format!("Could not copy {key} to the new storage: {}", short_error(&e.to_string())))?;
    }
    Ok(keys.len())
}

// ───────────────────────── Image uploads ─────────────────────────

/// What an image field asks for: leave it, take it away, or store this new file.
pub enum ImageChange {
    Keep,
    Remove,
    Set(Vec<u8>, &'static str),
}

/// Content type from the file's first bytes, never from what the browser claims. No SVG: it can carry script.
pub fn sniff_image(data: &[u8]) -> Option<&'static str> {
    match data {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

/// Reads an optional file field plus its "remove" checkbox.
pub fn image_change(file: Option<UploadedFile>, remove: bool) -> Result<ImageChange, &'static str> {
    match file.filter(|f| !f.data.is_empty()) {
        Some(f) if f.data.len() > IMAGE_MAX => Err("The image must be 512 KB or smaller."),
        Some(f) => match sniff_image(&f.data) {
            Some(kind) => Ok(ImageChange::Set(f.data.to_vec(), kind)),
            None => Err("The image must be a PNG, JPEG, WebP or GIF file."),
        },
        None if remove => Ok(ImageChange::Remove),
        None => Ok(ImageChange::Keep),
    }
}

/// A fresh key per upload, so old URLs never show the new file from cache.
pub fn new_key(prefix: &str, kind: &str) -> String {
    let ext = kind.trim_start_matches("image/");
    format!("{prefix}/{}.{ext}", Uuid::new_v4().simple())
}

/// Applies an image change to one row: stores the new file, updates the row,
/// then removes the file it replaced. `sql` takes ($1 key, $2 type, $3 row id)
/// and returns the previous key.
pub async fn apply_image(
    storage: &Storage, pool: &PgPool, change: ImageChange, prefix: &str, sql: &'static str, id: Uuid,
) -> Result<(), String> {
    let (key, kind) = match change {
        ImageChange::Keep => return Ok(()),
        ImageChange::Remove => (None, None),
        ImageChange::Set(data, kind) => {
            let key = new_key(prefix, kind);
            storage.put(&key, data).await.map_err(|e| format!("The image could not be stored: {e}"))?;
            (Some(key), Some(kind))
        }
    };
    let old: Result<Option<String>, _> = sqlx::query_scalar(sql).bind(&key).bind(kind).bind(id).fetch_one(pool).await;
    match old {
        Ok(old) => {
            if let Some(old) = old { storage.delete(&old).await }
            Ok(())
        }
        Err(e) => {
            if let Some(key) = key { storage.delete(&key).await }
            Err(format!("The image could not be saved: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_images_not_svg() {
        assert_eq!(sniff_image(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
        assert_eq!(sniff_image(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff_image(b"<svg onload=alert(1)>"), None);
        assert_eq!(sniff_image(b""), None);
    }

    #[test]
    fn env_wins_over_saved_settings() {
        // SAFETY: single-threaded test, variable unique to it.
        unsafe { std::env::set_var("S3_REGION", "eu-west-3") };
        let saved = HashMap::from([("s3_region".to_string(), "us-east-2".to_string()), ("backend".to_string(), "s3".to_string())]);
        let c = Config::resolve(&saved);
        assert_eq!(c.get("s3_region"), "eu-west-3");
        assert_eq!(c.env_var("s3_region"), Some("S3_REGION"));
        assert_eq!(c.get("backend"), "s3");
        assert_eq!(c.env_var("backend"), None);
        assert_eq!(c.get("fs_path"), "./data/uploads");
        assert!(c.build().is_err(), "S3 without bucket or keys is refused");
    }

    #[tokio::test]
    async fn local_disk_round_trip() {
        let dir = std::env::temp_dir().join(format!("bento-test-{}", Uuid::new_v4().simple()));
        let saved = HashMap::from([("fs_path".to_string(), dir.to_string_lossy().into_owned())]);
        let store = Config::resolve(&saved).build().unwrap();
        probe(store.as_ref()).await.unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
