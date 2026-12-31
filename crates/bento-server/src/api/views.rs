//! Saved views: a named filter over the issues of a team. A personal one is seen by its owner alone; a shared one
//! by whoever sees the team. Sharing is for the members of the team and the admins; changing a view, for its owner
//! and, once shared, the admins.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, delete, get, patch, post};
use bento_api::{NewSavedView, Problem, SavedView, SavedViewChange, ViewFilter, rules};
use bento_domain::ports::StoreError;
use bento_domain::{RecurringTaskId, SavedViewDetails, SavedViewId, TeamId, Workspace, WorkspaceId};
use uuid::Uuid;

use super::issues::date;
use super::teams::{may_change, not_found, own_workspace, seen};
use super::{Answer, Refusal};
use crate::Stores;

/// Values one list of a filter may hold.
const VALUES_MAX: usize = 100;
const TOO_MANY: &str = "A list of the filter holds more than 100 values.";
const STATE_INVALID: &str = "A state of the filter is not one of the team's.";
const ASSIGNEE_INVALID: &str = "An assignee of the filter is not a member of this workspace.";
const LABEL_INVALID: &str = "A label of the filter is not shared nor one of the team's.";
const TASK_INVALID: &str = "The recurring task of the filter is not `any` nor one of the team's.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound | StoreError::Invalid(_) => not_found(),
        e => Refusal::failed(e),
    }
}

fn body(view: bento_domain::SavedView) -> Result<SavedView, Refusal> {
    let filter = serde_json::from_value(view.details.filter)
        .map_err(|e| Refusal::failed(&StoreError::backend(format!("the filter of the view {}: {e}", view.id))))?;
    Ok(SavedView {
        id: view.id.to_string(),
        team: view.team.to_string(),
        name: view.details.name,
        owner: view.owner.to_string(),
        shared: view.details.shared,
        filter,
        created_at: date(view.created_at),
        updated_at: date(view.updated_at),
    })
}

fn name(name: &str) -> Result<String, Refusal> {
    let name = name.trim();
    if rules::valid_name(name) { Ok(name.to_owned()) } else { Err(Refusal::invalid(rules::NAME_INVALID)) }
}

/// Every value names something of the team, so that nothing in it is left out unseen when the list applies it.
async fn filter(stores: &Stores, workspace: &Workspace, team: TeamId, filter: &ViewFilter) -> Result<(), Refusal> {
    let ViewFilter { states, priorities, assignees, labels, recurring_task, .. } = filter;
    if [states.len(), priorities.len(), assignees.len(), labels.len()].into_iter().any(|n| n > VALUES_MAX) {
        return Err(Refusal::invalid(TOO_MANY));
    }
    if !states.is_empty() {
        let known = stores.teams.states(workspace.id, team).await.map_err(|e| refusal(&e))?;
        let category = |state: &bento_domain::WorkflowState| super::teams::category(state.category);
        if !states.iter().all(|s| known.iter().any(|k| k.name == s.name && category(k) == s.category)) {
            return Err(Refusal::invalid(STATE_INVALID));
        }
    }
    if assignees.iter().any(Option::is_some) {
        let people = stores.teams.people(workspace.id, team).await.map_err(|e| refusal(&e))?;
        let known = |id: &String| people.iter().any(|person| person.id.to_string() == *id);
        if !assignees.iter().flatten().all(known) {
            return Err(Refusal::invalid(ASSIGNEE_INVALID));
        }
    }
    if !labels.is_empty() {
        let (_, known) = stores.labels.labels(workspace.id, &[team]).await.map_err(|e| refusal(&e))?;
        if !labels.iter().all(|id| known.iter().any(|label| label.id.to_string() == *id)) {
            return Err(Refusal::invalid(LABEL_INVALID));
        }
    }
    if let Some(task) = recurring_task.as_deref().filter(|task| *task != "any") {
        let id = Uuid::try_parse(task).map_err(|_| Refusal::invalid(TASK_INVALID))?;
        match stores.recurring.recurring_task(workspace.id, RecurringTaskId(id)).await {
            Ok(task) if task.team == team => {}
            Ok(_) | Err(StoreError::NotFound) => return Err(Refusal::invalid(TASK_INVALID)),
            Err(e) => return Err(refusal(&e)),
        }
    }
    Ok(())
}

fn stored(filter: &ViewFilter) -> Result<serde_json::Value, Refusal> {
    serde_json::to_value(filter.clone().tidy()).map_err(|e| Refusal::failed(&StoreError::backend(e)))
}

/// A view they see: their own, or one shared in a team they see. Any other is a plain 404.
async fn visible(stores: &Stores, workspace: &Workspace, id: Uuid) -> Result<bento_domain::SavedView, Refusal> {
    let view = stores.views.view(workspace.id, SavedViewId(id)).await.map_err(|e| refusal(&e))?;
    seen(stores, workspace, view.team).await?;
    if view.owner == workspace.member || view.details.shared { Ok(view) } else { Err(not_found()) }
}

/// Its owner changes it; the admins too, once it is shared.
fn may_edit(workspace: &Workspace, view: &bento_domain::SavedView) -> Result<(), Refusal> {
    if view.owner == workspace.member || workspace.is_admin() {
        Ok(())
    } else {
        Err(Refusal::new(StatusCode::FORBIDDEN, "Only who made this view and the admins of the workspace change it."))
    }
}

/// Read the saved views
#[utoipa::path(tag = "views", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Their personal views and those shared in the teams they see, by name", body = Vec<SavedView>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/views")]
pub async fn read_views(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<SavedView>> {
    all(&stores, &own_workspace(&req, &stores, *id).await?).await
}

async fn all(stores: &Stores, workspace: &Workspace) -> Answer<Vec<SavedView>> {
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    let teams: Vec<TeamId> = teams.iter().map(|team| team.id).collect();
    let views = stores.views.views(workspace.id, workspace.member, &teams).await.map_err(|e| refusal(&e))?;
    // Their own, of a team they no longer see, wait until they see it again.
    let seen = views.into_iter().filter(|view| teams.contains(&view.team));
    Ok(Json(seen.map(body).collect::<Result<_, _>>()?))
}

/// Read a saved view
#[utoipa::path(tag = "views", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("view" = String, Path, description = "Id of the view"),
), responses(
    (status = 200, description = "The view", body = SavedView),
    (status = 404, description = "No such view, or one they do not see", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/views/{view}")]
pub async fn read_view(req: HttpRequest, stores: Data<Stores>, path: Path<(WorkspaceId, Uuid)>) -> Answer<SavedView> {
    let (workspace, view) = path.into_inner();
    let workspace = own_workspace(&req, &stores, workspace).await?;
    Ok(Json(body(visible(&stores, &workspace, view).await?)?))
}

/// Save a view
///
/// Its filter is checked against the team: an unknown state, assignee or label is refused.
#[utoipa::path(tag = "views", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Saved, theirs", body = SavedView),
    (status = 403, description = "Shared with a team they are not in, without being an admin", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "The name or the filter is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/views")]
pub async fn create_view(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    new: Json<NewSavedView>,
) -> Answer<SavedView> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    let team = Uuid::try_parse(&new.team).map(TeamId).map_err(|_| not_found())?;
    let team = seen(&stores, &workspace, team).await?;
    if new.shared {
        may_change(&workspace, &team)?;
    }
    let details = SavedViewDetails { name: name(&new.name)?, shared: new.shared, filter: stored(&new.filter)? };
    filter(&stores, &workspace, team.id, &new.filter).await?;
    let view_id =
        stores.views.create_view(workspace.id, workspace.member, team.id, &details).await.map_err(|e| refusal(&e))?;
    Ok(Json(body(stores.views.view(workspace.id, view_id).await.map_err(|e| refusal(&e))?)?))
}

/// Change a saved view
#[utoipa::path(tag = "views", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("view" = String, Path, description = "Id of the view"),
), responses(
    (status = 200, description = "Changed", body = SavedView),
    (status = 403, description = "Not who made it nor an admin, or shared with a team they are not in", body = Problem),
    (status = 404, description = "No such view, or one they do not see", body = Problem),
    (status = 422, description = "The name or the filter is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/views/{view}")]
pub async fn change_view(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, Uuid)>,
    change: Json<SavedViewChange>,
) -> Answer<SavedView> {
    let (workspace, view) = path.into_inner();
    let workspace = own_workspace(&req, &stores, workspace).await?;
    let old = visible(&stores, &workspace, view).await?;
    may_edit(&workspace, &old)?;
    let shared = change.shared.unwrap_or(old.details.shared);
    if shared && !old.details.shared {
        may_change(&workspace, &seen(&stores, &workspace, old.team).await?)?;
    }
    let filter_json = match &change.filter {
        Some(new) => {
            filter(&stores, &workspace, old.team, new).await?;
            stored(new)?
        }
        None => old.details.filter,
    };
    let name = change.name.as_deref().map(name).transpose()?.unwrap_or(old.details.name);
    let details = SavedViewDetails { name, shared, filter: filter_json };
    stores.views.change_view(workspace.id, workspace.member, old.id, &details).await.map_err(|e| refusal(&e))?;
    Ok(Json(body(stores.views.view(workspace.id, old.id).await.map_err(|e| refusal(&e))?)?))
}

/// Delete a saved view
#[utoipa::path(tag = "views", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("view" = String, Path, description = "Id of the view"),
), responses(
    (status = 200, description = "Deleted: the views left", body = Vec<SavedView>),
    (status = 403, description = "Not who made it nor an admin", body = Problem),
    (status = 404, description = "No such view, or one they do not see", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/views/{view}")]
pub async fn delete_view(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, Uuid)>,
) -> Answer<Vec<SavedView>> {
    let (workspace, view) = path.into_inner();
    let workspace = own_workspace(&req, &stores, workspace).await?;
    let old = visible(&stores, &workspace, view).await?;
    may_edit(&workspace, &old)?;
    stores.views.delete_view(workspace.id, workspace.member, old.id).await.map_err(|e| refusal(&e))?;
    all(&stores, &workspace).await
}
