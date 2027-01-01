//! Recurring tasks of a team (#151). Whoever sees a team reads them; its members and the admins, but guests, change
//! them, as its cycles.

use actix_web::http::StatusCode;
use std::collections::HashMap;

use actix_web::web::{Data, Json, Path, Query};
use actix_web::{HttpRequest, delete, get, patch, post, put};
use bento_api::{
    IssueTemplate, NewRecurringTask, Problem, RecurringTask, RecurringTaskChange, RecurringTaskFollow,
    RecurringTaskRun, RecurringTaskSubscription, RunIssue, RunTrigger, Schedule, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{
    Event, IssueFilter, IssueId, MemberId, ProjectId, RecurringTaskDetails, RecurringTaskId, TeamId, Trigger,
    Workspace, WorkspaceId,
};
use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;

use super::issues::{criteria, date, description, labels, member, priority, priority_body, title};
use super::teams::{may_change, not_found, own_workspace, seen};
use super::{Answer, Refusal, by_hand};
use crate::Stores;

/// How many runs to come an answer gives.
const NEXT_RUNS: usize = 5;
/// How many past runs the history gives.
const PAST_RUNS: usize = 20;
/// The events of a task are read by pages of this size, at most `EVENT_PAGES` of them.
const EVENT_PAGE: u16 = 100;
const EVENT_PAGES: usize = 10;
/// The issues of a task looked up to name those of its history.
const ISSUES_NAMED: u16 = 500;
const PROJECTS_INVALID: &str = "A project is not one of this team's.";
const SUBSCRIBERS_INVALID: &str = "A subscriber is not a member of this workspace.";

fn refusal(e: &StoreError) -> Refusal {
    if let Some(refusal) = super::agent_sessions::over_budget(e) {
        return refusal;
    }
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Invalid(what) if what == "projects" => Refusal::invalid(PROJECTS_INVALID),
        StoreError::Invalid(what) if what == "assignee" => {
            Refusal::invalid("The assignee is not a member of this team.")
        }
        StoreError::Invalid(what) if what == "labels" => {
            Refusal::invalid("A label is not shared nor one of this team's, or two are of the same group.")
        }
        StoreError::Invalid(what) if what == "subscribers" => Refusal::invalid(SUBSCRIBERS_INVALID),
        StoreError::Invalid(what) if what == "schedule" => Refusal::invalid("This schedule never runs."),
        StoreError::Invalid(what) if what == "granted" => {
            Refusal::new(StatusCode::FORBIDDEN, super::agent_sessions::NOT_GRANTED)
        }
        e => Refusal::failed(e),
    }
}

fn body(task: bento_domain::RecurringTask) -> RecurringTask {
    let details = task.details;
    // From the next one, which may be due already.
    let next_runs = task.next_run_at.map_or_else(Vec::new, |next| {
        let later = details.schedule.runs_after(next, NEXT_RUNS.saturating_sub(1)).unwrap_or_default();
        std::iter::once(next).chain(later).map(date).collect()
    });
    RecurringTask {
        id: task.id.to_string(),
        team: task.team.to_string(),
        name: details.name,
        projects: details.projects.iter().map(ToString::to_string).collect(),
        template: template_body(details.template),
        schedule: Schedule { cron: details.schedule.cron, time_zone: details.schedule.time_zone },
        paused: details.paused,
        next_run_at: task.next_run_at.map(date),
        next_runs,
        subscribers: details.subscribers.iter().map(ToString::to_string).collect(),
        created_by: task.created_by.to_string(),
        created_at: date(task.created_at),
    }
}

pub(super) fn template_body(template: bento_domain::IssueTemplate) -> IssueTemplate {
    IssueTemplate {
        title: template.title,
        description: template.description,
        labels: template.labels.iter().map(ToString::to_string).collect(),
        priority: priority_body(template.priority),
        assignee: template.assignee.map(|member| member.to_string()),
        criteria: template.criteria,
    }
}

pub(super) fn name(name: &str) -> Result<String, Refusal> {
    let name = name.trim();
    if rules::valid_title(name) { Ok(name.into()) } else { Err(Refusal::invalid(rules::TITLE_INVALID)) }
}

fn projects(ids: &[String]) -> Result<Vec<ProjectId>, Refusal> {
    let project = |id: &String| Uuid::try_parse(id).map(ProjectId).map_err(|_| Refusal::invalid(PROJECTS_INVALID));
    ids.iter().map(project).collect()
}

fn subscribers(ids: &[String]) -> Result<Vec<MemberId>, Refusal> {
    let one = |id: &String| Uuid::try_parse(id).map(MemberId).map_err(|_| Refusal::invalid(SUBSCRIBERS_INVALID));
    ids.iter().map(one).collect()
}

pub(super) fn template(sent: IssueTemplate) -> Result<bento_domain::IssueTemplate, Refusal> {
    Ok(bento_domain::IssueTemplate {
        title: title(&sent.title)?,
        description: description(sent.description)?,
        labels: labels(&sent.labels)?,
        priority: priority(sent.priority),
        assignee: sent.assignee.as_deref().map(member).transpose()?,
        criteria: criteria(sent.criteria)?,
    })
}

/// One that runs: an invalid cron or time zone says why.
fn schedule(sent: Schedule) -> Result<bento_domain::Schedule, Refusal> {
    let schedule = bento_domain::Schedule { cron: sent.cron.trim().into(), time_zone: sent.time_zone.trim().into() };
    schedule.next_after(Utc::now()).map_err(|e| Refusal::invalid(e.to_string()))?;
    Ok(schedule)
}

/// A team they may change.
async fn writable(stores: &Stores, workspace: &Workspace, team: TeamId) -> Result<(), Refusal> {
    may_change(workspace, &seen(stores, workspace, team).await?)?;
    if workspace.is_guest() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, "Guests cannot change recurring tasks."));
    }
    Ok(())
}

/// A task of the team: one of another team is a 404 too.
async fn find(
    stores: &Stores,
    workspace: &Workspace,
    team: TeamId,
    id: RecurringTaskId,
) -> Result<bento_domain::RecurringTask, Refusal> {
    let task = stores.recurring.recurring_task(workspace.id, id).await.map_err(|e| refusal(&e))?;
    if task.team == team { Ok(task) } else { Err(not_found()) }
}

/// Reads it again, so the answer shows what was really saved.
async fn answer(stores: &Stores, workspace: &Workspace, team: TeamId, id: RecurringTaskId) -> Answer<RecurringTask> {
    Ok(Json(body(find(stores, workspace, team, id).await?)))
}

async fn list(stores: &Stores, workspace: &Workspace, team: TeamId) -> Answer<Vec<RecurringTask>> {
    let tasks = stores.recurring.recurring_tasks(workspace.id, team).await.map_err(|e| refusal(&e))?;
    Ok(Json(tasks.into_iter().map(body).collect()))
}

/// List the recurring tasks of a team
#[utoipa::path(tag = "recurring-tasks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "By name", body = Vec<RecurringTask>),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks")]
pub async fn read_recurring_tasks(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
) -> Answer<Vec<RecurringTask>> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    list(&stores, &workspace, team).await
}

/// Create a recurring task
///
/// Each time its schedule comes, an issue is made from its template in each project it covers, unless the last one
/// there is still open. An agent as assignee opens a session on each issue.
#[utoipa::path(tag = "recurring-tasks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Created, with its next runs", body = RecurringTask),
    (status = 403, description = "Not a member of the team, nor an admin, or a guest", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "A field is not valid: the cron, the time zone, a project...", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks")]
pub async fn create_recurring_task(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    sent: Json<NewRecurringTask>,
) -> Answer<RecurringTask> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    writable(&stores, &workspace, team).await?;
    let sent = sent.into_inner();
    let details = RecurringTaskDetails {
        name: name(&sent.name)?,
        projects: projects(&sent.projects)?,
        template: template(sent.template)?,
        schedule: schedule(sent.schedule)?,
        paused: sent.paused,
        subscribers: match sent.subscribers {
            Some(ids) => subscribers(&ids)?,
            None => vec![workspace.member],
        },
    };
    let made = stores
        .recurring
        .create_recurring_task(id, (workspace.member, by_hand(&req, &stores).await?), team, &details, Utc::now())
        .await
        .map_err(|e| refusal(&e))?;
    answer(&stores, &workspace, team, made).await
}

/// Read a recurring task
#[utoipa::path(tag = "recurring-tasks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("task" = String, Path, description = "Id of the recurring task"),
), responses(
    (status = 200, description = "With its next runs", body = RecurringTask),
    (status = 404, description = "No such task in this team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}")]
pub async fn read_recurring_task(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, RecurringTaskId)>,
) -> Answer<RecurringTask> {
    let (id, team, task) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    answer(&stores, &workspace, team, task).await
}

/// Change, pause or resume a recurring task
///
/// A new schedule, or a resume, moves the next run to the first one from now: missed runs are not made up.
#[utoipa::path(tag = "recurring-tasks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("task" = String, Path, description = "Id of the recurring task"),
), responses(
    (status = 200, description = "Saved, with its next runs", body = RecurringTask),
    (status = 403, description = "Not a member of the team, nor an admin, or a guest", body = Problem),
    (status = 404, description = "No such task in this team", body = Problem),
    (status = 422, description = "A field is not valid: the cron, the time zone, a project...", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}")]
pub async fn change_recurring_task(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, RecurringTaskId)>,
    sent: Json<RecurringTaskChange>,
) -> Answer<RecurringTask> {
    let (id, team, task) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    writable(&stores, &workspace, team).await?;
    let mut details = find(&stores, &workspace, team, task).await?.details;
    let sent = sent.into_inner();
    if let Some(sent) = sent.name {
        details.name = name(&sent)?;
    }
    if let Some(sent) = sent.projects {
        details.projects = projects(&sent)?;
    }
    if let Some(sent) = sent.template {
        details.template = template(sent)?;
    }
    if let Some(sent) = sent.schedule {
        details.schedule = schedule(sent)?;
    }
    if let Some(paused) = sent.paused {
        details.paused = paused;
    }
    if let Some(sent) = sent.subscribers {
        details.subscribers = subscribers(&sent)?;
    }
    stores
        .recurring
        .change_recurring_task(id, (Some(workspace.member), by_hand(&req, &stores).await?), task, &details, Utc::now())
        .await
        .map_err(|e| refusal(&e))?;
    answer(&stores, &workspace, team, task).await
}

/// Delete a recurring task
///
/// The issues it made stay, without it.
#[utoipa::path(tag = "recurring-tasks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("task" = String, Path, description = "Id of the recurring task"),
), responses(
    (status = 200, description = "Deleted: the tasks of the team left", body = Vec<RecurringTask>),
    (status = 403, description = "Not a member of the team, nor an admin, or a guest", body = Problem),
    (status = 404, description = "No such task in this team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}")]
pub async fn delete_recurring_task(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, RecurringTaskId)>,
) -> Answer<Vec<RecurringTask>> {
    let (id, team, task) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    writable(&stores, &workspace, team).await?;
    find(&stores, &workspace, team, task).await?;
    stores.recurring.delete_recurring_task(id, workspace.member, task).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace, team).await
}

/// Runs to come of a schedule, from now
#[utoipa::path(tag = "recurring-tasks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("cron" = String, Query, description = "5 fields, such as `0 9 * * 1`"),
    ("time_zone" = String, Query, description = "An IANA name, such as `Europe/Paris`"),
), responses(
    (status = 200, description = "The next 5 runs, RFC 3339 in UTC", body = Vec<String>),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "The cron or the time zone is not valid, or it never runs", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/next-runs")]
pub async fn read_next_runs(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    query: Query<Schedule>,
) -> Answer<Vec<String>> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    let schedule = schedule(query.into_inner())?;
    let runs = schedule.runs_after(Utc::now(), NEXT_RUNS).map_err(|e| Refusal::invalid(e.to_string()))?;
    Ok(Json(runs.into_iter().map(date).collect()))
}

/// What `recurring_task.fired` says.
#[derive(Deserialize)]
struct FiredPayload {
    trigger: RunTrigger,
    #[serde(default)]
    created: Vec<FiredIssue>,
    #[serde(default)]
    skipped: Vec<FiredIssue>,
}

#[derive(Deserialize)]
struct FiredIssue {
    project: ProjectId,
    issue: IssueId,
}

/// The identifier and title of the issues of a task still in its team.
async fn named_issues(
    stores: &Stores,
    workspace: &Workspace,
    team: TeamId,
    task: RecurringTaskId,
) -> Result<HashMap<IssueId, bento_domain::Issue>, Refusal> {
    let filter = IssueFilter { teams: vec![team], recurring_task: Some(task), ..IssueFilter::default() };
    // shortcut: only its last `ISSUES_NAMED` issues are named, the older ones show by id; page if tasks get bigger.
    let issues = stores.issues.list(workspace.id, &filter, None, ISSUES_NAMED).await.map_err(|e| refusal(&e))?;
    Ok(issues.into_iter().map(|issue| (issue.id, issue)).collect())
}

fn run_issue(issues: &HashMap<IssueId, bento_domain::Issue>, project: Option<ProjectId>, id: IssueId) -> RunIssue {
    let issue = issues.get(&id);
    RunIssue {
        project: project.or_else(|| issue.and_then(|issue| issue.project)).map(|p| p.to_string()).unwrap_or_default(),
        issue: id.to_string(),
        identifier: issue.map(bento_domain::Issue::identifier),
        title: issue.map(|issue| issue.title.clone()),
    }
}

fn run(event: &Event, issues: &HashMap<IssueId, bento_domain::Issue>) -> Option<RecurringTaskRun> {
    let payload = FiredPayload::deserialize(&event.payload).ok()?;
    let named = |list: &[FiredIssue]| list.iter().map(|one| run_issue(issues, Some(one.project), one.issue)).collect();
    Some(RecurringTaskRun {
        at: date(event.occurred_at),
        trigger: payload.trigger,
        by: event.actor.map(|member| member.to_string()),
        created: named(&payload.created),
        skipped: named(&payload.skipped),
    })
}

/// Fire a recurring task now
///
/// Out of its schedule, which stays: an issue in each project it covers, but where its last one is still open.
#[utoipa::path(tag = "recurring-tasks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("task" = String, Path, description = "Id of the recurring task"),
), responses(
    (status = 200, description = "What it created, and the projects it skipped", body = RecurringTaskRun),
    (status = 403, description = "Not a member of the team, nor an admin, or a guest", body = Problem),
    (status = 404, description = "No such task in this team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/run")]
pub async fn run_recurring_task(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, RecurringTaskId)>,
) -> Answer<RecurringTaskRun> {
    let (id, team, task) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    writable(&stores, &workspace, team).await?;
    find(&stores, &workspace, team, task).await?;
    let at = Utc::now();
    let fired =
        stores.recurring.fire(id, Some(workspace.member), task, Trigger::RunNow).await.map_err(|e| refusal(&e))?;
    let issues = named_issues(&stores, &workspace, team, task).await?;
    Ok(Json(RecurringTaskRun {
        at: date(at),
        trigger: RunTrigger::RunNow,
        by: Some(workspace.member.to_string()),
        created: fired.created.iter().map(|&issue| run_issue(&issues, None, issue)).collect(),
        skipped: fired.skipped.iter().map(|skip| run_issue(&issues, Some(skip.project), skip.open)).collect(),
    }))
}

/// The last runs of a recurring task
#[utoipa::path(tag = "recurring-tasks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("task" = String, Path, description = "Id of the recurring task"),
), responses(
    (status = 200, description = "Its last 20 runs, newest first", body = Vec<RecurringTaskRun>),
    (status = 404, description = "No such task in this team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/runs")]
pub async fn read_recurring_task_runs(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, RecurringTaskId)>,
) -> Answer<Vec<RecurringTaskRun>> {
    let (id, team, task) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    find(&stores, &workspace, team, task).await?;
    // Newest first. Its other events, its changes, are few beside its runs.
    let (mut fired, mut before) = (Vec::new(), None);
    for _ in 0..EVENT_PAGES {
        let page = stores.events.before(id, task.0, before, EVENT_PAGE).await.map_err(|e| refusal(&e))?;
        let last = page.len() < usize::from(EVENT_PAGE);
        before = page.first().map(|event| event.id);
        fired.extend(page.into_iter().rev().filter(|event| event.name == "recurring_task.fired"));
        if last || fired.len() >= PAST_RUNS {
            break;
        }
    }
    fired.truncate(PAST_RUNS);
    let issues = named_issues(&stores, &workspace, team, task).await?;
    Ok(Json(fired.iter().filter_map(|event| run(event, &issues)).collect()))
}

/// A task of a team they see, and how they follow it.
async fn subscription(
    stores: &Stores,
    workspace: &Workspace,
    (team, task): (TeamId, RecurringTaskId),
) -> Answer<RecurringTaskSubscription> {
    seen(stores, workspace, team).await?;
    find(stores, workspace, team, task).await?;
    let followed =
        stores.recurring.task_subscription(workspace.id, workspace.member, task).await.map_err(|e| refusal(&e))?;
    Ok(Json(RecurringTaskSubscription { subscribed: followed.is_some(), occurrences: followed.unwrap_or_default() }))
}

/// Whether one follows a recurring task
#[utoipa::path(tag = "recurring-tasks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("task" = String, Path, description = "Id of the recurring task"),
), responses(
    (status = 200, description = "Whether they follow it, and its every issue", body = RecurringTaskSubscription),
    (status = 404, description = "No such task in this team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/subscription")]
pub async fn read_task_subscription(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, RecurringTaskId)>,
) -> Answer<RecurringTaskSubscription> {
    let (id, team, task) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    subscription(&stores, &workspace, (team, task)).await
}

/// Follow a recurring task
///
/// For oneself, whoever sees the team. Its followers hear when one of its issues closes by itself; with
/// `occurrences`, they also follow every issue it creates from now on.
#[utoipa::path(tag = "recurring-tasks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("task" = String, Path, description = "Id of the recurring task"),
), request_body = RecurringTaskFollow, responses(
    (status = 200, description = "Saved", body = RecurringTaskSubscription),
    (status = 403, description = "A key that only reads", body = Problem),
    (status = 404, description = "No such task in this team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/subscription")]
pub async fn follow_task(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, RecurringTaskId)>,
    sent: Json<RecurringTaskFollow>,
) -> Answer<RecurringTaskSubscription> {
    let (id, team, task) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    subscription(&stores, &workspace, (team, task)).await?;
    let follow = stores.recurring.subscribe_task(id, workspace.member, task, Some(sent.occurrences));
    follow.await.map_err(|e| refusal(&e))?;
    subscription(&stores, &workspace, (team, task)).await
}

/// Stop following a recurring task
#[utoipa::path(tag = "recurring-tasks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("task" = String, Path, description = "Id of the recurring task"),
), responses(
    (status = 200, description = "Saved", body = RecurringTaskSubscription),
    (status = 403, description = "A key that only reads", body = Problem),
    (status = 404, description = "No such task in this team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/subscription")]
pub async fn unfollow_task(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId, RecurringTaskId)>,
) -> Answer<RecurringTaskSubscription> {
    let (id, team, task) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    subscription(&stores, &workspace, (team, task)).await?;
    stores.recurring.subscribe_task(id, workspace.member, task, None).await.map_err(|e| refusal(&e))?;
    subscription(&stores, &workspace, (team, task)).await
}
