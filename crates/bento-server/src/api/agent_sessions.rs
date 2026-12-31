//! The runs of agents on an issue (#50). Assigning the issue to an agent opens one; anyone who may change the issue
//! opens one by hand; its owner or an admin cancels it (ADR-0015).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use actix_web::HttpRequest;
use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{delete, get, patch, post, put};
use bento_api::{
    AgentSession, Claim, ClaimedNames, ClaimedSession, Decision, EarlierSession, Evidence, EvidenceKind,
    EvidenceResult, NewAgentSession, Problem, Runner, RunnerPresence, SessionAnswer, SessionEnd, SessionEvidence,
    SessionInvite, SessionLogEntry, SessionLogPage, SessionReport, SessionState, SessionStatus, SessionSteps,
    SessionWithIssue, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{
    AgentSessionId, AttachmentId, CriterionId, IssueId, IssueRef, MemberId, SessionFilter, SessionOrder, TeamId,
    Workspace, WorkspaceId,
};
use chrono::{DateTime, Utc};

use super::issues::{body as issue_body, criteria_of, date, find, full, own};
use super::runners::{calling, driver, driving, reporter};
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal, caller};
use crate::Stores;
use crate::auth::Caller;

const AGENT_INVALID: &str = "Pick an agent of this workspace that sees this issue: add it to the team first.";
const OPEN: &str = "This agent already has a session open on this issue.";
pub(super) const NOT_GRANTED: &str = "Only its owner, an admin, or those it is granted to start this agent.";
const FOLLOWS_INVALID: &str = "Follow a session of this issue that has ended.";
const CRITERION_INVALID: &str = "A criterion is no longer one of this issue: read them again.";
const ATTACHMENT_INVALID: &str = "An attachment is not one of this issue.";
const ENDED: &str = "This session has already ended.";
pub(super) const NOT_RUNNING: &str =
    "This session is not running: canceled, ended, or taken back after its lease ran out.";
const SESSION_NEEDED: &str = "Say which session: this application only runs those you started.";
const AGENTS_ONLY: &str = "Only an agent's API key runs sessions.";
const NOT_YOURS: &str = "Only its owner, an admin, or those they invited answer this session.";
const NOT_OWNER: &str = "Only the owner of this session, or an admin, invites others to answer it.";
const NOT_OWNER_CANCEL: &str = "Only the owner of this session, or an admin, cancels it.";
const INVITE_INVALID: &str = "Invite a member of this workspace who sees this issue.";
const NOT_WAITING: &str = "This session is not waiting for an answer.";
const ANSWERED: &str = "This session was answered already: its agent has not taken it up yet.";
const ANSWER_INVALID: &str = "Send one of its choices, or a text of at most 4096 bytes when it has none.";
const LOST: &str = "Another runner holds this session now, or this claim's lease ran out: stop.";
const REGISTERED: &str = "Only the runners registered for this agent take its sessions: use the key of one.";
const RUNNER_INVALID: &str = "A runner has a name and up to 16 labels, without spaces.";

/// How long a runner holds a session between two calls.
pub const LEASE_SECONDS: u16 = 60;
/// Claims after which a session whose lease ran out fails instead of going back to pending.
pub const CLAIMS_MAX: i32 = 3;
const WAIT_MAX: u8 = 30;

/// Why the budgets let no session open, if they are why.
pub(super) fn over_budget(e: &StoreError) -> Option<Refusal> {
    let StoreError::Invalid(what) = e else { return None };
    let why = match what.as_ref() {
        "budget" => "What agents may spend this month is spent: an admin can raise it.",
        "unpriced" => "The last session of this agent said no cost, and this team only runs agents that say it.",
        _ => return None,
    };
    Some(Refusal::new(StatusCode::CONFLICT, why))
}

pub(super) fn refusal(e: &StoreError) -> Refusal {
    if let Some(refusal) = over_budget(e) {
        return refusal;
    }
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, OPEN),
        StoreError::Invalid(what) if what == "agent" => Refusal::invalid(AGENT_INVALID),
        StoreError::Invalid(what) if what == "follows" => Refusal::invalid(FOLLOWS_INVALID),
        StoreError::Invalid(what) if what == "granted" => Refusal::new(StatusCode::FORBIDDEN, NOT_GRANTED),
        StoreError::Invalid(what) if what == "registered" => Refusal::new(StatusCode::FORBIDDEN, REGISTERED),
        StoreError::Invalid(what) if what == "status" => Refusal::new(StatusCode::CONFLICT, ENDED),
        e => Refusal::failed(e),
    }
}

fn status_body(status: bento_domain::SessionStatus) -> SessionStatus {
    use bento_domain::SessionStatus as S;
    match status {
        S::Pending => SessionStatus::Pending,
        S::Running => SessionStatus::Running,
        S::Waiting => SessionStatus::Waiting,
        S::Succeeded => SessionStatus::Succeeded,
        S::Failed => SessionStatus::Failed,
        S::Canceled => SessionStatus::Canceled,
    }
}

fn status_of(status: SessionStatus) -> bento_domain::SessionStatus {
    use bento_domain::SessionStatus as S;
    match status {
        SessionStatus::Pending => S::Pending,
        SessionStatus::Running => S::Running,
        SessionStatus::Waiting => S::Waiting,
        SessionStatus::Succeeded => S::Succeeded,
        SessionStatus::Failed => S::Failed,
        SessionStatus::Canceled => S::Canceled,
    }
}

pub(super) fn body(s: bento_domain::AgentSession) -> AgentSession {
    let status = status_body(s.status);
    AgentSession {
        waiting_for: s.waiting_for,
        choices: s.choices,
        answer: s.answer,
        lease_until: s.lease_until.map(date),
        id: s.id.to_string(),
        issue: s.issue.to_string(),
        agent: s.agent.to_string(),
        started_by: s.started_by.map(|member| member.to_string()),
        owner: s.owner.map(|member| member.to_string()),
        suggest: s.suggest,
        invited: s.invited.iter().map(ToString::to_string).collect(),
        status,
        runs_on: s.runs_on,
        instructions: s.instructions,
        from_branch: s.from_branch.filter(|branch| rules::valid_branch(branch)),
        follows: s.follows.map(|id| id.to_string()),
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
        evidence: s.evidence.into_iter().map(evidence).collect(),
        decisions: s.decisions.into_iter().map(decision).collect(),
    }
}

fn decision(d: bento_domain::Decision) -> Decision {
    Decision {
        what: d.what,
        why: d.why,
        instead_of: d.instead_of,
        question: d.question,
        answered_by: d.answered_by.map(|member| member.to_string()),
        created_at: date(d.created_at),
    }
}

/// Decisions as sent, checked.
fn decisions(sent: Vec<bento_api::NewDecision>) -> Result<Vec<bento_domain::NewDecision>, Refusal> {
    let invalid = || Refusal::invalid(rules::DECISIONS_INVALID);
    if sent.len() > rules::DECISIONS_MAX {
        return Err(invalid());
    }
    let one = |sent: bento_api::NewDecision| {
        let (what, why) = (sent.what.trim().to_owned(), sent.why.trim().to_owned());
        let instead_of = sent.instead_of.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
        let size = [Some(&what), Some(&why), instead_of.as_ref()].into_iter().flatten().map(String::len).sum::<usize>();
        if what.is_empty() || why.is_empty() || size > rules::DECISION_MAX {
            return Err(invalid());
        }
        Ok(bento_domain::NewDecision { what, why, instead_of })
    };
    sent.into_iter().map(one).collect()
}

fn evidence(e: bento_domain::Evidence) -> Evidence {
    use bento_domain::{EvidenceKind as Kind, EvidenceResult as Said};
    Evidence {
        criterion: e.proof.criterion.to_string(),
        wording: e.wording,
        result: match e.proof.result {
            Said::Met => EvidenceResult::Met,
            Said::NotMet => EvidenceResult::NotMet,
            Said::NotChecked => EvidenceResult::NotChecked,
        },
        kind: match e.proof.kind {
            Kind::Test => EvidenceKind::Test,
            Kind::Capture => EvidenceKind::Capture,
            Kind::Page => EvidenceKind::Page,
            Kind::Output => EvidenceKind::Output,
            Kind::Note => EvidenceKind::Note,
        },
        text: e.proof.text,
        attachment: e.proof.attachment.map(|a| a.to_string()),
        url: e.proof.url,
        head: e.proof.head,
        reworded: e.reworded,
        outdated: e.outdated,
        updated_at: date(e.updated_at),
    }
}

/// A proof as sent, checked; its criterion and its attachment are checked against the issue as it is kept.
fn proof(sent: bento_api::Proof) -> Result<bento_domain::Proof, Refusal> {
    use bento_domain::{EvidenceKind as Kind, EvidenceResult as Said};
    let invalid = || Refusal::invalid(rules::EVIDENCE_INVALID);
    let text = sent.text.trim().to_owned();
    let url = sent.url.map(|url| url.trim().to_owned()).filter(|url| !url.is_empty());
    let head = sent.head.map(|head| head.trim().to_owned()).filter(|head| !head.is_empty());
    if text.is_empty()
        || text.len() > rules::SESSION_TEXT_MAX
        || url.as_deref().is_some_and(|url| !rules::valid_link_url(url))
        || head.as_deref().is_some_and(|head| !rules::valid_commit(head))
    {
        return Err(invalid());
    }
    Ok(bento_domain::Proof {
        criterion: sent.criterion.parse().map(CriterionId).map_err(|_| Refusal::invalid(CRITERION_INVALID))?,
        result: match sent.result {
            EvidenceResult::Met => Said::Met,
            EvidenceResult::NotMet => Said::NotMet,
            EvidenceResult::NotChecked => Said::NotChecked,
        },
        kind: match sent.kind {
            EvidenceKind::Test => Kind::Test,
            EvidenceKind::Capture => Kind::Capture,
            EvidenceKind::Page => Kind::Page,
            EvidenceKind::Output => Kind::Output,
            EvidenceKind::Note => Kind::Note,
        },
        text,
        attachment: sent
            .attachment
            .map(|a| a.parse().map(AttachmentId))
            .transpose()
            .map_err(|_| Refusal::invalid(ATTACHMENT_INVALID))?,
        url,
        head,
    })
}

/// What the session that `session` follows made.
pub(super) async fn earlier(
    stores: &Stores,
    workspace: &Workspace,
    session: &bento_domain::AgentSession,
) -> Result<Option<EarlierSession>, Refusal> {
    let Some(follows) = session.follows else { return Ok(None) };
    let all = stores.sessions.sessions(workspace.id, session.issue).await.map_err(|e| refusal(&e))?;
    Ok(all.into_iter().find(|s| s.id == follows).map(|s| EarlierSession {
        id: s.id.to_string(),
        summary: s.summary,
        branch: s.branch,
        pull_request: s.pull_request,
    }))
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

#[derive(serde::Deserialize)]
pub struct LogQuery {
    pub(super) after: Option<bento_domain::EventId>,
    pub(super) before: Option<bento_domain::EventId>,
}

/// The token of the claim that holds the session, on every call of its runner.
#[derive(serde::Deserialize)]
pub struct ClaimQuery {
    pub(super) claim: uuid::Uuid,
}

#[derive(serde::Deserialize)]
pub struct AgentSessionsQuery {
    status: Option<SessionStatus>,
}

/// List the sessions of the agent or runner whose key calls
///
/// With the agent's key: its sessions, the oldest first, with their issues: the open ones (pending, running, waiting),
/// or those in `status`. An interactive runner lists the pending
/// ones for a person to pick, then claims that one. With a registered runner's key: the pending ones it may take, and
/// those it runs, of all its agents.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("status" = Option<SessionStatus>, Query, description = "Only those in this status. Left out: the open ones"),
), responses(
    (status = 200, description = "The oldest first, 100 at most", body = Vec<SessionWithIssue>),
    (status = 403, description = "Not an agent's key, nor a runner's", body = Problem),
    (status = 404, description = "No such workspace", body = Problem),
), security(("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/agent-sessions")]
pub async fn read_own_sessions(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<WorkspaceId>,
    query: actix_web::web::Query<AgentSessionsQuery>,
) -> Answer<Vec<SessionWithIssue>> {
    let id = path.into_inner();
    let status = query.status.map(status_of);
    let sessions = if let Some(runner) = calling(&req, &stores, id).await? {
        let mut sessions = stores.runners.runner_sessions(runner.id).await.map_err(|e| refusal(&e))?;
        sessions.retain(|s| status.is_none_or(|status| s.status == status));
        sessions
    } else {
        let workspace = own_workspace(&req, &stores, id).await?;
        let agent = agent(&stores, &workspace).await?;
        stores.sessions.agent_sessions(id, agent.id, status).await.map_err(|e| refusal(&e))?
    };
    // The teams each agent sees.
    let mut seen: HashMap<MemberId, Vec<TeamId>> = HashMap::new();
    let mut listed = Vec::with_capacity(sessions.len());
    // shortcut: one read per session, fine for the few an agent has open; a join when it shows in the times.
    for session in sessions {
        if let Entry::Vacant(teams) = seen.entry(session.agent) {
            let list = stores.teams.list(id, session.agent).await.map_err(|e| refusal(&e))?;
            teams.insert(list.iter().map(|team| team.id).collect());
        }
        let issue = match stores.issues.read(id, &IssueRef::Id(session.issue)).await {
            Err(StoreError::NotFound) => continue,
            read => read.map_err(|e| refusal(&e))?.0,
        };
        if seen.get(&session.agent).is_some_and(|teams| teams.contains(&issue.team)) && issue.trashed_at.is_none() {
            listed.push(SessionWithIssue { session: body(session), issue: issue_body(issue) });
        }
    }
    Ok(Json(listed))
}

#[derive(serde::Deserialize)]
pub struct SeenQuery {
    pub(super) issue: Option<String>,
    pub(super) agent: Option<MemberId>,
    #[serde(default)]
    pub(super) mine: bool,
    #[serde(default)]
    pub(super) all: bool,
}

/// List the sessions one sees
///
/// Those on the issues one sees, whichever the agent, with their issues.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = Option<String>, Query, description = "Only those of this issue: its id or identifier, such as ENG-123"),
    ("agent" = Option<String>, Query, description = "Only those of this agent: the id of its membership"),
    ("mine" = Option<bool>, Query, description = "Only those one owns: started, or whose recurring task one made"),
    ("all" = Option<bool>, Query, description = "Those that ended too. Left out: pending, running or waiting"),
), responses(
    (status = 200, description = "The last first, 100 at most", body = Vec<SessionWithIssue>),
    (status = 404, description = "No such workspace or issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/agent-sessions/seen")]
pub async fn read_seen_sessions(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<WorkspaceId>,
    query: actix_web::web::Query<SeenQuery>,
) -> Answer<Vec<SessionWithIssue>> {
    let workspace = own_workspace(&req, &stores, path.into_inner()).await?;
    seen(&stores, &workspace, query.into_inner()).await
}

/// What the route above does once it knows who calls; MCP's `list_sessions` too.
pub(super) async fn seen(stores: &Stores, workspace: &Workspace, query: SeenQuery) -> Answer<Vec<SessionWithIssue>> {
    let issue = match query.issue {
        Some(name) => Some(find(stores, workspace, &name).await?.0.id),
        None => None,
    };
    let owner = query.mine.then_some(workspace.member);
    let filter = SessionFilter { id: None, issue, agent: query.agent, owner, open: !query.all };
    let sessions = stores.sessions.seen_sessions(workspace.id, workspace.member, &filter).await;
    let mut issues: HashMap<IssueId, bento_api::Issue> = HashMap::new();
    let mut listed = Vec::new();
    // shortcut: one read per issue, 100 at most; a join when it shows in the times.
    for session in sessions.map_err(|e| refusal(&e))? {
        let issue = match issues.entry(session.issue) {
            Entry::Occupied(known) => known.get().clone(),
            Entry::Vacant(new) => match stores.issues.read(workspace.id, &IssueRef::Id(session.issue)).await {
                Err(StoreError::NotFound) => continue,
                read => new.insert(issue_body(read.map_err(|e| refusal(&e))?.0)).clone(),
            },
        };
        listed.push(SessionWithIssue { session: body(session), issue });
    }
    Ok(Json(listed))
}

/// One session, on an issue they see.
pub(super) async fn one(
    stores: &Stores,
    workspace: &Workspace,
    session: AgentSessionId,
) -> Result<bento_domain::AgentSession, Refusal> {
    let filter = SessionFilter { id: Some(session), ..SessionFilter::default() };
    let found = stores.sessions.seen_sessions(workspace.id, workspace.member, &filter).await;
    found.map_err(|e| refusal(&e))?.pop().ok_or_else(not_found)
}

/// Read a session, with its issue
///
/// On an issue one sees. With an OAuth token that has only the `sessions` scope: one the person may run.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("session" = String, Path, description = "Id of the session"),
), responses(
    (status = 200, description = "The session, and its issue with its description", body = SessionWithIssue),
    (status = 404, description = "No such session, or not one this application may run", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/agent-sessions/{session}")]
pub async fn read_agent_session(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, AgentSessionId)>,
) -> Answer<SessionWithIssue> {
    let (id, session) = path.into_inner();
    let workspace = match caller(&req, &stores).await? {
        Caller::Sessions(_) => reporter(&req, &stores, id, session).await?,
        _ => own_workspace(&req, &stores, id).await?,
    };
    let session = one(&stores, &workspace, session).await?;
    let (issue, description, _) = find(&stores, &workspace, &session.issue.to_string()).await?;
    Ok(Json(SessionWithIssue { session: body(session), issue: full(issue, description) }))
}

#[derive(serde::Deserialize)]
pub struct RunnersQuery {
    online: Option<bool>,
}

const LOG_PAGE: u16 = 100;

/// What an event of a session shows: a step as it was sent, a move with its status.
fn entry(event: bento_domain::Event) -> SessionLogEntry {
    let field = |name: &str| event.payload.get(name).and_then(serde_json::Value::as_str).map(str::to_owned);
    let (kind, text, tool, at) = if event.name == "agent_session.step" {
        (field("kind").unwrap_or_default(), field("text"), field("tool"), field("at"))
    } else {
        ("status".to_owned(), field("status"), None, None)
    };
    SessionLogEntry { id: event.id.to_string(), at: at.unwrap_or_else(|| date(event.occurred_at)), kind, text, tool }
}

/// Read what a session did
///
/// Without `after` nor `before`: the last page, to show a run as it is now. `before` goes back from there, `after`
/// follows it.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as ENG-123"),
    ("session" = String, Path, description = "Id of the session"),
    ("after" = Option<String>, Query, description = "The `next` of the page before, or the id of the last one known"),
    ("before" = Option<String>, Query, description = "The `earlier` of the page after, or the id of the first one known"),
), responses(
    (status = 200, description = "One page, the oldest first", body = SessionLogPage),
    (status = 422, description = "Both `after` and `before`", body = Problem),
    (status = 404, description = "No such session on this issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/log")]
pub async fn read_session_log(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String, AgentSessionId)>,
    query: actix_web::web::Query<LogQuery>,
) -> Answer<SessionLogPage> {
    let (id, name, session) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, ..) = find(&stores, &workspace, &name).await?;
    let sessions = stores.sessions.sessions(id, issue.id).await.map_err(|e| refusal(&e))?;
    if !sessions.iter().any(|s| s.id == session) {
        return Err(not_found());
    }
    log(&stores, id, session, &query, LOG_PAGE).await
}

/// `max` events of a session, as they show; MCP's `read_session` too.
pub(super) async fn log(
    stores: &Stores,
    id: WorkspaceId,
    session: AgentSessionId,
    query: &LogQuery,
    max: u16,
) -> Answer<SessionLogPage> {
    let full = |events: &Vec<bento_domain::Event>| events.len() == usize::from(max);
    let (events, next, earlier) = match (query.after, query.before) {
        (Some(_), Some(_)) => return Err(Refusal::invalid("Send `after` or `before`, not both.")),
        (Some(after), None) => {
            let events = stores.events.about(id, session.0, Some(after), max).await.map_err(|e| refusal(&e))?;
            let next = full(&events).then(|| events.last().map(|e| e.id.to_string())).flatten();
            (events, next, None)
        }
        (None, before) => {
            let events = stores.events.before(id, session.0, before, max).await.map_err(|e| refusal(&e))?;
            let earlier = full(&events).then(|| events.first().map(|e| e.id.to_string())).flatten();
            (events, None, earlier)
        }
    };
    // Who may answer is not something the run did, and its proofs show with the session.
    let done = events.into_iter().filter(|e| {
        !matches!(
            e.name.as_str(),
            "agent_session.invited" | "agent_session.uninvited" | "agent_session.proved" | "agent_session.dismissed"
        )
    });
    Ok(Json(SessionLogPage { entries: done.map(entry).collect(), next, earlier }))
}

/// Launch an agent on an issue
///
/// Opens a pending session for a runner of the agent to take: to run the issue again, or with another agent than its
/// assignee. Assigning the issue to an agent does the same, without an order. `follows` goes on from an earlier session,
/// on its branch, and its runner gets what that one made.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as ENG-123"),
), responses(
    (status = 200, description = "Opened: the sessions of the issue, the last first", body = Vec<AgentSession>),
    (status = 403, description = "Not a member of the issue's team, or a key that only reads", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
    (status = 409, description = "This agent already has a session open on this issue, or what agents may spend is spent", body = Problem),
    (status = 422, description = "No such agent, a field is not valid, or `follows` is not an ended session of this issue", body = Problem),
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
    let issue = open(&stores, &workspace, &name, &sent).await?.0;
    list(&stores, &workspace, issue).await
}

/// What the route above does once it knows who calls; MCP's `launch_agent` too.
pub(super) async fn open(
    stores: &Stores,
    workspace: &Workspace,
    name: &str,
    sent: &NewAgentSession,
) -> Result<(IssueId, AgentSessionId), Refusal> {
    let issue = own(stores, workspace, name).await?;
    let agent = sent.agent.parse().map(MemberId).map_err(|_| Refusal::invalid(AGENT_INVALID))?;
    let runs_on: Vec<String> = sent.runs_on.iter().map(|label| label.trim().to_owned()).collect();
    if runs_on.len() > rules::RUNS_ON_MAX || !runs_on.iter().all(|label| rules::valid_runner_label(label)) {
        return Err(Refusal::invalid(rules::RUNS_ON_INVALID));
    }
    let filled = |value: &Option<String>| value.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
    let (instructions, branch) = (filled(&sent.instructions), filled(&sent.branch));
    if instructions.as_ref().is_some_and(|text| text.len() > rules::INSTRUCTIONS_MAX) {
        return Err(Refusal::invalid(rules::INSTRUCTIONS_INVALID));
    }
    if branch.as_deref().is_some_and(|branch| !rules::valid_branch(branch)) {
        return Err(Refusal::invalid(rules::BRANCH_INVALID));
    }
    let follows = sent.follows.as_deref().map(|id| id.parse().map(AgentSessionId)).transpose();
    let follows = follows.map_err(|_| Refusal::invalid(FOLLOWS_INVALID))?;
    let order = SessionOrder { runs_on, instructions, branch, follows };
    let opened = stores.sessions.launch_with(workspace.id, workspace.member, issue.id, agent, &order).await;
    Ok((issue.id, opened.map_err(|e| refusal(&e))?))
}

/// Cancel an agent session
///
/// By its owner or an admin. Its runner sees it at its next heartbeat, and stops.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as ENG-123"),
    ("session" = String, Path, description = "Id of the session"),
), responses(
    (status = 200, description = "Canceled: the sessions of the issue, the last first", body = Vec<AgentSession>),
    (status = 403, description = "Not its owner nor an admin, or a key that only reads", body = Problem),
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
    let issue = cancel(&stores, &workspace, &name, session).await?;
    list(&stores, &workspace, issue).await
}

/// What the route above does once it knows who calls; MCP's `cancel_session` too.
pub(super) async fn cancel(
    stores: &Stores,
    workspace: &Workspace,
    name: &str,
    session: AgentSessionId,
) -> Result<IssueId, Refusal> {
    let issue = owned(stores, workspace, name, session, NOT_OWNER_CANCEL).await?;
    stores.sessions.cancel(workspace.id, workspace.member, session).await.map_err(|e| refusal(&e))?;
    Ok(issue.id)
}

/// Who answers it: its owner, an admin, or one they invited (ADR-0015).
fn may_answer(workspace: &Workspace, session: &bento_domain::AgentSession) -> bool {
    workspace.is_admin() || session.owner == Some(workspace.member) || session.invited.contains(&workspace.member)
}

/// The session of an issue they see, for its owner or an admin.
async fn owned(
    stores: &Stores,
    workspace: &Workspace,
    name: &str,
    session: AgentSessionId,
    refused: &'static str,
) -> Result<bento_domain::Issue, Refusal> {
    let (issue, _, _) = find(stores, workspace, name).await?;
    let sessions = stores.sessions.sessions(workspace.id, issue.id).await.map_err(|e| refusal(&e))?;
    let found = sessions.iter().find(|s| s.id == session).ok_or_else(not_found)?;
    if found.owner != Some(workspace.member) && !workspace.is_admin() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, refused));
    }
    Ok(issue)
}

/// Answer a waiting agent
///
/// By its owner: who started the session, or for one a recurring task opened on its schedule, who created the task
/// while they are in the issue's team. By an admin, or someone they invited to. Its runner gets the answer at its
/// next call.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as ENG-123"),
    ("session" = String, Path, description = "Id of the session"),
), request_body = SessionAnswer, responses(
    (status = 200, description = "Answered: the sessions of the issue, the last first", body = Vec<AgentSession>),
    (status = 403, description = "Not its owner, an admin, nor invited, or a key that only reads", body = Problem),
    (status = 404, description = "No such session on this issue", body = Problem),
    (status = 409, description = "It is not waiting, or was answered already", body = Problem),
    (status = 422, description = "Empty, too long, or not one of its choices", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/answer")]
pub async fn answer_agent_session(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String, AgentSessionId)>,
    sent: Json<SessionAnswer>,
) -> Answer<Vec<AgentSession>> {
    let (id, name, session) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let issue = answer(&stores, &workspace, &name, session, &sent.answer).await?;
    list(&stores, &workspace, issue).await
}

/// What the route above does once it knows who calls; MCP's `answer_session` too.
pub(super) async fn answer(
    stores: &Stores,
    workspace: &Workspace,
    name: &str,
    session: AgentSessionId,
    said: &str,
) -> Result<IssueId, Refusal> {
    let (issue, _, _) = find(stores, workspace, name).await?;
    let sessions = stores.sessions.sessions(workspace.id, issue.id).await.map_err(|e| refusal(&e))?;
    if !may_answer(workspace, sessions.iter().find(|s| s.id == session).ok_or_else(not_found)?) {
        return Err(Refusal::new(StatusCode::FORBIDDEN, NOT_YOURS));
    }
    let answer = said.trim();
    if answer.is_empty() || answer.len() > rules::SESSION_TEXT_MAX {
        return Err(Refusal::invalid(ANSWER_INVALID));
    }
    stores.sessions.answer(workspace.id, workspace.member, session, answer).await.map_err(|e| match e {
        StoreError::Invalid(what) if what == "answered" => Refusal::new(StatusCode::CONFLICT, ANSWERED),
        StoreError::Invalid(what) if what == "status" => Refusal::new(StatusCode::CONFLICT, NOT_WAITING),
        StoreError::Invalid(what) if what == "choice" => Refusal::invalid(ANSWER_INVALID),
        e => refusal(&e),
    })?;
    Ok(issue.id)
}

/// Invite someone to answer a session
///
/// By its owner or an admin. They must see the issue: a guest, only in a team they are in.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as ENG-123"),
    ("session" = String, Path, description = "Id of the session"),
), request_body = SessionInvite, responses(
    (status = 200, description = "Invited: the sessions of the issue, the last first", body = Vec<AgentSession>),
    (status = 403, description = "Not its owner nor an admin, or a key that only reads", body = Problem),
    (status = 404, description = "No such session on this issue", body = Problem),
    (status = 422, description = "Not a member who sees the issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/invited")]
pub async fn invite_to_answer(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String, AgentSessionId)>,
    sent: Json<SessionInvite>,
) -> Answer<Vec<AgentSession>> {
    let (id, name, session) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let issue = owned(&stores, &workspace, &name, session, NOT_OWNER).await?;
    let member = uuid::Uuid::try_parse(&sent.member).map(MemberId).map_err(|_| Refusal::invalid(INVITE_INVALID))?;
    let teams = stores.teams.list(id, member).await.map_err(|e| refusal(&e))?;
    if !teams.iter().any(|team| team.id == issue.team) {
        return Err(Refusal::invalid(INVITE_INVALID));
    }
    stores.sessions.invite(id, workspace.member, session, member, true).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace, issue.id).await
}

/// No longer let someone answer a session
///
/// By its owner or an admin.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as ENG-123"),
    ("session" = String, Path, description = "Id of the session"),
    ("member" = String, Path, description = "Id of the membership invited"),
), responses(
    (status = 200, description = "The sessions of the issue, the last first", body = Vec<AgentSession>),
    (status = 403, description = "Not its owner nor an admin, or a key that only reads", body = Problem),
    (status = 404, description = "No such session on this issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/invited/{member}")]
pub async fn uninvite_to_answer(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String, AgentSessionId, MemberId)>,
) -> Answer<Vec<AgentSession>> {
    let (id, name, session, member) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let issue = owned(&stores, &workspace, &name, session, NOT_OWNER).await?;
    stores.sessions.invite(id, workspace.member, session, member, false).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace, issue.id).await
}

/// Say a runner is there
///
/// With the agent's key, at least every 90 seconds, by a runner that waits for a person to pick a session rather than
/// claiming: it stays listed online. A registered runner need not: each of its calls says so.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
), request_body = RunnerPresence, responses(
    (status = 204, description = "Seen"),
    (status = 403, description = "Not an agent's key nor a runner's, or one that only reads", body = Problem),
    (status = 422, description = "A name or a label is not valid", body = Problem),
), security(("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/runners/presence")]
pub async fn runner_presence(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<WorkspaceId>,
    sent: Json<RunnerPresence>,
) -> Result<actix_web::HttpResponse, Refusal> {
    let id = path.into_inner();
    // Its key said it already.
    if calling(&req, &stores, id).await?.is_some() {
        return Ok(actix_web::HttpResponse::NoContent().finish());
    }
    let workspace = own_workspace(&req, &stores, id).await?;
    let agent = agent(&stores, &workspace).await?;
    let runner = sign(&sent.name, &sent.labels, false)?;
    stores.sessions.seen(workspace.id, agent.id, &runner).await.map_err(|e| refusal(&e))?;
    Ok(actix_web::HttpResponse::NoContent().finish())
}

/// A runner's name and labels, trimmed, or 422. `person`: with a person's token.
fn sign(name: &str, labels: &[String], person: bool) -> Result<bento_domain::RunnerSign, Refusal> {
    let runner = bento_domain::RunnerSign {
        name: name.trim().to_owned(),
        labels: labels.iter().map(|l| l.trim().to_owned()).collect(),
        person,
    };
    if !rules::valid_runner_label(&runner.name)
        || runner.labels.len() > rules::RUNS_ON_MAX
        || !runner.labels.iter().all(|l| rules::valid_runner_label(l))
    {
        return Err(Refusal::invalid(RUNNER_INVALID));
    }
    Ok(runner)
}

/// The agent whose key calls, and its settings.
async fn agent(stores: &Stores, workspace: &Workspace) -> Result<bento_domain::Agent, Refusal> {
    let agents = stores.agents.agents(workspace.id, workspace.member).await.map_err(|e| Refusal::failed(&e))?;
    agents
        .into_iter()
        .find(|a| a.id == workspace.member)
        .ok_or_else(|| Refusal::new(StatusCode::FORBIDDEN, AGENTS_ONLY))
}

fn running(e: &StoreError) -> Refusal {
    match e {
        StoreError::Invalid(what) if what == "status" => Refusal::new(StatusCode::CONFLICT, NOT_RUNNING),
        StoreError::Invalid(what) if what == "claim" => Refusal::new(StatusCode::CONFLICT, LOST),
        StoreError::Invalid(what) if what == "criterion" => Refusal::invalid(CRITERION_INVALID),
        StoreError::Invalid(what) if what == "attachment" => Refusal::invalid(ATTACHMENT_INVALID),
        e => refusal(e),
    }
}

/// Every call of a runner holds the session a lease more, and tells it where the session is.
pub(super) async fn state(
    stores: &Stores,
    workspace: &Workspace,
    session: AgentSessionId,
    claim: uuid::Uuid,
) -> Answer<SessionState> {
    let held = stores
        .sessions
        .heartbeat(workspace.id, workspace.member, session, claim, LEASE_SECONDS)
        .await
        .map_err(|e| running(&e))?;
    Ok(Json(SessionState { status: status_body(held.status), lease_seconds: LEASE_SECONDS, answer: held.answer }))
}

fn choices(sent: &[String]) -> Result<Vec<String>, Refusal> {
    let kept: Vec<String> = sent.iter().map(|c| c.trim().to_owned()).collect();
    if kept.len() > rules::CHOICES_MAX || kept.iter().any(|c| c.is_empty() || c.len() > rules::CHOICE_MAX) {
        return Err(Refusal::invalid(rules::SESSION_REPORT_INVALID));
    }
    Ok(kept)
}

fn text(value: Option<&String>, max: usize) -> Result<Option<String>, Refusal> {
    match value.map(|v| v.trim()) {
        Some(v) if v.len() > max => Err(Refusal::invalid(rules::SESSION_REPORT_INVALID)),
        Some("") | None => Ok(None),
        Some(v) => Ok(Some(v.to_owned())),
    }
}

fn link(value: Option<&String>) -> Result<Option<String>, Refusal> {
    match text(value, rules::WEBHOOK_URL_MAX)? {
        Some(url) if !rules::valid_webhook_url(&url) => Err(Refusal::invalid(rules::SESSION_REPORT_INVALID)),
        url => Ok(url),
    }
}

fn usage(u: bento_api::SessionUsage) -> Result<bento_domain::Usage, Refusal> {
    let model = u.model.map(|model| model.trim().to_owned()).filter(|model| !model.is_empty());
    if model.as_ref().is_some_and(|model| model.chars().count() > rules::MODEL_MAX) {
        return Err(Refusal::invalid(rules::MODEL_INVALID));
    }
    Ok(bento_domain::Usage {
        input_tokens: i64::from(u.input_tokens),
        output_tokens: i64::from(u.output_tokens),
        cost_micros: i64::from(u.cost_micros),
        model,
    })
}

/// Who claims: an agent's key, for the machine that says it is so, a person's application (#285), or a registered
/// runner's key.
enum Claimer {
    Agent(MemberId, bento_domain::RunnerSign),
    /// The member, for the session they started.
    Person(MemberId, AgentSessionId, bento_domain::RunnerSign),
    Registered(bento_domain::RunnerId),
}

/// The names a runner shows and picks its target by.
async fn names(
    stores: &Stores,
    workspace: &Workspace,
    agent: &str,
    session: &bento_domain::AgentSession,
    issue: &bento_domain::Issue,
) -> Result<ClaimedNames, Refusal> {
    let project = match issue.project {
        // Deleted since: no name.
        Some(project) => match stores.projects.project(workspace.id, project).await {
            Err(StoreError::NotFound) => None,
            read => Some(read.map_err(|e| refusal(&e))?.0.details.name),
        },
        None => None,
    };
    let (_, all) = stores.labels.labels(workspace.id, &[issue.team]).await.map_err(|e| refusal(&e))?;
    let labels = issue.labels.iter().filter_map(|id| all.iter().find(|l| l.id == *id)).map(|l| l.details.name.clone());
    let started_by = match session.started_by {
        Some(member) => {
            let members = stores.members.members(workspace.id).await.map_err(|e| refusal(&e))?;
            members.into_iter().find(|m| m.id == member).map(|m| m.name)
        }
        None => None,
    };
    let (url_key, agent) = (workspace.url_key.clone(), agent.to_owned());
    Ok(ClaimedNames { url_key, agent, project, labels: labels.collect(), started_by })
}

/// Take a session to run
///
/// With the agent's key. Every later call about the session sends the `claim` of the answer: a runner that lost the
/// session gets 409 and stops, and cannot hold it for the runner that took it next. Takes the oldest pending session of the agent whose `runs_on` this runner matches (its
/// labels, or its name), or waits up to `wait` seconds for one. The runner then calls within `lease_seconds`, or the
/// session goes back to pending.
///
/// With a registered runner's key: among the sessions of its agents, by the name and labels it was registered with;
/// `name` and `labels` are not read. Once an agent has a registered runner, the agent's own key gets 403.
///
/// With an OAuth token that has the `sessions` scope: only a `session` the person started, of an interactive agent they
/// may start.
#[utoipa::path(tag = "agent-sessions", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Taken", body = ClaimedSession),
    (status = 204, description = "None to take in time: claim again"),
    (status = 403, description = "Not an agent's key nor a runner's, or one that only reads", body = Problem),
    (status = 422, description = "The name or a label is not valid", body = Problem),
), security(("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/agent-sessions/claim")]
pub async fn claim_agent_session(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<WorkspaceId>,
    live: Data<super::live::Live>,
    sent: Json<Claim>,
) -> Result<actix_web::HttpResponse, Refusal> {
    let id = path.into_inner();
    let Claim { name, labels, session, wait } = sent.into_inner();
    let only = session.map(|s| s.parse().map(AgentSessionId)).transpose().map_err(|_| not_found())?;
    let (by, agents) = if let Some(member) = driver(&req, &stores, id).await? {
        let session = only.ok_or_else(|| Refusal::invalid(SESSION_NEEDED))?;
        let agent = driving(&stores, id, member, session).await?.member;
        (Claimer::Person(member, session, sign(&name, &labels, true)?), vec![agent])
    } else if let Some(runner) = calling(&req, &stores, id).await? {
        (Claimer::Registered(runner.id), runner.details.agents)
    } else {
        let workspace = own_workspace(&req, &stores, id).await?;
        let agent = agent(&stores, &workspace).await?.id;
        (Claimer::Agent(agent, sign(&name, &labels, false)?), vec![agent])
    };
    // Listening before looking: a session opened in between still wakes it. A waiting claim holds no connection to
    // the database, and looks again only when a session of its agent is pending, whichever server opened it.
    let mut heard = live.hear();
    let wait = std::time::Duration::from_secs(u64::from(wait.unwrap_or(WAIT_MAX).min(WAIT_MAX)));
    let until = tokio::time::Instant::now().checked_add(wait).unwrap_or_else(tokio::time::Instant::now);
    let claimed = loop {
        let found = match &by {
            Claimer::Agent(agent, runner) => stores.sessions.claim(id, *agent, runner, only, LEASE_SECONDS).await,
            Claimer::Person(member, session, runner) => {
                // Again after each wait: what they may do can change in between.
                let agent = driving(&stores, id, *member, *session).await?.member;
                stores.sessions.claim(id, agent, runner, only, LEASE_SECONDS).await
            }
            Claimer::Registered(runner) => stores.runners.claim_as(*runner, only, LEASE_SECONDS).await,
        };
        let found = found.map_err(|e| refusal(&e))?;
        if let Some(claimed) = found {
            break claimed;
        }
        if !woken(&mut heard, &agents, until).await {
            return Ok(actix_web::HttpResponse::NoContent().finish());
        }
    };
    let (claimed, claim) = claimed;
    let workspace = stores.workspaces.of_member(claimed.agent).await.map_err(|e| Refusal::failed(&e))?;
    let workspace = workspace.ok_or_else(not_found)?;
    let agent = agent(&stores, &workspace).await?;
    let (issue, description, _) = find(&stores, &workspace, &claimed.issue.to_string()).await?;
    let Json(criteria) = criteria_of(&stores, &workspace, issue.id).await?;
    let follows = earlier(&stores, &workspace, &claimed).await?;
    let names = names(&stores, &workspace, &agent.name, &claimed, &issue).await?;
    let suggest_from = if claimed.suggest {
        let context = crate::suggest::context(&stores, id, issue.id).await.map_err(|e| refusal(&e))?;
        // The issue is in the claim already, whole.
        context.and_then(|c| match c.prompt {
            serde_json::Value::Object(mut from) => from.remove("issue").map(|_| from),
            _ => None,
        })
    } else {
        None
    };
    let taken = ClaimedSession {
        claim: claim.to_string(),
        session: body(claimed),
        issue: full(issue, description),
        criteria,
        follows,
        names,
        suggest_from,
        settings: agent.settings,
        lease_seconds: LEASE_SECONDS,
    };
    Ok(actix_web::HttpResponse::Ok().json(taken))
}

/// Hold a session
///
/// With the agent's key, within its lease. `canceled` in the answer: stop the agent.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("session" = String, Path, description = "Id of the session"),
    ("claim" = String, Query, description = "The `claim` the session was taken with"),
), responses(
    (status = 200, description = "Held while it runs", body = SessionState),
    (status = 403, description = "Not an agent's key nor a runner's, or one that only reads", body = Problem),
    (status = 404, description = "Not a session of this agent, or of this runner", body = Problem),
    (status = 409, description = "Not this claim's any more, or not running", body = Problem),
), security(("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/agent-sessions/{session}/heartbeat")]
pub async fn hold_agent_session(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, AgentSessionId)>,
    claim: actix_web::web::Query<ClaimQuery>,
) -> Answer<SessionState> {
    let (id, session) = path.into_inner();
    let workspace = reporter(&req, &stores, id, session).await?;
    state(&stores, &workspace, session, claim.claim).await
}

/// Report the steps of a session
///
/// With the agent's key. Each step is an `agent_session.step` event of the session, and its usage adds up.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("session" = String, Path, description = "Id of the session"),
    ("claim" = String, Query, description = "The `claim` the session was taken with"),
), responses(
    (status = 200, description = "Kept, and the session held", body = SessionState),
    (status = 403, description = "Not an agent's key nor a runner's, or one that only reads", body = Problem),
    (status = 404, description = "Not a session of this agent, or of this runner", body = Problem),
    (status = 409, description = "Not this claim's any more, or not running", body = Problem),
    (status = 422, description = "A step is not valid", body = Problem),
), security(("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/agent-sessions/{session}/steps")]
pub async fn add_session_steps(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, AgentSessionId)>,
    claim: actix_web::web::Query<ClaimQuery>,
    sent: Json<SessionSteps>,
) -> Answer<SessionState> {
    let (id, session) = path.into_inner();
    let workspace = reporter(&req, &stores, id, session).await?;
    add_steps(&stores, &workspace, session, claim.claim, sent.into_inner()).await
}

/// What the steps route does once it knows who calls; MCP's `report_step` too.
pub(super) async fn add_steps(
    stores: &Stores,
    workspace: &Workspace,
    session: AgentSessionId,
    claim: uuid::Uuid,
    sent: SessionSteps,
) -> Answer<SessionState> {
    let SessionSteps { steps, usage: used } = sent;
    let mut kept = Vec::with_capacity(steps.len());
    if !(1..=rules::STEPS_MAX).contains(&steps.len()) {
        return Err(Refusal::invalid(rules::STEPS_INVALID));
    }
    for step in steps {
        if !rules::valid_step(&step.kind, step.text.as_deref(), step.tool.as_deref()) {
            return Err(Refusal::invalid(rules::STEPS_INVALID));
        }
        let at = step
            .at
            .map(|at| DateTime::parse_from_rfc3339(&at).map(|at| at.with_timezone(&Utc)))
            .transpose()
            .map_err(|_| Refusal::invalid(rules::STEPS_INVALID))?;
        kept.push(bento_domain::Step { kind: step.kind, text: step.text, tool: step.tool, at });
    }
    stores
        .sessions
        .add_steps(workspace.id, workspace.member, session, claim, &kept, usage(used)?)
        .await
        .map_err(|e| running(&e))?;
    state(stores, workspace, session, claim).await
}

/// Tell where a session is
///
/// With the agent's key: `running`, or `waiting` for a person, and the session's page in the runner.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("session" = String, Path, description = "Id of the session"),
    ("claim" = String, Query, description = "The `claim` the session was taken with"),
), responses(
    (status = 200, description = "Saved, and the session held", body = SessionState),
    (status = 403, description = "Not an agent's key nor a runner's, or one that only reads", body = Problem),
    (status = 404, description = "Not a session of this agent, or of this runner", body = Problem),
    (status = 409, description = "Not this claim's any more, or not running", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/agent-sessions/{session}")]
pub async fn report_agent_session(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, AgentSessionId)>,
    claim: actix_web::web::Query<ClaimQuery>,
    sent: Json<SessionReport>,
) -> Answer<SessionState> {
    let (id, session) = path.into_inner();
    let workspace = reporter(&req, &stores, id, session).await?;
    report(&stores, &workspace, session, claim.claim, &sent).await
}

/// What `PATCH` does once it knows who calls; MCP's `ask` and `get_answer` too.
pub(super) async fn report(
    stores: &Stores,
    workspace: &Workspace,
    session: AgentSessionId,
    claim: uuid::Uuid,
    sent: &SessionReport,
) -> Answer<SessionState> {
    let status = match sent.status {
        None => None,
        Some(s @ (SessionStatus::Running | SessionStatus::Waiting)) => Some(status_of(s)),
        Some(_) => return Err(Refusal::invalid("Finish a session to end it.")),
    };
    let report = bento_domain::SessionReport {
        status,
        waiting_for: text(sent.waiting_for.as_ref(), rules::SESSION_TEXT_MAX)?,
        choices: sent.choices.as_ref().map(|c| choices(c)).transpose()?,
        external_url: link(sent.external_url.as_ref())?,
    };
    stores.sessions.report(workspace.id, workspace.member, session, claim, &report).await.map_err(|e| running(&e))?;
    state(stores, workspace, session, claim).await
}

/// Send what shows that the criteria of the issue hold
///
/// With the agent's key, on the session it runs. Each proof replaces what the session said of the same criterion; the
/// others stay. They show as the agent's word, not as checked. A session may finish without any.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("session" = String, Path, description = "Id of the session"),
    ("claim" = String, Query, description = "The `claim` the session was taken with"),
), responses(
    (status = 200, description = "Kept, and the session held", body = SessionState),
    (status = 403, description = "Not an agent's key nor a runner's, or one that only reads", body = Problem),
    (status = 404, description = "Not a session of this agent, or of this runner", body = Problem),
    (status = 409, description = "Not this claim's any more, or not running", body = Problem),
    (status = 422, description = "A proof is not valid, or its criterion or attachment is not of this issue", body = Problem),
), security(("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/agent-sessions/{session}/evidence")]
pub async fn prove_agent_session(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, AgentSessionId)>,
    claim: actix_web::web::Query<ClaimQuery>,
    sent: Json<SessionEvidence>,
) -> Answer<SessionState> {
    let (id, session) = path.into_inner();
    let workspace = reporter(&req, &stores, id, session).await?;
    prove(&stores, &workspace, session, claim.claim, sent.into_inner()).await
}

/// What the evidence route does once it knows who calls; MCP's `prove` too.
pub(super) async fn prove(
    stores: &Stores,
    workspace: &Workspace,
    session: AgentSessionId,
    claim: uuid::Uuid,
    sent: SessionEvidence,
) -> Answer<SessionState> {
    let count = sent.evidence.len();
    let proofs = sent.evidence.into_iter().map(proof).collect::<Result<Vec<_>, _>>()?;
    let about: std::collections::HashSet<_> = proofs.iter().map(|p| p.criterion).collect();
    if !(1..=rules::CRITERIA_MAX).contains(&count) || about.len() != count {
        return Err(Refusal::invalid(rules::EVIDENCE_INVALID));
    }
    stores.sessions.prove(workspace.id, workspace.member, session, claim, &proofs).await.map_err(|e| running(&e))?;
    state(stores, workspace, session, claim).await
}

/// Finish a session
///
/// With the agent's key: `succeeded` or `failed`, what it did, the branch and pull request it made, and what it decided
/// that would surprise who reads the code later.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("session" = String, Path, description = "Id of the session"),
    ("claim" = String, Query, description = "The `claim` the session was taken with"),
), responses(
    (status = 200, description = "Ended", body = SessionState),
    (status = 403, description = "Not an agent's key nor a runner's, or one that only reads", body = Problem),
    (status = 404, description = "Not a session of this agent, or of this runner", body = Problem),
    (status = 409, description = "Not this claim's any more, or not running", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/agent-sessions/{session}/finish")]
pub async fn finish_agent_session(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, AgentSessionId)>,
    claim: actix_web::web::Query<ClaimQuery>,
    sent: Json<SessionEnd>,
) -> Answer<SessionState> {
    let (id, session) = path.into_inner();
    let workspace = reporter(&req, &stores, id, session).await?;
    finish(&stores, &workspace, session, claim.claim, sent.into_inner()).await
}

/// What the finish route does once it knows who calls; MCP's `finish` too.
pub(super) async fn finish(
    stores: &Stores,
    workspace: &Workspace,
    session: AgentSessionId,
    claim: uuid::Uuid,
    sent: SessionEnd,
) -> Answer<SessionState> {
    let SessionEnd { status, summary, branch, pull_request, usage: used, decisions: decided } = sent;
    if !matches!(status, SessionStatus::Succeeded | SessionStatus::Failed) {
        return Err(Refusal::invalid("A session ends succeeded or failed."));
    }
    let end = bento_domain::SessionEnd {
        status: status_of(status),
        summary: text(summary.as_ref(), rules::SESSION_TEXT_MAX)?,
        branch: text(branch.as_ref(), 255)?,
        pull_request: link(pull_request.as_ref())?,
        usage: usage(used)?,
        decisions: decisions(decided)?,
    };
    stores.sessions.finish(workspace.id, workspace.member, session, claim, &end).await.map_err(|e| running(&e))?;
    state(stores, workspace, session, claim).await
}

/// List the runners of a workspace
///
/// Every runner that claimed for one of its agents, the last seen first. Online: heard from in the last 90 seconds.
#[utoipa::path(tag = "agent-sessions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("online" = Option<bool>, Query, description = "Only those online, or only those offline. Left out: all"),
), responses(
    (status = 200, description = "The last seen first", body = Vec<Runner>),
    (status = 404, description = "No such workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/runners")]
pub async fn read_runners(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<WorkspaceId>,
    query: actix_web::web::Query<RunnersQuery>,
) -> Answer<Vec<Runner>> {
    let workspace = own_workspace(&req, &stores, path.into_inner()).await?;
    runners(&stores, &workspace, query.online).await
}

/// What the route above does once it knows who calls; MCP's `list_runners` too.
pub(super) async fn runners(stores: &Stores, workspace: &Workspace, online: Option<bool>) -> Answer<Vec<Runner>> {
    let runners = stores.sessions.runners(workspace.id).await.map_err(|e| refusal(&e))?;
    Ok(Json(
        runners
            .into_iter()
            .filter(|r| online.is_none_or(|online| r.online == online))
            .map(|r| Runner {
                agent: r.agent.to_string(),
                name: r.name,
                labels: r.labels,
                last_seen_at: date(r.last_seen_at),
                running: r.running,
                online: r.online,
            })
            .collect(),
    ))
}

/// Waits until a session of one of `agents` may be pending, or `until`. False: time is up.
async fn woken(
    heard: &mut tokio::sync::broadcast::Receiver<bento_domain::Notice>,
    agents: &[MemberId],
    until: tokio::time::Instant,
) -> bool {
    use bento_domain::Notice;
    use tokio::sync::broadcast::error::RecvError;
    loop {
        match tokio::time::timeout_at(until, heard.recv()).await {
            Err(_) | Ok(Err(RecvError::Closed)) => return false,
            Ok(Ok(Notice::Pending(pending))) if agents.contains(&pending) => return true,
            Ok(Ok(Notice::Missed) | Err(RecvError::Lagged(_))) => return true,
            Ok(Ok(_)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::Notice;
    use tokio::sync::broadcast::channel;
    use tokio::time::{Duration, Instant};

    use super::*;

    #[tokio::test]
    async fn a_waiting_claim_wakes_for_its_agent_only() {
        let (tell, mut heard) = channel(4);
        let (mine, other) = (MemberId::new(), MemberId::new());
        let soon = Instant::now() + Duration::from_millis(50);
        assert!(!woken(&mut heard, &[mine], soon).await, "nothing: time is up");

        tell.send(Notice::Pending(other)).unwrap();
        tell.send(Notice::Workspace(WorkspaceId::new())).unwrap();
        tell.send(Notice::Pending(mine)).unwrap();
        assert!(woken(&mut heard, &[mine], Instant::now() + Duration::from_secs(5)).await);
        tell.send(Notice::Missed).unwrap();
        assert!(woken(&mut heard, &[mine], Instant::now() + Duration::from_secs(5)).await, "may have missed one");
        drop(tell);
        assert!(!woken(&mut heard, &[mine], Instant::now() + Duration::from_secs(5)).await, "the server stops");
    }
}
