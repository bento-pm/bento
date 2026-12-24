//! Recurring tasks of a team (#151). Whoever sees a team reads them; its members and the admins, but guests, change
//! them, as its cycles.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, delete, get, patch, post};
use bento_api::{IssueTemplate, NewRecurringTask, Problem, RecurringTask, RecurringTaskChange, Schedule, rules};
use bento_domain::ports::StoreError;
use bento_domain::{MemberId, ProjectId, RecurringTaskDetails, RecurringTaskId, TeamId, Workspace, WorkspaceId};
use chrono::Utc;
use uuid::Uuid;

use super::issues::{date, description, labels, member, priority, priority_body, title};
use super::teams::{may_change, not_found, own_workspace, seen};
use super::{Answer, Refusal};
use crate::Stores;

/// How many runs to come an answer gives.
const NEXT_RUNS: usize = 5;
const PROJECTS_INVALID: &str = "A project is not one of this team's.";
const SUBSCRIBERS_INVALID: &str = "A subscriber is not a member of this workspace.";

fn refusal(e: &StoreError) -> Refusal {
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
    let template = details.template;
    RecurringTask {
        id: task.id.to_string(),
        team: task.team.to_string(),
        name: details.name,
        projects: details.projects.iter().map(ToString::to_string).collect(),
        template: IssueTemplate {
            title: template.title,
            description: template.description,
            labels: template.labels.iter().map(ToString::to_string).collect(),
            priority: priority_body(template.priority),
            assignee: template.assignee.map(|member| member.to_string()),
        },
        schedule: Schedule { cron: details.schedule.cron, time_zone: details.schedule.time_zone },
        paused: details.paused,
        next_run_at: task.next_run_at.map(date),
        next_runs,
        subscribers: details.subscribers.iter().map(ToString::to_string).collect(),
        created_by: task.created_by.to_string(),
        created_at: date(task.created_at),
    }
}

fn name(name: &str) -> Result<String, Refusal> {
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

fn template(sent: IssueTemplate) -> Result<bento_domain::IssueTemplate, Refusal> {
    Ok(bento_domain::IssueTemplate {
        title: title(&sent.title)?,
        description: description(sent.description)?,
        labels: labels(&sent.labels)?,
        priority: priority(sent.priority),
        assignee: sent.assignee.as_deref().map(member).transpose()?,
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
        .create_recurring_task(id, workspace.member, team, &details, Utc::now())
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
        .change_recurring_task(id, workspace.member, task, &details, Utc::now())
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
