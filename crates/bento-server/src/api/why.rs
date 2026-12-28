//! From a commit to its reasons (#316, ADR-0037): the merge request that brought it, its issue, what was decided on the
//! way and who approved.

use actix_web::HttpRequest;
use actix_web::get;
use actix_web::http::StatusCode;
use actix_web::web::{Data, Path, Query};
use bento_api::{Problem, Verdict, Why, WhySession, behind, rules};
use bento_domain::{Workspace, WorkspaceId};
use serde::Deserialize;

use super::issues::{criteria_of, find};
use super::teams::own_workspace;
use super::{Answer, Refusal, agent_sessions, links, reviews};
use crate::Stores;

#[derive(Deserialize)]
pub struct Commits {
    #[serde(default)]
    commit: String,
}

/// Ask why commits are there
///
/// For each merge request that brought some of them: its issue and criteria, the agent's sessions behind it with what
/// was decided and why, and the approval. A commit that is in none of the answers is not known, or leads to an issue
/// one does not see.
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("commit" = String, Query, description = "Whole ids, 1 to 20, with commas between them"),
), responses(
    (status = 200, description = "One per merge request, in the order of the commits; empty when none is known", body = Vec<Why>),
    (status = 404, description = "No such workspace", body = Problem),
    (status = 422, description = "No commit, too many, or one that is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/why")]
pub async fn read_why(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    query: Query<Commits>,
) -> Answer<Vec<Why>> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    let commits: Vec<&str> = query.commit.split(',').map(str::trim).collect();
    why(&stores, &workspace, &commits).await
}

pub(super) async fn why(stores: &Stores, workspace: &Workspace, commits: &[&str]) -> Answer<Vec<Why>> {
    let valid = 1..=rules::WHY_COMMITS_MAX;
    if !valid.contains(&commits.len()) || !commits.iter().all(|sha| rules::valid_commit(sha)) {
        return Err(Refusal::invalid(rules::WHY_COMMITS_INVALID));
    }
    let mut found: Vec<Why> = Vec::new();
    // shortcut: a few short reads per commit and merge request, 20 at most; one query when it shows in the times.
    for sha in commits {
        let brought = stores.links.links_of_commit(workspace.id, sha).await.map_err(|e| Refusal::failed(&e))?;
        for (link, partial) in brought {
            let id = link.issue.to_string();
            if let Some(known) = found.iter_mut().find(|why| why.issue == id && why.link.url == link.url) {
                if !known.commits.iter().any(|known| known == sha) {
                    known.commits.push((*sha).to_owned());
                }
                continue;
            }
            let issue = match find(stores, workspace, &id).await {
                Ok((issue, ..)) => issue,
                // One they do not see is as one that is not there.
                Err(refusal) if refusal.status == StatusCode::NOT_FOUND => continue,
                Err(refusal) => return Err(refusal),
            };
            let link = links::body(link)?;
            let runs = stores.sessions.sessions(workspace.id, issue.id).await.map_err(|e| Refusal::failed(&e))?;
            let runs: Vec<_> = runs.into_iter().map(agent_sessions::body).collect();
            let sessions = behind(&runs, &link).into_iter().rev().map(|run| WhySession {
                id: run.id.clone(),
                agent: run.agent.clone(),
                started_by: run.started_by.clone(),
                summary: run.summary.clone(),
                decisions: run.decisions.clone(),
            });
            let approval = reviews::list(stores, workspace.id, issue.id).await?.into_iter().find(|review| {
                review.url == link.url && review.verdict == Verdict::Approved && !review.outdated && !review.replaced
            });
            found.push(Why {
                commits: vec![(*sha).to_owned()],
                partial,
                issue: id,
                identifier: issue.identifier(),
                title: issue.title.clone(),
                criteria: criteria_of(stores, workspace, issue.id).await?.0,
                sessions: sessions.collect(),
                approval,
                link,
            });
        }
    }
    Ok(actix_web::web::Json(found))
}
