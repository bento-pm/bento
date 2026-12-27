//! Teams. Any member of a workspace creates one; its members and the workspace's admins change it.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, delete, get, patch, post, put};
use bento_api::{Problem, StateCategory, Team, TeamDetails, TeamPerson, WorkflowState, rules};
use bento_domain::ports::StoreError;
use bento_domain::{MemberId, TeamId, TeamKey, Workspace, WorkspaceId};

use super::{Answer, Refusal, caller, signed_in};
use crate::auth::Caller;
use crate::{Stores, auth};

pub(super) const NOT_A_REVIEWER: &str = "Only a person approves and merges: in Bento, or through an application they \
                                         let do it when they connected it.";

pub(super) fn not_found() -> Refusal {
    Refusal::new(StatusCode::NOT_FOUND, "Not found.")
}

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, "This key is already used by another team."),
        // A member or a team of another workspace.
        StoreError::NotFound | StoreError::Invalid(_) => not_found(),
        StoreError::Backend(_) => Refusal::failed(e),
    }
}

/// The workspace as who asks sees it. Someone else's is a plain 404. The one way in for API keys: a route that gives
/// more than the content of the workspace starts with `signed_in`.
pub(super) async fn own_workspace(req: &HttpRequest, stores: &Stores, id: WorkspaceId) -> Result<Workspace, Refusal> {
    let key = match caller(req, stores).await? {
        Caller::Person(user) => {
            let list = stores.workspaces.of(user.id).await.map_err(|e| Refusal::failed(&e))?;
            return list.into_iter().find(|w| w.id == id).ok_or_else(not_found);
        }
        Caller::Key(key) if key.workspace != id => return Err(not_found()),
        Caller::Key(key) if !key.scopes.write && !req.method().is_safe() => {
            return Err(Refusal::new(StatusCode::FORBIDDEN, "This API key only reads."));
        }
        Caller::Key(key) => key,
        Caller::Sessions(_) => return Err(super::sessions_refused()),
        Caller::Runner(_) => return Err(super::runner_refused()),
    };
    stores.workspaces.of_member(key.member).await.map_err(|e| Refusal::failed(&e))?.ok_or_else(not_found)
}

/// Who decides on code: a person in Bento, or through an application they gave the `review` scope, whose name comes with
/// it. No API key does, nor an application that only writes (ADR-0035).
pub(super) async fn deciding(
    req: &HttpRequest,
    stores: &Stores,
    id: WorkspaceId,
) -> Result<(Workspace, Option<String>), Refusal> {
    match caller(req, stores).await? {
        Caller::Key(key) if key.scopes.review => {
            if key.workspace != id {
                return Err(not_found());
            }
            let workspace = stores.workspaces.of_member(key.member).await.map_err(|e| Refusal::failed(&e))?;
            Ok((workspace.ok_or_else(not_found)?, key.client))
        }
        Caller::Key(_) => Err(Refusal::new(StatusCode::FORBIDDEN, NOT_A_REVIEWER)),
        _ => {
            signed_in(req, stores).await?;
            Ok((own_workspace(req, stores, id).await?, None))
        }
    }
}

/// A team they may see; a private one they are not in is a 404 too.
pub(super) async fn seen(stores: &Stores, workspace: &Workspace, id: TeamId) -> Result<bento_domain::Team, Refusal> {
    let list = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    list.into_iter().find(|t| t.id == id).ok_or_else(not_found)
}

/// Someone may always join or leave by themselves a team they see; the rest is for its people and the admins.
pub(super) fn may_change(workspace: &Workspace, team: &bento_domain::Team) -> Result<(), Refusal> {
    if team.joined || workspace.is_admin() {
        Ok(())
    } else {
        Err(Refusal::new(StatusCode::FORBIDDEN, "Only the members of this team can do this."))
    }
}

/// Reads the teams again, so the answer shows what was really saved.
pub(super) async fn list(stores: &Stores, workspace: &Workspace) -> Answer<Vec<Team>> {
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    Ok(Json(teams.into_iter().map(body).collect()))
}

pub(super) fn body(team: bento_domain::Team) -> Team {
    Team {
        id: team.id.to_string(),
        key: team.details.key.to_string(),
        name: team.details.name,
        private: team.details.private,
        members: team.members,
        joined: team.joined,
        cycles: team.cycles,
        triage: team.triage,
    }
}

pub fn details(key: &str, name: &str, private: bool) -> Result<bento_domain::TeamDetails, Refusal> {
    let name = name.trim().to_owned();
    if !rules::valid_name(&name) {
        return Err(Refusal::invalid(rules::NAME_INVALID));
    }
    let typed = key.trim().to_uppercase();
    let key = if typed.is_empty() { rules::suggest_team_key(&name) } else { typed };
    let key = TeamKey::try_from(key).map_err(|_| Refusal::invalid(rules::TEAM_KEY_INVALID))?;
    Ok(bento_domain::TeamDetails { key, name, private })
}

/// List the teams of a workspace
///
/// A private team is only there for its members and the admins of the workspace.
#[utoipa::path(tag = "teams", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "The teams, by name", body = Vec<Team>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams")]
pub async fn read_teams(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Team>> {
    list(&stores, &own_workspace(&req, &stores, *id).await?).await
}

/// Create a team
///
/// Everyone in the workspace joins it, or only its creator when it is private.
#[utoipa::path(tag = "teams", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Created: the teams of the workspace", body = Vec<Team>),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 409, description = "The key is taken", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/teams")]
pub async fn create_team(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    body: Json<TeamDetails>,
) -> Answer<Vec<Team>> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    if workspace.is_guest() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, "Guests cannot create teams."));
    }
    let details = details(&body.key, &body.name, body.private)?;
    stores.teams.create(workspace.id, workspace.member, &details).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}

/// Change a team
///
/// Issues can still be found with the identifiers they had under the old key.
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Saved: the teams of the workspace", body = Vec<Team>),
    (status = 403, description = "Not a member of this team", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 409, description = "The key is taken", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/teams/{team}")]
pub async fn change_team(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    body: Json<TeamDetails>,
) -> Answer<Vec<Team>> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    may_change(&workspace, &seen(&stores, &workspace, team).await?)?;
    let details = details(&body.key, &body.name, body.private)?;
    stores.teams.change(id, workspace.member, team, &details).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}

/// List the states the issues of a team go through
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "The states, in order", body = Vec<WorkflowState>),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/states")]
pub async fn read_states(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
) -> Answer<Vec<WorkflowState>> {
    let (id, team) = path.into_inner();
    seen(&stores, &own_workspace(&req, &stores, id).await?, team).await?;
    let states = stores.teams.states(id, team).await.map_err(|e| refusal(&e))?;
    let states = states.into_iter().map(|s| WorkflowState {
        id: s.id.to_string(),
        name: s.name,
        category: category(s.category),
        color: s.color,
    });
    Ok(Json(states.collect()))
}

pub(super) fn category(category: bento_domain::StateCategory) -> StateCategory {
    match category {
        bento_domain::StateCategory::Backlog => StateCategory::Backlog,
        bento_domain::StateCategory::Unstarted => StateCategory::Unstarted,
        bento_domain::StateCategory::Started => StateCategory::Started,
        bento_domain::StateCategory::Completed => StateCategory::Completed,
        bento_domain::StateCategory::Canceled => StateCategory::Canceled,
    }
}

/// List the people of a workspace, and who is in the team
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Everyone in the workspace, by name; only the team's for a guest", body = Vec<TeamPerson>),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/members")]
pub async fn read_people(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
) -> Answer<Vec<TeamPerson>> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    let people = stores.teams.people(id, team).await.map_err(|e| refusal(&e))?;
    // A guest only meets the people of their teams.
    let people = people.into_iter().filter(|p| p.joined || !workspace.is_guest()).map(|p| TeamPerson {
        id: p.id.to_string(),
        user: p.user.map(|user| user.to_string()),
        name: p.name,
        avatar: p.user.zip(p.avatar_key).map(|(user, key)| auth::avatar_path(user, &key)),
        joined: p.joined,
    });
    Ok(Json(people.collect()))
}

/// Add someone to a team
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("member" = String, Path, description = "Id of their membership in the workspace"),
), responses(
    (status = 200, description = "Added: the teams of the workspace", body = Vec<Team>),
    (status = 403, description = "Not a member of this team", body = Problem),
    (status = 404, description = "No such team or person", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/teams/{team}/members/{member}")]
pub async fn add_to_team(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, MemberId)>,
) -> Answer<Vec<Team>> {
    let (id, team, member) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let seen = seen(&stores, &workspace, team).await?;
    if member != workspace.member {
        may_change(&workspace, &seen)?;
    }
    stores.teams.join(id, workspace.member, team, member).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}

/// Take someone out of a team
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("member" = String, Path, description = "Id of their membership in the workspace"),
), responses(
    (status = 200, description = "Removed: the teams of the workspace", body = Vec<Team>),
    (status = 403, description = "Not a member of this team", body = Problem),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/teams/{team}/members/{member}")]
pub async fn remove_from_team(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, MemberId)>,
) -> Answer<Vec<Team>> {
    let (id, team, member) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let seen = seen(&stores, &workspace, team).await?;
    if member != workspace.member {
        may_change(&workspace, &seen)?;
    }
    stores.teams.leave(id, workspace.member, team, member).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}
