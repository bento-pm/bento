//! One search over issues, projects, docs and initiatives (ADR-0057). Each person finds what they may open, no more.

use actix_web::web::{Data, Json, Path, Query};
use actix_web::{HttpRequest, get};
use bento_api::{Problem, SearchKind, SearchPage, SearchResult, SearchState};
use bento_domain::{Found, FoundWhat, IssueId, Search, TeamId, Workspace, WorkspaceId};
use serde::Deserialize;
use uuid::Uuid;

use super::issues::searched;
use super::teams::{category, own_workspace};
use super::{Answer, Refusal};
use crate::Stores;

const PAGE: u16 = 50;

fn body(Found { id, title, what }: Found) -> SearchResult {
    let (kind, identifier, state) = match what {
        FoundWhat::Issue { identifier, state, category: of, color } => {
            let state = SearchState { name: state, category: category(of), color };
            (SearchKind::Issue, Some(identifier), Some(state))
        }
        FoundWhat::Project => (SearchKind::Project, None, None),
        FoundWhat::Doc => (SearchKind::Doc, None, None),
        FoundWhat::Initiative => (SearchKind::Initiative, None, None),
    };
    SearchResult { kind, id: id.to_string(), title, identifier, state }
}

/// The issues of `teams` that hold the words, for a list to keep among its own.
pub(super) async fn issues_with(
    stores: &Stores,
    workspace: &Workspace,
    teams: &[TeamId],
    text: &str,
) -> Result<Vec<IssueId>, Refusal> {
    let search = Search { text: searched(text)?, teams: teams.to_vec(), issues_only: true, ..Search::default() };
    let found = stores.search.search(workspace.id, &search).await.map_err(|e| Refusal::failed(&e))?;
    Ok(found.into_iter().map(|found| IssueId(found.id)).collect())
}

pub(super) async fn everything(
    stores: &Stores,
    workspace: &Workspace,
    text: &str,
    before: Option<Uuid>,
) -> Answer<SearchPage> {
    let text = searched(text)?;
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| Refusal::failed(&e))?;
    let teams = teams.iter().map(|team| team.id).collect();
    let search = Search { text, teams, before, limit: Some(PAGE), ..Search::default() };
    let found = stores.search.search(workspace.id, &search).await.map_err(|e| Refusal::failed(&e))?;
    let next = if found.len() == usize::from(PAGE) { found.last().map(|last| last.id.to_string()) } else { None };
    Ok(Json(SearchPage { results: found.into_iter().map(body).collect(), next }))
}

#[derive(Deserialize)]
pub struct EverythingQuery {
    q: String,
    before: Option<Uuid>,
}

/// Search issues, projects, docs and initiatives
///
/// Those the signed-in person may open and that hold every word, in any order, in their title, their text or, for an
/// issue, its comments. A word may be the start of one. An issue is also found by its identifier, an old one included.
/// The best first: an identifier, then a title, then a text, and in each what is open before what is closed.
#[utoipa::path(tag = "search", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("q" = String, Query, description = "What to look for, 1 to 200 characters"),
    ("before" = Option<String>, Query, description = "The `next` of the page before"),
), responses(
    (status = 200, description = "One page, the best first", body = SearchPage),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "Nothing or too much to look for", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/search/all")]
pub async fn search_everything(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    query: Query<EverythingQuery>,
) -> Answer<SearchPage> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    everything(&stores, &workspace, &query.q, query.before).await
}
