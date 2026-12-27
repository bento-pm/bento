//! The machines that run agents (ADR-0034). An admin, signed in, registers them and says what they may run; a runner
//! calls with its own key, which opens nothing but its sessions.

use actix_web::HttpRequest;
use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{delete, get, patch, post};
use bento_api::{
    Comment, Issue, NewComment, Problem, RegisteredRunner, RunnerAgent, RunnerCreated, RunnerDetails, RunnerSelf, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{AgentSessionId, IssueId, MemberId, RunnerId, Workspace, WorkspaceId};

use super::agent_sessions::{ClaimQuery, state};
use super::issues::{date, find, full};
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal, caller, comments, workspace_admin};
use crate::auth::Caller;
use crate::{Stores, auth};

const NAME_TAKEN: &str = "Another runner has this name.";
const AGENTS_INVALID: &str = "Pick agents of this workspace.";
const DETAILS_INVALID: &str = "A runner has a name and up to 16 labels, without spaces.";
const RUNNERS_ONLY: &str = "Only a registered runner's key does this.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, NAME_TAKEN),
        StoreError::Invalid(what) if what == "agents" => Refusal::invalid(AGENTS_INVALID),
        e => Refusal::failed(e),
    }
}

/// The runner whose key calls. `None`: a person, or a key that acts as a member.
pub(super) async fn calling(
    req: &HttpRequest,
    stores: &Stores,
    id: WorkspaceId,
) -> Result<Option<bento_domain::RegisteredRunner>, Refusal> {
    match caller(req, stores).await? {
        Caller::Runner(runner) if runner.workspace == id => Ok(Some(runner)),
        Caller::Runner(_) => Err(not_found()),
        Caller::Person(_) | Caller::Key(_) | Caller::Sessions(_) => Ok(None),
    }
}

/// The workspace as the agent of a session sees it, for the runner that took it.
async fn holding(stores: &Stores, runner: RunnerId, session: AgentSessionId) -> Result<(Workspace, IssueId), Refusal> {
    let (agent, issue) = stores.runners.held_by(runner, session).await.map_err(|e| refusal(&e))?;
    let workspace = stores.workspaces.of_member(agent).await.map_err(|e| Refusal::failed(&e))?;
    Ok((workspace.ok_or_else(not_found)?, issue))
}

/// Who calls with a grant that has the `sessions` scope (#285). `None`: anyone else.
pub(super) async fn driver(req: &HttpRequest, stores: &Stores, id: WorkspaceId) -> Result<Option<MemberId>, Refusal> {
    match caller(req, stores).await? {
        Caller::Key(key) | Caller::Sessions(key) if key.scopes.sessions => {
            if key.workspace == id {
                Ok(Some(key.member))
            } else {
                Err(not_found())
            }
        }
        _ => Ok(None),
    }
}

/// The workspace as the agent of a session sees it, for the person who runs it themselves. Asked again at each call:
/// they may have lost the agent, or the issue.
pub(super) async fn driving(
    stores: &Stores,
    id: WorkspaceId,
    member: MemberId,
    session: AgentSessionId,
) -> Result<Workspace, Refusal> {
    let agent = stores.sessions.driven_by(id, member, session).await.map_err(|e| refusal(&e))?;
    stores.workspaces.of_member(agent).await.map_err(|e| Refusal::failed(&e))?.ok_or_else(not_found)
}

/// Who reports on a session: its agent, called by its own key, by the runner that took the session, or by the person
/// who started it, through an application they let do it.
pub(super) async fn reporter(
    req: &HttpRequest,
    stores: &Stores,
    id: WorkspaceId,
    session: AgentSessionId,
) -> Result<Workspace, Refusal> {
    if let Some(member) = driver(req, stores, id).await? {
        return driving(stores, id, member, session).await;
    }
    match calling(req, stores, id).await? {
        Some(runner) => Ok(holding(stores, runner.id, session).await?.0),
        None => own_workspace(req, stores, id).await,
    }
}

/// The agent and the issue of the session this runner holds with `claim`, held one lease more.
async fn at_work(
    req: &HttpRequest,
    stores: &Stores,
    (id, session): (WorkspaceId, AgentSessionId),
    claim: uuid::Uuid,
) -> Result<(Workspace, String), Refusal> {
    let runner = calling(req, stores, id).await?.ok_or_else(|| Refusal::new(StatusCode::FORBIDDEN, RUNNERS_ONLY))?;
    let (workspace, issue) = holding(stores, runner.id, session).await?;
    let Json(now) = state(stores, &workspace, session, claim).await?;
    if !matches!(now.status, bento_api::SessionStatus::Running | bento_api::SessionStatus::Waiting) {
        return Err(Refusal::new(StatusCode::CONFLICT, super::agent_sessions::NOT_RUNNING));
    }
    Ok((workspace, issue.to_string()))
}

fn body(runner: bento_domain::RegisteredRunner) -> RegisteredRunner {
    RegisteredRunner {
        id: runner.id.to_string(),
        name: runner.details.name,
        labels: runner.details.labels,
        agents: runner.details.agents.iter().map(ToString::to_string).collect(),
        created_at: date(runner.created_at),
        last_seen_at: runner.last_seen_at.map(date),
        online: runner.online,
    }
}

fn checked(sent: &RunnerDetails) -> Result<bento_domain::RunnerDetails, Refusal> {
    let name = sent.name.trim().to_owned();
    let mut labels: Vec<String> = sent.labels.iter().map(|l| l.trim().to_owned()).collect();
    labels.sort();
    labels.dedup();
    if !rules::valid_runner_label(&name)
        || labels.len() > rules::RUNS_ON_MAX
        || !labels.iter().all(|l| rules::valid_runner_label(l))
    {
        return Err(Refusal::invalid(DETAILS_INVALID));
    }
    let agents = sent.agents.iter().map(|a| uuid::Uuid::try_parse(a).map(MemberId)).collect::<Result<_, _>>();
    Ok(bento_domain::RunnerDetails { name, labels, agents: agents.map_err(|_| Refusal::invalid(AGENTS_INVALID))? })
}

/// The membership of an admin, signed in.
async fn admin(req: &HttpRequest, stores: &Stores, id: WorkspaceId) -> Result<MemberId, Refusal> {
    workspace_admin(req, stores, id).await?;
    Ok(own_workspace(req, stores, id).await?.member)
}

async fn list(stores: &Stores, id: WorkspaceId) -> Answer<Vec<RegisteredRunner>> {
    let runners = stores.runners.registered(id).await.map_err(|e| refusal(&e))?;
    Ok(Json(runners.into_iter().map(body).collect()))
}

async fn one(stores: &Stores, id: WorkspaceId, runner: RunnerId) -> Result<RegisteredRunner, Refusal> {
    let Json(runners) = list(stores, id).await?;
    runners.into_iter().find(|r| r.id == runner.to_string()).ok_or_else(not_found)
}

/// List the registered runners
#[utoipa::path(tag = "runners", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "By name", body = Vec<RegisteredRunner>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/registered-runners")]
pub async fn read_registered_runners(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
) -> Answer<Vec<RegisteredRunner>> {
    admin(&req, &stores, *id).await?;
    list(&stores, *id).await
}

/// Register a runner
///
/// A machine that runs agents, with a key of its own. It only sees and takes the sessions of these agents whose
/// `runs_on` its name and labels cover. From then on, the keys of these agents no longer claim sessions: only their
/// registered runners do.
#[utoipa::path(tag = "runners", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Registered, with its key", body = RunnerCreated),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 409, description = "Another runner has this name", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/registered-runners")]
pub async fn register_runner(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    sent: Json<RunnerDetails>,
) -> Answer<RunnerCreated> {
    let by = admin(&req, &stores, *id).await?;
    let details = checked(&sent)?;
    let token = format!("{}{}", auth::RUNNER_PREFIX, auth::random_token());
    let made = stores.runners.register(*id, by, &details, &auth::sha256(&token)).await.map_err(|e| refusal(&e))?;
    Ok(Json(RunnerCreated { runner: one(&stores, *id, made).await?, token }))
}

/// Change a runner
///
/// Its key stays. A session it runs for an agent taken off is no longer its own: it goes back to pending.
#[utoipa::path(tag = "runners", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("runner" = String, Path, description = "Id of the runner"),
), responses(
    (status = 200, description = "Changed", body = RegisteredRunner),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such runner", body = Problem),
    (status = 409, description = "Another runner has this name", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = [])))]
#[patch("/api/v1/workspaces/{id}/registered-runners/{runner}")]
pub async fn change_runner(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, RunnerId)>,
    sent: Json<RunnerDetails>,
) -> Answer<RegisteredRunner> {
    let (id, runner) = path.into_inner();
    let by = admin(&req, &stores, id).await?;
    stores.runners.change_runner(id, by, runner, &checked(&sent)?).await.map_err(|e| refusal(&e))?;
    Ok(Json(one(&stores, id, runner).await?))
}

/// Remove a runner
///
/// Its key stops at once, and the sessions it runs go back to pending. An agent left without a registered runner is
/// run with its own key again.
#[utoipa::path(tag = "runners", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("runner" = String, Path, description = "Id of the runner"),
), responses(
    (status = 200, description = "Removed: the runners left", body = Vec<RegisteredRunner>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such runner", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/registered-runners/{runner}")]
pub async fn remove_runner(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, RunnerId)>,
) -> Answer<Vec<RegisteredRunner>> {
    let (id, runner) = path.into_inner();
    let by = admin(&req, &stores, id).await?;
    stores.runners.remove_runner(id, by, runner).await.map_err(|e| refusal(&e))?;
    list(&stores, id).await
}

/// Read the runner whose key calls
///
/// What its admin registered: its name, its labels, its workspace and the agents it runs.
#[utoipa::path(tag = "runners", responses(
    (status = 200, description = "The runner", body = RunnerSelf),
    (status = 403, description = "Not a registered runner's key", body = Problem),
), security(("api_key" = [])))]
#[get("/api/v1/runner")]
pub async fn read_runner(req: HttpRequest, stores: Data<Stores>) -> Answer<RunnerSelf> {
    let Caller::Runner(runner) = caller(&req, &stores).await? else {
        return Err(Refusal::new(StatusCode::FORBIDDEN, RUNNERS_ONLY));
    };
    let mut agents = Vec::with_capacity(runner.details.agents.len());
    let mut workspace_name = String::new();
    if let Some(&viewer) = runner.details.agents.first() {
        let all = stores.agents.agents(runner.workspace, viewer).await.map_err(|e| refusal(&e))?;
        let mine = all.into_iter().filter(|a| runner.details.agents.contains(&a.id));
        agents.extend(mine.map(|a| RunnerAgent { id: a.id.to_string(), name: a.name }));
        let workspace = stores.workspaces.of_member(viewer).await.map_err(|e| refusal(&e))?;
        workspace_name = workspace.map(|w| w.name).unwrap_or_default();
    }
    Ok(Json(RunnerSelf {
        name: runner.details.name,
        labels: runner.details.labels,
        workspace: runner.workspace.to_string(),
        workspace_name,
        agents,
    }))
}

/// Read the issue of a session one runs
///
/// With a registered runner's key: the only issues it reads.
#[utoipa::path(tag = "runners", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("session" = String, Path, description = "Id of the session"),
    ("claim" = String, Query, description = "The `claim` the session was taken with"),
), responses(
    (status = 200, description = "The issue, and the session held", body = Issue),
    (status = 403, description = "Not a registered runner's key", body = Problem),
    (status = 404, description = "Not a session of this runner", body = Problem),
    (status = 409, description = "Not this claim's any more, or not running", body = Problem),
), security(("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/agent-sessions/{session}/issue")]
pub async fn read_session_issue(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, AgentSessionId)>,
    claim: actix_web::web::Query<ClaimQuery>,
) -> Answer<Issue> {
    let (workspace, issue) = at_work(&req, &stores, path.into_inner(), claim.claim).await?;
    let (issue, description, _) = find(&stores, &workspace, &issue).await?;
    Ok(Json(full(issue, description)))
}

/// Comment the issue of a session one runs
///
/// With a registered runner's key: written as the agent of the session.
#[utoipa::path(tag = "runners", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("session" = String, Path, description = "Id of the session"),
    ("claim" = String, Query, description = "The `claim` the session was taken with"),
), responses(
    (status = 200, description = "Written, and the session held", body = Comment),
    (status = 403, description = "Not a registered runner's key, or the agent is not in this team", body = Problem),
    (status = 404, description = "Not a session of this runner", body = Problem),
    (status = 409, description = "Not this claim's any more, or not running", body = Problem),
    (status = 422, description = "Empty, too long, or an answer to a reply", body = Problem),
), security(("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/agent-sessions/{session}/comments")]
pub async fn comment_session_issue(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, AgentSessionId)>,
    claim: actix_web::web::Query<ClaimQuery>,
    new: Json<NewComment>,
) -> Answer<Comment> {
    let (workspace, issue) = at_work(&req, &stores, path.into_inner(), claim.claim).await?;
    comments::create(&stores, &workspace, &issue, &new).await
}
