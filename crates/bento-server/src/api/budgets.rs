//! What agents may spend (#319, ADR-0039). Only admins signed in set it: never an API key, nor an agent.

use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, get, put};
use bento_api::{Budget, BudgetUse, Problem, rules};
use bento_domain::{TeamId, WorkspaceId};

use super::members::admin;
use super::teams::{own_workspace, seen};
use super::{Answer, Refusal};
use crate::Stores;

async fn answer(stores: &Stores, workspace: WorkspaceId, team: Option<TeamId>) -> Answer<BudgetUse> {
    let used = stores.sessions.budget(workspace, team).await.map_err(|e| Refusal::failed(&e))?;
    let bento_domain::Budget { session_micros, month_micros, running, priced_only } = used.budget;
    Ok(Json(BudgetUse {
        budget: Budget { session_micros, month_micros, running, priced_only },
        spent_micros: used.spent_micros,
        running: used.running,
    }))
}

fn valid(sent: &Budget) -> Result<bento_domain::Budget, Refusal> {
    let money = [sent.session_micros, sent.month_micros];
    if !money.iter().flatten().all(|micros| (1..=rules::BUDGET_MICROS_MAX).contains(micros)) {
        return Err(Refusal::invalid(rules::BUDGET_INVALID));
    }
    if sent.running.is_some_and(|running| !(1..=rules::BUDGET_RUNNING_MAX).contains(&running)) {
        return Err(Refusal::invalid(rules::BUDGET_RUNNING_INVALID));
    }
    let Budget { session_micros, month_micros, running, priced_only } = *sent;
    Ok(bento_domain::Budget { session_micros, month_micros, running, priced_only })
}

/// Read what the agents may spend in a workspace
///
/// For its admins: it counts the teams they may not all see. Its limits hold for every team, beside the team's own.
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Its limits, and what counts against them now", body = BudgetUse),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/budget")]
pub async fn read_budget(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<BudgetUse> {
    let workspace = admin(&req, &stores, *id).await?;
    answer(&stores, workspace.id, None).await
}

/// Set what the agents may spend in a workspace
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Saved. It counts at once", body = BudgetUse),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "A limit is not valid", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/workspaces/{id}/budget")]
pub async fn set_budget(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    sent: Json<Budget>,
) -> Answer<BudgetUse> {
    let workspace = admin(&req, &stores, *id).await?;
    let budget = valid(&sent)?;
    let set = stores.sessions.set_budget(workspace.id, workspace.member, None, &budget).await;
    set.map_err(|e| Refusal::failed(&e))?;
    answer(&stores, workspace.id, None).await
}

/// Read what the agents may spend in a team
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Its limits, and what counts against them now", body = BudgetUse),
    (status = 404, description = "No such team", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/teams/{team}/budget")]
pub async fn read_team_budget(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
) -> Answer<BudgetUse> {
    let (id, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    answer(&stores, workspace.id, Some(team)).await
}

/// Set what the agents may spend in a team
///
/// Past `session_micros`, a session is canceled: its runner learns it at its next call. Past `month_micros`, no session
/// opens nor starts until the next month, in UTC. The cost is what the runners say: this stops accidents.
#[utoipa::path(tag = "teams", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Saved. It counts at once", body = BudgetUse),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "A limit is not valid", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/workspaces/{id}/teams/{team}/budget")]
pub async fn set_team_budget(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    sent: Json<Budget>,
) -> Answer<BudgetUse> {
    let (id, team) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    seen(&stores, &workspace, team).await?;
    let budget = valid(&sent)?;
    let set = stores.sessions.set_budget(workspace.id, workspace.member, Some(team), &budget).await;
    set.map_err(|e| Refusal::failed(&e))?;
    answer(&stores, workspace.id, Some(team)).await
}
