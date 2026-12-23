//! The agents of a workspace (#134): members that are programs, each with its own key (ADR-0009). Only its admins,
//! signed in, see and change them.

use actix_web::HttpRequest;
use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{delete, get, patch, post};
use bento_api::{Agent, AgentDetails, AgentKey, LaunchMode, Problem, rules};
use bento_domain::ports::StoreError;
use bento_domain::{MemberId, NewApiKey, WorkspaceId};

use super::issues::date;
use super::members::admin;
use super::teams::not_found;
use super::{Answer, Refusal};
use crate::{Stores, auth};

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, "Another agent has this name."),
        e => Refusal::failed(e),
    }
}

fn body(agent: bento_domain::Agent) -> Agent {
    let mode = match agent.mode {
        bento_domain::LaunchMode::Headless => LaunchMode::Headless,
        bento_domain::LaunchMode::Interactive => LaunchMode::Interactive,
    };
    Agent {
        id: agent.id.to_string(),
        name: agent.name,
        mode,
        settings: agent.settings,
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

async fn list(stores: &Stores, id: WorkspaceId) -> Answer<Vec<Agent>> {
    let agents = stores.agents.agents(id).await.map_err(|e| refusal(&e))?;
    Ok(Json(agents.into_iter().map(body).collect()))
}

async fn one(stores: &Stores, id: WorkspaceId, agent: MemberId) -> Result<Agent, Refusal> {
    let Json(agents) = list(stores, id).await?;
    agents.into_iter().find(|a| a.id == agent.to_string()).ok_or_else(not_found)
}

/// List the agents
#[utoipa::path(tag = "agents", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Those in use, by name", body = Vec<Agent>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/agents")]
pub async fn read_agents(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Agent>> {
    admin(&req, &stores, *id).await?;
    list(&stores, *id).await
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
    Ok(Json(AgentKey { agent: one(&stores, *id, made).await?, token }))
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
    Ok(Json(one(&stores, id, agent).await?))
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
    list(&stores, id).await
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
    Ok(Json(AgentKey { agent: one(&stores, id, agent).await?, token }))
}
