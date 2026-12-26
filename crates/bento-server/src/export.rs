//! Archives of whole workspaces (#245, ADR-0024): a background job writes one `.tar.gz` straight into the file
//! storage, with a JSON file per kind of thing, the docs as Markdown and the attachments' files (docs/export.md).

use std::io::Write;
use std::time::Duration;

use actix_web::web::{Bytes, Data};
use bento_domain::ports::{ByteStream, StoreError};
use bento_domain::{EXPORT_DAYS, EXPORT_FILES, Export, attachment_key, export_key};
use chrono::{TimeDelta, Utc};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use crate::Stores;
use crate::storage::{Storage, explain};

/// What `bento-import` and other readers check first.
pub const FORMAT: &str = "bento-export";
pub const VERSION: u32 = 1;
/// An export still running this long after it was taken is taken again: its server stopped.
const LEASE_SECONDS: u32 = 6 * 3600;

/// Wakes the job when an admin asks for an export; other servers see it at their next minute.
#[derive(Default)]
pub struct ExportQueue(Notify);

impl ExportQueue {
    pub fn wake(&self) {
        self.0.notify_one();
    }
}

/// Makes the exports that are asked for, one at a time.
pub async fn run(stores: Data<Stores>, files: Data<Storage>, queue: Data<ExportQueue>) {
    loop {
        match stores.exports.take_export(LEASE_SECONDS).await {
            Ok(Some(export)) => {
                make_one(&stores, &files, &export).await;
                continue;
            }
            Ok(None) => {}
            Err(e) => tracing::error!(error = ?e, "cannot read the exports asked for, next try in a minute"),
        }
        tokio::select! {
            () = queue.0.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(60)) => {}
        }
    }
}

pub async fn make_one(stores: &Stores, files: &Storage, export: &Export) {
    let outcome = write(stores, files, export).await;
    match &outcome {
        Ok(size) => tracing::info!(export = %export.id, size, "made the export of a workspace"),
        Err(e) => tracing::warn!(export = %export.id, error = %e, "the export of a workspace failed"),
    }
    let expires_at = Utc::now().checked_add_signed(TimeDelta::days(EXPORT_DAYS.into())).unwrap_or_else(Utc::now);
    if let Err(e) = stores.exports.finish_export(export.id, outcome, expires_at).await {
        tracing::error!(export = %export.id, error = ?e, "cannot record the end of an export; it is made again later");
    }
}

/// A file name that stays where it is put once the archive is opened.
fn safe(name: &str) -> String {
    let name: String = name.chars().map(|c| if c == '/' || c == '\\' || c.is_control() { '_' } else { c }).collect();
    if name.trim_matches('.').is_empty() { "file".to_owned() } else { name }
}

/// The archive's bytes, as the gzip encoder writes them, to the storage that reads them.
struct Chunks {
    to: mpsc::Sender<bento_domain::ports::Result<Bytes>>,
    size: u64,
}

impl Write for Chunks {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.to
            .blocking_send(Ok(Bytes::copy_from_slice(buf)))
            .map_err(|_| std::io::Error::other("the file storage stopped reading"))?;
        self.size = self.size.saturating_add(u64::try_from(buf.len()).unwrap_or(u64::MAX));
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Writes the entries it is sent into a `.tar.gz`, under `root/`. Returns its size.
fn pack(
    root: &str,
    mut entries: mpsc::Receiver<(String, Bytes)>,
    to: mpsc::Sender<bento_domain::ports::Result<Bytes>>,
) -> std::io::Result<u64> {
    let chunks = std::io::BufWriter::with_capacity(1 << 20, Chunks { to, size: 0 });
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(chunks, flate2::Compression::default()));
    let now = u64::try_from(Utc::now().timestamp()).unwrap_or_default();
    while let Some((path, data)) = entries.blocking_recv() {
        let mut header = tar::Header::new_gnu();
        header.set_size(u64::try_from(data.len()).unwrap_or(u64::MAX));
        header.set_mode(0o644);
        header.set_mtime(now);
        tar.append_data(&mut header, format!("{root}/{path}"), data.as_ref())?;
    }
    let chunks = tar.into_inner()?.finish()?;
    let chunks = chunks.into_inner().map_err(std::io::IntoInnerError::into_error)?;
    Ok(chunks.size)
}

/// Writes the archive of the workspace to the storage, as it is made, never whole in memory. Its size.
async fn write(stores: &Stores, files: &Storage, export: &Export) -> Result<i64, String> {
    let (entries, received) = mpsc::channel::<(String, Bytes)>(2);
    let (chunks, read) = mpsc::channel(8);
    let abort = chunks.clone();
    let root = format!("bento-export-{}", export.created_at.format("%Y-%m-%d"));
    let packer = tokio::task::spawn_blocking(move || pack(&root, received, chunks));
    let stream: ByteStream =
        Box::pin(futures_util::stream::unfold(
            read,
            |mut read| async move { read.recv().await.map(|chunk| (chunk, read)) },
        ));
    let key = export_key(export.workspace, export.id);
    let store = files.store();
    let (fed, stored) = tokio::join!(
        async {
            let fed = feed(stores, files, export, &entries).await;
            if let Err(e) = &fed {
                // Before the end of the archive: the storage keeps nothing.
                if abort.send(Err(StoreError::backend(e.clone()))).await.is_err() {
                    tracing::debug!("the file storage had stopped reading already");
                }
            }
            drop((entries, abort));
            fed
        },
        store.put_stream(&key, stream)
    );
    let packed = packer.await.map_err(|e| format!("The archive could not be written: {e}"))?;
    fed?;
    stored.map_err(|e| format!("The file storage did not take the archive: {}", explain(&e)))?;
    let size = packed.map_err(|e| format!("The archive could not be written: {e}"))?;
    Ok(i64::try_from(size).unwrap_or(i64::MAX))
}

/// Sends each file of the archive to the packer.
async fn feed(
    stores: &Stores,
    files: &Storage,
    export: &Export,
    entries: &mpsc::Sender<(String, Bytes)>,
) -> Result<(), String> {
    let send = async |path: String, data: Bytes| {
        entries.send((path, data)).await.map_err(|_| "The archive stopped being written.".to_owned())
    };
    let json = |value: &Value| Bytes::from(serde_json::to_vec_pretty(value).unwrap_or_default());
    let workspace = export.workspace;
    for file in EXPORT_FILES {
        let mut value = stores.exports.dump(workspace, file).await.map_err(|e| explain(&e))?;
        match file {
            "workspace" => {
                let manifest = json!({
                    "format": FORMAT,
                    "version": VERSION,
                    "exported_at": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                    "workspace": value,
                });
                send("manifest.json".into(), json(&manifest)).await?;
                continue;
            }
            "docs" => {
                for doc in value.as_array_mut().into_iter().flatten() {
                    let markdown = doc.get_mut("markdown").map(Value::take);
                    let path = format!("docs/{}.md", doc["id"].as_str().unwrap_or_default());
                    let text = markdown.as_ref().and_then(Value::as_str).unwrap_or_default().to_owned();
                    send(path.clone(), Bytes::from(text)).await?;
                    if let Some(doc) = doc.as_object_mut() {
                        doc.remove("markdown");
                        doc.insert("file".into(), path.into());
                    }
                }
            }
            "attachments" => {
                for attachment in value.as_array_mut().into_iter().flatten() {
                    let (Some(id), Some(name)) = (attachment["id"].as_str(), attachment["file_name"].as_str()) else {
                        continue;
                    };
                    let key = attachment_key(workspace, bento_domain::AttachmentId(id.parse().unwrap_or_default()));
                    let path = format!("attachments/{id}/{}", safe(name));
                    // shortcut: each file is read whole, as big as the attachment limit; stream it if that is raised.
                    let file = match files.get(&key).await {
                        Some(data) => {
                            send(path.clone(), data).await?;
                            Value::from(path)
                        }
                        // Lost from the storage: the rest of the workspace is still worth having.
                        None => Value::Null,
                    };
                    attachment["file"] = file;
                }
            }
            _ => {}
        }
        send(format!("{file}.json"), json(&value)).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_name_stays_in_its_folder() {
        assert_eq!(super::safe("report.pdf"), "report.pdf");
        assert_eq!(super::safe("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(super::safe(".."), "file");
        assert_eq!(super::safe("a\\b\nc"), "a_b_c");
    }
}
