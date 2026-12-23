//! The runs of agents on an issue (#50). Assigning the issue to an agent opens one; anyone who may change the issue
//! opens one by hand, or cancels one.

use actix_web::HttpRequest;
use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{get, post};
use bento_api::{AgentSession, NewAgentSession, Problem, SessionStatus, rules};
use bento_domain::ports::StoreError;
use bento_domain::{AgentSessionId, IssueId, MemberId, Workspace, WorkspaceId};

use super::issues::{date, find, own};
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal};
use crate::Stores;

const AGENT_INVALID: &str = "Pick an agent of this workspace that sees this issue: add it to the team first.";
const OPEN: &str = "This agent already has a session open on this issue.";
const ENDED: &str = "This session has already ended.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, OPEN),
        StoreError::Invalid(what) if what == "agent" => Refusal::invalid(AGENT_INVALID),
        StoreError::Invalid(what) if what == "status" => Refusal::new(StatusCode::CONFLICT, ENDED),
        e => Refusal::failed(e),
    }
}

fn body(s: bento_domain::AgentSession) -> AgentSession {
    use bento_domain::SessionStatus as S;
    let status = match s.status {
        S::Pending => SessionStatus::Pending,
        S::Running => SessionStatus::Running,
        S::Waiting => SessionStatus::Waiting,
        S::Succeeded => SessionStatus::Succeeded,
        S::Failed => SessionStatus::Failed,
        S::Canceled => SessionStatus::Canceled,
    };
    AgentSession {
        id: s.id.to_string(),
        issue: s.issue.to_string(),
        agent: s.agent.to_string(),
        started_by: s.started_by.to_string(),
        status,
        runs_on: s.runs_on,
        runner: s.runner,
        external_url: s.external_url,
        input_tokens: s.input_tokens,
        output_tokens: s.output_tokens,
        cost_micros: s.cost_micros,
        summary: s.summary,
        branch: s.branch,
        pull_request: s.pull_request,
        created_at: date(s.created_at),
        updated_at: date(s.updated_at),
        ended_at: s.ended_at.map(date),
    }
}

async fn list(stores: &Stores, workspace: &Workspace, issue: IssueId) -> Answer<Vec<AgentSession>> {
    let sessions = stores.sessions.sessions(workspace.id, issue).await.map_err(|e| refusal(&e))?;
    Ok(Json(sessions.into_iter().map(body).collect()))
}

/// List the agent sessions of an issue
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as ENG-123"),
), responses(
    (status = 200, description = "The last first", body = Vec<AgentSession>),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions")]
pub async fn read_agent_sessions(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<Vec<AgentSession>> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, ..) = find(&stores, &workspace, &name).await?;
    list(&stores, &workspace, issue.id).await
}

/// Launch an agent on an issue
///
/// Opens a pending session for a runner of the agent to take: to run the issue again, or with another agent than its
/// assignee. Assigning the issue to an agent does the same.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as ENG-123"),
), responses(
    (status = 200, description = "Opened: the sessions of the issue, the last first", body = Vec<AgentSession>),
    (status = 403, description = "Not a member of the issue's team, or a key that only reads", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
    (status = 409, description = "This agent already has a session open on this issue", body = Problem),
    (status = 422, description = "No such agent, or runs_on is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions")]
pub async fn launch_agent(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    sent: Json<NewAgentSession>,
) -> Answer<Vec<AgentSession>> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let issue = own(&stores, &workspace, &name).await?;
    let agent = sent.agent.parse().map(MemberId).map_err(|_| Refusal::invalid(AGENT_INVALID))?;
    let runs_on: Vec<String> = sent.runs_on.iter().map(|label| label.trim().to_owned()).collect();
    if runs_on.len() > rules::RUNS_ON_MAX || !runs_on.iter().all(|label| rules::valid_runner_label(label)) {
        return Err(Refusal::invalid(rules::RUNS_ON_INVALID));
    }
    stores.sessions.launch(id, workspace.member, issue.id, agent, &runs_on).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace, issue.id).await
}

/// Cancel an agent session
///
/// Its runner sees it at its next heartbeat, and stops.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as ENG-123"),
    ("session" = String, Path, description = "Id of the session"),
), responses(
    (status = 200, description = "Canceled: the sessions of the issue, the last first", body = Vec<AgentSession>),
    (status = 403, description = "Not a member of the issue's team, or a key that only reads", body = Problem),
    (status = 404, description = "No such session on this issue", body = Problem),
    (status = 409, description = "It has already ended", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/cancel")]
pub async fn cancel_agent_session(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String, AgentSessionId)>,
) -> Answer<Vec<AgentSession>> {
    let (id, name, session) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let issue = own(&stores, &workspace, &name).await?;
    let sessions = stores.sessions.sessions(id, issue.id).await.map_err(|e| refusal(&e))?;
    if !sessions.iter().any(|s| s.id == session) {
        return Err(not_found());
    }
    stores.sessions.cancel(id, workspace.member, session).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace, issue.id).await
}
