//! The agents of a workspace (#134): members that are programs, each with its own key (ADR-0009). Its members see
//! them, and which they may start (ADR-0016); only its admins, signed in, change them.

use actix_web::HttpRequest;
use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{delete, get, patch, post};
use bento_api::{Agent, AgentDetails, AgentGrant, AgentKey, LaunchMode, OnOwnerLeave, Problem, rules};
use bento_domain::ports::StoreError;
use bento_domain::{Grantee, MemberId, NewApiKey, Workspace, WorkspaceId};

use super::issues::date;
use super::members::admin;
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal};
use crate::{Stores, auth};

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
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

/// As `workspace`'s member sees it: the settings only for who manages it.
fn body(workspace: &Workspace, agent: bento_domain::Agent) -> Agent {
    let mode = match agent.mode {
        bento_domain::LaunchMode::Headless => LaunchMode::Headless,
        bento_domain::LaunchMode::Interactive => LaunchMode::Interactive,
    };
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
    Ok(bento_domain::AgentDetails { name, mode, settings: sent.settings.clone() })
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

/// Create an agent
///
/// A member of the workspace that is a program, with a key that reads and writes as it. Add it to a team to assign it
/// that team's issues. It cannot sign in, and is never notified.
#[utoipa::path(tag = "agents", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Created, with its key's token", body = AgentKey),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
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
    let workspace = admin(&req, &stores, *id).await?;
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
    (status = 403, description = "Not an admin of this workspace", body = Problem),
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
    let workspace = admin(&req, &stores, id).await?;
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
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such agent", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/agents/{agent}")]
pub async fn deactivate_agent(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MemberId)>,
) -> Answer<Vec<Agent>> {
    let (id, agent) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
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
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such agent", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/agents/{agent}/key")]
pub async fn replace_agent_key(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MemberId)>,
) -> Answer<AgentKey> {
    let (id, agent) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    let (key, token) = new_key();
    stores.agents.replace_agent_key(id, workspace.member, agent, &key).await.map_err(|e| refusal(&e))?;
    Ok(Json(AgentKey { agent: one(&stores, &workspace, agent).await?, token }))
}
