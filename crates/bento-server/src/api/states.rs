//! The states of a team, edited by its members and the admins of the workspace (ADR-0051).

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path, Query};
use actix_web::{HttpRequest, delete, patch, post};
use bento_api::{NewWorkflowState, Problem, StateCategory, StateRole, WorkflowState, WorkflowStateChange};
use bento_domain::ports::StoreError;
use bento_domain::{TeamId, WorkflowStateId, Workspace, WorkspaceId};
use serde::Deserialize;
use uuid::Uuid;

use super::labels::{color, name};
use super::teams::{category, may_change, not_found, own_workspace, seen};
use super::{Answer, Refusal};
use crate::Stores;

const TAKEN: &str = "The team already has a status with this name.";
const LAST: &str = "A team keeps at least one status in each category.";
const TO_INVALID: &str = "Say where its issues go: another status of the team.";
const ROLE_INVALID: &str = "Reviews go to a started status, and merged issues to a completed one.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, TAKEN),
        StoreError::Invalid(what) if what == "last" => Refusal::new(StatusCode::CONFLICT, LAST),
        StoreError::Invalid(what) if what == "to" => Refusal::invalid(TO_INVALID),
        StoreError::Invalid(what) if what == "role" => Refusal::invalid(ROLE_INVALID),
        e => Refusal::failed(e),
    }
}

fn kind(category: StateCategory) -> bento_domain::StateCategory {
    match category {
        StateCategory::Backlog => bento_domain::StateCategory::Backlog,
        StateCategory::Unstarted => bento_domain::StateCategory::Unstarted,
        StateCategory::Started => bento_domain::StateCategory::Started,
        StateCategory::Completed => bento_domain::StateCategory::Completed,
        StateCategory::Canceled => bento_domain::StateCategory::Canceled,
    }
}

pub(super) async fn all(stores: &Stores, workspace: WorkspaceId, team: TeamId) -> Answer<Vec<WorkflowState>> {
    let states = stores.teams.states(workspace, team).await.map_err(|e| refusal(&e))?;
    let states = states.into_iter().map(|state| WorkflowState {
        id: state.id.to_string(),
        name: state.name,
        category: category(state.category),
        color: state.color,
        role: state.role.map(|role| match role {
            bento_domain::StateRole::Review => StateRole::Review,
            bento_domain::StateRole::Done => StateRole::Done,
        }),
    });
    Ok(Json(states.collect()))
}

/// Whoever changes the settings of the team, but its guests: the states are every list's.
async fn editor(req: &HttpRequest, stores: &Stores, id: WorkspaceId, team: TeamId) -> Result<Workspace, Refusal> {
    let workspace = own_workspace(req, stores, id).await?;
    let team = seen(stores, &workspace, team).await?;
    if workspace.is_guest() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, "Guests cannot change the statuses of a team."));
    }
    may_change(&workspace, &team)?;
    Ok(workspace)
}

/// Add a state to a team
///
/// It goes last of its category.
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Added: the states, in order", body = Vec<WorkflowState>),
    (status = 403, description = "Not a member of this team nor an admin, or a guest", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 409, description = "The name is taken in the team", body = Problem),
    (status = 422, description = "The name or the color is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/teams/{team}/states")]
pub async fn create_state(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    new: Json<NewWorkflowState>,
) -> Answer<Vec<WorkflowState>> {
    let (id, team) = path.into_inner();
    let workspace = editor(&req, &stores, id, team).await?;
    let new =
        bento_domain::NewState { name: name(&new.name)?, category: kind(new.category), color: color(&new.color)? };
    stores.teams.add_state(id, workspace.member, team, &new).await.map_err(|e| refusal(&e))?;
    all(&stores, id, team).await
}

/// Change a state of a team
///
/// Its category stays. The saved views of the team that name it follow its new name.
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("state" = String, Path, description = "Id of the state"),
), responses(
    (status = 200, description = "Changed: the states, in order", body = Vec<WorkflowState>),
    (status = 403, description = "Not a member of this team nor an admin, or a guest", body = Problem),
    (status = 404, description = "No such team or state", body = Problem),
    (status = 409, description = "The name is taken in the team", body = Problem),
    (status = 422, description = "A field is not valid, or the role is not for its category", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/teams/{team}/states/{state}")]
pub async fn change_state(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, WorkflowStateId)>,
    change: Json<WorkflowStateChange>,
) -> Answer<Vec<WorkflowState>> {
    let (id, team, state) = path.into_inner();
    let workspace = editor(&req, &stores, id, team).await?;
    let change = bento_domain::StateChange {
        name: change.name.as_deref().map(name).transpose()?,
        color: change.color.as_deref().map(color).transpose()?,
        place: change.place,
        role: change.role.map(|role| match role {
            StateRole::Review => bento_domain::StateRole::Review,
            StateRole::Done => bento_domain::StateRole::Done,
        }),
    };
    stores.teams.change_state(id, workspace.member, team, state, &change).await.map_err(|e| refusal(&e))?;
    all(&stores, id, team).await
}

#[derive(Deserialize)]
pub struct Heir {
    to: Option<Uuid>,
}

/// Delete a state of a team
///
/// Its issues go to another state of the team, and the saved views that name it name that one. What it did for Bento,
/// its role, goes there too, or else to another state of its category.
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("state" = String, Path, description = "Id of the state"),
    ("to" = String, Query, description = "Id of the state its issues go to"),
), responses(
    (status = 200, description = "Deleted: the states left, in order", body = Vec<WorkflowState>),
    (status = 403, description = "Not a member of this team nor an admin, or a guest", body = Problem),
    (status = 404, description = "No such team or state", body = Problem),
    (status = 409, description = "The only state of its category", body = Problem),
    (status = 422, description = "`to` is not another state of the team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/teams/{team}/states/{state}")]
pub async fn delete_state(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, WorkflowStateId)>,
    heir: Query<Heir>,
) -> Answer<Vec<WorkflowState>> {
    let (id, team, state) = path.into_inner();
    let workspace = editor(&req, &stores, id, team).await?;
    let to = heir.to.map(WorkflowStateId).ok_or_else(|| Refusal::invalid(TO_INVALID))?;
    stores.teams.delete_state(id, workspace.member, team, state, to).await.map_err(|e| refusal(&e))?;
    all(&stores, id, team).await
}
