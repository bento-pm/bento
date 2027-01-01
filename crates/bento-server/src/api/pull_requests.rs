//! Where the issues of a team go along with their pull requests (#406). Whoever sees a team reads it, its members and the
//! admins change it.

use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, get, put};
use bento_api::{Problem, PullRequestStates};
use bento_domain::ports::StoreError;
use bento_domain::{TeamId, WorkflowStateId, WorkspaceId};
use uuid::Uuid;

use super::teams::{may_change, not_found, own_workspace, seen};
use super::{Answer, Refusal};
use crate::Stores;

const STATE_INVALID: &str = "The state is not one of this team.";
const MERGED_TWICE: &str = "A merge either completes the issue it closes, or moves it to a state: not both.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Invalid(_) => Refusal::invalid(STATE_INVALID),
        e => Refusal::failed(e),
    }
}

async fn answer(stores: &Stores, workspace: WorkspaceId, team: TeamId) -> Answer<PullRequestStates> {
    let chosen = stores.links.pull_request_states(workspace, team).await.map_err(|e| refusal(&e))?;
    let id = |state: Option<WorkflowStateId>| state.map(|state| state.to_string());
    Ok(Json(PullRequestStates {
        draft: id(chosen.draft),
        open: id(chosen.open),
        merged: id(chosen.merged),
        merged_completes: chosen.merged_completes,
    }))
}

/// Read where the issues of a team go along with their pull requests
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "A state for each step", body = PullRequestStates),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/pull_requests")]
pub async fn read_pull_request_states(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
) -> Answer<PullRequestStates> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    answer(&stores, workspace.id, team).await
}

/// Change where the issues of a team go along with their pull requests
///
/// It counts for the pull requests that change from then: no issue moves at once.
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Saved", body = PullRequestStates),
    (status = 403, description = "Not a member of this team nor an admin", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "A state is not one of this team, or `merged` goes with `merged_completes`", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/teams/{team}/pull_requests")]
pub async fn set_pull_request_states(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    body: Json<PullRequestStates>,
) -> Answer<PullRequestStates> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    may_change(&workspace, &seen(&stores, &workspace, team).await?)?;
    let state = |id: &Option<String>| {
        let id = id.as_deref().map(Uuid::try_parse).transpose();
        id.map(|id| id.map(WorkflowStateId)).map_err(|_| Refusal::invalid(STATE_INVALID))
    };
    let chosen = bento_domain::PullRequestStates {
        draft: state(&body.draft)?,
        open: state(&body.open)?,
        merged: state(&body.merged)?,
        merged_completes: body.merged_completes,
    };
    if chosen.merged_completes && chosen.merged.is_some() {
        return Err(Refusal::invalid(MERGED_TWICE));
    }
    stores
        .links
        .set_pull_request_states(workspace.id, workspace.member, team, &chosen)
        .await
        .map_err(|e| refusal(&e))?;
    answer(&stores, workspace.id, team).await
}
