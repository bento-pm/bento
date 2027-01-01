//! Notifications put off until later, and reminders on issues (ADR-0058). Each one only reaches their own.

use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, delete, get, post, put};
use bento_api::{Notification, Problem, Snooze};
use bento_domain::{NotificationId, Workspace, WorkspaceId};
use chrono::{DateTime, Utc};

use super::inbox::{LIMIT, body, list, refusal};
use super::issues::find;
use super::teams::own_workspace;
use super::{Answer, Refusal};
use crate::Stores;

const UNTIL_INVALID: &str = "The time must look like 2026-12-31T09:00:00+01:00.";
const UNTIL_PAST: &str = "Choose a time in the future.";

fn until(snooze: &Snooze) -> Result<DateTime<Utc>, Refusal> {
    let at = DateTime::parse_from_rfc3339(&snooze.until).map_err(|_| Refusal::invalid(UNTIL_INVALID))?.to_utc();
    if at > Utc::now() { Ok(at) } else { Err(Refusal::invalid(UNTIL_PAST)) }
}

async fn snoozed(stores: &Stores, workspace: &Workspace) -> Answer<Vec<Notification>> {
    let list = stores.inbox.snoozed(workspace.id, workspace.member, LIMIT).await.map_err(|e| refusal(&e))?;
    Ok(Json(list.into_iter().map(body).collect()))
}

/// Read what one snoozed
///
/// The notifications put off, and the reminders to come.
#[utoipa::path(tag = "inbox", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "The first to come back first, 200 at most", body = Vec<Notification>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/notifications/snoozed")]
pub async fn read_snoozed(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Notification>> {
    snoozed(&stores, &own_workspace(&req, &stores, *id).await?).await
}

/// Snooze a notification
///
/// It leaves the inbox, and comes back unread within a minute of that time. Until then it is not sent by email. One
/// already snoozed, or a reminder, is moved to that time.
#[utoipa::path(tag = "inbox", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("notification" = String, Path, description = "Id of the notification"),
), responses(
    (status = 200, description = "The inbox", body = Vec<Notification>),
    (status = 404, description = "Not theirs, or archived", body = Problem),
    (status = 422, description = "Not a time in the future", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/notifications/{notification}/snooze")]
pub async fn snooze_notification(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, NotificationId)>,
    body: Json<Snooze>,
) -> Answer<Vec<Notification>> {
    let (id, notification) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let until = until(&body)?;
    stores.inbox.snooze(id, workspace.member, notification, Some(until)).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}

/// Bring a snoozed notification back now
///
/// It is unread in the inbox. To cancel a reminder, take the notification out of the inbox instead.
#[utoipa::path(tag = "inbox", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("notification" = String, Path, description = "Id of the notification"),
), responses(
    (status = 200, description = "The inbox", body = Vec<Notification>),
    (status = 404, description = "Not one they snoozed", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/notifications/{notification}/snooze")]
pub async fn unsnooze_notification(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, NotificationId)>,
) -> Answer<Vec<Notification>> {
    let (id, notification) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    stores.inbox.snooze(id, workspace.member, notification, None).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}

/// Set a reminder on an issue
///
/// A notification about it arrives in one's inbox within a minute of that time, if they may still see the issue.
#[utoipa::path(tag = "inbox", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "What they snoozed, this reminder included", body = Vec<Notification>),
    (status = 404, description = "No such issue", body = Problem),
    (status = 422, description = "Not a time in the future", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/reminders")]
pub async fn set_reminder(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    body: Json<Snooze>,
) -> Answer<Vec<Notification>> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, _, _) = find(&stores, &workspace, &name).await?;
    let at = until(&body)?;
    stores.inbox.remind(id, workspace.member, issue.id, at).await.map_err(|e| refusal(&e))?;
    snoozed(&stores, &workspace).await
}
