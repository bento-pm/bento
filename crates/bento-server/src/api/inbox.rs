//! What someone is told about (ADR-0007), and the issues they follow. Each one only reaches their own.

use actix_web::web::{Data, Json, Path, Query};
use actix_web::{HttpRequest, delete, get, patch, put};
use bento_api::{
    AttentionKind, AttentionPage, Notification, NotificationActor, NotificationIssue, NotificationKind, Problem,
    ReadChange, Subscription, ToReview,
};
use bento_domain::ports::StoreError;
use bento_domain::{AgentSessionId, AttentionItem, Kind, NotificationId, Workspace, WorkspaceId};
use serde::Deserialize;

use super::issues::{date, find};
use super::links::to_api;
use super::teams::{category, not_found, own_workspace};
use super::{Answer, Refusal};
use crate::{Stores, auth};

/// The inbox shows the last ones; older ones wait until these are archived.
pub(super) const LIMIT: u16 = 200;
const ATTENTION_PAGE: usize = 50;
const CURSOR_INVALID: &str = "Send `after` as the `next` of a page gave it.";

pub(super) fn refusal(e: &StoreError) -> Refusal {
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
        Kind::MergeRefused => NotificationKind::MergeRefused,
        Kind::SlaNear => NotificationKind::SlaNear,
        Kind::BudgetNear => NotificationKind::BudgetNear,
        Kind::Mentioned => NotificationKind::Mentioned,
        Kind::SlaMissed => NotificationKind::SlaMissed,
        Kind::Reminder => NotificationKind::Reminder,
    }
}

pub(super) fn body(n: bento_domain::Notification) -> Notification {
    let named = |name: &str| n.payload.get(name).and_then(|value| value.as_str()).map(str::to_owned);
    Notification {
        id: n.id.to_string(),
        kind: kind(n.kind),
        from: named("from"),
        to: named("to"),
        actor: n.actor.map(actor),
        issue: n.issue.map(issue),
        comment: n.comment,
        created_at: date(n.created_at),
        read_at: n.read_at.map(date),
        snoozed_until: n.snoozed_until.map(date),
        returned_at: n.returned_at.map(date),
    }
}

/// Reads them again, so the answer shows what was really saved.
pub(super) async fn list(stores: &Stores, workspace: &Workspace) -> Answer<Vec<Notification>> {
    let list = stores.inbox.notifications(workspace.id, workspace.member, LIMIT).await.map_err(|e| refusal(&e))?;
    Ok(Json(list.into_iter().map(body).collect()))
}

fn actor(a: bento_domain::Actor) -> NotificationActor {
    NotificationActor {
        id: a.member.to_string(),
        avatar: a.user.zip(a.avatar_key).map(|(user, key)| auth::avatar_path(user, &key)),
        name: a.name,
    }
}

fn issue(i: bento_domain::IssueSummary) -> NotificationIssue {
    NotificationIssue {
        id: i.id.to_string(),
        identifier: i.identifier,
        title: i.title,
        state: i.state,
        category: category(i.category),
        color: i.color,
    }
}

fn cursor(item: &AttentionItem) -> String {
    let (class, since, id) = item.rank();
    format!("{class}_{since}_{id}")
}

fn place(cursor: &str) -> Option<(u8, i64, uuid::Uuid)> {
    let mut parts = cursor.splitn(3, '_');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

async fn waiting(stores: &Stores, workspace: &Workspace, after: Option<&str>) -> Answer<AttentionPage> {
    let after = after.map(|after| place(after).ok_or_else(|| Refusal::invalid(CURSOR_INVALID))).transpose()?;
    let all = stores.inbox.attention(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    let count = all.len();
    let mut left = all.into_iter().filter(|item| after.is_none_or(|after| item.rank() > after)).peekable();
    let page: Vec<AttentionItem> = left.by_ref().take(ATTENTION_PAGE).collect();
    let next = left.peek().and(page.last()).map(cursor);
    Ok(Json(AttentionPage { items: page.into_iter().map(shown).collect::<Result<_, _>>()?, count, next }))
}

pub(super) fn shown(item: AttentionItem) -> Result<bento_api::AttentionItem, Refusal> {
    let review = item.review.map(|review| {
        Ok::<_, Refusal>(ToReview {
            url: review.url,
            title: review.title,
            head: review.head,
            ci_status: to_api(review.ci_status.as_str())?,
            ci_url: review.ci_url,
            diff_bytes: review.diff_bytes,
        })
    });
    Ok(bento_api::AttentionItem {
        id: item.id.to_string(),
        kind: match item.kind {
            bento_domain::AttentionKind::Answer => AttentionKind::Answer,
            bento_domain::AttentionKind::Review => AttentionKind::Review,
            bento_domain::AttentionKind::Failed => AttentionKind::Failed,
        },
        since: date(item.since),
        issue: issue(item.issue),
        session: item.session.map(|s| s.to_string()),
        agent: item.agent.map(actor),
        question: item.question,
        choices: item.choices,
        summary: item.summary,
        review: review.transpose()?,
        criteria: item.criteria,
        proved: item.proved,
        cost_micros: item.cost_micros,
    })
}

#[derive(Deserialize)]
pub struct AttentionQuery {
    after: Option<String>,
}

/// Read what needs one's attention
///
/// The questions of agents they may answer, the merge requests to review, and their runs that failed: what is so now,
/// where the inbox says what happened. An item leaves once someone deals with it.
#[utoipa::path(tag = "inbox", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("after" = Option<String>, Query, description = "The `next` of the page before"),
), responses(
    (status = 200, description = "Answers first, then the reviews whose CI is green, then the rest", body = AttentionPage),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "`after` is not one of a page", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/attention")]
pub async fn read_attention(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    query: Query<AttentionQuery>,
) -> Answer<AttentionPage> {
    waiting(&stores, &own_workspace(&req, &stores, *id).await?, query.after.as_deref()).await
}

/// Dismiss a run that failed
///
/// It no longer needs their attention. The run itself does not change.
#[utoipa::path(tag = "inbox", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("session" = String, Path, description = "Id of the session"),
), responses(
    (status = 200, description = "What is left, its first page", body = AttentionPage),
    (status = 404, description = "Not a session of theirs that failed", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/attention/{session}")]
pub async fn dismiss_failure(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, AgentSessionId)>,
) -> Answer<AttentionPage> {
    let (id, session) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    stores.inbox.dismiss(id, workspace.member, session).await.map_err(|e| refusal(&e))?;
    waiting(&stores, &workspace, None).await
}

/// Read one's inbox
#[utoipa::path(tag = "inbox", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Neither archived nor snoozed, the last first, 200 at most", body = Vec<Notification>),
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
