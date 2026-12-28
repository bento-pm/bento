//! The agents of a workspace (#134): members that are programs, each with its own key (ADR-0009). Its members see
//! them, and which they may start (ADR-0016). Its admins, and those they let, make agents; an agent's owner and the
//! admins, signed in, manage it and its grants.

use actix_web::HttpRequest;
use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path, Query};
use actix_web::{delete, get, patch, post};
use bento_api::{Agent, AgentDetails, AgentGrant, AgentKey, LaunchMode, OnOwnerLeave, Problem, rules};
use bento_domain::ports::StoreError;
use bento_domain::{Grantee, MemberId, NewApiKey, Workspace, WorkspaceId};

use super::issues::date;
use super::members::not_guest;
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal, signed_in};
use crate::{Stores, auth};

const NOT_YOURS: &str = "Only its owner, or an admin, manages this agent.";
const NOT_ALLOWED: &str = "Only the admins, and those they let, make agents.";
const GRANT_INVALID: &str =
    "Grant it to a member of this workspace, to one of its teams, or, with neither, to all of it.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Invalid(what) if what == "grantee" => Refusal::invalid(GRANT_INVALID),
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, "Another agent has this name."),
        e => Refusal::failed(e),
    }
}

pub(super) fn grant_body(grantee: Grantee) -> AgentGrant {
    match grantee {
        Grantee::Workspace => AgentGrant::default(),
        Grantee::Team(team) => AgentGrant { team: Some(team.to_string()), member: None },
        Grantee::Member(member) => AgentGrant { member: Some(member.to_string()), team: None },
    }
}

pub(super) fn mode(mode: bento_domain::LaunchMode) -> LaunchMode {
    match mode {
        bento_domain::LaunchMode::Headless => LaunchMode::Headless,
        bento_domain::LaunchMode::Interactive => LaunchMode::Interactive,
    }
}

/// As `workspace`'s member sees it: the settings only for who manages it.
fn body(workspace: &Workspace, agent: bento_domain::Agent) -> Agent {
    let mode = mode(agent.mode);
    let on_owner_leave = match agent.on_owner_leave {
        bento_domain::OnOwnerLeave::Transfer => OnOwnerLeave::Transfer,
        bento_domain::OnOwnerLeave::Deactivate => OnOwnerLeave::Deactivate,
    };
    let manages = workspace.is_admin() || agent.owner == Some(workspace.member);
    Agent {
        id: agent.id.to_string(),
        name: agent.name,
        mode,
        settings: if manages { agent.settings } else { serde_json::Map::new() },
        owner: agent.owner.map(|member| member.to_string()),
        on_owner_leave,
        grants: agent.grants.into_iter().map(grant_body).collect(),
        may_start: agent.may_start,
        created_at: date(agent.created_at),
    }
}

fn checked(sent: &AgentDetails) -> Result<bento_domain::AgentDetails, Refusal> {
    let name = sent.name.trim().to_owned();
    if !rules::valid_name(&name) {
        return Err(Refusal::invalid(rules::NAME_INVALID));
    }
    if !rules::valid_agent_settings(&sent.settings) {
        return Err(Refusal::invalid(rules::AGENT_SETTINGS_INVALID));
    }
    let mode = match sent.mode {
        LaunchMode::Headless => bento_domain::LaunchMode::Headless,
        LaunchMode::Interactive => bento_domain::LaunchMode::Interactive,
    };
    let on_owner_leave = match sent.on_owner_leave {
        OnOwnerLeave::Transfer => bento_domain::OnOwnerLeave::Transfer,
        OnOwnerLeave::Deactivate => bento_domain::OnOwnerLeave::Deactivate,
    };
    Ok(bento_domain::AgentDetails { name, mode, settings: sent.settings.clone(), on_owner_leave })
}

/// A key that writes, until it is revoked, and its token.
fn new_key() -> (NewApiKey, String) {
    let token = format!("{}{}", auth::KEY_PREFIX, auth::random_token());
    let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: auth::sha256(&token), expires_at: None };
    (key, token)
}

pub(super) async fn list(stores: &Stores, workspace: &Workspace) -> Answer<Vec<Agent>> {
    let agents = stores.agents.agents(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    Ok(Json(agents.into_iter().map(|agent| body(workspace, agent)).collect()))
}

async fn one(stores: &Stores, workspace: &Workspace, agent: MemberId) -> Result<Agent, Refusal> {
    let Json(agents) = list(stores, workspace).await?;
    agents.into_iter().find(|a| a.id == agent.to_string()).ok_or_else(not_found)
}

/// List the agents
///
/// With, for each, whether the caller may start it: pickers offer only those.
#[utoipa::path(tag = "agents", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Those in use, by name", body = Vec<Agent>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/agents")]
pub async fn read_agents(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Agent>> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    list(&stores, &workspace).await
}

/// A person of the workspace, signed in: keys never manage agents (ADR-0009).
async fn person(req: &HttpRequest, stores: &Stores, id: WorkspaceId) -> Result<Workspace, Refusal> {
    signed_in(req, stores).await?;
    let workspace = own_workspace(req, stores, id).await?;
    not_guest(&workspace)?;
    Ok(workspace)
}

/// Its owner, or an admin.
async fn manager(req: &HttpRequest, stores: &Stores, id: WorkspaceId, agent: MemberId) -> Result<Workspace, Refusal> {
    let workspace = person(req, stores, id).await?;
    let agents = stores.agents.agents(id, workspace.member).await.map_err(|e| refusal(&e))?;
    let found = agents.into_iter().find(|a| a.id == agent).ok_or_else(not_found)?;
    // The rules that merge without a person believe that one: its key is an admin's business (ADR-0040).
    let forge = stores.merge_rules.merge_ruling(id).await.map_err(|e| refusal(&e))?.forge;
    if workspace.is_admin() || found.owner == Some(workspace.member) && forge != Some(agent) {
        Ok(workspace)
    } else {
        Err(Refusal::new(StatusCode::FORBIDDEN, NOT_YOURS))
    }
}

/// Create an agent
///
/// A member of the workspace that is a program, with a key that reads and writes as it. Add it to a team to assign it
/// that team's issues. It cannot sign in, and is never notified. Its maker owns it, and is the only one besides the
/// admins to start it until they grant it. For the admins, and the members they let make agents.
#[utoipa::path(tag = "agents", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Created, with its key's token", body = AgentKey),
    (status = 403, description = "Not an admin of this workspace, nor let make agents", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 409, description = "Another agent has this name", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/agents")]
pub async fn create_agent(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    sent: Json<AgentDetails>,
) -> Answer<AgentKey> {
    let workspace = person(&req, &stores, *id).await?;
    if !workspace.makes_agents() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, NOT_ALLOWED));
    }
    let details = checked(&sent)?;
    let (key, token) = new_key();
    let new = bento_domain::NewAgent { details, key };
    let made = stores.agents.add_agent(*id, workspace.member, &new).await.map_err(|e| refusal(&e))?;
    Ok(Json(AgentKey { agent: one(&stores, &workspace, made).await?, token }))
}

/// Change an agent
///
/// Its name shows at once on what it wrote.
#[utoipa::path(tag = "agents", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("agent" = String, Path, description = "Id of the agent"),
), responses(
    (status = 200, description = "Changed", body = Agent),
    (status = 403, description = "Neither its owner nor an admin", body = Problem),
    (status = 404, description = "No such agent", body = Problem),
    (status = 409, description = "Another agent has this name", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = [])))]
#[patch("/api/v1/workspaces/{id}/agents/{agent}")]
pub async fn change_agent(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MemberId)>,
    sent: Json<AgentDetails>,
) -> Answer<Agent> {
    let (id, agent) = path.into_inner();
    let workspace = manager(&req, &stores, id, agent).await?;
    let details = checked(&sent)?;
    stores.agents.change_agent(id, workspace.member, agent, &details).await.map_err(|e| refusal(&e))?;
    Ok(Json(one(&stores, &workspace, agent).await?))
}

/// Deactivate an agent
///
/// Its keys stop at once. What it wrote stays, under its name.
#[utoipa::path(tag = "agents", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("agent" = String, Path, description = "Id of the agent"),
), responses(
    (status = 200, description = "Deactivated: the agents left", body = Vec<Agent>),
    (status = 403, description = "Neither its owner nor an admin", body = Problem),
    (status = 404, description = "No such agent", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/agents/{agent}")]
pub async fn deactivate_agent(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MemberId)>,
) -> Answer<Vec<Agent>> {
    let (id, agent) = path.into_inner();
    let workspace = manager(&req, &stores, id, agent).await?;
    stores.agents.deactivate_agent(id, workspace.member, agent).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}

/// Give an agent a new key
///
/// Its other keys stop at once: the way to replace a key that leaked, or was lost.
#[utoipa::path(tag = "agents", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("agent" = String, Path, description = "Id of the agent"),
), responses(
    (status = 200, description = "The new key's token", body = AgentKey),
    (status = 403, description = "Neither its owner nor an admin", body = Problem),
    (status = 404, description = "No such agent", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/agents/{agent}/key")]
pub async fn replace_agent_key(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MemberId)>,
) -> Answer<AgentKey> {
    let (id, agent) = path.into_inner();
    let workspace = manager(&req, &stores, id, agent).await?;
    let (key, token) = new_key();
    stores.agents.replace_agent_key(id, workspace.member, agent, &key).await.map_err(|e| refusal(&e))?;
    Ok(Json(AgentKey { agent: one(&stores, &workspace, agent).await?, token }))
}

fn grantee(sent: &AgentGrant) -> Result<Grantee, Refusal> {
    let id = |text: &str| uuid::Uuid::try_parse(text).map_err(|_| Refusal::invalid(GRANT_INVALID));
    match (&sent.member, &sent.team) {
        (None, None) => Ok(Grantee::Workspace),
        (Some(member), None) => Ok(Grantee::Member(MemberId(id(member)?))),
        (None, Some(team)) => Ok(Grantee::Team(bento_domain::TeamId(id(team)?))),
        (Some(_), Some(_)) => Err(Refusal::invalid(GRANT_INVALID)),
    }
}

async fn grant(
    req: &HttpRequest,
    stores: &Stores,
    path: (WorkspaceId, MemberId),
    sent: &AgentGrant,
    on: bool,
) -> Answer<Agent> {
    let (id, agent) = path;
    let workspace = manager(req, stores, id, agent).await?;
    let to = grantee(sent)?;
    stores.agents.grant_agent(id, workspace.member, agent, to, on).await.map_err(|e| refusal(&e))?;
    Ok(Json(one(stores, &workspace, agent).await?))
}

/// Grant an agent
///
/// To a member, a team, or, with neither, the whole workspace: they may start its sessions too. It never widens what
/// its key reads: that is its teams.
#[utoipa::path(tag = "agents", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("agent" = String, Path, description = "Id of the agent"),
), responses(
    (status = 200, description = "Granted, once", body = Agent),
    (status = 403, description = "Neither its owner nor an admin", body = Problem),
    (status = 404, description = "No such agent", body = Problem),
    (status = 422, description = "No such member or team in this workspace, or both", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/agents/{agent}/grants")]
pub async fn grant_agent(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MemberId)>,
    sent: Json<AgentGrant>,
) -> Answer<Agent> {
    grant(&req, &stores, path.into_inner(), &sent, true).await
}

/// Take a grant of an agent back
#[utoipa::path(tag = "agents", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("agent" = String, Path, description = "Id of the agent"),
    ("member" = Option<String>, Query, description = "Id of the member it was granted to"),
    ("team" = Option<String>, Query, description = "Id of the team it was granted to; neither: the workspace"),
), responses(
    (status = 200, description = "Taken back, or never given", body = Agent),
    (status = 403, description = "Neither its owner nor an admin", body = Problem),
    (status = 404, description = "No such agent", body = Problem),
    (status = 422, description = "Both a member and a team", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/agents/{agent}/grants")]
pub async fn ungrant_agent(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MemberId)>,
    sent: Query<AgentGrant>,
) -> Answer<Agent> {
    grant(&req, &stores, path.into_inner(), &sent, false).await
}
