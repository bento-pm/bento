//! Uploaded files (profile photos, workspace logos) live in one storage: a local
//! folder or an S3-compatible bucket, never both. Each setting comes from its
//! environment variable when set, else from Settings → Storage (instance_settings).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use actix_web::HttpResponse;
use actix_web::web::Bytes;
use bento_blob::{Blobs, S3};
use bento_api::rules;
use bento_domain::StoredImage;
use bento_domain::ports::{self, BlobStore, InstanceStore, StoreError};
use uuid::Uuid;

/// The one setting that never goes back to a client.
pub const SECRET: &str = "s3_secret_access_key";

/// (setting key, environment variable, default). The secret is never shown back.
/// Not where files are: changing it copies nothing.
pub const ATTACHMENT_MAX: &str = "attachment_max_mb";
/// `on`: an attachment is downloaded straight from the bucket, by a signed link. Not where files are either.
pub const DIRECT_DOWNLOADS: &str = "s3_direct_downloads";

pub const FIELDS: [(&str, &str, &str); 9] = [
    ("backend", "STORAGE_BACKEND", "fs"),
    ("fs_path", "STORAGE_FS_PATH", "./data/uploads"),
    ("s3_endpoint", "S3_ENDPOINT", ""),
    ("s3_region", "S3_REGION", "us-east-1"),
    ("s3_bucket", "S3_BUCKET", ""),
    ("s3_access_key_id", "S3_ACCESS_KEY_ID", ""),
    (SECRET, "S3_SECRET_ACCESS_KEY", ""),
    (ATTACHMENT_MAX, "ATTACHMENT_MAX_MB", "25"),
    (DIRECT_DOWNLOADS, "S3_DIRECT_DOWNLOADS", "off"),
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
        Config::resolve_with(&FIELDS, saved, |name| std::env::var(name).ok())
    }

    /// `resolve`, for other settings than the storage's: Settings → Email has its own.
    pub fn resolve_with(
        fields: &[(&'static str, &'static str, &'static str)],
        saved: &HashMap<String, String>,
        env: impl Fn(&str) -> Option<String>,
    ) -> Config {
        Config(fields.iter().map(|&(key, name, default)| {
            let value = match env(name).filter(|v| !v.is_empty()) {
                Some(v) => (v, Some(name)),
                None => (saved.get(key).cloned().filter(|v| !v.is_empty()).unwrap_or_else(|| default.into()), None),
            };
            (key, value)
        }).collect())
    }

    /// Whether both keep files in the same place.
    fn same_place(&self, other: &Config) -> bool {
        FIELDS
            .iter()
            .filter(|(key, _, _)| ![ATTACHMENT_MAX, DIRECT_DOWNLOADS].contains(key))
            .all(|(key, _, _)| self.get(key) == other.get(key))
    }

    /// How big an attachment may be, in bytes. A value that is not a number from 1 to 1024 counts as the default.
    pub fn attachment_max(&self) -> usize {
        let mb = self.get(ATTACHMENT_MAX).parse().ok().filter(|mb| (1..=1024).contains(mb));
        usize::try_from(mb.unwrap_or(rules::ATTACHMENT_MAX_MB)).unwrap_or(usize::MAX).saturating_mul(1024 * 1024)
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

    /// The one place that picks a file storage.
    pub fn build(&self) -> Result<Arc<dyn BlobStore>, String> {
        let blobs = match self.get("backend") {
            "fs" => {
                let path = self.get("fs_path");
                Blobs::on_disk(Path::new(path)).map_err(|e| format!("Cannot use {path}: {}", explain(&e)))?
            }
            "s3" => {
                for (key, label) in [("s3_bucket", "Bucket"), ("s3_access_key_id", "Access key ID"), ("s3_secret_access_key", "Secret access key")] {
                    if self.get(key).is_empty() {
                        return Err(format!("{label} is required for S3."));
                    }
                }
                Blobs::on_s3(S3 {
                    bucket: self.get("s3_bucket").into(),
                    region: self.get("s3_region").into(),
                    endpoint: Some(self.get("s3_endpoint").to_string()).filter(|e| !e.is_empty()),
                    access_key_id: self.get("s3_access_key_id").into(),
                    secret_access_key: self.get("s3_secret_access_key").into(),
                    direct_downloads: self.get(DIRECT_DOWNLOADS) == "on",
                }).map_err(|e| explain(&e))?
            }
            other => return Err(format!("Unknown storage backend \"{other}\": use fs or s3.")),
        };
        Ok(Arc::new(blobs))
    }
}

/// Writes, reads back and deletes a small object: proves the storage really works.
pub async fn probe(store: &dyn BlobStore) -> Result<(), String> {
    let key = format!(".bento-probe-{}", Uuid::new_v4().simple());
    let check = async {
        store.put(&key, Bytes::from_static(b"ok")).await?;
        store.get(&key).await?;
        store.delete(&key).await
    };
    match tokio::time::timeout(Duration::from_secs(8), check).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(explain(&e)),
        Err(_) => Err("No answer within 8 seconds.".into()),
    }
}

/// Whether the storage answers, without writing: for `/ready`, which anyone may call every few seconds. A key that
/// is not there is an answer.
pub async fn reachable(store: &dyn BlobStore) -> Result<(), String> {
    match tokio::time::timeout(Duration::from_secs(5), store.get(".bento-ready")).await {
        Ok(Ok(_) | Err(StoreError::NotFound)) => Ok(()),
        Ok(Err(e)) => Err(explain(&e)),
        Err(_) => Err("No answer within 5 seconds.".into()),
    }
}

/// What went wrong, for an admin: the cause, not our "storage failed".
pub fn explain(e: &StoreError) -> String {
    match e {
        StoreError::Backend(cause) => short_error(&cause.to_string()),
        e => e.to_string(),
    }
}

/// Storage errors carry the whole request; the first line is what an admin needs.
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
    active: RwLock<(Config, Arc<dyn BlobStore>)>,
}

impl Storage {
    /// Boot: a storage that cannot be built is a configuration error, so stop here.
    pub async fn start(instance: &dyn InstanceStore) -> Result<Storage, String> {
        let saved = instance.settings().await.map_err(|e| format!("file storage settings: {}", explain(&e)))?;
        let config = Config::resolve(&saved);
        let store = config.build().map_err(|e| format!("file storage: {e}"))?;
        tracing::info!("file storage: {}", config.describe());
        Ok(Storage { active: RwLock::new((config, store)) })
    }

    pub fn config(&self) -> Config {
        self.active.read().unwrap_or_else(PoisonError::into_inner).0.clone()
    }

    pub fn store(&self) -> Arc<dyn BlobStore> {
        self.active.read().unwrap_or_else(PoisonError::into_inner).1.clone()
    }

    /// Builds the new storage, proves it works, copies the existing files over, and only then saves
    /// the settings and switches to it. Returns how many files were copied.
    pub async fn change(&self, instance: &dyn InstanceStore, change: &HashMap<String, String>) -> Result<usize, String> {
        let current = self.config();
        // Start from what is saved, then apply the change; an empty secret keeps the saved one.
        let mut saved = instance.settings().await
            .map_err(|e| format!("Could not read the current settings, nothing was changed: {}", explain(&e)))?;
        for (key, _, _) in FIELDS {
            match change.get(key).map(|v| v.trim()) {
                Some("") if key == SECRET => {}
                Some(v) => { saved.insert(key.into(), v.into()); }
                None => {}
            }
        }
        let next = Config::resolve(&saved);
        if !next.get(ATTACHMENT_MAX).parse::<u32>().is_ok_and(|mb| (1..=1024).contains(&mb)) {
            return Err(rules::ATTACHMENT_LIMIT_INVALID.to_owned());
        }
        if !["on", "off"].contains(&next.get(DIRECT_DOWNLOADS)) {
            return Err("Direct downloads are on or off.".to_owned());
        }
        let store = next.build()?;
        probe(store.as_ref()).await
            .map_err(|e| format!("Bento could not write to this storage, nothing was changed: {e}"))?;
        let copied = if next.same_place(&current) {
            0
        } else {
            let keys = instance.files().await
                .map_err(|e| format!("Could not list the files, nothing was changed: {}", explain(&e)))?;
            copy_all(&keys, self.store().as_ref(), store.as_ref()).await
                .map_err(|e| format!("{e} Nothing was changed."))?
        };
        // Environment-set fields stay out of the database: they win anyway.
        saved.retain(|key, _| FIELDS.iter().any(|(k, _, _)| k == key) && next.env_var(key).is_none());
        instance.save_settings(&saved).await.map_err(|e| format!("Could not save: {}", explain(&e)))?;
        tracing::info!("file storage switched to {}", next.describe());
        *self.active.write().unwrap_or_else(PoisonError::into_inner) = (next, store);
        Ok(copied)
    }

    pub async fn get(&self, key: &str) -> Option<Bytes> {
        self.store().get(key).await.inspect_err(|e| tracing::warn!("storage get {key}: {}", explain(e))).ok()
    }

    /// Best effort: a leftover file is not worth failing the user's action. Its preview goes with it.
    pub async fn delete(&self, key: &str) {
        for key in [key.to_owned(), bento_domain::preview_key(key)] {
            if let Err(e) = self.store().delete(&key).await {
                tracing::warn!("storage delete {key}: {}", explain(&e));
            }
        }
    }
}

/// Copies each file from the old storage to the new one; stops at the first failure.
pub async fn copy_all(keys: &[String], from: &dyn BlobStore, to: &dyn BlobStore) -> Result<usize, String> {
    for key in keys {
        let data = from.get_stream(key).await
            .map_err(|e| format!("Could not read {key} from the current storage: {}", explain(&e)))?;
        to.put_stream(key, data).await
            .map_err(|e| format!("Could not copy {key} to the new storage: {}", explain(&e)))?;
    }
    Ok(keys.len())
}

// ───────────────────────── Image uploads ─────────────────────────

/// What an image field asks for: leave it, take it away, or store this new file.
pub enum ImageChange {
    Remove,
    Set(Bytes, &'static str),
}

/// A stored image (logo, photo). Its URL changes with each upload, so it can be cached for good.
pub fn image_response(data: Option<Bytes>, kind: &str) -> HttpResponse {
    match data {
        Some(data) => HttpResponse::Ok()
            .content_type(kind.to_string())
            .insert_header(("Cache-Control", "private, max-age=31536000, immutable"))
            .body(data),
        None => HttpResponse::NotFound().finish(),
    }
}

/// A fresh key per upload, so old URLs never show the new file from cache.
pub fn new_key(prefix: &str, kind: &str) -> String {
    let ext = kind.trim_start_matches("image/");
    format!("{prefix}/{}.{ext}", Uuid::new_v4().simple())
}

/// Applies an image change: stores the new file, records it, then removes the file it replaced.
/// `record` saves the new image and returns the key of the previous one.
pub async fn apply_image<F: Future<Output = ports::Result<Option<String>>>>(
    storage: &Storage, change: ImageChange, prefix: &str, record: impl FnOnce(Option<StoredImage>) -> F,
) -> Result<(), String> {
    let image = match change {
        ImageChange::Remove => None,
        ImageChange::Set(data, kind) => {
            let key = new_key(prefix, kind);
            storage.store().put(&key, data).await
                .map_err(|e| format!("The image could not be stored: {}", explain(&e)))?;
            Some(StoredImage { key, content_type: kind.into() })
        }
    };
    let key = image.as_ref().map(|i| i.key.clone());
    match record(image).await {
        Ok(old) => {
            if let Some(old) = old { storage.delete(&old).await }
            Ok(())
        }
        Err(e) => {
            if let Some(key) = key { storage.delete(&key).await }
            Err(format!("The image could not be saved: {}", explain(&e)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_wins_over_saved_settings() {
        let saved = HashMap::from([("s3_region".to_string(), "us-east-2".to_string()), ("backend".to_string(), "s3".to_string())]);
        let c = Config::resolve_with(&FIELDS, &saved, |name| (name == "S3_REGION").then(|| "eu-west-3".to_string()));
        assert_eq!(c.get("s3_region"), "eu-west-3");
        assert_eq!(c.env_var("s3_region"), Some("S3_REGION"));
        assert_eq!(c.get("backend"), "s3");
        assert_eq!(c.env_var("backend"), None);
        assert_eq!(c.get("fs_path"), "./data/uploads");
        assert!(c.build().is_err(), "S3 without bucket or keys is refused");
    }

    fn on_disk(dir: &Path) -> Config {
        Config::resolve_with(&FIELDS, &HashMap::from([("fs_path".to_string(), dir.to_string_lossy().into_owned())]), |_| None)
    }

    #[actix_web::test]
    async fn changing_storage_copies_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let [old, new] = ["old", "new"].map(|name| on_disk(&dir.path().join(name)).build().unwrap());
        probe(old.as_ref()).await.unwrap();
        old.put("users/1/a.png", Bytes::from_static(b"a")).await.unwrap();
        assert_eq!(copy_all(&["users/1/a.png".into()], old.as_ref(), new.as_ref()).await, Ok(1));
        assert_eq!(new.get("users/1/a.png").await.unwrap(), "a");
        let missing = copy_all(&["gone".into()], old.as_ref(), new.as_ref()).await.unwrap_err();
        assert!(missing.contains("gone"), "{missing}");
    }

    #[actix_web::test]
    async fn a_file_lives_as_long_as_its_record() {
        let dir = tempfile::tempdir().unwrap();
        let config = on_disk(dir.path());
        let store = config.build().unwrap();
        let storage = Storage { active: RwLock::new((config, store)) };
        let png = || ImageChange::Set(Bytes::from_static(b"png"), "image/png");
        let mut saved = None;
        apply_image(&storage, png(), "u", |i| { saved = i; async { Ok(None) } }).await.unwrap();
        let first = saved.take().unwrap().key;
        assert!(storage.get(&first).await.is_some());
        // Refused by the database: the new file goes, the old one stays.
        let refused = apply_image(&storage, png(), "u", |i| { saved = i; async { Err(StoreError::NotFound) } }).await;
        assert!(refused.is_err());
        assert!(storage.get(&saved.take().unwrap().key).await.is_none());
        let old = first.clone();
        apply_image(&storage, png(), "u", |_| async { Ok(Some(old)) }).await.unwrap();
        assert!(storage.get(&first).await.is_none());
    }
}
