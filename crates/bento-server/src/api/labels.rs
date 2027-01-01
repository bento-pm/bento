//! Labels and their groups. Whoever sees a team reads its labels; its members manage them, and the admins of the
//! workspace manage the shared ones.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, delete, get, patch, post};
use bento_api::{Label, LabelChange, LabelGroup, LabelGroupChange, Labels, NewLabel, NewLabelGroup, Problem, rules};
use bento_domain::ports::StoreError;
use bento_domain::{LabelDetails, LabelGroupId, LabelId, TeamId, Workspace, WorkspaceId};
use uuid::Uuid;

use super::teams::{not_found, own_workspace, seen};
use super::{Answer, Refusal};
use crate::Stores;

const TAKEN: &str = "This name is taken here.";
const GROUP_INVALID: &str = "The group must be of the same team as the label, or shared as it is.";
const GROUP_TAKEN: &str = "Some issue already holds another label of this group.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, TAKEN),
        StoreError::Invalid(what) if what == "group" => Refusal::invalid(GROUP_INVALID),
        StoreError::Invalid(what) if what == "group_taken" => Refusal::new(StatusCode::CONFLICT, GROUP_TAKEN),
        e => Refusal::failed(e),
    }
}

pub(super) fn label(label: bento_domain::Label) -> Label {
    Label {
        id: label.id.to_string(),
        team: label.team.map(|team| team.to_string()),
        group: label.details.group.map(|group| group.to_string()),
        name: label.details.name,
        color: label.details.color,
    }
}

fn group(group: bento_domain::LabelGroup) -> LabelGroup {
    LabelGroup { id: group.id.to_string(), team: group.team.map(|team| team.to_string()), name: group.name }
}

pub(super) fn name(name: &str) -> Result<String, Refusal> {
    let name = name.trim();
    if rules::valid_name(name) { Ok(name.to_owned()) } else { Err(Refusal::invalid(rules::NAME_INVALID)) }
}

pub(super) fn color(color: &str) -> Result<String, Refusal> {
    let color = color.trim().to_ascii_lowercase();
    if rules::valid_hex_color(&color) { Ok(color) } else { Err(Refusal::invalid(rules::COLOR_INVALID)) }
}

fn group_id(text: &str) -> Result<Uuid, Refusal> {
    Uuid::try_parse(text).map_err(|_| Refusal::invalid(GROUP_INVALID))
}

/// The shared ones are the admins' business; those of a team, its members'. A team unseen is a 404.
async fn may_manage(stores: &Stores, workspace: &Workspace, team: Option<TeamId>) -> Result<(), Refusal> {
    let allowed = match team {
        None => workspace.is_admin(),
        Some(team) => seen(stores, workspace, team).await?.joined,
    };
    if allowed {
        Ok(())
    } else if team.is_none() {
        Err(Refusal::new(StatusCode::FORBIDDEN, "Only the admins of the workspace manage the shared labels."))
    } else {
        Err(Refusal::new(StatusCode::FORBIDDEN, "Only the members of this team manage its labels."))
    }
}

/// A label they see: the shared ones, and those of the teams they see.
async fn visible_label(stores: &Stores, workspace: &Workspace, label: Uuid) -> Result<bento_domain::Label, Refusal> {
    let label = stores.labels.label(workspace.id, LabelId(label)).await.map_err(|e| refusal(&e))?;
    if let Some(team) = label.team {
        seen(stores, workspace, team).await?;
    }
    Ok(label)
}

async fn visible_group(
    stores: &Stores,
    workspace: &Workspace,
    group: Uuid,
) -> Result<bento_domain::LabelGroup, Refusal> {
    let group = stores.labels.group(workspace.id, LabelGroupId(group)).await.map_err(|e| refusal(&e))?;
    if let Some(team) = group.team {
        seen(stores, workspace, team).await?;
    }
    Ok(group)
}

/// Read the labels and their groups
#[utoipa::path(tag = "labels", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "The shared ones and those of the teams one sees", body = Labels),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/labels")]
pub async fn read_labels(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Labels> {
    all(&stores, &own_workspace(&req, &stores, *id).await?).await
}

/// Those they see, after a change.
pub(super) async fn all(stores: &Stores, workspace: &Workspace) -> Answer<Labels> {
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    let teams: Vec<TeamId> = teams.iter().map(|team| team.id).collect();
    let (groups, labels) = stores.labels.labels(workspace.id, &teams).await.map_err(|e| refusal(&e))?;
    Ok(Json(Labels {
        groups: groups.into_iter().map(group).collect(),
        labels: labels.into_iter().map(label).collect(),
    }))
}

/// Create a label
#[utoipa::path(tag = "labels", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Created", body = Label),
    (status = 403, description = "Not a member of the team, or not an admin for a shared one", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 409, description = "The name is taken there", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/labels")]
pub async fn create_label(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    new: Json<NewLabel>,
) -> Answer<Label> {
    create(&stores, &own_workspace(&req, &stores, *id).await?, new.into_inner()).await
}

pub(super) async fn create(stores: &Stores, workspace: &Workspace, new: NewLabel) -> Answer<Label> {
    let team =
        new.team.as_deref().map(|team| Uuid::try_parse(team).map(TeamId).map_err(|_| not_found())).transpose()?;
    may_manage(stores, workspace, team).await?;
    let details = LabelDetails {
        name: name(&new.name)?,
        color: color(&new.color)?,
        group: new.group.as_deref().map(group_id).transpose()?.map(LabelGroupId),
    };
    let label_id =
        stores.labels.create_label(workspace.id, workspace.member, team, &details).await.map_err(|e| refusal(&e))?;
    let saved = stores.labels.label(workspace.id, label_id).await.map_err(|e| refusal(&e))?;
    Ok(Json(label(saved)))
}

/// Change a label
#[utoipa::path(tag = "labels", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("label" = String, Path, description = "Id of the label"),
), responses(
    (status = 200, description = "Changed", body = Label),
    (status = 403, description = "Not a member of its team, or not an admin for a shared one", body = Problem),
    (status = 404, description = "No such label", body = Problem),
    (status = 409, description = "The name is taken there, or an issue holds another label of the group", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/labels/{label}")]
pub async fn change_label(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, Uuid)>,
    change: Json<LabelChange>,
) -> Answer<Label> {
    let (workspace, label_id) = path.into_inner();
    let workspace = own_workspace(&req, &stores, workspace).await?;
    let old = visible_label(&stores, &workspace, label_id).await?;
    may_manage(&stores, &workspace, old.team).await?;
    let details = LabelDetails {
        name: change.name.as_deref().map(name).transpose()?.unwrap_or(old.details.name),
        color: change.color.as_deref().map(color).transpose()?.unwrap_or(old.details.color),
        group: match &change.group {
            Some(group) => group.as_deref().map(group_id).transpose()?.map(LabelGroupId),
            None => old.details.group,
        },
    };
    stores.labels.change_label(workspace.id, workspace.member, old.id, &details).await.map_err(|e| refusal(&e))?;
    Ok(Json(label(stores.labels.label(workspace.id, old.id).await.map_err(|e| refusal(&e))?)))
}

/// Delete a label
///
/// It is taken off its issues too.
#[utoipa::path(tag = "labels", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("label" = String, Path, description = "Id of the label"),
), responses(
    (status = 200, description = "Deleted: the labels left", body = Labels),
    (status = 403, description = "Not a member of its team, or not an admin for a shared one", body = Problem),
    (status = 404, description = "No such label", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/labels/{label}")]
pub async fn delete_label(req: HttpRequest, stores: Data<Stores>, path: Path<(WorkspaceId, Uuid)>) -> Answer<Labels> {
    let (workspace, label_id) = path.into_inner();
    let workspace = own_workspace(&req, &stores, workspace).await?;
    let old = visible_label(&stores, &workspace, label_id).await?;
    may_manage(&stores, &workspace, old.team).await?;
    stores.labels.delete_label(workspace.id, workspace.member, old.id).await.map_err(|e| refusal(&e))?;
    all(&stores, &workspace).await
}

/// Create a group of labels
///
/// An issue holds one label of a group at most.
#[utoipa::path(tag = "labels", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Created", body = LabelGroup),
    (status = 403, description = "Not a member of the team, or not an admin for a shared one", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 409, description = "The name is taken there", body = Problem),
    (status = 422, description = "The name is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/label-groups")]
pub async fn create_label_group(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    new: Json<NewLabelGroup>,
) -> Answer<LabelGroup> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    let team =
        new.team.as_deref().map(|team| Uuid::try_parse(team).map(TeamId).map_err(|_| not_found())).transpose()?;
    may_manage(&stores, &workspace, team).await?;
    let name = name(&new.name)?;
    let group_id =
        stores.labels.create_group(workspace.id, workspace.member, team, &name).await.map_err(|e| refusal(&e))?;
    Ok(Json(group(stores.labels.group(workspace.id, group_id).await.map_err(|e| refusal(&e))?)))
}

/// Rename a group of labels
#[utoipa::path(tag = "labels", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("group" = String, Path, description = "Id of the group"),
), responses(
    (status = 200, description = "Renamed", body = LabelGroup),
    (status = 403, description = "Not a member of its team, or not an admin for a shared one", body = Problem),
    (status = 404, description = "No such group", body = Problem),
    (status = 409, description = "The name is taken there", body = Problem),
    (status = 422, description = "The name is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/label-groups/{group}")]
pub async fn rename_label_group(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, Uuid)>,
    change: Json<LabelGroupChange>,
) -> Answer<LabelGroup> {
    let (workspace, group_id) = path.into_inner();
    let workspace = own_workspace(&req, &stores, workspace).await?;
    let old = visible_group(&stores, &workspace, group_id).await?;
    may_manage(&stores, &workspace, old.team).await?;
    let name = name(&change.name)?;
    stores.labels.rename_group(workspace.id, workspace.member, old.id, &name).await.map_err(|e| refusal(&e))?;
    Ok(Json(group(stores.labels.group(workspace.id, old.id).await.map_err(|e| refusal(&e))?)))
}

/// Delete a group of labels
///
/// Its labels stay, out of any group.
#[utoipa::path(tag = "labels", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("group" = String, Path, description = "Id of the group"),
), responses(
    (status = 200, description = "Deleted: the labels left", body = Labels),
    (status = 403, description = "Not a member of its team, or not an admin for a shared one", body = Problem),
    (status = 404, description = "No such group", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/label-groups/{group}")]
pub async fn delete_label_group(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, Uuid)>,
) -> Answer<Labels> {
    let (workspace, group_id) = path.into_inner();
    let workspace = own_workspace(&req, &stores, workspace).await?;
    let old = visible_group(&stores, &workspace, group_id).await?;
    may_manage(&stores, &workspace, old.team).await?;
    stores.labels.delete_group(workspace.id, workspace.member, old.id).await.map_err(|e| refusal(&e))?;
    all(&stores, &workspace).await
}
