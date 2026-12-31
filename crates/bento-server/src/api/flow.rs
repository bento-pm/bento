//! The flow of a team's issues (#166): its triage and deadlines, and the AI suggestions that help sort them. Whoever
//! sees a team reads its flow, its members and the admins change it; the admins choose how the workspace runs AI.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, HttpResponse, delete, get, post, put};
use bento_api::{AiMode, Problem, Slas, Suggestion, SuggestionAnswer, SuggestionStatus, TeamFlow, WorkspaceAi};
use bento_api::{Priority, WorkspaceAiChange};
use bento_domain::ports::StoreError;
use bento_domain::{IssueId, IssueRef, LabelId, MemberId, RunnerId, SLA_MINUTES_MAX, TeamId, Workspace, WorkspaceId};
use uuid::Uuid;

use super::issues::{criteria, date, find, members_only, priority, priority_body};
use super::members::admin;
use super::runners::{calling, holding};
use super::teams::{may_change, not_found, own_workspace, seen};
use super::{Answer, Refusal};
use crate::Stores;
use crate::suggest::Model;
use crate::webhooks::{Seal, url_problem};

const SLA_INVALID: &str = "A deadline is 1 minute to a year.";
const AGENT_INVALID: &str = "This is not an agent of the workspace.";
const OFF: &str = "AI is off for this team, or its agent or model is not set.";
const BUSY: &str = "The agent already has a session open on this issue.";
const SUMMARY_MAX: usize = 2000;
const DUPLICATES_MAX: usize = 5;
const MODEL_MAX: usize = 200;
const MODEL_INCOMPLETE: &str = "A model needs its URL and its name.";

fn refusal(e: &StoreError) -> Refusal {
    if let Some(refusal) = super::agent_sessions::over_budget(e) {
        return refusal;
    }
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Invalid(what) if what == "agent" => Refusal::invalid(AGENT_INVALID),
        StoreError::Invalid(what) if what == "granted" => {
            Refusal::new(StatusCode::FORBIDDEN, super::agent_sessions::NOT_GRANTED)
        }
        StoreError::Invalid(what) if what == "off" => Refusal::new(StatusCode::CONFLICT, OFF),
        StoreError::Invalid(what) if what == "duplicates" => {
            Refusal::invalid("A duplicate is not an issue of the workspace out of the trash, or it is this one.")
        }
        StoreError::Invalid(what) if what == "labels" => {
            Refusal::invalid("A label is not shared nor one of this team's, or two are of the same group.")
        }
        StoreError::Invalid(what) if what == "assignee" => {
            Refusal::invalid("The assignee is not a member of this team.")
        }
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, BUSY),
        e => Refusal::failed(e),
    }
}

fn parse_id(text: &str) -> Result<Uuid, Refusal> {
    Uuid::try_parse(text).map_err(|_| Refusal::invalid(format!("`{text}` is not an id.")))
}

fn mode(mode: AiMode) -> bento_domain::AiMode {
    match mode {
        AiMode::Off => bento_domain::AiMode::Off,
        AiMode::Agent => bento_domain::AiMode::Agent,
        AiMode::Llm => bento_domain::AiMode::Llm,
    }
}

fn mode_body(mode: bento_domain::AiMode) -> AiMode {
    match mode {
        bento_domain::AiMode::Off => AiMode::Off,
        bento_domain::AiMode::Agent => AiMode::Agent,
        bento_domain::AiMode::Llm => AiMode::Llm,
    }
}

fn flow_body(flow: bento_domain::TeamFlow) -> TeamFlow {
    let mut slas = Slas::default();
    for (level, minutes) in flow.slas {
        let at = match priority_body(level) {
            Priority::Urgent => &mut slas.urgent,
            Priority::High => &mut slas.high,
            Priority::Medium => &mut slas.medium,
            Priority::Low => &mut slas.low,
            Priority::None => continue,
        };
        *at = Some(minutes);
    }
    TeamFlow {
        triage: flow.triage,
        slas,
        ai: flow.ai.map(mode_body),
        ai_agent: flow.ai_agent.map(|agent| agent.to_string()),
    }
}

async fn flow_answer(stores: &Stores, workspace: &Workspace, team: TeamId) -> Answer<TeamFlow> {
    Ok(Json(flow_body(stores.teams.flow(workspace.id, team).await.map_err(|e| refusal(&e))?)))
}

/// Read how a team handles its flow of issues
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Its triage, deadlines and AI choice", body = TeamFlow),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/flow")]
pub async fn read_flow(req: HttpRequest, stores: Data<Stores>, path: Path<(WorkspaceId, TeamId)>) -> Answer<TeamFlow> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    flow_answer(&stores, &workspace, team).await
}

/// Change how a team handles its flow of issues
///
/// With triage on, someone outside the team may create issues in it: they wait in its triage queue until a member
/// takes them in. Turned off, those waiting stay there. A deadline counts from when an issue is created or taken in;
/// a new one counts for the issues changed from then.
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Saved", body = TeamFlow),
    (status = 403, description = "Not a member of this team nor an admin, or may not start the agent", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "A deadline or the agent is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/teams/{team}/flow")]
pub async fn set_flow(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    body: Json<TeamFlow>,
) -> Answer<TeamFlow> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    may_change(&workspace, &seen(&stores, &workspace, team).await?)?;
    let Slas { urgent, high, medium, low } = body.slas;
    let levels = [
        (bento_domain::Priority::Urgent, urgent),
        (bento_domain::Priority::High, high),
        (bento_domain::Priority::Medium, medium),
        (bento_domain::Priority::Low, low),
    ];
    let mut slas = Vec::new();
    for (level, minutes) in levels {
        match minutes {
            Some(minutes) if !(1..=SLA_MINUTES_MAX).contains(&minutes) => return Err(Refusal::invalid(SLA_INVALID)),
            Some(minutes) => slas.push((level, minutes)),
            None => {}
        }
    }
    let flow = bento_domain::TeamFlow {
        triage: body.triage,
        slas,
        ai: body.ai.map(mode),
        ai_agent: body.ai_agent.as_deref().map(parse_id).transpose()?.map(MemberId),
    };
    stores.teams.set_flow(workspace.id, workspace.member, team, &flow).await.map_err(|e| refusal(&e))?;
    flow_answer(&stores, &workspace, team).await
}

async fn ai_answer(stores: &Stores, workspace: WorkspaceId) -> Answer<WorkspaceAi> {
    let ai = stores.suggestions.ai(workspace).await.map_err(|e| refusal(&e))?;
    Ok(Json(WorkspaceAi {
        mode: mode_body(ai.mode),
        agent: ai.agent.map(|agent| agent.to_string()),
        llm_url: ai.llm_url,
        llm_model: ai.llm_model,
        llm_key_set: ai.llm_key.is_some_and(|key| !key.is_empty()),
    }))
}

/// Read how the workspace makes AI suggestions
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Off by default. The key is never shown", body = WorkspaceAi),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/ai")]
pub async fn read_ai(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<WorkspaceAi> {
    own_workspace(&req, &stores, *id).await?;
    ai_answer(&stores, *id).await
}

/// Two URLs of the same scheme, host and port.
fn same_host(one: Option<&str>, other: Option<&str>) -> bool {
    let origin = |url: Option<&str>| url.and_then(|url| url::Url::parse(url).ok()).map(|url| url.origin());
    origin(one).is_some_and(|one| Some(one) == origin(other))
}

/// The URL and the key to call a model with: the key given, or the one kept for this host.
pub(super) async fn asked_model(
    stores: &Stores,
    seal: Option<&Seal>,
    workspace: WorkspaceId,
    change: &WorkspaceAiChange,
) -> Result<(String, Option<String>), Refusal> {
    let url = change.llm_url.as_deref().map(str::trim).filter(|url| !url.is_empty());
    let url = url.ok_or_else(|| Refusal::invalid(MODEL_INCOMPLETE))?;
    if let Some(problem) = url_problem(url) {
        return Err(Refusal::invalid(problem));
    }
    let key = match change.llm_key.as_deref().map(str::trim) {
        Some(key) => Some(key.to_owned()),
        None => {
            let kept = stores.suggestions.ai(workspace).await.map_err(|e| refusal(&e))?;
            let sealed = kept.llm_key.filter(|key| !key.is_empty() && same_host(kept.llm_url.as_deref(), Some(url)));
            match sealed {
                None => None,
                Some(sealed) => {
                    let key = seal.and_then(|seal| seal.open(&sealed)).and_then(|key| String::from_utf8(key).ok());
                    Some(key.ok_or_else(|| Refusal::invalid("The key kept cannot be read: enter it again."))?)
                }
            }
        }
    };
    Ok((url.to_owned(), key.filter(|key| !key.is_empty())))
}

pub(super) fn model_client() -> Result<reqwest::Client, Refusal> {
    crate::suggest::client().map_err(|e| Refusal::failed(&StoreError::backend(e)))
}

/// Try a model without saving it
///
/// One short call to `llm_url`, with `llm_key`, or the key kept when it is left out and the host is the same.
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 204, description = "The model answered as Bento needs"),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "It did not, and the message says why", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/ai/test")]
pub async fn test_ai(
    req: HttpRequest,
    stores: Data<Stores>,
    seal: Data<Option<Seal>>,
    id: Path<WorkspaceId>,
    body: Json<WorkspaceAiChange>,
) -> Result<HttpResponse, Refusal> {
    let workspace = admin(&req, &stores, *id).await?;
    let (url, key) = asked_model(&stores, seal.as_ref().as_ref(), workspace.id, &body).await?;
    let name = body.llm_model.as_deref().map(str::trim).filter(|name| !name.is_empty());
    let name = name.ok_or_else(|| Refusal::invalid(MODEL_INCOMPLETE))?;
    let model = Model { url: &url, name, key: key.as_deref() };
    model.test(&model_client()?).await.map_err(Refusal::invalid)?;
    Ok(HttpResponse::NoContent().finish())
}

/// List the models of a provider
///
/// Those `llm_url` names with `llm_key`, or with the key kept when it is left out and the host is the same.
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Their names, sorted", body = Vec<String>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "The provider does not list them, and the message says why", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/ai/models")]
pub async fn list_ai_models(
    req: HttpRequest,
    stores: Data<Stores>,
    seal: Data<Option<Seal>>,
    id: Path<WorkspaceId>,
    body: Json<WorkspaceAiChange>,
) -> Answer<Vec<String>> {
    let workspace = admin(&req, &stores, *id).await?;
    let (url, key) = asked_model(&stores, seal.as_ref().as_ref(), workspace.id, &body).await?;
    let model = Model { url: &url, name: "", key: key.as_deref() };
    Ok(Json(model.list(&model_client()?).await.map_err(Refusal::invalid)?))
}

/// Change how the workspace makes AI suggestions
///
/// `agent`: a session of the agent, which one of its runners takes and answers with `PUT …/suggestion`. `llm`: the
/// server calls an OpenAI-compatible chat completions URL, or Anthropic's when it ends in `/messages`, with the title
/// and description of the issue, the labels and people of its team, and the titles of its other open issues. A team may
/// choose otherwise. A key left out is kept while the URL stays on the same host, and taken away otherwise.
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Saved", body = WorkspaceAi),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 409, description = "A key needs `server.instance_key` to be sealed with", body = Problem),
    (status = 422, description = "A field is not valid, or the URL is in a private network", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/workspaces/{id}/ai")]
pub async fn set_ai(
    req: HttpRequest,
    stores: Data<Stores>,
    seal: Data<Option<Seal>>,
    id: Path<WorkspaceId>,
    body: Json<WorkspaceAiChange>,
) -> Answer<WorkspaceAi> {
    let workspace = admin(&req, &stores, *id).await?;
    let WorkspaceAiChange { mode: new_mode, agent, llm_url, llm_model, llm_key } = body.into_inner();
    let llm_url = llm_url.map(|url| url.trim().to_owned()).filter(|url| !url.is_empty());
    if let Some(problem) = llm_url.as_deref().and_then(url_problem) {
        return Err(Refusal::invalid(problem));
    }
    let llm_model = llm_model.map(|model| model.trim().to_owned()).filter(|model| !model.is_empty());
    if llm_model.as_ref().is_some_and(|model| model.chars().count() > MODEL_MAX) {
        return Err(Refusal::invalid("A model is 1 to 200 characters."));
    }
    if new_mode == AiMode::Llm && (llm_url.is_none() || llm_model.is_none()) {
        return Err(Refusal::invalid(MODEL_INCOMPLETE));
    }
    let kept = stores.suggestions.ai(workspace.id).await.map_err(|e| refusal(&e))?;
    let llm_key = match llm_key.as_deref().map(str::trim) {
        // Never sent to another host than the one it was given for.
        None if !same_host(kept.llm_url.as_deref(), llm_url.as_deref()) => Some(Vec::new()),
        None => None,
        // Empty: sealed nothing, which a model is called without.
        Some("") => Some(Vec::new()),
        Some(key) => {
            let Some(seal) = seal.as_ref() else {
                let why = "A key needs an instance key: ask the admin of this server to set server.instance_key.";
                return Err(Refusal::new(StatusCode::CONFLICT, why));
            };
            Some(seal.seal(key.as_bytes()).ok_or_else(|| Refusal::failed(&StoreError::backend("seal")))?)
        }
    };
    let ai = bento_domain::WorkspaceAi {
        mode: mode(new_mode),
        agent: agent.as_deref().map(parse_id).transpose()?.map(MemberId),
        llm_url,
        llm_model,
        llm_key,
    };
    stores.suggestions.set_ai(workspace.id, workspace.member, &ai).await.map_err(|e| refusal(&e))?;
    ai_answer(&stores, workspace.id).await
}

fn suggestion_body(s: bento_domain::Suggestion) -> Suggestion {
    Suggestion {
        issue: s.issue.to_string(),
        status: match s.status {
            bento_domain::SuggestionStatus::Pending => SuggestionStatus::Pending,
            bento_domain::SuggestionStatus::Ready => SuggestionStatus::Ready,
            bento_domain::SuggestionStatus::Failed => SuggestionStatus::Failed,
        },
        via: mode_body(s.via),
        session: s.session.map(|session| session.to_string()),
        asked_by: s.asked_by.map(|member| member.to_string()),
        asked_at: date(s.asked_at),
        summary: s.answer.summary,
        duplicates: s.answer.duplicates.iter().map(ToString::to_string).collect(),
        priority: s.answer.priority.map(priority_body),
        labels: s.answer.labels.iter().map(ToString::to_string).collect(),
        assignee: s.answer.assignee.map(|member| member.to_string()),
        criteria: s.answer.criteria,
        error: s.error,
    }
}

/// Read the AI suggestion about an issue
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "The last one asked", body = Suggestion),
    (status = 404, description = "No such issue, or none was asked about it, or it was dismissed", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/suggestion")]
pub async fn read_suggestion(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<Suggestion> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, ..) = find(&stores, &workspace, &name).await?;
    let found = stores.suggestions.suggestion(workspace.id, issue.id).await.map_err(|e| refusal(&e))?;
    Ok(Json(suggestion_body(found.ok_or_else(not_found)?)))
}

/// Ask AI for a suggestion about an issue
///
/// In place of the last one. It is pending until the agent or the model answers: listen for its change.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Asked", body = Suggestion),
    (status = 403, description = "Not a member of its team", body = Problem),
    (status = 404, description = "No such issue, or it is in the trash", body = Problem),
    (status = 409, description = "AI is off for its team, or its agent is busy on the issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/suggestion")]
pub async fn ask_suggestion(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<Suggestion> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, _, team) = find(&stores, &workspace, &name).await?;
    members_only(&team)?;
    let asked = stores
        .suggestions
        .ask_suggestion(workspace.id, Some(workspace.member), issue.id)
        .await
        .map_err(|e| refusal(&e))?;
    Ok(Json(suggestion_body(asked)))
}

/// The workspace as the agent sees it, for the registered runner that holds its session on this issue.
async fn suggesting(stores: &Stores, runner: RunnerId, id: WorkspaceId, name: &str) -> Result<Workspace, Refusal> {
    let sessions = stores.runners.runner_sessions(runner).await.map_err(|e| refusal(&e))?;
    for session in sessions.into_iter().filter(|s| s.suggest && s.status == bento_domain::SessionStatus::Running) {
        let read = stores.issues.read(id, &IssueRef::Id(session.issue)).await;
        if read.is_ok_and(|(issue, _)| issue.id.to_string() == name || issue.identifier() == name) {
            return Ok(holding(stores, runner, session.id).await?.0);
        }
    }
    Err(not_found())
}

/// Answer the pending suggestion about an issue
///
/// What the agent of its session sends, or the registered runner that holds it, or a member of the team. Once, with what it suggests or with an `error`.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Answered", body = Suggestion),
    (status = 403, description = "Neither the agent of its session nor a member of its team", body = Problem),
    (status = 404, description = "No such issue, or no suggestion pending about it", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/issues/{issue}/suggestion")]
pub async fn answer_suggestion(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    body: Json<SuggestionAnswer>,
) -> Answer<Suggestion> {
    let (id, name) = path.into_inner();
    let workspace = match calling(&req, &stores, id).await? {
        Some(runner) => suggesting(&stores, runner.id, id, &name).await?,
        None => own_workspace(&req, &stores, id).await?,
    };
    let (issue, _, team) = find(&stores, &workspace, &name).await?;
    let pending = stores.suggestions.suggestion(workspace.id, issue.id).await.map_err(|e| refusal(&e))?;
    let Some(pending) = pending.filter(|s| s.status == bento_domain::SuggestionStatus::Pending) else {
        return Err(not_found());
    };
    let session_agent = match pending.session {
        Some(session) => {
            let sessions = stores.sessions.sessions(workspace.id, issue.id).await.map_err(|e| refusal(&e))?;
            sessions.into_iter().find(|s| s.id == session).map(|s| s.agent)
        }
        None => None,
    };
    if session_agent != Some(workspace.member) {
        members_only(&team)?;
    }
    let body = body.into_inner();
    let answer = checked(body.clone())?;
    let given = match &body.error {
        Some(error) => Err(error.as_str()),
        None => Ok(&answer),
    };
    stores
        .suggestions
        .answer_suggestion(workspace.id, Some(workspace.member), issue.id, given)
        .await
        .map_err(|e| refusal(&e))?;
    let found = stores.suggestions.suggestion(workspace.id, issue.id).await.map_err(|e| refusal(&e))?;
    Ok(Json(suggestion_body(found.ok_or_else(not_found)?)))
}

/// What is sent, as the store takes it. Shared with the server's own calls to a model.
pub(crate) fn checked(body: SuggestionAnswer) -> Result<bento_domain::SuggestionAnswer, Refusal> {
    let summary = body.summary.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
    if summary.as_ref().is_some_and(|text| text.chars().count() > SUMMARY_MAX) {
        return Err(Refusal::invalid("A summary is at most 2000 characters."));
    }
    if body.duplicates.len() > DUPLICATES_MAX {
        return Err(Refusal::invalid("At most 5 duplicates."));
    }
    let mut duplicates = Vec::new();
    for text in &body.duplicates {
        let issue = IssueId(parse_id(text)?);
        if !duplicates.contains(&issue) {
            duplicates.push(issue);
        }
    }
    Ok(bento_domain::SuggestionAnswer {
        summary,
        duplicates,
        priority: body.priority.map(priority),
        labels: body.labels.iter().map(|text| parse_id(text).map(LabelId)).collect::<Result<_, _>>()?,
        assignee: body.assignee.as_deref().map(parse_id).transpose()?.map(MemberId),
        criteria: criteria(body.criteria)?,
    })
}

/// Dismiss the suggestion about an issue
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 204, description = "Dismissed, or there was none"),
    (status = 403, description = "Not a member of its team", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/issues/{issue}/suggestion")]
pub async fn dismiss_suggestion(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Result<HttpResponse, Refusal> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, _, team) = find(&stores, &workspace, &name).await?;
    members_only(&team)?;
    stores.suggestions.dismiss_suggestion(workspace.id, workspace.member, issue.id).await.map_err(|e| refusal(&e))?;
    Ok(HttpResponse::NoContent().finish())
}
