//! Cycles of teams. Whoever sees a team reads its cycles; its members and the admins schedule them, and anyone but
//! the guests names one.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path, Query};
use actix_web::{HttpRequest, get, patch, put};
use bento_api::{Cycle, CycleChange, CycleSettings, CycleState, IssuePage, Problem, Progress, TeamCycles, rules};
use bento_domain::ports::StoreError;
use bento_domain::{CycleId, IssueFilter, TeamId, Workspace, WorkspaceId};
use chrono::{TimeDelta, Utc};

use super::issues::{date, page};
use super::projects::IssuesQuery;
use super::teams::{may_change, not_found, own_workspace, seen};
use super::{Answer, Refusal};
use crate::Stores;

const SETTINGS_INVALID: &str =
    "A cycle lasts 1 to 8 weeks, with 0 to 4 weeks between two, from a day 0 (Monday) to 6, and 1 to 8 ahead.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Invalid(what) if what == "settings" => Refusal::invalid(SETTINGS_INVALID),
        StoreError::Invalid(what) if what == "cycles_name_check" || what == "cycles_name_length" => {
            Refusal::invalid(rules::TITLE_INVALID)
        }
        e => Refusal::failed(e),
    }
}

fn body(cycle: bento_domain::Cycle) -> Cycle {
    let progress = cycle.progress;
    let now = Utc::now();
    let state = if cycle.closed_at.is_some() || cycle.ends_at <= now {
        CycleState::Past
    } else if cycle.starts_at <= now {
        CycleState::Current
    } else {
        CycleState::Upcoming
    };
    let left = cycle.ends_at.date_naive().signed_duration_since(now.date_naive()).num_days();
    let days_left = if state == CycleState::Current { u32::try_from(left).unwrap_or_default() } else { 0 };
    let last_day = cycle.ends_at.checked_sub_signed(TimeDelta::seconds(1)).unwrap_or(cycle.ends_at);
    Cycle {
        id: cycle.id.to_string(),
        team: cycle.team.to_string(),
        number: cycle.number,
        name: cycle.name,
        starts_at: date(cycle.starts_at),
        ends_at: date(cycle.ends_at),
        starts_on: cycle.starts_at.date_naive().to_string(),
        ends_on: last_day.date_naive().to_string(),
        state,
        days_left,
        closed_at: cycle.closed_at.map(date),
        moved: cycle.moved,
        progress: Progress { issues: progress.issues, started: progress.started, completed: progress.completed },
    }
}

/// Reads them again, so the answer shows what was really saved.
pub(super) async fn answer(stores: &Stores, workspace: &Workspace, team: TeamId) -> Answer<TeamCycles> {
    let (settings, cycles) = stores.cycles.cycles(workspace.id, team).await.map_err(|e| refusal(&e))?;
    Ok(Json(TeamCycles {
        settings: settings.map(|s| CycleSettings {
            weeks: s.weeks,
            cooldown: s.cooldown,
            start_day: s.start_day,
            upcoming: s.upcoming,
        }),
        cycles: cycles.into_iter().map(body).collect(),
    }))
}

/// The team of a cycle, if they see it.
async fn team_of(stores: &Stores, workspace: &Workspace, id: CycleId) -> Result<bento_domain::Team, Refusal> {
    let team = stores.cycles.team_of(workspace.id, id).await.map_err(|e| refusal(&e))?;
    seen(stores, workspace, team).await
}

/// Read the cycles of a team
#[utoipa::path(tag = "cycles", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "How it schedules them, and its cycles, first first", body = TeamCycles),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/cycles")]
pub async fn read_cycles(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
) -> Answer<TeamCycles> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    answer(&stores, &workspace, team).await
}

/// Turn cycles on, schedule them, or turn them off
#[utoipa::path(tag = "cycles", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), request_body(content = Option<CycleSettings>, description = "`null` turns them off; past cycles stay"),
responses(
    (status = 200, description = "Saved: the cycles to come moved, the one that runs did not", body = TeamCycles),
    (status = 403, description = "Not a member of the team, nor an admin, or a guest", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "A setting is out of its range", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/teams/{team}/cycles")]
pub async fn set_cycles(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    settings: Json<Option<CycleSettings>>,
) -> Answer<TeamCycles> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let found = seen(&stores, &workspace, team).await?;
    may_change(&workspace, &found)?;
    if workspace.is_guest() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, "Guests cannot schedule cycles."));
    }
    let settings = settings.into_inner().map(|s| bento_domain::CycleSettings {
        weeks: s.weeks,
        cooldown: s.cooldown,
        start_day: s.start_day,
        upcoming: s.upcoming,
    });
    stores
        .cycles
        .set_cycles(id, workspace.member, team, settings.as_ref(), Utc::now())
        .await
        .map_err(|e| refusal(&e))?;
    answer(&stores, &workspace, team).await
}

/// Name a cycle
#[utoipa::path(tag = "cycles", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("cycle" = String, Path, description = "Id of the cycle"),
), responses(
    (status = 200, description = "Named: the cycles of its team", body = TeamCycles),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "No such cycle", body = Problem),
    (status = 422, description = "The name is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/cycles/{cycle}")]
pub async fn change_cycle(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, CycleId)>,
    change: Json<CycleChange>,
) -> Answer<TeamCycles> {
    let (id, cycle) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let team = team_of(&stores, &workspace, cycle).await?;
    if workspace.is_guest() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, "Guests cannot name cycles."));
    }
    let name = change.name.as_deref().map(str::trim).filter(|name| !name.is_empty());
    if name.is_some_and(|name| !rules::valid_title(name)) {
        return Err(Refusal::invalid(rules::TITLE_INVALID));
    }
    stores.cycles.rename_cycle(id, workspace.member, cycle, name).await.map_err(|e| refusal(&e))?;
    answer(&stores, &workspace, team.id).await
}

/// List the issues of a cycle
#[utoipa::path(tag = "cycles", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("cycle" = String, Path, description = "Id of the cycle"),
    ("before" = Option<String>, Query, description = "The `next` of the page before"),
    ("recurring_task" = Option<String>, Query, description = "Only those this recurring task created, or `any`: those of any recurring task"),
    ("filter" = Option<String>, Query, description = "Only those that `Conditions`, in JSON, keep: `{\"groups\":[{\"conditions\":[{\"property\":\"due_date\",\"op\":\"before\",\"values\":[\"2026-12-31\"]}]}]}`. 422 when it is not valid"),
), responses(
    (status = 200, description = "The last created first", body = IssuePage),
    (status = 404, description = "No such cycle", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/cycles/{cycle}/issues")]
pub async fn read_cycle_issues(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, CycleId)>,
    query: Query<IssuesQuery>,
) -> Answer<IssuePage> {
    let (id, cycle) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let team = team_of(&stores, &workspace, cycle).await?;
    let filter = IssueFilter { teams: vec![team.id], cycle: Some(cycle), ..IssueFilter::default() };
    let conditions = super::conditions::from_query(query.filter.as_deref())?;
    let filter = IssueFilter { conditions, ..super::issues::occurrences(filter, query.recurring_task) };
    page(&stores, &workspace, &filter, query.before).await
}
