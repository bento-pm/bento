//! How a project goes, as its people say it (ADR-0056). Whoever sees the project reads; its lead and those who may
//! change it write; only the author changes or deletes one.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, delete, get, patch, post};
use bento_api::{Health, NewProjectUpdate, Problem, ProjectUpdate, ProjectUpdateChange, rules};
use bento_domain::ports::StoreError;
use bento_domain::{ProjectId, ProjectUpdateId, Workspace, WorkspaceId};

use super::issues::date;
use super::projects::{may_change, visible};
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal};
use crate::Stores;

const NOT_YOURS: &str = "Only its author can change an update.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(e),
    }
}

pub(super) fn health_of(health: bento_domain::Health) -> Health {
    match health {
        bento_domain::Health::OnTrack => Health::OnTrack,
        bento_domain::Health::AtRisk => Health::AtRisk,
        bento_domain::Health::OffTrack => Health::OffTrack,
    }
}

fn health(health: Health) -> bento_domain::Health {
    match health {
        Health::OnTrack => bento_domain::Health::OnTrack,
        Health::AtRisk => bento_domain::Health::AtRisk,
        Health::OffTrack => bento_domain::Health::OffTrack,
    }
}

fn body(update: bento_domain::ProjectUpdate) -> ProjectUpdate {
    ProjectUpdate {
        id: update.id.to_string(),
        project: update.project.to_string(),
        author: update.author.to_string(),
        health: health_of(update.health),
        body: update.body,
        created_at: date(update.created_at),
        edited_at: update.edited_at.map(date),
    }
}

fn text(body: &str) -> Result<&str, Refusal> {
    let body = body.trim();
    if rules::valid_comment(body) && !body.contains('\0') {
        Ok(body)
    } else {
        Err(Refusal::invalid(rules::PROJECT_UPDATE_INVALID))
    }
}

/// One of their own updates, of a project they still see.
async fn own(
    stores: &Stores,
    workspace: &Workspace,
    id: ProjectUpdateId,
) -> Result<bento_domain::ProjectUpdate, Refusal> {
    let update = stores.project_updates.project_update(workspace.id, id).await.map_err(|e| refusal(&e))?;
    visible(stores, workspace, update.project).await?;
    if update.author == workspace.member { Ok(update) } else { Err(Refusal::new(StatusCode::FORBIDDEN, NOT_YOURS)) }
}

async fn answer(stores: &Stores, workspace: &Workspace, id: ProjectUpdateId) -> Answer<ProjectUpdate> {
    Ok(Json(body(stores.project_updates.project_update(workspace.id, id).await.map_err(|e| refusal(&e))?)))
}

/// List the updates of a project
#[utoipa::path(tag = "projects", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("project" = String, Path, description = "Id of the project"),
), responses(
    (status = 200, description = "The latest first: its health is that of the project", body = Vec<ProjectUpdate>),
    (status = 404, description = "No such project", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/projects/{project}/updates")]
pub async fn read_project_updates(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectId)>,
) -> Answer<Vec<ProjectUpdate>> {
    let (id, project) = path.into_inner();
    list(&stores, &own_workspace(&req, &stores, id).await?, project).await
}

pub(super) async fn list(stores: &Stores, workspace: &Workspace, project: ProjectId) -> Answer<Vec<ProjectUpdate>> {
    visible(stores, workspace, project).await?;
    let list = stores.project_updates.project_updates(workspace.id, project).await.map_err(|e| refusal(&e))?;
    Ok(Json(list.into_iter().map(body).collect()))
}

/// Post an update on a project
///
/// How it goes: a health, which becomes that of the project, and a text. For its lead, and the members who may change it.
#[utoipa::path(tag = "projects", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("project" = String, Path, description = "Id of the project"),
), responses(
    (status = 200, description = "Posted", body = ProjectUpdate),
    (status = 403, description = "A guest who does not lead it", body = Problem),
    (status = 404, description = "No such project", body = Problem),
    (status = 422, description = "A text that is empty or too long", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/projects/{project}/updates")]
pub async fn create_project_update(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectId)>,
    new: Json<NewProjectUpdate>,
) -> Answer<ProjectUpdate> {
    let (id, project) = path.into_inner();
    create(&stores, &own_workspace(&req, &stores, id).await?, project, &new).await
}

pub(super) async fn create(
    stores: &Stores,
    workspace: &Workspace,
    project: ProjectId,
    new: &NewProjectUpdate,
) -> Answer<ProjectUpdate> {
    let (read, ..) = visible(stores, workspace, project).await?;
    if read.details.lead != Some(workspace.member) {
        may_change(workspace)?;
    }
    let (how, text) = (health(new.health), text(&new.body)?);
    let id = stores
        .project_updates
        .post_project_update(workspace.id, workspace.member, project, how, text)
        .await
        .map_err(|e| refusal(&e))?;
    answer(stores, workspace, id).await
}

/// Change one's update
#[utoipa::path(tag = "projects", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("update" = String, Path, description = "Id of the update"),
), responses(
    (status = 200, description = "Changed", body = ProjectUpdate),
    (status = 403, description = "Someone else's", body = Problem),
    (status = 404, description = "No such update", body = Problem),
    (status = 422, description = "A text that is empty or too long", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/project-updates/{update}")]
pub async fn change_project_update(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectUpdateId)>,
    change: Json<ProjectUpdateChange>,
) -> Answer<ProjectUpdate> {
    let (id, update) = path.into_inner();
    change_one(&stores, &own_workspace(&req, &stores, id).await?, update, &change).await
}

pub(super) async fn change_one(
    stores: &Stores,
    workspace: &Workspace,
    id: ProjectUpdateId,
    change: &ProjectUpdateChange,
) -> Answer<ProjectUpdate> {
    let old = own(stores, workspace, id).await?;
    let how = change.health.map_or(old.health, health);
    let text = change.body.as_deref().map(text).transpose()?.unwrap_or(&old.body);
    stores
        .project_updates
        .edit_project_update(workspace.id, workspace.member, id, how, text)
        .await
        .map_err(|e| refusal(&e))?;
    answer(stores, workspace, id).await
}

/// Delete one's update
///
/// For good. The one before gives the health of the project again.
#[utoipa::path(tag = "projects", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("update" = String, Path, description = "Id of the update"),
), responses(
    (status = 200, description = "Deleted: those left, the latest first", body = Vec<ProjectUpdate>),
    (status = 403, description = "Someone else's", body = Problem),
    (status = 404, description = "No such update", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/project-updates/{update}")]
pub async fn delete_project_update(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectUpdateId)>,
) -> Answer<Vec<ProjectUpdate>> {
    let (id, update) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let project = own(&stores, &workspace, update).await?.project;
    stores.project_updates.delete_project_update(id, workspace.member, update).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace, project).await
}
