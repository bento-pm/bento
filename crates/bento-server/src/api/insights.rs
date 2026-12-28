//! Charts of a team and of its cycles, replayed from the events of their issues. Whoever sees the team reads them.

use actix_web::HttpRequest;
use actix_web::get;
use actix_web::web::{Data, Json, Path, Query};
use bento_api::{
    AgentResult, AgentResults, Burnup, BurnupDay, CreatedClosed, CycleTime, CycleTimeWeek, CycleVelocity, FlowWeek,
    LabelResult, Problem, Velocity, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{
    CycleId, History, RESULTS_ENOUGH, TeamId, Within, Workspace, WorkspaceId, agent_results, cycle_days, last_weeks,
};
use chrono::{DateTime, TimeDelta, Utc};
use serde::Deserialize;

use super::teams::{not_found, own_workspace, seen};
use super::{Answer, Refusal};
use crate::Stores;

/// How many weeks, and how many cycles, the charts of a team go back.
const WEEKS: u8 = 12;
const CYCLES: usize = 6;

fn tally(tally: bento_domain::Tally) -> bento_api::Tally {
    bento_api::Tally { issues: tally.issues, points: tally.points, done: tally.done, done_points: tally.done_points }
}

/// The issues ever `within`, replayed with the states of `team`.
async fn history(
    stores: &Stores,
    workspace: &Workspace,
    team: TeamId,
    within: Within,
    since: Option<DateTime<Utc>>,
) -> Result<History, Refusal> {
    let events = stores.events.issue_history(workspace.id, within, since).await.map_err(|e| Refusal::failed(&e))?;
    let states = stores.teams.states(workspace.id, team).await.map_err(|e| Refusal::failed(&e))?;
    Ok(History::new(&events, &states))
}

/// The last weeks of a team it sees.
async fn weeks(
    req: &HttpRequest,
    stores: &Stores,
    id: WorkspaceId,
    team: TeamId,
) -> Result<Vec<bento_domain::Week>, Refusal> {
    let workspace = own_workspace(req, stores, id).await?;
    seen(stores, &workspace, team).await?;
    let starts = last_weeks(Utc::now(), WEEKS);
    let history = history(stores, &workspace, team, Within::Team(team), starts.first().copied()).await?;
    Ok(history.weeks(team, &starts))
}

fn monday(week: &bento_domain::Week) -> String {
    week.starts_at.date_naive().to_string()
}

/// Read the burn-up of a cycle
#[utoipa::path(tag = "cycles", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("cycle" = String, Path, description = "Id of the cycle"),
), responses(
    (status = 200, description = "Its scope and what was done, each day up to today; none before it starts", body = Burnup),
    (status = 404, description = "No such cycle", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/cycles/{cycle}/burnup")]
pub async fn read_burnup(req: HttpRequest, stores: Data<Stores>, path: Path<(WorkspaceId, CycleId)>) -> Answer<Burnup> {
    let (id, cycle) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let team = stores.cycles.team_of(id, cycle).await.map_err(|e| match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(&e),
    })?;
    seen(&stores, &workspace, team).await?;
    let (_, cycles) = stores.cycles.cycles(id, team).await.map_err(|e| Refusal::failed(&e))?;
    let found = cycles.into_iter().find(|c| c.id == cycle).ok_or_else(not_found)?;
    let history = history(&stores, &workspace, team, Within::Cycle(cycle), None).await?;
    let days = cycle_days(found.starts_at, found.ends_at, Utc::now());
    let days =
        days.into_iter().map(|(day, at)| BurnupDay { day: day.to_string(), tally: tally(history.cycle(cycle, at)) });
    Ok(Json(Burnup { days: days.collect() }))
}

/// Read the velocity of a team
#[utoipa::path(tag = "cycles", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Its last cycles that started, as they were at their end", body = Velocity),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/insights/velocity")]
pub async fn read_velocity(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
) -> Answer<Velocity> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    let now = Utc::now();
    let (_, mut cycles) = stores.cycles.cycles(id, team).await.map_err(|e| Refusal::failed(&e))?;
    cycles.retain(|cycle| cycle.starts_at <= now);
    let cycles = cycles.split_off(cycles.len().saturating_sub(CYCLES));
    let history = history(&stores, &workspace, team, Within::Team(team), None).await?;
    let cycles = cycles.into_iter().map(|cycle| CycleVelocity {
        cycle: cycle.id.to_string(),
        number: cycle.number,
        tally: tally(history.cycle(cycle.id, cycle.ends_at.min(now))),
    });
    Ok(Json(Velocity { cycles: cycles.collect() }))
}

/// Read the cycle time and lead time of a team
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Its last 12 weeks", body = CycleTime),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/insights/cycle-time")]
pub async fn read_cycle_time(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
) -> Answer<CycleTime> {
    let (id, team) = path.into_inner();
    let weeks = weeks(&req, &stores, id, team).await?;
    let weeks = weeks.iter().map(|week| CycleTimeWeek {
        week: monday(week),
        closed: week.closed,
        cycle_days: week.cycle_days,
        lead_days: week.lead_days,
    });
    Ok(Json(CycleTime { weeks: weeks.collect() }))
}

/// Read the issues a team created and closed
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Its last 12 weeks", body = CreatedClosed),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/insights/created-closed")]
pub async fn read_created_closed(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
) -> Answer<CreatedClosed> {
    let (id, team) = path.into_inner();
    let weeks = weeks(&req, &stores, id, team).await?;
    let weeks = weeks.iter().map(|week| FlowWeek { week: monday(week), created: week.created, closed: week.closed });
    Ok(Json(CreatedClosed { weeks: weeks.collect() }))
}

#[derive(Deserialize)]
pub struct ResultsQuery {
    days: Option<u16>,
}

/// Read the results of a team's agents
///
/// What became of the issues each agent worked on: how many were merged, in how many rounds, at what cost. Counted when
/// asked, from the sessions, merge requests and reviews. It says nothing of who reviewed, and is no ranking: agents do
/// not get the same issues.
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
    ("days" = Option<u16>, Query, description = "How far back, 1 to 366. Left out: 90"),
), responses(
    (status = 200, description = "By agent and model, by name; those that worked on no issue are left out", body = AgentResults),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "Not a number of days it goes back", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/insights/agents")]
pub async fn read_agent_results(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    query: Query<ResultsQuery>,
) -> Answer<AgentResults> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    let days = query.days.unwrap_or(90);
    if !(1..=rules::RESULTS_DAYS_MAX).contains(&days) {
        return Err(Refusal::invalid(rules::RESULTS_DAYS_INVALID));
    }
    let since = Utc::now().checked_sub_signed(TimeDelta::days(i64::from(days))).unwrap_or(DateTime::UNIX_EPOCH);
    let worked = stores.sessions.worked(id, team, since).await.map_err(|e| Refusal::failed(&e))?;
    let (_, names) = stores.labels.labels(id, &[team]).await.map_err(|e| Refusal::failed(&e))?;
    let agents = agent_results(&worked, since).into_iter().map(|((agent, model), r)| {
        let mut labels: Vec<LabelResult> = names
            .iter()
            .filter_map(|label| {
                let (finished, merged) = *r.labels.get(&label.id.0)?;
                Some(LabelResult { label: label.id.to_string(), name: label.details.name.clone(), finished, merged })
            })
            .collect();
        labels.sort_by_key(|label| std::cmp::Reverse(label.finished));
        AgentResult {
            agent: agent.to_string(),
            name: r.name,
            model,
            enough: r.finished >= RESULTS_ENOUGH,
            open: r.open,
            succeeded: r.succeeded,
            failed: r.failed,
            canceled: r.canceled,
            without_cost: r.without_cost,
            issues: r.issues,
            finished: r.finished,
            merged: r.merged,
            without_request: r.without_request,
            reviewed: r.reviewed,
            approved_first: r.approved_first,
            rounds: r.rounds,
            cost_per_merged_micros: r.cost_per_merged,
            review_hours: r.review_hours,
            waited_hours: r.waited_hours,
            undone: r.undone,
            labels,
        }
    });
    Ok(Json(AgentResults { days, agents: agents.collect() }))
}
