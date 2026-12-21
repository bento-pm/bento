//! Attachments. Whoever sees an issue reads and downloads them; only the members of its team add or delete one.
//! A download is always saved as a file: the browser never shows nor runs it.

use actix_web::http::StatusCode;
use actix_web::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use actix_web::web::{Data, Json, Path, Payload, Query};
use actix_web::{HttpRequest, HttpResponse, delete, get, post};
use bento_api::{Attachment, Problem, rules};
use bento_domain::ports::StoreError;
use bento_domain::{AttachmentId, Workspace, WorkspaceId, attachment_key};
use serde::Deserialize;

use super::issues::{date, find, members_only};
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal};
use crate::Stores;
use crate::storage::Storage;

const TRASHED: &str = "This issue is in the trash.";
const STORE_FAILED: &str = "The file could not be stored, check Settings → Storage.";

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
), security(("session" = [])))]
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
}

/// Attach a file to an issue
///
/// The body is the file itself. Its size limit is set by the instance admins, in Settings → Storage.
#[utoipa::path(tag = "attachments", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
    ("name" = String, Query, description = "Its file name, without a folder"),
), request_body(content = Vec<u8>, description = "The file", content_type = "application/octet-stream"), responses(
    (status = 200, description = "Attached", body = Attachment),
    (status = 403, description = "Not a member of this team, or the issue is in the trash", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
    (status = 413, description = "Over the size limit", body = Problem),
    (status = 422, description = "The file name is not valid", body = Problem),
    (status = 502, description = "The file storage refused it", body = Problem),
), security(("session" = [])))]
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
    let max = files.config().attachment_max();
    let too_big = || {
        let mb = max / (1024 * 1024);
        Refusal::new(StatusCode::PAYLOAD_TOO_LARGE, format!("A file must be {mb} MB or smaller."))
    };
    let data = payload
        .to_bytes_limited(max)
        .await
        .map_err(|_| too_big())?
        .map_err(|_| Refusal::new(StatusCode::BAD_REQUEST, "The file could not be read."))?;
    let attachment = bento_domain::Attachment {
        id: AttachmentId::new(),
        issue: issue.id,
        file_name: file_name.to_owned(),
        content_type: rules::content_type(file_name).to_owned(),
        size: i64::try_from(data.len()).unwrap_or(i64::MAX),
        uploaded_by: workspace.member,
        created_at: chrono::Utc::now(),
    };
    let key = attachment_key(id, attachment.id);
    files.store().put(&key, data).await.map_err(|e| {
        tracing::warn!("attachment {key}: {e}");
        Refusal::new(StatusCode::BAD_GATEWAY, STORE_FAILED)
    })?;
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
    (status = 404, description = "No such attachment, or on an issue they cannot see", body = Problem),
    (status = 502, description = "The file storage did not give it", body = Problem),
), security(("session" = [])))]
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
    let data = files
        .get(&attachment_key(id, attachment.id))
        .await
        .ok_or_else(|| Refusal::new(StatusCode::BAD_GATEWAY, "The file could not be read from the storage."))?;
    Ok(HttpResponse::Ok()
        // As bytes whatever it is, and in a sandbox should a browser open it anyway.
        .insert_header((CONTENT_TYPE, "application/octet-stream"))
        .insert_header((CONTENT_DISPOSITION, disposition(&attachment.file_name)))
        .insert_header(("Content-Security-Policy", "sandbox; default-src 'none'"))
        .insert_header(("Cache-Control", "private, no-store"))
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
), security(("session" = [])))]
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
