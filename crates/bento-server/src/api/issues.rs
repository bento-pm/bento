//! Issues. Whoever sees a team reads its issues; only its members create and change them.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path, Query};
use actix_web::{HttpRequest, delete, get, patch, post, put};
use bento_api::{
    Action, Activity, ActivityPage, Criterion, CriterionDraft, FieldChange, Issue, IssueChange, IssueField, IssueLinks,
    IssuePage, NewIssue, NewRelation, Priority, Problem, RelatedIssue, RelationKind, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{
    CriterionId, CycleId, Description, Event, EventId, IssueFilter, IssueId, IssueRef, LabelId, MemberId, MilestoneId,
    ProjectId, RecurringTaskId, Relation, TeamId, WorkflowStateId, Workspace, WorkspaceId,
};
use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::teams::{not_found, own_workspace, seen};
use super::{Answer, Refusal, by_hand, conditions, search};
use crate::Stores;

const PAGE: u16 = 100;
const STATE_INVALID: &str = "This state is not one of the team's.";
const VERSION_OLD: &str = "The description changed too much since this version: read the issue again.";
const ASSIGNEE_INVALID: &str = "The assignee is not a member of this team.";
const LABELS_INVALID: &str = "A label is not shared nor one of this team's, or two are of the same group.";
const PARENT_INVALID: &str =
    "The parent is not an issue out of the trash, or it is this issue or one of its sub-issues.";
const RELATED_INVALID: &str = "The other issue is not one out of the trash, or it is this one.";
const PROJECT_INVALID: &str = "This project is not one you see.";
const MILESTONE_INVALID: &str = "This milestone is not one of the issue's project.";
const CYCLE_INVALID: &str = "This cycle is not one of the issue's team, or it is over.";
const AGENT_CRITERIA: &str = "Only people change the criteria of an issue: an agent gives them when it creates one.";
const CRITERION_GONE: &str = "A criterion is no longer one of this issue's: read them again.";
const OUTSIDE_FIELDS: &str = "Only the members of this team set the state, assignee or cycle of its issues.";
/// Characters a search may hold.
const SEARCH_MAX: usize = 200;
const SEARCH_INVALID: &str = "Type between 1 and 200 characters to search.";

pub(super) fn refusal(e: &StoreError) -> Refusal {
    if let Some(refusal) = super::agent_sessions::over_budget(e) {
        return refusal;
    }
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Invalid(what) if what == "state" => Refusal::invalid(STATE_INVALID),
        StoreError::Invalid(what) if what == "assignee" => Refusal::invalid(ASSIGNEE_INVALID),
        StoreError::Invalid(what) if what == "labels" => Refusal::invalid(LABELS_INVALID),
        StoreError::Invalid(what) if what == "parent" => Refusal::invalid(PARENT_INVALID),
        StoreError::Invalid(what) if what == "project" => Refusal::invalid(PROJECT_INVALID),
        StoreError::Invalid(what) if what == "milestone" => Refusal::invalid(MILESTONE_INVALID),
        StoreError::Invalid(what) if what == "cycle" => Refusal::invalid(CYCLE_INVALID),
        StoreError::Invalid(what) if what == "agent" => Refusal::new(StatusCode::FORBIDDEN, AGENT_CRITERIA),
        StoreError::Invalid(what) if what == "criterion" => Refusal::invalid(CRITERION_GONE),
        StoreError::Invalid(what) if what == "version" => Refusal::new(StatusCode::CONFLICT, VERSION_OLD),
        StoreError::Invalid(what) if what == "granted" => {
            Refusal::new(StatusCode::FORBIDDEN, super::agent_sessions::NOT_GRANTED)
        }
        e => Refusal::failed(e),
    }
}

/// An issue of a team they may see; any other is a plain 404.
pub(super) async fn find(
    stores: &Stores,
    workspace: &Workspace,
    name: &str,
) -> Result<(bento_domain::Issue, Description, bento_domain::Team), Refusal> {
    let name = IssueRef::parse(name).ok_or_else(not_found)?;
    let (issue, description) = stores.issues.read(workspace.id, &name).await.map_err(|e| refusal(&e))?;
    let team = seen(stores, workspace, issue.team).await?;
    Ok((issue, description, team))
}

/// The admins of the workspace too must join a team to work in it.
pub(super) fn members_only(team: &bento_domain::Team) -> Result<(), Refusal> {
    if team.joined {
        Ok(())
    } else {
        Err(Refusal::new(StatusCode::FORBIDDEN, "Only the members of this team can do this."))
    }
}

/// An issue they may change.
pub(super) async fn own(stores: &Stores, workspace: &Workspace, name: &str) -> Result<bento_domain::Issue, Refusal> {
    let (issue, _, team) = find(stores, workspace, name).await?;
    members_only(&team)?;
    Ok(issue)
}

/// Reads the issue again, so the answer shows what was really saved.
async fn answer(stores: &Stores, workspace: &Workspace, id: IssueId) -> Answer<Issue> {
    let (issue, description) = stores.issues.read(workspace.id, &IssueRef::Id(id)).await.map_err(|e| refusal(&e))?;
    Ok(Json(full(issue, description)))
}

pub(super) fn full(issue: bento_domain::Issue, description: Description) -> Issue {
    let Description { text, version } = description;
    Issue { description: Some(text), description_version: Some(version), ..body(issue) }
}

pub(super) fn date(date: DateTime<Utc>) -> String {
    date.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(super) fn body(issue: bento_domain::Issue) -> Issue {
    Issue {
        id: issue.id.to_string(),
        identifier: issue.identifier(),
        team: issue.team.to_string(),
        title: issue.title,
        description: None,
        description_version: None,
        state: issue.state.to_string(),
        priority: priority_body(issue.priority),
        estimate: issue.estimate,
        due_date: issue.due_date.map(|day| day.to_string()),
        creator: issue.creator.map(|member| member.to_string()),
        assignee: issue.assignee.map(|member| member.to_string()),
        created_at: date(issue.created_at),
        updated_at: date(issue.updated_at),
        started_at: issue.started_at.map(date),
        completed_at: issue.completed_at.map(date),
        canceled_at: issue.canceled_at.map(date),
        trashed_at: issue.trashed_at.map(date),
        labels: issue.labels.iter().map(ToString::to_string).collect(),
        parent: issue.parent.map(|parent| parent.to_string()),
        project: issue.project.map(|project| project.to_string()),
        milestone: issue.milestone.map(|milestone| milestone.to_string()),
        cycle: issue.cycle.map(|cycle| cycle.to_string()),
        recurring_task: issue.recurring_task.map(|task| task.to_string()),
        triage: issue.triage,
        sla_due_at: issue.sla_due_at.map(date),
        ci_status: super::links::to_api(issue.ci_status.as_str()).unwrap_or_default(),
    }
}

pub(super) fn priority_body(priority: bento_domain::Priority) -> Priority {
    match priority {
        bento_domain::Priority::None => Priority::None,
        bento_domain::Priority::Urgent => Priority::Urgent,
        bento_domain::Priority::High => Priority::High,
        bento_domain::Priority::Medium => Priority::Medium,
        bento_domain::Priority::Low => Priority::Low,
    }
}

/// An issue as the log of changes holds it, with the names `Issue` has.
pub(super) fn logged(id: Uuid, payload: &Value) -> Option<Issue> {
    let mut issue = payload.as_object()?.clone();
    issue.insert("id".into(), id.to_string().into());
    let priority = value(IssueField::Priority, issue.get("priority")?);
    issue.insert("priority".into(), priority.into());
    for name in ["created_at", "updated_at", "started_at", "completed_at", "canceled_at", "trashed_at", "sla_due_at"] {
        if let Some(Value::String(text)) = issue.get_mut(name) {
            *text = date(text.parse().ok()?);
        }
    }
    serde_json::from_value(issue.into()).ok()
}

pub(super) fn title(title: &str) -> Result<String, Refusal> {
    let title = title.trim();
    if rules::valid_title(title) { Ok(title.into()) } else { Err(Refusal::invalid(rules::TITLE_INVALID)) }
}

pub(super) fn description(text: String) -> Result<String, Refusal> {
    if text.contains('\0') {
        return Err(Refusal::invalid("The description holds a character that is not text."));
    }
    Ok(text)
}

pub(super) fn criteria(texts: Vec<String>) -> Result<Vec<String>, Refusal> {
    let texts: Vec<String> = texts.iter().map(|text| text.trim().to_owned()).collect();
    if texts.len() > rules::CRITERIA_MAX || !texts.iter().all(|text| rules::valid_criterion(text)) {
        return Err(Refusal::invalid(rules::CRITERIA_INVALID));
    }
    Ok(texts)
}

pub(super) fn priority(priority: Priority) -> bento_domain::Priority {
    match priority {
        Priority::None => bento_domain::Priority::None,
        Priority::Urgent => bento_domain::Priority::Urgent,
        Priority::High => bento_domain::Priority::High,
        Priority::Medium => bento_domain::Priority::Medium,
        Priority::Low => bento_domain::Priority::Low,
    }
}

/// Only `2026-12-31`: chrono also takes `+12026-1-1`, which the database may not.
fn day(text: &str) -> Result<NaiveDate, Refusal> {
    let day = if text.len() == 10 { text.parse().ok() } else { None };
    day.ok_or_else(|| Refusal::invalid("The due date must look like 2026-12-31."))
}

fn state(id: &str) -> Result<WorkflowStateId, Refusal> {
    Uuid::try_parse(id).map(WorkflowStateId).map_err(|_| Refusal::invalid(STATE_INVALID))
}

pub(super) fn labels(ids: &[String]) -> Result<Vec<LabelId>, Refusal> {
    let label = |id: &String| Uuid::try_parse(id).map(LabelId).map_err(|_| Refusal::invalid(LABELS_INVALID));
    ids.iter().map(label).collect()
}

/// An issue of a team they see, as parent: an unknown one says no more than one they may not see.
async fn parent(stores: &Stores, workspace: &Workspace, id: &str) -> Result<IssueId, Refusal> {
    let (issue, ..) = find(stores, workspace, id).await.map_err(|_| Refusal::invalid(PARENT_INVALID))?;
    Ok(issue.id)
}

/// A project they see, or none.
pub(super) async fn project(
    stores: &Stores,
    workspace: &Workspace,
    id: Option<&str>,
) -> Result<Option<ProjectId>, Refusal> {
    let Some(id) = id else { return Ok(None) };
    let id = Uuid::try_parse(id).map(ProjectId).map_err(|_| Refusal::invalid(PROJECT_INVALID))?;
    match super::projects::visible(stores, workspace, id).await {
        Ok(_) => Ok(Some(id)),
        Err(_) => Err(Refusal::invalid(PROJECT_INVALID)),
    }
}

fn cycle(id: &str) -> Result<CycleId, Refusal> {
    Uuid::try_parse(id).map(CycleId).map_err(|_| Refusal::invalid(CYCLE_INVALID))
}

fn milestone(id: &str) -> Result<MilestoneId, Refusal> {
    Uuid::try_parse(id).map(MilestoneId).map_err(|_| Refusal::invalid(MILESTONE_INVALID))
}

pub(super) fn member(id: &str) -> Result<MemberId, Refusal> {
    Uuid::try_parse(id).map(MemberId).map_err(|_| Refusal::invalid(ASSIGNEE_INVALID))
}

pub(super) async fn page(
    stores: &Stores,
    workspace: &Workspace,
    filter: &IssueFilter,
    before: Option<IssueId>,
) -> Answer<IssuePage> {
    let issues = stores.issues.list(workspace.id, filter, before, PAGE).await.map_err(|e| refusal(&e))?;
    let next = if issues.len() == usize::from(PAGE) { issues.last().map(|issue| issue.id.to_string()) } else { None };
    Ok(Json(IssuePage { issues: issues.into_iter().map(body).collect(), next }))
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    trashed: bool,
    before: Option<IssueId>,
    label: Option<LabelId>,
    recurring_task: Option<Occurrences>,
    triage: Option<bool>,
    filter: Option<String>,
}

/// The `recurring_task` of a list: `any`, or the id of one.
#[derive(Clone, Copy, Deserialize)]
#[serde(untagged)]
pub(super) enum Occurrences {
    Any(AnyTask),
    Of(RecurringTaskId),
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AnyTask {
    Any,
}

/// `filter`, narrowed to what a recurring task created.
pub(super) fn occurrences(filter: IssueFilter, of: Option<Occurrences>) -> IssueFilter {
    match of {
        Some(Occurrences::Any(_)) => IssueFilter { recurring: true, ..filter },
        Some(Occurrences::Of(task)) => IssueFilter { recurring_task: Some(task), ..filter },
        None => filter,
    }
}

/// List the issues of a team, or its trash
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("trashed" = Option<bool>, Query, description = "The trash instead of the issues"),
    ("before" = Option<String>, Query, description = "The `next` of the page before"),
    ("label" = Option<String>, Query, description = "Only those with this label"),
    ("recurring_task" = Option<String>, Query, description = "Only those this recurring task created, or `any`: those of any recurring task"),
    ("triage" = Option<bool>, Query, description = "`true`: only those waiting in triage. `false`: only those taken in"),
    ("filter" = Option<String>, Query, description = "Only those that `Conditions`, in JSON, keep: `{\"groups\":[{\"conditions\":[{\"property\":\"due_date\",\"op\":\"before\",\"values\":[\"2026-12-31\"]}]}]}`. 422 when it is not valid"),
), responses(
    (status = 200, description = "One page, the last created first", body = IssuePage),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/issues")]
pub async fn read_issues(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    query: Query<ListQuery>,
) -> Answer<IssuePage> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    let filter = IssueFilter {
        teams: vec![team],
        trashed: query.trashed,
        label: query.label,
        triage: query.triage,
        conditions: conditions::from_query(query.filter.as_deref())?,
        ..IssueFilter::default()
    };
    let filter = occurrences(filter, query.recurring_task);
    page(&stores, &workspace, &filter, query.before).await
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum MyRole {
    Assignee,
    Creator,
}

#[derive(Deserialize)]
pub struct MineQuery {
    role: MyRole,
    before: Option<IssueId>,
    filter: Option<String>,
}

/// List the signed-in person's issues
///
/// Across the teams they see in this workspace, without the trash.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("role" = String, Query, description = "`assignee`: assigned to them. `creator`: created by them"),
    ("before" = Option<String>, Query, description = "The `next` of the page before"),
    ("filter" = Option<String>, Query, description = "Only those that `Conditions`, in JSON, keep: `{\"groups\":[{\"conditions\":[{\"property\":\"due_date\",\"op\":\"before\",\"values\":[\"2026-12-31\"]}]}]}`. 422 when it is not valid"),
), responses(
    (status = 200, description = "One page, the last created first", body = IssuePage),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/my-issues")]
pub async fn read_my_issues(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    query: Query<MineQuery>,
) -> Answer<IssuePage> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    let me = Some(workspace.member);
    let (assignee, creator) = match query.role {
        MyRole::Assignee => (me, None),
        MyRole::Creator => (None, me),
    };
    let conditions = conditions::from_query(query.filter.as_deref())?;
    let teams = teams.iter().map(|team| team.id).collect();
    let filter = IssueFilter { teams, assignee, creator, conditions, ..IssueFilter::default() };
    page(&stores, &workspace, &filter, query.before).await
}

/// List someone's issues
///
/// Those assigned to a member of the workspace, or created by them, across the teams the signed-in person sees,
/// without the trash.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("member" = String, Path, description = "Id of their membership"),
    ("role" = String, Query, description = "`assignee`: assigned to them. `creator`: created by them. `mentioned`: `@` and their name is in the description or a comment"),
    ("before" = Option<String>, Query, description = "The `next` of the page before"),
    ("filter" = Option<String>, Query, description = "Only those that `Conditions`, in JSON, keep: `{\"groups\":[{\"conditions\":[{\"property\":\"due_date\",\"op\":\"before\",\"values\":[\"2026-12-31\"]}]}]}`. 422 when it is not valid"),
), responses(
    (status = 200, description = "One page, the last created first", body = IssuePage),
    (status = 404, description = "Not a member of this workspace, or not someone a guest meets", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/members/{member}/issues")]
pub async fn read_member_issues(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MemberId)>,
    query: Query<MemberQuery>,
) -> Answer<IssuePage> {
    let (id, member) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let members = stores.members.members(workspace.id).await.map_err(|e| refusal(&e))?;
    let name = members.into_iter().find(|known| known.id == member).ok_or_else(not_found)?.name;
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    // A guest only meets the people of their teams.
    if workspace.is_guest() {
        let mut met = false;
        for team in &teams {
            let people = stores.teams.people(workspace.id, team.id).await.map_err(|e| refusal(&e))?;
            met |= people.iter().any(|person| person.id == member && person.joined);
        }
        if !met {
            return Err(not_found());
        }
    }
    let conditions = conditions::from_query(query.filter.as_deref())?;
    let teams = teams.iter().map(|team| team.id).collect();
    let mut filter = IssueFilter { teams, conditions, ..IssueFilter::default() };
    match query.role {
        MemberRole::Assignee => filter.assignee = Some(member),
        MemberRole::Creator => filter.creator = Some(member),
        MemberRole::Mentioned => filter.text = Some(format!("@{name}")),
    }
    page(&stores, &workspace, &filter, query.before).await
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum MemberRole {
    Assignee,
    Creator,
    Mentioned,
}

#[derive(Deserialize)]
pub struct MemberQuery {
    role: MemberRole,
    before: Option<IssueId>,
    filter: Option<String>,
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
    before: Option<IssueId>,
    filter: Option<String>,
}

/// Search the issues
///
/// Those that hold every word, in any order, in their title, description or comments, or that have this identifier,
/// across the teams the signed-in person sees in this workspace, without the trash. `/search/all` finds projects,
/// docs and initiatives too, the best first.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("q" = String, Query, description = "What to look for, 1 to 200 characters"),
    ("before" = Option<String>, Query, description = "The `next` of the page before"),
    ("filter" = Option<String>, Query, description = "Only those that `Conditions`, in JSON, keep: `{\"groups\":[{\"conditions\":[{\"property\":\"due_date\",\"op\":\"before\",\"values\":[\"2026-12-31\"]}]}]}`. 422 when it is not valid"),
), responses(
    (status = 200, description = "One page, the last created first", body = IssuePage),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "Nothing or too much to look for", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/search")]
pub async fn search_issues(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    query: Query<SearchQuery>,
) -> Answer<IssuePage> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    let conditions = conditions::from_query(query.filter.as_deref())?;
    let teams: Vec<_> = teams.iter().map(|team| team.id).collect();
    let among = Some(search::issues_with(&stores, &workspace, &teams, &query.q).await?);
    let filter = IssueFilter { teams, among, conditions, ..IssueFilter::default() };
    page(&stores, &workspace, &filter, query.before).await
}

/// What a search looks for, trimmed.
pub(super) fn searched(text: &str) -> Result<String, Refusal> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > SEARCH_MAX || text.contains('\0') {
        return Err(Refusal::invalid(SEARCH_INVALID));
    }
    Ok(text.to_owned())
}

/// Create an issue
///
/// Someone outside a team with triage creates one too, without a state, an assignee or a cycle: it waits in the
/// team's triage queue until a member takes it in.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Created", body = Issue),
    (status = 403, description = "Not a member of this team, nor one with triage; or a field only its members set", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/teams/{team}/issues")]
pub async fn create_issue(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    body: Json<NewIssue>,
) -> Answer<Issue> {
    let (id, team) = path.into_inner();
    let hand = by_hand(&req, &stores).await?;
    create(&stores, &own_workspace(&req, &stores, id).await?, team, (body.into_inner(), hand)).await
}

pub(super) async fn create(
    stores: &Stores,
    workspace: &Workspace,
    team: TeamId,
    (body, by_hand): (NewIssue, bool),
) -> Answer<Issue> {
    let team_seen = seen(stores, workspace, team).await?;
    // Outside a team with triage, an issue is a request: its members decide the rest when they take it in.
    if !team_seen.joined && team_seen.triage {
        if body.state.is_some() || body.assignee.is_some() || body.cycle.is_some() {
            return Err(Refusal::new(StatusCode::FORBIDDEN, OUTSIDE_FIELDS));
        }
    } else {
        members_only(&team_seen)?;
    }
    // What a template brings, nobody wrote here: a program may have (ADR-0053).
    let by_hand = by_hand && body.template.is_none();
    let body = super::issue_templates::fill(stores, workspace, &team_seen, body).await?;
    let new = bento_domain::NewIssue {
        title: title(&body.title)?,
        description: description(body.description)?,
        state: body.state.as_deref().map(state).transpose()?,
        priority: priority(body.priority),
        estimate: body.estimate,
        due_date: body.due_date.as_deref().map(day).transpose()?,
        assignee: body.assignee.as_deref().map(member).transpose()?,
        labels: labels(&body.labels)?,
        parent: match body.parent.as_deref() {
            Some(id) => Some(parent(stores, workspace, id).await?),
            None => None,
        },
        project: project(stores, workspace, body.project.as_deref()).await?,
        milestone: body.milestone.as_deref().map(milestone).transpose()?,
        cycle: body.cycle.as_deref().map(cycle).transpose()?,
        recurring_task: None,
        criteria: criteria(body.criteria)?,
        by_hand,
    };
    let issue = stores.issues.create(workspace.id, workspace.member, team, &new).await.map_err(|e| refusal(&e))?;
    answer(stores, workspace, issue).await
}

/// Read an issue
///
/// An identifier it had in another team, or under another key of its team, finds it too.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "The issue, in the trash or not", body = Issue),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}")]
pub async fn read_issue(req: HttpRequest, stores: Data<Stores>, path: Path<(WorkspaceId, String)>) -> Answer<Issue> {
    let (id, name) = path.into_inner();
    let (issue, description, _) = find(&stores, &own_workspace(&req, &stores, id).await?, &name).await?;
    Ok(Json(full(issue, description)))
}

/// Change an issue, or move it to another team
///
/// A new description is merged with what others wrote since `description_version`: the answer has the result.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Saved", body = Issue),
    (status = 403, description = "Not a member of its team, or of the one it moves to", body = Problem),
    (status = 404, description = "No such issue or team, or the issue is in the trash", body = Problem),
    (status = 409, description = "The version of the description is too old to merge with", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/issues/{issue}")]
pub async fn change_issue(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    body: Json<IssueChange>,
) -> Answer<Issue> {
    let (id, name) = path.into_inner();
    let hand = by_hand(&req, &stores).await?;
    change(&stores, &own_workspace(&req, &stores, id).await?, &name, (body.into_inner(), hand)).await
}

pub(super) async fn change(
    stores: &Stores,
    workspace: &Workspace,
    name: &str,
    (body, by_hand): (IssueChange, bool),
) -> Answer<Issue> {
    let issue = own(stores, workspace, name).await?;
    let team = match &body.team {
        Some(team) => {
            let team = TeamId(Uuid::try_parse(team).map_err(|_| not_found())?);
            members_only(&seen(stores, workspace, team).await?)?;
            Some(team)
        }
        None => None,
    };
    let new_text = match (body.description, body.description_version) {
        (Some(text), Some(version)) => Some(Description { text: description(text)?, version }),
        (Some(_), None) => return Err(Refusal::invalid("A description goes with the version it was written from.")),
        (None, _) => None,
    };
    let change = bento_domain::IssueChange {
        description: new_text,
        title: body.title.as_deref().map(title).transpose()?,
        team,
        state: body.state.as_deref().map(state).transpose()?,
        priority: body.priority.map(priority),
        estimate: body.estimate,
        due_date: body.due_date.as_ref().map(|new| new.as_deref().map(day).transpose()).transpose()?,
        assignee: body.assignee.as_ref().map(|new| new.as_deref().map(member).transpose()).transpose()?,
        labels: body.labels.as_deref().map(labels).transpose()?,
        parent: match body.parent.as_ref() {
            Some(Some(id)) => Some(Some(parent(stores, workspace, id).await?)),
            Some(None) => Some(None),
            None => None,
        },
        project: match &body.project {
            Some(new) => Some(project(stores, workspace, new.as_deref()).await?),
            None => None,
        },
        milestone: body.milestone.as_ref().map(|new| new.as_deref().map(milestone).transpose()).transpose()?,
        cycle: body.cycle.as_ref().map(|new| new.as_deref().map(cycle).transpose()).transpose()?,
        triage: body.triage,
        by_hand,
        moved_by: None,
    };
    stores.issues.change(workspace.id, workspace.member, issue.id, &change).await.map_err(|e| refusal(&e))?;
    answer(stores, workspace, issue.id).await
}

pub(super) async fn criteria_of(stores: &Stores, workspace: &Workspace, issue: IssueId) -> Answer<Vec<Criterion>> {
    let list = stores.issues.criteria(workspace.id, issue).await.map_err(|e| refusal(&e))?;
    let body = |criterion: bento_domain::Criterion| Criterion {
        id: criterion.id.to_string(),
        text: criterion.text,
        author: criterion.author.map(|member| member.to_string()),
    };
    Ok(Json(list.into_iter().map(body).collect()))
}

/// Read the criteria of an issue
///
/// What must be true for it to be done, in order.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "In order", body = Vec<Criterion>),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/criteria")]
pub async fn read_criteria(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<Vec<Criterion>> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, ..) = find(&stores, &workspace, &name).await?;
    criteria_of(&stores, &workspace, issue.id).await
}

/// Write the criteria of an issue
///
/// The whole list, in order: one sent with its id stays, maybe reworded, one without is added, one left out is
/// removed. An agent never changes them: it would edit what it is judged by.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "What they are now", body = Vec<Criterion>),
    (status = 403, description = "Not a member of its team, or an agent", body = Problem),
    (status = 404, description = "No such issue, or it is in the trash", body = Problem),
    (status = 422, description = "Too many, one is not valid, or one is no longer the issue's", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/issues/{issue}/criteria")]
pub async fn set_criteria(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    body: Json<Vec<CriterionDraft>>,
) -> Answer<Vec<Criterion>> {
    let (id, name) = path.into_inner();
    let hand = by_hand(&req, &stores).await?;
    write_criteria(&stores, &own_workspace(&req, &stores, id).await?, &name, (body.into_inner(), hand)).await
}

/// The route and the `criteria` of the `update_issue` tool.
pub(super) async fn write_criteria(
    stores: &Stores,
    workspace: &Workspace,
    name: &str,
    (sent, by_hand): (Vec<CriterionDraft>, bool),
) -> Answer<Vec<Criterion>> {
    let issue = own(stores, workspace, name).await?;
    let (ids, texts): (Vec<_>, Vec<_>) = sent.into_iter().map(|draft| (draft.id, draft.text)).unzip();
    let id = |id: Option<String>| {
        id.map(|id| Uuid::try_parse(&id).map(CriterionId).map_err(|_| Refusal::invalid(CRITERION_GONE))).transpose()
    };
    let ids: Vec<Option<CriterionId>> = ids.into_iter().map(id).collect::<Result<_, _>>()?;
    let wanted: Vec<_> = ids.into_iter().zip(criteria(texts)?).collect();
    stores
        .issues
        .set_criteria(workspace.id, (workspace.member, by_hand), issue.id, &wanted)
        .await
        .map_err(|e| refusal(&e))?;
    criteria_of(stores, workspace, issue.id).await
}

/// Put an issue in the trash
///
/// It can be restored for 30 days, then it is deleted with its files.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "In the trash", body = Issue),
    (status = 403, description = "Not a member of this team", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/issues/{issue}")]
pub async fn trash_issue(req: HttpRequest, stores: Data<Stores>, path: Path<(WorkspaceId, String)>) -> Answer<Issue> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let issue = own(&stores, &workspace, &name).await?;
    stores.issues.trash(id, workspace.member, issue.id).await.map_err(|e| refusal(&e))?;
    answer(&stores, &workspace, issue.id).await
}

/// Take an issue out of the trash
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Restored", body = Issue),
    (status = 403, description = "Not a member of this team", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/issues/{issue}/restore")]
pub async fn restore_issue(req: HttpRequest, stores: Data<Stores>, path: Path<(WorkspaceId, String)>) -> Answer<Issue> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let issue = own(&stores, &workspace, &name).await?;
    stores.issues.restore(id, workspace.member, issue.id).await.map_err(|e| refusal(&e))?;
    answer(&stores, &workspace, issue.id).await
}

/// None: an event that is not about what people see of an issue.
fn activity(event: Event) -> Option<Activity> {
    let action = match event.name.as_str() {
        "issue.created" => Action::Created,
        "issue.updated" => Action::Updated,
        "issue.trashed" => Action::Trashed,
        "issue.restored" => Action::Restored,
        _ => return None,
    };
    let after = event.payload.get("after").and_then(Value::as_object);
    let changes = after.into_iter().flatten().filter_map(|(name, after)| {
        let field = serde_json::from_value(Value::from(name.as_str())).ok()?;
        let before = event.payload.get("before").and_then(|before| before.get(name));
        Some(FieldChange { field, before: value(field, before?), after: value(field, after) })
    });
    Some(Activity {
        id: event.id.to_string(),
        at: date(event.occurred_at),
        actor: event.actor.map(|member| member.to_string()),
        action,
        changes: changes.collect(),
        pull_request: event.payload.get("pull_request").and_then(|by| serde_json::from_value(by.clone()).ok()),
    })
}

/// A value of an event, as `Issue` writes it.
fn value(field: IssueField, value: &Value) -> Option<String> {
    // Events hold the number the database has.
    let number = if field == IssueField::Priority { value.as_u64() } else { None };
    match (number, value) {
        (Some(1), _) => Some("urgent".into()),
        (Some(2), _) => Some("high".into()),
        (Some(3), _) => Some("medium".into()),
        (Some(4), _) => Some("low".into()),
        (Some(_), _) => Some("none".into()),
        (None, Value::Null) => None,
        (None, Value::String(text)) => Some(text.clone()),
        (None, other) => Some(other.to_string()),
    }
}

#[derive(Deserialize)]
pub struct ActivityQuery {
    after: Option<EventId>,
}

/// Read what happened to an issue
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
    ("after" = Option<String>, Query, description = "The `next` of the page before, or the id of the last one known"),
), responses(
    (status = 200, description = "One page, the oldest first", body = ActivityPage),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/activity")]
pub async fn read_activity(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    query: Query<ActivityQuery>,
) -> Answer<ActivityPage> {
    let (id, name) = path.into_inner();
    let (issue, ..) = find(&stores, &own_workspace(&req, &stores, id).await?, &name).await?;
    let events = stores.events.about(id, issue.id.0, query.after, PAGE).await.map_err(|e| refusal(&e))?;
    let next = if events.len() == usize::from(PAGE) { events.last().map(|event| event.id.to_string()) } else { None };
    Ok(Json(ActivityPage { activity: events.into_iter().filter_map(activity).collect(), next }))
}

/// What the issue links to, in the teams they see and out of the trash.
pub(super) async fn links(stores: &Stores, workspace: &Workspace, issue: &bento_domain::Issue) -> Answer<IssueLinks> {
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    let teams: Vec<TeamId> = teams.iter().map(|team| team.id).collect();
    // shortcut: one read per linked issue, fine for the few an issue has; a join when it shows in the times.
    let shown = async |id: IssueId| -> Result<Option<Issue>, Refusal> {
        let (other, _) = match stores.issues.read(workspace.id, &IssueRef::Id(id)).await {
            Err(StoreError::NotFound) => return Ok(None),
            read => read.map_err(|e| refusal(&e))?,
        };
        Ok((teams.contains(&other.team) && other.trashed_at.is_none()).then(|| body(other)))
    };
    let parent = match issue.parent {
        Some(id) => shown(id).await?,
        None => None,
    };
    let filter = IssueFilter { teams: teams.clone(), parent: Some(issue.id), ..IssueFilter::default() };
    let mut children = stores.issues.list(workspace.id, &filter, None, PAGE).await.map_err(|e| refusal(&e))?;
    children.reverse();
    let mut relations = Vec::new();
    for relation in stores.issues.relations(workspace.id, issue.id).await.map_err(|e| refusal(&e))? {
        let mine = relation.issue == issue.id;
        let kind = match (relation.kind, mine) {
            (bento_domain::RelationKind::Blocks, true) => RelationKind::Blocks,
            (bento_domain::RelationKind::Blocks, false) => RelationKind::BlockedBy,
            (bento_domain::RelationKind::Relates, _) => RelationKind::Relates,
            (bento_domain::RelationKind::Duplicates, true) => RelationKind::Duplicates,
            (bento_domain::RelationKind::Duplicates, false) => RelationKind::DuplicatedBy,
        };
        let other = if mine { relation.related } else { relation.issue };
        if let Some(other) = shown(other).await? {
            relations.push(RelatedIssue { kind, issue: other });
        }
    }
    Ok(Json(IssueLinks { parent, children: children.into_iter().map(body).collect(), relations }))
}

/// The relation as it is kept: `blocked_by` is the other one that `blocks`.
fn relation(this: IssueId, kind: RelationKind, other: IssueId) -> Relation {
    use bento_domain::RelationKind as Kept;
    let (kind, reverse) = match kind {
        RelationKind::Blocks => (Kept::Blocks, false),
        RelationKind::BlockedBy => (Kept::Blocks, true),
        RelationKind::Relates => (Kept::Relates, false),
        RelationKind::Duplicates => (Kept::Duplicates, false),
        RelationKind::DuplicatedBy => (Kept::Duplicates, true),
    };
    if reverse {
        Relation { issue: other, related: this, kind }
    } else {
        Relation { issue: this, related: other, kind }
    }
}

/// Read the parent, sub-issues and relations of an issue
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Those in teams they see, out of the trash", body = IssueLinks),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/links")]
pub async fn read_links(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<IssueLinks> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, ..) = find(&stores, &workspace, &name).await?;
    links(&stores, &workspace, &issue).await
}

/// Relate an issue to another
///
/// The other issue may be in any team they see. Nothing changes when the relation is there already.
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "What the issue links to now", body = IssueLinks),
    (status = 403, description = "Not a member of its team", body = Problem),
    (status = 404, description = "No such issue, or it is in the trash", body = Problem),
    (status = 422, description = "The other issue is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/relations")]
pub async fn relate(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    body: Json<NewRelation>,
) -> Answer<IssueLinks> {
    let (id, name) = path.into_inner();
    relate_to(&stores, &own_workspace(&req, &stores, id).await?, &name, body.into_inner()).await
}

pub(super) async fn relate_to(
    stores: &Stores,
    workspace: &Workspace,
    name: &str,
    body: NewRelation,
) -> Answer<IssueLinks> {
    let issue = own(stores, workspace, name).await?;
    let (other, ..) = find(stores, workspace, &body.issue).await.map_err(|_| Refusal::invalid(RELATED_INVALID))?;
    if other.id == issue.id || other.trashed_at.is_some() {
        return Err(Refusal::invalid(RELATED_INVALID));
    }
    let relation = relation(issue.id, body.kind, other.id);
    stores.issues.relate(workspace.id, workspace.member, relation).await.map_err(|e| refusal(&e))?;
    links(stores, workspace, &issue).await
}

/// Take a relation off
#[utoipa::path(tag = "issues", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
    ("kind" = RelationKind, Path, description = "As the issue says it, such as `blocked_by`"),
    ("other" = String, Path, description = "Id of the other issue"),
), responses(
    (status = 200, description = "What the issue links to now", body = IssueLinks),
    (status = 403, description = "Not a member of its team", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/issues/{issue}/relations/{kind}/{other}")]
pub async fn unrelate(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String, RelationKind, IssueId)>,
) -> Answer<IssueLinks> {
    let (id, name, kind, other) = path.into_inner();
    unrelate_from(&stores, &own_workspace(&req, &stores, id).await?, &name, (kind, other)).await
}

pub(super) async fn unrelate_from(
    stores: &Stores,
    workspace: &Workspace,
    name: &str,
    (kind, other): (RelationKind, IssueId),
) -> Answer<IssueLinks> {
    let issue = own(stores, workspace, name).await?;
    let relation = relation(issue.id, kind, other);
    stores.issues.unrelate(workspace.id, workspace.member, relation).await.map_err(|e| refusal(&e))?;
    links(stores, workspace, &issue).await
}
