//! Archives of a whole workspace (#245, ADR-0024). Only its admins, signed in, ask for them and download them.

use actix_web::http::StatusCode;
use actix_web::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE, LOCATION};
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, HttpResponse, get, post};
use bento_api::{ExportStatus, NewExport, Problem, WorkspaceExport};
use bento_domain::ports::StoreError;
use bento_domain::{Export, ExportId, WorkspaceId, export_key};

use super::issues::date;
use super::members::admin;
use super::teams::not_found;
use super::{Answer, Refusal};
use crate::Stores;
use crate::export::ExportQueue;
use crate::storage::Storage;

const ONE_AT_A_TIME: &str = "An export of this workspace is already being made.";
const READ_FAILED: &str = "The file storage did not give the archive. Try again, or ask for a new export.";

fn body(export: Export) -> WorkspaceExport {
    WorkspaceExport {
        id: export.id.to_string(),
        status: match export.status {
            bento_domain::ExportStatus::Queued => ExportStatus::Queued,
            bento_domain::ExportStatus::Running => ExportStatus::Running,
            bento_domain::ExportStatus::Done => ExportStatus::Done,
            bento_domain::ExportStatus::Failed => ExportStatus::Failed,
        },
        requested_by: export.requested_by.to_string(),
        created_at: date(export.created_at),
        finished_at: export.finished_at.map(date),
        expires_at: export.expires_at.map(date),
        size: export.size,
        error: export.error,
    }
}

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(e),
    }
}

/// List the exports of the workspace
#[utoipa::path(tag = "exports", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Those not expired, the last first", body = Vec<WorkspaceExport>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/exports")]
pub async fn read_exports(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
) -> Answer<Vec<WorkspaceExport>> {
    admin(&req, &stores, *id).await?;
    let list = stores.exports.exports(*id).await.map_err(|e| refusal(&e))?;
    Ok(Json(list.into_iter().map(body).collect()))
}

/// Export the whole workspace
///
/// Queues an archive of everything in it, private teams included: a JSON file per kind of thing, the docs as
/// Markdown and the attachments' files (docs/export.md). The server makes it in the background; it can then be
/// downloaded for 7 days.
#[utoipa::path(tag = "exports", params(("id" = String, Path, description = "Id of the workspace")), request_body = NewExport, responses(
    (status = 200, description = "Queued", body = WorkspaceExport),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 409, description = "Another one is queued or being made", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/exports")]
pub async fn create_export(
    req: HttpRequest,
    stores: Data<Stores>,
    queue: Data<ExportQueue>,
    id: Path<WorkspaceId>,
    _: Json<NewExport>,
) -> Answer<WorkspaceExport> {
    let workspace = admin(&req, &stores, *id).await?;
    let export = stores.exports.request_export(*id, workspace.member).await.map_err(|e| match e {
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, ONE_AT_A_TIME),
        e => Refusal::failed(&e),
    })?;
    queue.wake();
    Ok(Json(body(export)))
}

/// Download the archive of an export
#[utoipa::path(tag = "exports", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("export" = String, Path, description = "Id of the export"),
), responses(
    (status = 200, description = "The `.tar.gz`", content_type = "application/gzip"),
    (status = 303, description = "Where to get it: a link to the bucket, signed for 5 minutes, when direct downloads are on"),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such export, not made yet, or expired", body = Problem),
    (status = 502, description = "The file storage did not give it", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/exports/{export}/archive")]
pub async fn download_export(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    path: Path<(WorkspaceId, ExportId)>,
) -> Result<HttpResponse, Refusal> {
    let (id, export) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    let export = stores.exports.export(id, export).await.map_err(|e| refusal(&e))?;
    if export.status != bento_domain::ExportStatus::Done {
        return Err(not_found());
    }
    let key = export_key(id, export.id);
    let name = format!("bento-{}-{}.tar.gz", workspace.url_key, export.created_at.format("%Y-%m-%d"));
    let disposition = format!("attachment; filename=\"{name}\"");
    match files.store().download_url(&key, &disposition).await {
        Ok(Some(url)) => {
            return Ok(HttpResponse::SeeOther()
                .insert_header((LOCATION, url))
                .insert_header(("Cache-Control", "private, no-store"))
                .finish());
        }
        Ok(None) => {}
        Err(e) => tracing::warn!("export {key}: no signed link: {e}"),
    }
    let data = files.store().get_stream(&key).await.map_err(|e| {
        tracing::warn!("export {key}: {e}");
        Refusal::new(StatusCode::BAD_GATEWAY, READ_FAILED)
    })?;
    Ok(HttpResponse::Ok()
        .insert_header((CONTENT_TYPE, "application/gzip"))
        .insert_header((CONTENT_DISPOSITION, disposition))
        .insert_header(("Cache-Control", "private, no-store"))
        .no_chunking(u64::try_from(export.size.unwrap_or_default()).unwrap_or_default())
        .streaming(data))
}
