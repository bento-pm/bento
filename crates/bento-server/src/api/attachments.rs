//! Attachments. Whoever sees an issue reads and downloads them; only the members of its team add or delete one.
//! A download is always saved as a file: the browser never shows nor runs it. Only a small raster image
//! is shown, at `…/preview`, once its bytes are checked to be one.

use actix_web::http::StatusCode;
use actix_web::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE, LOCATION};
use actix_web::web::{Bytes, Data, Json, Path, Payload, Query};
use actix_web::{HttpRequest, HttpResponse, delete, get, post};
use bento_api::{Attachment, Problem, rules};
use bento_domain::ports::{ByteStream, StoreError};
use bento_domain::{AttachmentId, Workspace, WorkspaceId, attachment_key, preview_key};
use futures_util::StreamExt;
use serde::Deserialize;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::comments::own;
use super::issues::{date, find, members_only};
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal};
use crate::storage::Storage;
use crate::{Stores, images};

const TRASHED: &str = "This issue is in the trash.";
const STORE_FAILED: &str = "The file could not be stored, check Settings → Storage.";
const READ_FAILED: &str = "The file could not be read from the storage.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(e),
    }
}

fn body(attachment: bento_domain::Attachment) -> Attachment {
    Attachment {
        id: attachment.id.to_string(),
        issue: attachment.issue.to_string(),
        comment: attachment.comment.map(|c| c.to_string()),
        file_name: attachment.file_name,
        content_type: attachment.content_type,
        size: u64::try_from(attachment.size).unwrap_or_default(),
        uploaded_by: attachment.uploaded_by.to_string(),
        created_at: date(attachment.created_at),
    }
}

/// An attachment of an issue they may see.
async fn seen(stores: &Stores, workspace: &Workspace, id: AttachmentId) -> Result<bento_domain::Attachment, Refusal> {
    let attachment = stores.attachments.read(workspace.id, id).await.map_err(|e| refusal(&e))?;
    find(stores, workspace, &attachment.issue.to_string()).await?;
    Ok(attachment)
}

/// `filename*` as RFC 6266 writes it: every byte but letters, digits and `-._~` as `%` and two hex digits.
fn disposition(name: &str) -> String {
    let encoded: String = name
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("attachment; filename*=UTF-8''{encoded}")
}

/// List the attachments of an issue
#[utoipa::path(tag = "attachments", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "The oldest first", body = Vec<Attachment>),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/attachments")]
pub async fn read_attachments(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<Vec<Attachment>> {
    let (id, name) = path.into_inner();
    let (issue, ..) = find(&stores, &own_workspace(&req, &stores, id).await?, &name).await?;
    let list = stores.attachments.list(id, issue.id).await.map_err(|e| refusal(&e))?;
    Ok(Json(list.into_iter().map(body).collect()))
}

#[derive(Deserialize)]
pub struct Upload {
    name: String,
    comment: Option<Uuid>,
}

/// Why the body stopped before its end.
enum Cut {
    TooBig,
    Broken,
}

/// Passes the body on to `to` a piece at a time, and stops past `max` bytes. Returns its size.
async fn feed(
    mut payload: Payload,
    max: usize,
    to: mpsc::Sender<bento_domain::ports::Result<Bytes>>,
) -> Result<usize, Cut> {
    let mut size = 0_usize;
    while let Some(piece) = payload.next().await {
        let cut = match piece {
            Ok(piece) => {
                size = size.saturating_add(piece.len());
                if size <= max {
                    if to.send(Ok(piece)).await.is_err() {
                        // The storage gave up: it says why.
                        return Ok(size);
                    }
                    continue;
                }
                Cut::TooBig
            }
            Err(_) => Cut::Broken,
        };
        // Tells the storage to throw away what it has.
        drop(to.send(Err(StoreError::Invalid("cut".into()))).await);
        return Err(cut);
    }
    Ok(size)
}

fn pieces(from: mpsc::Receiver<bento_domain::ports::Result<Bytes>>) -> ByteStream {
    futures_util::stream::unfold(from, |mut from| async { from.recv().await.map(|piece| (piece, from)) }).boxed()
}

/// Attach a file to an issue
///
/// The body is the file itself. Its size limit is set by the instance admins, in Settings → Storage.
#[utoipa::path(tag = "attachments", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
    ("name" = String, Query, description = "Its file name, without a folder"),
    ("comment" = Option<String>, Query, description = "Id of a comment of theirs on this issue, to add it to"),
), request_body(content = Vec<u8>, description = "The file", content_type = "application/octet-stream"), responses(
    (status = 200, description = "Attached", body = Attachment),
    (status = 403, description = "Not a member of this team, not their comment, or the issue is in the trash", body = Problem),
    (status = 404, description = "No such issue or comment", body = Problem),
    (status = 413, description = "Over the size limit", body = Problem),
    (status = 422, description = "The file name is not valid", body = Problem),
    (status = 502, description = "The file storage refused it", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/attachments")]
pub async fn create_attachment(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    path: Path<(WorkspaceId, String)>,
    query: Query<Upload>,
    payload: Payload,
) -> Answer<Attachment> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, _, team) = find(&stores, &workspace, &name).await?;
    members_only(&team)?;
    if issue.trashed_at.is_some() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, TRASHED));
    }
    let file_name = query.name.trim();
    if !rules::valid_file_name(file_name) {
        return Err(Refusal::invalid(rules::FILE_NAME_INVALID));
    }
    let comment = match query.comment {
        Some(comment) => Some(own(&stores, &workspace, &name, comment).await?),
        None => None,
    };
    let max = files.config().attachment_max();
    let mut attachment = bento_domain::Attachment {
        id: AttachmentId::new(),
        issue: issue.id,
        comment,
        file_name: file_name.to_owned(),
        content_type: rules::content_type(file_name).to_owned(),
        size: 0,
        uploaded_by: workspace.member,
        created_at: chrono::Utc::now(),
    };
    let key = attachment_key(id, attachment.id);
    let (to, from) = mpsc::channel(4);
    let store = files.store();
    let (fed, stored) = tokio::join!(feed(payload, max, to), store.put_stream(&key, pieces(from)));
    let size = match (fed, stored) {
        (Err(Cut::TooBig), _) => {
            let mb = max / (1024 * 1024);
            return Err(Refusal::new(StatusCode::PAYLOAD_TOO_LARGE, format!("A file must be {mb} MB or smaller.")));
        }
        (Err(Cut::Broken), _) => return Err(Refusal::new(StatusCode::BAD_REQUEST, "The file could not be read.")),
        (Ok(_), Err(e)) => {
            tracing::warn!("attachment {key}: {e}");
            return Err(Refusal::new(StatusCode::BAD_GATEWAY, STORE_FAILED));
        }
        (Ok(size), Ok(())) => size,
    };
    attachment.size = i64::try_from(size).unwrap_or(i64::MAX);
    if let Err(e) = stores.attachments.create(id, workspace.member, &attachment).await {
        files.delete(&key).await;
        return Err(match e {
            StoreError::NotFound => Refusal::new(StatusCode::FORBIDDEN, TRASHED),
            e => Refusal::failed(&e),
        });
    }
    let saved = stores.attachments.read(id, attachment.id).await.map_err(|e| refusal(&e))?;
    Ok(Json(body(saved)))
}

/// Download an attachment
///
/// Always as a file to save, never shown in the browser.
#[utoipa::path(tag = "attachments", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("attachment" = String, Path, description = "Id of the attachment"),
), responses(
    (status = 200, description = "The file", content_type = "application/octet-stream"),
    (status = 303, description = "Where to get it: a link to the bucket, signed for 5 minutes, when direct downloads are on"),
    (status = 404, description = "No such attachment, or on an issue they cannot see", body = Problem),
    (status = 502, description = "The file storage did not give it", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/attachments/{attachment}")]
pub async fn download_attachment(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    path: Path<(WorkspaceId, AttachmentId)>,
) -> Result<HttpResponse, Refusal> {
    let (id, attachment) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let attachment = seen(&stores, &workspace, attachment).await?;
    let key = attachment_key(id, attachment.id);
    let disposition = disposition(&attachment.file_name);
    match files.store().download_url(&key, &disposition).await {
        Ok(Some(url)) => {
            return Ok(HttpResponse::SeeOther()
                .insert_header((LOCATION, url))
                .insert_header(("Cache-Control", "private, no-store"))
                .finish());
        }
        Ok(None) => {}
        // The bytes can still go through Bento.
        Err(e) => tracing::warn!("attachment {key}: no signed link: {e}"),
    }
    let data = files.store().get_stream(&key).await.map_err(|e| {
        tracing::warn!("attachment {key}: {e}");
        Refusal::new(StatusCode::BAD_GATEWAY, READ_FAILED)
    })?;
    Ok(HttpResponse::Ok()
        // As bytes whatever it is, and in a sandbox should a browser open it anyway.
        .insert_header((CONTENT_TYPE, "application/octet-stream"))
        .insert_header((CONTENT_DISPOSITION, disposition))
        .insert_header(("Content-Security-Policy", "sandbox; default-src 'none'"))
        .insert_header(("Cache-Control", "private, no-store"))
        .no_chunking(u64::try_from(attachment.size).unwrap_or_default())
        .streaming(data))
}

/// Makes and keeps the preview of an attachment, the first time it is shown. An image that does not decode
/// is shown as it is, as attachments stored before previews were.
async fn small_copy(files: &Storage, key: &str) -> Result<Bytes, Refusal> {
    let data = files.get(key).await.ok_or_else(|| Refusal::new(StatusCode::BAD_GATEWAY, READ_FAILED))?;
    let small = match images::shrink(data.clone(), images::PREVIEW_SIDE).await {
        Ok(Some((small, _))) => small,
        // Kept too, small as it is: not decoded again at each view.
        Ok(None) => data,
        Err(e) => {
            tracing::debug!("attachment {key}: no preview: {e}");
            return Ok(data);
        }
    };
    if let Err(e) = files.store().put(&preview_key(key), small.clone()).await {
        tracing::warn!("attachment {key}: preview not kept: {e}");
    }
    Ok(small)
}

/// Show an image attachment
///
/// Only a PNG, JPEG, GIF or WebP image of 4 MB at most (`rules::has_preview`), whose bytes are one. A
/// bigger one than 320 px is shown shrunk to fit in 320 px, as a PNG or a JPEG: download it for the
/// original.
#[utoipa::path(tag = "attachments", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("attachment" = String, Path, description = "Id of the attachment"),
), responses(
    (status = 200, description = "The image", content_type = "image/*"),
    (status = 404, description = "No such attachment, on an issue they cannot see, or not an image shown", body = Problem),
    (status = 502, description = "The file storage did not give it", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/attachments/{attachment}/preview")]
pub async fn preview_attachment(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    path: Path<(WorkspaceId, AttachmentId)>,
) -> Result<HttpResponse, Refusal> {
    let (id, attachment) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let attachment = seen(&stores, &workspace, attachment).await?;
    if !rules::has_preview(&attachment.content_type, u64::try_from(attachment.size).unwrap_or(u64::MAX)) {
        return Err(not_found());
    }
    let key = attachment_key(id, attachment.id);
    let data = match files.store().get(&preview_key(&key)).await {
        Ok(small) => small,
        Err(e) => {
            if !matches!(e, StoreError::NotFound) {
                tracing::warn!("attachment {key}: preview: {e}");
            }
            small_copy(&files, &key).await?
        }
    };
    // Named `.png` is not enough: the bytes must be an image of a kind a browser draws and never runs.
    let kind = rules::sniff_image(&data).ok_or_else(not_found)?;
    Ok(HttpResponse::Ok()
        .insert_header((CONTENT_TYPE, kind))
        .insert_header(("Content-Security-Policy", "sandbox; default-src 'none'"))
        // Its id never names other bytes.
        .insert_header(("Cache-Control", "private, max-age=86400, immutable"))
        .body(data))
}

/// Delete an attachment
#[utoipa::path(tag = "attachments", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("attachment" = String, Path, description = "Id of the attachment"),
), responses(
    (status = 200, description = "Deleted: what it was", body = Attachment),
    (status = 403, description = "Not a member of this team, or the issue is in the trash", body = Problem),
    (status = 404, description = "No such attachment", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/attachments/{attachment}")]
pub async fn delete_attachment(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    path: Path<(WorkspaceId, AttachmentId)>,
) -> Answer<Attachment> {
    let (id, attachment) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let attachment = stores.attachments.read(id, attachment).await.map_err(|e| refusal(&e))?;
    let (_, _, team) = find(&stores, &workspace, &attachment.issue.to_string()).await?;
    members_only(&team)?;
    let gone = stores.attachments.delete(id, workspace.member, attachment.id).await.map_err(|e| match e {
        StoreError::NotFound => Refusal::new(StatusCode::FORBIDDEN, TRASHED),
        e => Refusal::failed(&e),
    })?;
    files.delete(&attachment_key(id, gone.id)).await;
    Ok(Json(body(gone)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_name_is_written_so_no_header_breaks() {
        assert_eq!(super::disposition("a b\"é.pdf"), "attachment; filename*=UTF-8''a%20b%22%C3%A9.pdf");
    }
}
