//! Reviews of merge requests (#306, ADR-0035). Whoever sees an issue reads them; only a person who may change it makes
//! one, in Bento or through an application they let do it (#311). No API key does it for them.

use actix_web::HttpRequest;
use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{get, post};
use bento_api::{NewReview, NotSentBack, Problem, Review, ReviewNote, ReviewSubmitted, Verdict, rules};
use bento_domain::ports::StoreError;
use bento_domain::{SentBack, Workspace, WorkspaceId};

use super::issues::{date, find, own};
use super::links::{rule_signature, to_api, to_domain};
use super::teams::{deciding, own_workspace};
use super::{Answer, Refusal};
use crate::Stores;

const TRASHED: &str = "This issue is in the trash.";
const LINK_GONE: &str = "This merge request is not linked to the issue.";
const CLOSED: &str = "This merge request is already merged or closed.";
const HEAD_MOVED: &str = "This merge request is at another commit now, or Bento does not know at which: read it again.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => Refusal::new(StatusCode::FORBIDDEN, TRASHED),
        StoreError::Invalid(what) if what == "link" => Refusal::invalid(LINK_GONE),
        StoreError::Invalid(what) if what == "closed" => Refusal::new(StatusCode::CONFLICT, CLOSED),
        StoreError::Invalid(what) if what == "head" => Refusal::new(StatusCode::CONFLICT, HEAD_MOVED),
        e => Refusal::failed(e),
    }
}

fn body(review: bento_domain::Review) -> Result<Review, Refusal> {
    let said = review.said;
    let notes = said.notes.into_iter().map(|note| {
        Ok(ReviewNote { path: note.path, line: note.line, side: to_api(note.side.as_str())?, text: note.text })
    });
    Ok(Review {
        id: review.id.to_string(),
        url: said.url,
        session: review.session.map(|s| s.to_string()),
        head: said.head,
        diff: review.diff.map(|a| a.to_string()),
        author: review.author.map(|author| author.to_string()),
        rule: review.rule.map(rule_signature),
        verdict: to_api(said.verdict.as_str())?,
        text: said.text,
        via: said.via,
        notes: notes.collect::<Result<_, Refusal>>()?,
        created_at: date(review.created_at),
        outdated: review.outdated,
        replaced: review.replaced,
    })
}

pub(super) async fn list(
    stores: &Stores,
    workspace: WorkspaceId,
    issue: bento_domain::IssueId,
) -> Result<Vec<Review>, Refusal> {
    let reviews = stores.reviews.reviews(workspace, issue).await.map_err(|e| Refusal::failed(&e))?;
    reviews.into_iter().map(body).collect()
}

/// List the reviews of an issue
///
/// Those of all its merge requests. For each, the one that counts is neither `outdated` nor `replaced`.
#[utoipa::path(tag = "reviews", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "The last first", body = Vec<Review>),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/reviews")]
pub async fn read_reviews(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<Vec<Review>> {
    let (id, name) = path.into_inner();
    let (issue, ..) = find(&stores, &own_workspace(&req, &stores, id).await?, &name).await?;
    Ok(Json(list(&stores, id, issue.id).await?))
}

/// Review a merge request
///
/// Approves the commit that was read, or asks for changes. Only people review: no API key does, and an OAuth token only
/// with the scope `review`. A review is never
/// changed: a later one of the same commit takes its place. Asking for changes moves the issue to its team's first
/// started state, and launches the agent behind the merge request again, told the text and every note. Approving does
/// not merge.
#[utoipa::path(tag = "reviews", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Kept, with what became of the agent", body = ReviewSubmitted),
    (status = 403, description = "Not a member of this team, the issue is in the trash, or a key without the scope `review`", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
    (status = 409, description = "The merge request is at another commit, merged or closed", body = Problem),
    (status = 422, description = "Not valid, or no such merge request on this issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/reviews")]
pub async fn submit_review(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    sent: Json<NewReview>,
) -> Answer<ReviewSubmitted> {
    let (id, name) = path.into_inner();
    let (workspace, via) = deciding(&req, &stores, id).await?;
    submit(&stores, &workspace, &name, via, sent.into_inner()).await
}

/// What the route above does once it knows who decides; MCP's `submit_review` too.
pub(super) async fn submit(
    stores: &Stores,
    workspace: &Workspace,
    name: &str,
    via: Option<String>,
    sent: NewReview,
) -> Answer<ReviewSubmitted> {
    let issue = own(stores, workspace, name).await?;
    let text = sent.text.trim().to_owned();
    if sent.verdict == Verdict::ChangesRequested && text.is_empty() && sent.notes.is_empty() {
        return Err(Refusal::invalid(rules::REVIEW_EMPTY));
    }
    if sent.notes.len() > rules::REVIEW_NOTES_MAX || !sent.notes.iter().all(rules::valid_review_note) {
        return Err(Refusal::invalid(rules::REVIEW_NOTES_INVALID));
    }
    let notes = sent.notes.into_iter().map(|note| {
        Ok(bento_domain::ReviewNote {
            path: note.path,
            line: note.line,
            side: to_domain(note.side, bento_domain::Side::parse)?,
            text: note.text.trim().to_owned(),
        })
    });
    let review = bento_domain::NewReview {
        issue: issue.id,
        url: sent.url.trim().to_owned(),
        head: sent.head,
        verdict: to_domain(sent.verdict, bento_domain::Verdict::parse)?,
        text,
        notes: notes.collect::<Result<_, Refusal>>()?,
        via,
    };
    // An agent gets it all as its instructions: refused here rather than cut there.
    if review.instructions().len() > rules::INSTRUCTIONS_MAX {
        return Err(Refusal::invalid(rules::REVIEW_TOO_LONG));
    }
    let done = stores.reviews.review(workspace.id, workspace.member, &review).await.map_err(|e| refusal(&e))?;
    let (session, not_sent_back) = match done {
        SentBack::No => (None, None),
        SentBack::To(session) => (Some(session.to_string()), None),
        SentBack::NotGranted => (None, Some(NotSentBack::NotGranted)),
        SentBack::Busy => (None, Some(NotSentBack::Busy)),
        SentBack::Gone => (None, Some(NotSentBack::Gone)),
        SentBack::OverBudget => (None, Some(NotSentBack::OverBudget)),
    };
    Ok(Json(ReviewSubmitted { reviews: list(stores, workspace.id, issue.id).await?, session, not_sent_back }))
}
