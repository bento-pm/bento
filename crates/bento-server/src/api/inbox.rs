//! What someone is told about (ADR-0007), and the issues they follow. Each one only reaches their own.

use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, delete, get, patch, put};
use bento_api::{
    Notification, NotificationActor, NotificationIssue, NotificationKind, Problem, ReadChange, Subscription,
};
use bento_domain::ports::StoreError;
use bento_domain::{Kind, NotificationId, Workspace, WorkspaceId};

use super::issues::{date, find};
use super::teams::{category, not_found, own_workspace};
use super::{Answer, Refusal};
use crate::{Stores, auth};

/// The inbox shows the last ones; older ones wait until these are archived.
const LIMIT: u16 = 200;

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(e),
    }
}

fn kind(kind: Kind) -> NotificationKind {
    match kind {
        Kind::Assigned => NotificationKind::Assigned,
        Kind::Commented => NotificationKind::Commented,
        Kind::StateChanged => NotificationKind::StateChanged,
        Kind::AutoClosed => NotificationKind::AutoClosed,
        Kind::AnswerWanted => NotificationKind::AnswerWanted,
        Kind::ReviewWanted => NotificationKind::ReviewWanted,
        Kind::SlaNear => NotificationKind::SlaNear,
        Kind::SlaMissed => NotificationKind::SlaMissed,
    }
}

fn body(n: bento_domain::Notification) -> Notification {
    let named = |name: &str| n.payload.get(name).and_then(|value| value.as_str()).map(str::to_owned);
    Notification {
        id: n.id.to_string(),
        kind: kind(n.kind),
        from: named("from"),
        to: named("to"),
        actor: n.actor.map(|a| NotificationActor {
            id: a.member.to_string(),
            avatar: a.user.zip(a.avatar_key).map(|(user, key)| auth::avatar_path(user, &key)),
            name: a.name,
        }),
        issue: n.issue.map(|i| NotificationIssue {
            id: i.id.to_string(),
            identifier: i.identifier,
            title: i.title,
            state: i.state,
            category: category(i.category),
            color: i.color,
        }),
        comment: n.comment,
        created_at: date(n.created_at),
        read_at: n.read_at.map(date),
    }
}

/// Reads them again, so the answer shows what was really saved.
pub(super) async fn list(stores: &Stores, workspace: &Workspace) -> Answer<Vec<Notification>> {
    let list = stores.inbox.notifications(workspace.id, workspace.member, LIMIT).await.map_err(|e| refusal(&e))?;
    Ok(Json(list.into_iter().map(body).collect()))
}

/// Read one's inbox
#[utoipa::path(tag = "inbox", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Not archived, the last first, 200 at most", body = Vec<Notification>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/notifications")]
pub async fn read_inbox(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Notification>> {
    list(&stores, &own_workspace(&req, &stores, *id).await?).await
}

/// Mark everything in one's inbox as read
#[utoipa::path(tag = "inbox", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "The inbox", body = Vec<Notification>),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/notifications/read")]
pub async fn read_all(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Notification>> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    stores.inbox.read_all(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}

/// Mark a notification as read, or unread
#[utoipa::path(tag = "inbox", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("notification" = String, Path, description = "Id of the notification"),
), responses(
    (status = 200, description = "The inbox", body = Vec<Notification>),
    (status = 404, description = "Not in their inbox", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/notifications/{notification}")]
pub async fn change_notification(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, NotificationId)>,
    body: Json<ReadChange>,
) -> Answer<Vec<Notification>> {
    let (id, notification) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    stores.inbox.set_read(id, workspace.member, notification, body.read).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}

/// Take a notification out of one's inbox
#[utoipa::path(tag = "inbox", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("notification" = String, Path, description = "Id of the notification"),
), responses(
    (status = 200, description = "The inbox", body = Vec<Notification>),
    (status = 404, description = "Not in their inbox", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/notifications/{notification}")]
pub async fn archive_notification(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, NotificationId)>,
) -> Answer<Vec<Notification>> {
    let (id, notification) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    stores.inbox.archive(id, workspace.member, notification).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}

/// Whether one follows an issue
///
/// Its creator, its assignee and who commented follow it until they stop.
#[utoipa::path(tag = "inbox", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Whether they follow it", body = Subscription),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/subscription")]
pub async fn read_subscription(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<Subscription> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, _, _) = find(&stores, &workspace, &name).await?;
    let subscribed = stores.inbox.subscribed(id, workspace.member, issue.id).await.map_err(|e| refusal(&e))?;
    Ok(Json(Subscription { subscribed }))
}

/// Follow an issue, or stop
#[utoipa::path(tag = "inbox", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Saved", body = Subscription),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/issues/{issue}/subscription")]
pub async fn change_subscription(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    body: Json<Subscription>,
) -> Answer<Subscription> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, _, _) = find(&stores, &workspace, &name).await?;
    stores.inbox.subscribe(id, workspace.member, issue.id, body.subscribed).await.map_err(|e| refusal(&e))?;
    Ok(Json(Subscription { subscribed: body.subscribed }))
}
