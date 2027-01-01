//! Saved views: a named filter over the issues of a team. A personal one is seen by its owner alone; a shared one
//! by whoever sees the team. Sharing is for the members of the team and the admins; changing a view, for its owner
//! and, once shared, the admins.

use std::future::{Ready, ready};

use actix_web::dev::Payload;
use actix_web::http::StatusCode;
use actix_web::http::header::{AUTHORIZATION, COOKIE};
use actix_web::web::{Data, Json, Path, Query};
use actix_web::{FromRequest, HttpRequest, delete, get, patch, post};
use bento_api::{FILTER_FORMAT, NewSavedView, Problem, SavedView, SavedViewChange, ViewFilter, rules};
use bento_domain::ports::StoreError;
use bento_domain::{SavedViewDetails, SavedViewId, TeamId, Workspace, WorkspaceId};
use serde::Deserialize;
use uuid::Uuid;

use super::conditions;
use super::issues::date;
use super::teams::{may_change, not_found, own_workspace, seen};
use super::{Answer, Refusal};
use crate::Stores;

/// What an app that reads another form of filters is told, which it shows as it is (ADR-0052).
const APP_OLD: &str =
    "This app is too old for the saved views of this server. Update Bento, or reload the page in a browser.";

/// Refuses an app made before the filters had their present form: it would not read one view, and would show none. A
/// key or an application is not asked: it follows the API. Extracted before the body, which such an app writes in the
/// old form.
pub struct ReadsFilters;

impl FromRequest for ReadsFilters {
    type Error = Refusal;
    type Future = Ready<Result<Self, Refusal>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        let reads = Query::<FormatQuery>::from_query(req.query_string()).ok().and_then(|query| query.format);
        let app = req.headers().contains_key(COOKIE) && !req.headers().contains_key(AUTHORIZATION);
        ready(if app && reads.is_none_or(|format| format < FILTER_FORMAT) {
            Err(Refusal::new(StatusCode::UPGRADE_REQUIRED, APP_OLD))
        } else {
            Ok(Self)
        })
    }
}

#[derive(Deserialize)]
struct FormatQuery {
    format: Option<u8>,
}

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

fn stored(filter: &ViewFilter) -> Result<serde_json::Value, Refusal> {
    serde_json::to_value(filter).map_err(|e| Refusal::failed(&StoreError::backend(e)))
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
#[utoipa::path(tag = "views", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("format" = Option<u8>, Query, description = "The form of filters a signed-in app reads: 2. Not for a key"),
), responses(
    (status = 200, description = "Their personal views and those shared in the teams they see, by name", body = Vec<SavedView>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 426, description = "A signed-in app that does not say it reads this form of filters, with `format`", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/views")]
pub async fn read_views(
    req: HttpRequest,
    reads: Result<ReadsFilters, Refusal>,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
) -> Answer<Vec<SavedView>> {
    let views = all(&stores, &own_workspace(&req, &stores, *id).await?).await?;
    // Without a view, an old app misses nothing.
    if !views.is_empty() {
        reads?;
    }
    Ok(views)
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
    ("format" = Option<u8>, Query, description = "The form of filters a signed-in app reads: 2. Not for a key"),
), responses(
    (status = 200, description = "The view", body = SavedView),
    (status = 404, description = "No such view, or one they do not see", body = Problem),
    (status = 426, description = "A signed-in app that does not say it reads this form of filters, with `format`", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/views/{view}")]
pub async fn read_view(
    req: HttpRequest,
    _: ReadsFilters,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, Uuid)>,
) -> Answer<SavedView> {
    let (workspace, view) = path.into_inner();
    let workspace = own_workspace(&req, &stores, workspace).await?;
    Ok(Json(body(visible(&stores, &workspace, view).await?)?))
}

/// Save a view
///
/// Its filter is checked against the team: a condition on a state, a person, a label, a project, a milestone, a cycle or
/// a recurring task it does not know is refused.
#[utoipa::path(tag = "views", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("format" = Option<u8>, Query, description = "The form of filters a signed-in app reads: 2. Not for a key"),
), responses(
    (status = 200, description = "Saved, theirs", body = SavedView),
    (status = 403, description = "Shared with a team they are not in, without being an admin", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "The name or the filter is not valid", body = Problem),
    (status = 426, description = "A signed-in app that does not say it reads this form of filters, with `format`", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/views")]
pub async fn create_view(
    req: HttpRequest,
    _: ReadsFilters,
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
    let filter = new.filter.clone().tidy();
    let details = SavedViewDetails { name: name(&new.name)?, shared: new.shared, filter: stored(&filter)? };
    conditions::check(&stores, &workspace, team.id, &filter.conditions).await?;
    let view_id =
        stores.views.create_view(workspace.id, workspace.member, team.id, &details).await.map_err(|e| refusal(&e))?;
    Ok(Json(body(stores.views.view(workspace.id, view_id).await.map_err(|e| refusal(&e))?)?))
}

/// Change a saved view
#[utoipa::path(tag = "views", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("view" = String, Path, description = "Id of the view"),
    ("format" = Option<u8>, Query, description = "The form of filters a signed-in app reads: 2. Not for a key"),
), responses(
    (status = 200, description = "Changed", body = SavedView),
    (status = 403, description = "Not who made it nor an admin, or shared with a team they are not in", body = Problem),
    (status = 404, description = "No such view, or one they do not see", body = Problem),
    (status = 422, description = "The name or the filter is not valid", body = Problem),
    (status = 426, description = "A signed-in app that does not say it reads this form of filters, with `format`", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/views/{view}")]
pub async fn change_view(
    req: HttpRequest,
    _: ReadsFilters,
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
            let new = new.clone().tidy();
            conditions::check(&stores, &workspace, old.team, &new.conditions).await?;
            stored(&new)?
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
    ("format" = Option<u8>, Query, description = "The form of filters a signed-in app reads: 2. Not for a key"),
), responses(
    (status = 200, description = "Deleted: the views left", body = Vec<SavedView>),
    (status = 403, description = "Not who made it nor an admin", body = Problem),
    (status = 404, description = "No such view, or one they do not see", body = Problem),
    (status = 426, description = "A signed-in app that does not say it reads this form of filters, with `format`", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/views/{view}")]
pub async fn delete_view(
    req: HttpRequest,
    _: ReadsFilters,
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
