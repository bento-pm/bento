//! Comments. Whoever sees an issue reads them; only the members of its team write, and only the author changes
//! one.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, delete, get, patch, post};
use bento_api::{Comment, CommentChange, NewComment, Problem, rules};
use bento_domain::ports::StoreError;
use bento_domain::{CommentId, Workspace, WorkspaceId};
use uuid::Uuid;

use super::issues::{date, find, members_only};
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal};
use crate::Stores;
use crate::storage::Storage;

const TRASHED: &str = "This issue is in the trash.";
const NOT_YOURS: &str = "Only its author can change a comment.";
const PARENT_INVALID: &str = "This comment cannot be answered: it is a reply, or it was deleted.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Invalid(what) if what == "parent" => Refusal::invalid(PARENT_INVALID),
        e => Refusal::failed(e),
    }
}

pub(super) fn body(comment: bento_domain::Comment) -> Comment {
    Comment {
        id: comment.id.to_string(),
        issue: comment.issue.to_string(),
        parent: comment.parent.map(|parent| parent.to_string()),
        author: comment.author.to_string(),
        body: comment.body,
        created_at: date(comment.created_at),
        edited_at: comment.edited_at.map(date),
        deleted_at: comment.deleted_at.map(date),
    }
}

/// A comment as the log of changes tells it.
pub(super) fn logged(id: Uuid, payload: &serde_json::Value) -> Option<Comment> {
    let text = |name: &str| payload.get(name)?.as_str().map(str::to_owned);
    let date = |name: &str| {
        let at: chrono::DateTime<chrono::Utc> = serde_json::from_value(payload.get(name)?.clone()).ok()?;
        Some(date(at))
    };
    Some(Comment {
        id: id.to_string(),
        issue: text("issue")?,
        parent: text("parent"),
        author: text("author")?,
        body: text("body")?,
        created_at: date("created_at")?,
        edited_at: date("edited_at"),
        deleted_at: date("deleted_at"),
    })
}

fn text(body: &str) -> Result<String, Refusal> {
    let body = body.trim();
    if rules::valid_comment(body) { Ok(body.to_owned()) } else { Err(Refusal::invalid(rules::COMMENT_INVALID)) }
}

/// An issue that is out of the trash.
async fn open_issue(stores: &Stores, workspace: &Workspace, name: &str) -> Result<bento_domain::Issue, Refusal> {
    let (issue, ..) = find(stores, workspace, name).await?;
    if issue.trashed_at.is_some() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, TRASHED));
    }
    Ok(issue)
}

/// One of their own comments, on this issue.
pub(super) async fn own(stores: &Stores, workspace: &Workspace, name: &str, id: Uuid) -> Result<CommentId, Refusal> {
    let issue = open_issue(stores, workspace, name).await?;
    let comment = stores.comments.read(workspace.id, CommentId(id)).await.map_err(|e| refusal(&e))?;
    if comment.issue != issue.id || comment.deleted_at.is_some() {
        return Err(not_found());
    }
    if comment.author != workspace.member {
        return Err(Refusal::new(StatusCode::FORBIDDEN, NOT_YOURS));
    }
    Ok(comment.id)
}

async fn answer(stores: &Stores, workspace: WorkspaceId, id: CommentId) -> Answer<Comment> {
    Ok(Json(body(stores.comments.read(workspace, id).await.map_err(|e| refusal(&e))?)))
}

/// Read the comments of an issue
#[utoipa::path(tag = "comments", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "The oldest first. A deleted comment that was answered is kept, without its text", body = Vec<Comment>),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/comments")]
pub async fn read_comments(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<Vec<Comment>> {
    let (id, name) = path.into_inner();
    list(&stores, &own_workspace(&req, &stores, id).await?, &name).await
}

pub(super) async fn list(stores: &Stores, workspace: &Workspace, name: &str) -> Answer<Vec<Comment>> {
    let (issue, ..) = find(stores, workspace, name).await?;
    let list = stores.comments.list(workspace.id, issue.id).await.map_err(|e| refusal(&e))?;
    Ok(Json(list.into_iter().map(body).collect()))
}

/// Comment an issue, or answer a comment
#[utoipa::path(tag = "comments", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Written", body = Comment),
    (status = 403, description = "Not a member of this team, or the issue is in the trash", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
    (status = 422, description = "Empty, too long, or an answer to a reply", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/comments")]
pub async fn create_comment(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    new: Json<NewComment>,
) -> Answer<Comment> {
    let (id, name) = path.into_inner();
    create(&stores, &own_workspace(&req, &stores, id).await?, &name, &new).await
}

pub(super) async fn create(stores: &Stores, workspace: &Workspace, name: &str, new: &NewComment) -> Answer<Comment> {
    let (_, _, team) = find(stores, workspace, name).await?;
    members_only(&team)?;
    let issue = open_issue(stores, workspace, name).await?;
    let body = text(&new.body)?;
    let parent = match new.parent.as_deref() {
        Some(parent) => Some(CommentId(parent.parse().map_err(|_| Refusal::invalid(PARENT_INVALID))?)),
        None => None,
    };
    let id = workspace.id;
    let comment =
        stores.comments.create(id, workspace.member, issue.id, parent, &body).await.map_err(|e| refusal(&e))?;
    answer(stores, id, comment).await
}

/// Change the text of one's comment
#[utoipa::path(tag = "comments", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
    ("comment" = String, Path, description = "Id of the comment"),
), responses(
    (status = 200, description = "Changed", body = Comment),
    (status = 403, description = "Someone else's, or the issue is in the trash", body = Problem),
    (status = 404, description = "No such comment", body = Problem),
    (status = 422, description = "Empty, or too long", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/issues/{issue}/comments/{comment}")]
pub async fn change_comment(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String, Uuid)>,
    change: Json<CommentChange>,
) -> Answer<Comment> {
    let (id, name, comment) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let comment = own(&stores, &workspace, &name, comment).await?;
    let body = text(&change.body)?;
    stores.comments.edit(id, workspace.member, comment, &body).await.map_err(|e| refusal(&e))?;
    answer(&stores, id, comment).await
}

/// Delete one's comment
///
/// Its text is gone for good. If someone answered it, it stays in the thread, empty.
#[utoipa::path(tag = "comments", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
    ("comment" = String, Path, description = "Id of the comment"),
), responses(
    (status = 200, description = "Deleted", body = Comment),
    (status = 403, description = "Someone else's, or the issue is in the trash", body = Problem),
    (status = 404, description = "No such comment", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/issues/{issue}/comments/{comment}")]
pub async fn delete_comment(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    path: Path<(WorkspaceId, String, Uuid)>,
) -> Answer<Comment> {
    let (id, name, comment) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let comment = own(&stores, &workspace, &name, comment).await?;
    let files_gone = stores.comments.delete(id, workspace.member, comment).await.map_err(|e| refusal(&e))?;
    for file in files_gone {
        files.delete(&bento_domain::attachment_key(id, file)).await;
    }
    answer(&stores, id, comment).await
}
