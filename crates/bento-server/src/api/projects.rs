//! Projects and their milestones. Whoever sees one of its teams reads a project; all but the guests change it.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path, Query};
use actix_web::{HttpRequest, delete, get, patch, post};
use bento_api::{
    IssuePage, Milestone, MilestoneChange, NewMilestone, NewProject, Problem, Progress, Project, ProjectChange,
    ProjectRepository, ProjectStatus, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{
    Description, Forge, InitiativeId, IssueFilter, IssueId, LinkProvider, MemberId, MilestoneId, ProjectDetails,
    ProjectId, TeamId, Workspace, WorkspaceId,
};
use chrono::NaiveDate;
use serde::Deserialize;
use uuid::Uuid;

use super::issues::{date, page};
use super::links::to_api;
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal};
use crate::Stores;

const TEAMS_INVALID: &str = "A project needs one team at least, among those you see.";
const TEAMS_HELD: &str = "A team that still has issues in this project stays in it.";
const LEAD_INVALID: &str = "The lead must be an active member of the workspace.";
const MOVE_INVALID: &str = "The issues can only move to another milestone of this project.";
const DATES_INVALID: &str = "The target date cannot be before the start date.";
const SUMMARY_INVALID: &str = "A summary is one line of 255 characters at most.";
const INITIATIVE_INVALID: &str = "No such initiative in this workspace.";
const VERSION_OLD: &str = "The description changed too much since this version: read the project again.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Invalid(what) if what == "teams" => Refusal::invalid(TEAMS_INVALID),
        StoreError::Invalid(what) if what == "teams_with_issues" => Refusal::new(StatusCode::CONFLICT, TEAMS_HELD),
        StoreError::Invalid(what) if what == "lead" => Refusal::invalid(LEAD_INVALID),
        StoreError::Invalid(what) if what == "move_to" => Refusal::invalid(MOVE_INVALID),
        StoreError::Invalid(what) if what == "projects_check" => Refusal::invalid(DATES_INVALID),
        StoreError::Invalid(what) if what == "version" => Refusal::new(StatusCode::CONFLICT, VERSION_OLD),
        StoreError::Invalid(what) if what == "initiative" => Refusal::invalid(INITIATIVE_INVALID),
        e => Refusal::failed(e),
    }
}

fn status(status: ProjectStatus) -> bento_domain::ProjectStatus {
    match status {
        ProjectStatus::Backlog => bento_domain::ProjectStatus::Backlog,
        ProjectStatus::Planned => bento_domain::ProjectStatus::Planned,
        ProjectStatus::Started => bento_domain::ProjectStatus::Started,
        ProjectStatus::Paused => bento_domain::ProjectStatus::Paused,
        ProjectStatus::Completed => bento_domain::ProjectStatus::Completed,
        ProjectStatus::Canceled => bento_domain::ProjectStatus::Canceled,
    }
}

fn status_of(status: bento_domain::ProjectStatus) -> ProjectStatus {
    match status {
        bento_domain::ProjectStatus::Backlog => ProjectStatus::Backlog,
        bento_domain::ProjectStatus::Planned => ProjectStatus::Planned,
        bento_domain::ProjectStatus::Started => ProjectStatus::Started,
        bento_domain::ProjectStatus::Paused => ProjectStatus::Paused,
        bento_domain::ProjectStatus::Completed => ProjectStatus::Completed,
        bento_domain::ProjectStatus::Canceled => ProjectStatus::Canceled,
    }
}

fn progress(progress: bento_domain::Progress) -> Progress {
    Progress { issues: progress.issues, started: progress.started, completed: progress.completed }
}

/// Its forge is told each time it is read: an admin may name the host of one later.
fn repository(address: String, forges: &[Forge]) -> Result<ProjectRepository, Refusal> {
    let provider =
        rules::repository(&address).map_or(LinkProvider::Other, |read| LinkProvider::guess(&read.web, forges));
    Ok(ProjectRepository { address, provider: to_api(provider.as_str())? })
}

async fn forges(stores: &Stores, workspace: &Workspace) -> Result<Vec<Forge>, Refusal> {
    stores.links.forges(workspace.id).await.map_err(|e| Refusal::failed(&e))
}

fn body(project: bento_domain::Project, forges: &[Forge]) -> Result<Project, Refusal> {
    let details = project.details;
    Ok(Project {
        id: project.id.to_string(),
        name: details.name,
        summary: details.summary,
        color: details.color,
        status: status_of(details.status),
        lead: details.lead.map(|lead| lead.to_string()),
        start_date: details.start_date.map(|day| day.to_string()),
        target_date: details.target_date.map(|day| day.to_string()),
        teams: details.teams.iter().map(ToString::to_string).collect(),
        creator: project.creator.map(|member| member.to_string()),
        progress: progress(project.progress),
        health: project.health.map(super::project_updates::health_of),
        description: None,
        description_version: None,
        milestones: None,
        initiative: details.initiative.map(|i| i.to_string()),
        repositories: details.repositories.into_iter().map(|a| repository(a, forges)).collect::<Result<_, _>>()?,
        created_at: date(project.created_at),
        updated_at: date(project.updated_at),
        started_at: project.started_at.map(date),
        completed_at: project.completed_at.map(date),
        canceled_at: project.canceled_at.map(date),
    })
}

fn milestone(milestone: bento_domain::Milestone) -> Milestone {
    Milestone {
        id: milestone.id.to_string(),
        name: milestone.name,
        target_date: milestone.target_date.map(|day| day.to_string()),
        progress: progress(milestone.progress),
    }
}

fn name(name: &str) -> Result<String, Refusal> {
    let name = name.trim();
    if rules::valid_title(name) { Ok(name.to_owned()) } else { Err(Refusal::invalid(rules::TITLE_INVALID)) }
}

fn summary(summary: &str) -> Result<String, Refusal> {
    let summary = summary.trim();
    if summary.chars().count() <= 255 && !summary.contains(['\n', '\r', '\0']) {
        Ok(summary.to_owned())
    } else {
        Err(Refusal::invalid(SUMMARY_INVALID))
    }
}

fn color(color: &str) -> Result<String, Refusal> {
    let color = color.trim().to_ascii_lowercase();
    if rules::valid_hex_color(&color) { Ok(color) } else { Err(Refusal::invalid(rules::COLOR_INVALID)) }
}

/// Only `2026-12-31`: chrono also takes `+12026-1-1`, which the database may not.
fn day(text: &str) -> Result<NaiveDate, Refusal> {
    let day = if text.len() == 10 { text.parse().ok() } else { None };
    day.ok_or_else(|| Refusal::invalid("A date must look like 2026-12-31."))
}

fn member(id: &str) -> Result<MemberId, Refusal> {
    Uuid::try_parse(id).map(MemberId).map_err(|_| Refusal::invalid(LEAD_INVALID))
}

fn initiative(id: &str) -> Result<InitiativeId, Refusal> {
    Uuid::try_parse(id).map(InitiativeId).map_err(|_| Refusal::invalid(INITIATIVE_INVALID))
}

/// Trimmed, and otherwise as they were given.
fn repositories(addresses: &[String]) -> Result<Vec<String>, Refusal> {
    let addresses: Vec<String> = addresses.iter().map(|address| address.trim().to_owned()).collect();
    match rules::repositories(&addresses) {
        Ok(_) => Ok(addresses),
        Err(why) => Err(Refusal::invalid(why.message())),
    }
}

fn description(text: String) -> Result<String, Refusal> {
    if text.contains('\0') {
        return Err(Refusal::invalid("The description holds a character that is not text."));
    }
    Ok(text)
}

/// Ids of the teams they see.
pub(super) async fn seen_teams(stores: &Stores, workspace: &Workspace) -> Result<Vec<TeamId>, Refusal> {
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| Refusal::failed(&e))?;
    Ok(teams.into_iter().map(|team| team.id).collect())
}

/// Teams among those they see, sorted, one at least.
async fn teams(stores: &Stores, workspace: &Workspace, ids: &[String]) -> Result<Vec<TeamId>, Refusal> {
    let seen = seen_teams(stores, workspace).await?;
    let mut teams = Vec::with_capacity(ids.len());
    for id in ids {
        let team = Uuid::try_parse(id).map(TeamId).map_err(|_| Refusal::invalid(TEAMS_INVALID))?;
        if !seen.contains(&team) {
            return Err(Refusal::invalid(TEAMS_INVALID));
        }
        teams.push(team);
    }
    teams.sort_by_key(|team| team.0);
    teams.dedup();
    if teams.is_empty() { Err(Refusal::invalid(TEAMS_INVALID)) } else { Ok(teams) }
}

/// A project of a team they see; any other is a plain 404.
pub(super) async fn visible(
    stores: &Stores,
    workspace: &Workspace,
    id: ProjectId,
) -> Result<(bento_domain::Project, Description, Vec<bento_domain::Milestone>), Refusal> {
    let (project, text, milestones) = stores.projects.project(workspace.id, id).await.map_err(|e| refusal(&e))?;
    let seen = seen_teams(stores, workspace).await?;
    if project.details.teams.iter().any(|team| seen.contains(team)) {
        Ok((project, text, milestones))
    } else {
        Err(not_found())
    }
}

/// The guests only read.
pub(super) fn may_change(workspace: &Workspace) -> Result<(), Refusal> {
    if workspace.is_guest() {
        Err(Refusal::new(StatusCode::FORBIDDEN, "Guests cannot change projects."))
    } else {
        Ok(())
    }
}

/// A project they may change.
async fn own(stores: &Stores, workspace: &Workspace, id: ProjectId) -> Result<bento_domain::Project, Refusal> {
    let (project, ..) = visible(stores, workspace, id).await?;
    may_change(workspace)?;
    Ok(project)
}

/// The project of a milestone they may change.
async fn own_milestone(stores: &Stores, workspace: &Workspace, id: MilestoneId) -> Result<ProjectId, Refusal> {
    let project = stores.projects.project_of(workspace.id, id).await.map_err(|e| refusal(&e))?;
    own(stores, workspace, project).await?;
    Ok(project)
}

/// Reads the project again, so the answer shows what was really saved.
pub(super) async fn answer(stores: &Stores, workspace: &Workspace, id: ProjectId) -> Answer<Project> {
    let (project, Description { text, version }, milestones) = visible(stores, workspace, id).await?;
    Ok(Json(Project {
        description: Some(text),
        description_version: Some(version),
        milestones: Some(milestones.into_iter().map(milestone).collect()),
        ..body(project, &forges(stores, workspace).await?)?
    }))
}

/// List the projects
#[utoipa::path(tag = "projects", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Those of the teams one sees, by name", body = Vec<Project>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/projects")]
pub async fn read_projects(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Project>> {
    list(&stores, &own_workspace(&req, &stores, *id).await?).await
}

pub(super) async fn list(stores: &Stores, workspace: &Workspace) -> Answer<Vec<Project>> {
    let teams = seen_teams(stores, workspace).await?;
    let list = stores.projects.projects(workspace.id, &teams).await.map_err(|e| refusal(&e))?;
    let forges = forges(stores, workspace).await?;
    Ok(Json(list.into_iter().map(|project| body(project, &forges)).collect::<Result<_, _>>()?))
}

/// Create a project
#[utoipa::path(tag = "projects", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Created, with its description and milestones", body = Project),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/projects")]
pub async fn create_project(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    new: Json<NewProject>,
) -> Answer<Project> {
    create(&stores, &own_workspace(&req, &stores, *id).await?, new.into_inner()).await
}

pub(super) async fn create(stores: &Stores, workspace: &Workspace, new: NewProject) -> Answer<Project> {
    may_change(workspace)?;
    let details = ProjectDetails {
        name: name(&new.name)?,
        summary: summary(&new.summary)?,
        color: color(new.color.as_deref().unwrap_or("#5e6ad2"))?,
        status: status(new.status),
        lead: new.lead.as_deref().map(member).transpose()?,
        start_date: new.start_date.as_deref().map(day).transpose()?,
        target_date: new.target_date.as_deref().map(day).transpose()?,
        teams: teams(stores, workspace, &new.teams).await?,
        initiative: new.initiative.as_deref().map(initiative).transpose()?,
        repositories: repositories(&new.repositories)?,
    };
    let text = description(new.description)?;
    let project = stores
        .projects
        .create_project(workspace.id, workspace.member, &details, &text)
        .await
        .map_err(|e| refusal(&e))?;
    answer(stores, workspace, project).await
}

/// Read a project
#[utoipa::path(tag = "projects", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("project" = String, Path, description = "Id of the project"),
), responses(
    (status = 200, description = "With its description and milestones", body = Project),
    (status = 404, description = "No such project", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/projects/{project}")]
pub async fn read_project(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectId)>,
) -> Answer<Project> {
    let (id, project) = path.into_inner();
    answer(&stores, &own_workspace(&req, &stores, id).await?, project).await
}

/// Change a project
///
/// A new description is merged with what others wrote since `description_version`: the answer has the result.
#[utoipa::path(tag = "projects", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("project" = String, Path, description = "Id of the project"),
), responses(
    (status = 200, description = "Saved", body = Project),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "No such project", body = Problem),
    (status = 409, description = "A team left still has issues in it, or the version is too old", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/projects/{project}")]
pub async fn change_project(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectId)>,
    body: Json<ProjectChange>,
) -> Answer<Project> {
    let (id, project) = path.into_inner();
    change(&stores, &own_workspace(&req, &stores, id).await?, project, body.into_inner()).await
}

pub(super) async fn change(
    stores: &Stores,
    workspace: &Workspace,
    project: ProjectId,
    body: ProjectChange,
) -> Answer<Project> {
    let old = own(stores, workspace, project).await?;
    let new_teams = match &body.teams {
        // The teams they do not see stay as they are.
        Some(ids) => {
            let seen = seen_teams(stores, workspace).await?;
            let mut all = teams(stores, workspace, ids).await?;
            all.extend(old.details.teams.iter().filter(|team| !seen.contains(team)));
            Some(all)
        }
        None => None,
    };
    let text = match (body.description, body.description_version) {
        (Some(text), Some(version)) => Some(Description { text: description(text)?, version }),
        (Some(_), None) => return Err(Refusal::invalid("A description goes with the version it was written from.")),
        (None, _) => None,
    };
    let change = bento_domain::ProjectChange {
        name: body.name.as_deref().map(name).transpose()?,
        summary: body.summary.as_deref().map(summary).transpose()?,
        color: body.color.as_deref().map(color).transpose()?,
        status: body.status.map(status),
        lead: body.lead.as_ref().map(|new| new.as_deref().map(member).transpose()).transpose()?,
        start_date: body.start_date.as_ref().map(|new| new.as_deref().map(day).transpose()).transpose()?,
        target_date: body.target_date.as_ref().map(|new| new.as_deref().map(day).transpose()).transpose()?,
        teams: new_teams,
        initiative: body.initiative.as_ref().map(|new| new.as_deref().map(initiative).transpose()).transpose()?,
        repositories: body.repositories.as_deref().map(repositories).transpose()?,
        description: text,
    };
    stores.projects.change_project(workspace.id, workspace.member, project, &change).await.map_err(|e| refusal(&e))?;
    answer(stores, workspace, project).await
}

/// Delete a project
///
/// Its issues stay, out of any project. Its milestones, its updates and its docs go.
#[utoipa::path(tag = "projects", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("project" = String, Path, description = "Id of the project"),
), responses(
    (status = 200, description = "Deleted: the projects left", body = Vec<Project>),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "No such project", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/projects/{project}")]
pub async fn delete_project(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectId)>,
) -> Answer<Vec<Project>> {
    let (id, project) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    own(&stores, &workspace, project).await?;
    stores.projects.delete_project(id, workspace.member, project).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}

#[derive(Deserialize)]
pub struct RemovalQuery {
    move_to: Option<MilestoneId>,
}

#[derive(Deserialize)]
pub struct IssuesQuery {
    pub(super) before: Option<IssueId>,
    pub(super) recurring_task: Option<super::issues::Occurrences>,
    pub(super) filter: Option<String>,
}

/// List the issues of a project
#[utoipa::path(tag = "projects", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("project" = String, Path, description = "Id of the project"),
    ("before" = Option<String>, Query, description = "The `next` of the page before"),
    ("recurring_task" = Option<String>, Query, description = "Only those this recurring task created, or `any`: those of any recurring task"),
    ("filter" = Option<String>, Query, description = "Only those that `Conditions`, in JSON, keep: `{\"groups\":[{\"conditions\":[{\"property\":\"due_date\",\"op\":\"before\",\"values\":[\"2026-12-31\"]}]}]}`. 422 when it is not valid"),
), responses(
    (status = 200, description = "Those of the teams one sees, the last created first", body = IssuePage),
    (status = 404, description = "No such project", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/projects/{project}/issues")]
pub async fn read_project_issues(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectId)>,
    query: Query<IssuesQuery>,
) -> Answer<IssuePage> {
    let (id, project) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    visible(&stores, &workspace, project).await?;
    let teams = seen_teams(&stores, &workspace).await?;
    let filter = IssueFilter { teams, project: Some(project), ..IssueFilter::default() };
    let conditions = super::conditions::from_query(query.filter.as_deref())?;
    let filter = IssueFilter { conditions, ..super::issues::occurrences(filter, query.recurring_task) };
    page(&stores, &workspace, &filter, query.before).await
}

/// Add a milestone to a project
#[utoipa::path(tag = "projects", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("project" = String, Path, description = "Id of the project"),
), responses(
    (status = 200, description = "Added last: the project", body = Project),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "No such project", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/projects/{project}/milestones")]
pub async fn create_milestone(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectId)>,
    new: Json<NewMilestone>,
) -> Answer<Project> {
    let (id, project) = path.into_inner();
    add_milestone(&stores, &own_workspace(&req, &stores, id).await?, project, new.into_inner()).await
}

pub(super) async fn add_milestone(
    stores: &Stores,
    workspace: &Workspace,
    project: ProjectId,
    new: NewMilestone,
) -> Answer<Project> {
    own(stores, workspace, project).await?;
    let target = new.target_date.as_deref().map(day).transpose()?;
    stores
        .projects
        .create_milestone(workspace.id, workspace.member, project, &name(&new.name)?, target)
        .await
        .map_err(|e| refusal(&e))?;
    answer(stores, workspace, project).await
}

/// Change a milestone, or move it in the list
#[utoipa::path(tag = "projects", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("milestone" = String, Path, description = "Id of the milestone"),
), responses(
    (status = 200, description = "Saved: its project", body = Project),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "No such milestone", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/milestones/{milestone}")]
pub async fn change_milestone(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MilestoneId)>,
    body: Json<MilestoneChange>,
) -> Answer<Project> {
    let (id, milestone) = path.into_inner();
    change_a_milestone(&stores, &own_workspace(&req, &stores, id).await?, milestone, body.into_inner()).await
}

pub(super) async fn change_a_milestone(
    stores: &Stores,
    workspace: &Workspace,
    milestone: MilestoneId,
    body: MilestoneChange,
) -> Answer<Project> {
    let project = own_milestone(stores, workspace, milestone).await?;
    let change = bento_domain::MilestoneChange {
        name: body.name.as_deref().map(name).transpose()?,
        target_date: body.target_date.as_ref().map(|new| new.as_deref().map(day).transpose()).transpose()?,
        position: body.position,
    };
    stores
        .projects
        .change_milestone(workspace.id, workspace.member, milestone, &change)
        .await
        .map_err(|e| refusal(&e))?;
    answer(stores, workspace, project).await
}

/// Delete a milestone
///
/// Its issues move to `move_to`, or out of any milestone.
#[utoipa::path(tag = "projects", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("milestone" = String, Path, description = "Id of the milestone"),
    ("move_to" = Option<String>, Query, description = "Id of another milestone of the project, for its issues"),
), responses(
    (status = 200, description = "Deleted: its project", body = Project),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "No such milestone", body = Problem),
    (status = 422, description = "`move_to` is not another milestone of the project", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/milestones/{milestone}")]
pub async fn delete_milestone(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MilestoneId)>,
    query: Query<RemovalQuery>,
) -> Answer<Project> {
    let (id, milestone) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let project = own_milestone(&stores, &workspace, milestone).await?;
    stores.projects.delete_milestone(id, workspace.member, milestone, query.move_to).await.map_err(|e| refusal(&e))?;
    answer(&stores, &workspace, project).await
}
