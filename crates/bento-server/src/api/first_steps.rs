//! From an empty workspace to an agent at work (#320): four steps, each done once it really happened. For the admins:
//! they connect the machines.

use actix_web::web::{Data, Path};
use actix_web::{HttpRequest, delete, get};
use bento_api::{Account, FirstAgent, FirstRunner, FirstSteps, Problem};
use bento_domain::WorkspaceId;

use super::{Answer, Refusal, account_of, workspace_admin};
use crate::Stores;

/// Read how far a workspace is from its first agent
///
/// Once the four steps are done, the workspace stops showing them.
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "What happened so far", body = FirstSteps),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/first-steps")]
pub async fn read_first_steps(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<FirstSteps> {
    workspace_admin(&req, &stores, *id).await?;
    let steps = stores.workspaces.first_steps(*id).await.map_err(|e| Refusal::failed(&e))?;
    Ok(actix_web::web::Json(FirstSteps {
        url: crate::workspace::public_url().trim_end_matches('/').to_owned(),
        agent: steps.agent.map(|agent| FirstAgent {
            id: agent.id.to_string(),
            name: agent.name,
            team: agent.team.map(|team| team.to_string()),
        }),
        runner: steps.runner.map(|(name, seen)| FirstRunner { name, seen }),
        issue: steps.issue,
        approved: steps.approved,
    }))
}

/// Put the first steps of a workspace away
///
/// For all its admins, and for good.
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Put away", body = Account),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/first-steps")]
pub async fn dismiss_first_steps(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Account> {
    workspace_admin(&req, &stores, *id).await?;
    stores.workspaces.end_first_steps(*id).await.map_err(|e| Refusal::failed(&e))?;
    account_of(&req, &stores).await
}
