//! External links. Whoever sees an issue reads them; whoever may change it writes them (#185).

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path, Query};
use actix_web::{HttpRequest, HttpResponse, delete, get, post, put};
use bento_api::{
    AskMerge, CommitLink, ExternalLink, ExternalRef, Forge, Issue, LinkMerge, LinkUpsert, Problem, RefuseMerge,
    RuleSignature, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{AgentSessionId, AttachmentId, LinkCommits, LinkProvider, Workspace, WorkspaceId, attachment_key};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::issues::{date, find, full, own};
use super::members::admin;
use super::teams::{deciding, not_found, own_workspace};
use super::{Answer, Refusal};
use crate::Stores;
use crate::storage::Storage;

const TRASHED: &str = "This issue is in the trash.";
const ATTACHMENT_INVALID: &str = "The attachment is not one of this issue.";
const SESSION_INVALID: &str = "The session is not one of this issue.";

const NOT_LINKED: &str = "This merge request is not linked to the issue.";
const NOT_OPEN: &str = "This merge request is not open.";
const HEAD_MOVED: &str = "This merge request is at another commit now: review it again.";
const NOT_MERGEABLE: &str = "Bento may not merge in this repository.";
const DIFF_MOVED: &str = "The diff of this merge request is not the one that was approved: review it again.";
const DIFF_NOT_THEIRS: &str = "Only the agent named for the forge attaches the diff of a merge request.";
const NOT_APPROVED: &str = "This commit is not approved.";
const CI_NOT_PASSED: &str = "The CI of this commit has not passed.";

fn merge_refusal(e: StoreError) -> Refusal {
    let conflict = |why| Refusal::new(StatusCode::CONFLICT, why);
    match e {
        StoreError::Invalid(what) if what == "link" => Refusal::invalid(NOT_LINKED),
        StoreError::Invalid(what) if what == "closed" => conflict(NOT_OPEN),
        StoreError::Invalid(what) if what == "head" => conflict(HEAD_MOVED),
        StoreError::Invalid(what) if what == "diff" => conflict(DIFF_MOVED),
        StoreError::Invalid(what) if what == "mergeable" => conflict(NOT_MERGEABLE),
        StoreError::Invalid(what) if what == "review" => conflict(NOT_APPROVED),
        StoreError::Invalid(what) if what == "ci" => conflict(CI_NOT_PASSED),
        e => refusal(e),
    }
}

fn refusal(e: StoreError) -> Refusal {
    match e {
        StoreError::NotFound => Refusal::new(StatusCode::FORBIDDEN, TRASHED),
        StoreError::Invalid(what) if what == "attachment" => Refusal::invalid(ATTACHMENT_INVALID),
        StoreError::Invalid(what) if what == "diff" => Refusal::new(StatusCode::FORBIDDEN, DIFF_NOT_THEIRS),
        StoreError::Invalid(what) if what == "session" => Refusal::invalid(SESSION_INVALID),
        StoreError::Invalid(_) => Refusal::invalid(rules::LINK_INVALID),
        e => Refusal::failed(&e),
    }
}

/// The API and the domain spell the values of a link alike: one goes to the other through its name.
pub(super) fn to_domain<D>(value: impl Serialize, parse: fn(&str) -> Option<D>) -> Result<D, Refusal> {
    serde_json::to_value(value).ok().as_ref().and_then(|v| v.as_str()).and_then(parse).ok_or_else(|| {
        tracing::error!("a link value has no name in the domain");
        Refusal::invalid(rules::LINK_INVALID)
    })
}

pub(super) fn to_api<A: DeserializeOwned>(name: &str) -> Result<A, Refusal> {
    serde_json::from_value(serde_json::Value::String(name.to_owned()))
        .map_err(|_| Refusal::failed(&StoreError::backend(format!("the API has no link value {name}"))))
}

pub(super) fn rule_signature(rule: bento_domain::RuleSignature) -> RuleSignature {
    RuleSignature { name: rule.name, author: rule.author.to_string() }
}

fn merge(merge: bento_domain::LinkMerge) -> Result<LinkMerge, Refusal> {
    Ok(LinkMerge {
        head: merge.head,
        by: merge.by.map(|by| by.to_string()),
        rule: merge.rule.map(rule_signature),
        diff_sha256: merge.diff,
        at: date(merge.at),
        message: merge.message,
        state: to_api(merge.state.as_str())?,
        refusal: merge.refusal,
        via: merge.via,
    })
}

pub(super) fn body(link: bento_domain::ExternalLink) -> Result<ExternalLink, Refusal> {
    Ok(ExternalLink {
        issue: link.issue.to_string(),
        session: link.session.map(|s| s.to_string()),
        kind: to_api(link.kind.as_str())?,
        provider: to_api(link.provider.as_str())?,
        url: link.url,
        title: link.title,
        state: link.state.map(|s| to_api(s.as_str())).transpose()?,
        head: link.head,
        ci_status: to_api(link.ci_status.as_str())?,
        ci_url: link.ci_url,
        attachment: link.attachment.map(|a| a.to_string()),
        attachment_at: link.attachment_at.map(date),
        mergeable: link.mergeable.unwrap_or_default(),
        merge: link.merge.map(merge).transpose()?,
        updated_at: date(link.updated_at),
    })
}

fn url(value: &str) -> Result<String, Refusal> {
    let url = value.trim();
    if rules::valid_link_url(url) { Ok(url.to_owned()) } else { Err(Refusal::invalid(rules::LINK_INVALID)) }
}

fn uuid(value: Option<&str>, invalid: &str) -> Result<Option<Uuid>, Refusal> {
    value.map(|v| v.parse().map_err(|_| Refusal::invalid(invalid))).transpose()
}

/// List the links of an issue
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "The oldest first", body = Vec<ExternalLink>),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/external_links")]
pub async fn read_external_links(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<Vec<ExternalLink>> {
    let (id, name) = path.into_inner();
    let (issue, ..) = find(&stores, &own_workspace(&req, &stores, id).await?, &name).await?;
    let list = stores.links.list(id, issue.id).await.map_err(|e| Refusal::failed(&e))?;
    Ok(Json(list.into_iter().map(body).collect::<Result<_, _>>()?))
}

/// Add a link to an issue, or change the one at its URL
///
/// What is not sent is cleared, but the attachment and the session: without one, the link keeps its own. With `closes`, a
/// merge request that changes state moves the issue as `GET …/teams/{team}/pull_requests` says.
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), request_body = LinkUpsert, responses(
    (status = 200, description = "What it is now", body = ExternalLink),
    (status = 403, description = "Not a member of this team, the issue is in the trash, or a diff that is not from the agent named for the forge", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
    (status = 422, description = "Not valid, or an attachment or a session of another issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/issues/{issue}/external_links")]
pub async fn upsert_external_link(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    path: Path<(WorkspaceId, String)>,
    sent: Json<LinkUpsert>,
) -> Answer<ExternalLink> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    upsert(&stores, &files, &workspace, &name, sent.into_inner()).await
}

/// Adds a link to an issue they may change, or changes the one at its URL: the route and the `link_issue` tool.
pub(super) async fn upsert(
    stores: &Stores,
    files: &Storage,
    workspace: &Workspace,
    name: &str,
    sent: LinkUpsert,
) -> Answer<ExternalLink> {
    let id = workspace.id;
    let issue = own(stores, workspace, name).await?;
    if issue.trashed_at.is_some() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, TRASHED));
    }
    let url = url(&sent.url)?;
    let title = sent.title.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
    let kind = to_domain(sent.kind, bento_domain::LinkKind::parse)?;
    let page = kind == bento_domain::LinkKind::Page;
    if title.as_ref().is_some_and(|t| t.chars().count() > rules::LINK_TITLE_MAX) || (page && sent.state.is_some()) {
        return Err(Refusal::invalid(rules::LINK_INVALID));
    }
    let commits_valid = sent.commits.len() <= rules::LINK_COMMITS_MAX;
    if !commits_valid || !sent.head.iter().chain(&sent.commits).all(|sha| rules::valid_commit(sha)) {
        return Err(Refusal::invalid(rules::COMMIT_INVALID));
    }
    let commits = LinkCommits { shas: sent.commits, partial: sent.commits_partial };
    let commits = Some(&commits).filter(|commits| !commits.shas.is_empty());
    let ci_url = sent.ci_url.as_deref().map(self::url).transpose()?;
    let session = uuid(sent.session.as_deref(), SESSION_INVALID)?.map(AgentSessionId);
    let link = bento_domain::ExternalLink {
        issue: issue.id,
        session,
        kind,
        provider: match sent.provider {
            Some(provider) => to_domain(provider, LinkProvider::parse)?,
            None => LinkProvider::guess(&url, &stores.links.forges(id).await.map_err(|e| Refusal::failed(&e))?),
        },
        url,
        title,
        state: sent.state.map(|s| to_domain(s, bento_domain::LinkState::parse)).transpose()?,
        head: sent.head,
        ci_status: to_domain(sent.ci_status, bento_domain::CiStatus::parse)?,
        ci_url,
        attachment: uuid(sent.attachment.as_deref(), ATTACHMENT_INVALID)?.map(AttachmentId),
        attachment_at: None,
        mergeable: sent.mergeable,
        undone: sent.undone,
        merge: None,
        updated_at: chrono::Utc::now(),
    };
    let told = (commits, sent.closes);
    let (saved, gone) = stores.links.upsert(id, workspace.member, &link, told).await.map_err(refusal)?;
    for attachment in gone {
        files.delete(&attachment_key(id, attachment)).await;
    }
    let saved = super::merge_rules::judged((stores, files), workspace, &issue.identifier(), saved, session).await?;
    Ok(Json(body(saved)?))
}

#[derive(Deserialize)]
pub struct Commit {
    #[serde(default)]
    commit: String,
}

/// Find the links that brought a commit
///
/// The merge requests, of the issues they see, that this commit was merged with.
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("commit" = String, Query, description = "Its whole id"),
), responses(
    (status = 200, description = "The oldest first; empty when none is known", body = Vec<CommitLink>),
    (status = 404, description = "No such workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/external_links")]
pub async fn find_commit_links(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    query: Query<Commit>,
) -> Answer<Vec<CommitLink>> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    let list = stores.links.links_of_commit(workspace.id, query.commit.trim()).await;
    let mut found = Vec::new();
    for (link, partial) in list.map_err(|e| Refusal::failed(&e))? {
        match find(&stores, &workspace, &link.issue.to_string()).await {
            Ok(_) => found.push(CommitLink { link: body(link)?, partial }),
            // One they do not see is as one that is not there.
            Err(refusal) if refusal.status == StatusCode::NOT_FOUND => {}
            Err(refusal) => return Err(refusal),
        }
    }
    Ok(Json(found))
}

#[derive(Deserialize)]
pub struct At {
    // Read after who asks is known: one without it is not told it is missing.
    #[serde(default)]
    url: String,
}

/// Delete a link of an issue, with its attachment
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
    ("url" = String, Query, description = "Its URL"),
), responses(
    (status = 204, description = "Deleted"),
    (status = 403, description = "Not a member of this team, or the issue is in the trash", body = Problem),
    (status = 404, description = "No such issue, or no link at this URL", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/issues/{issue}/external_links")]
pub async fn delete_external_link(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    path: Path<(WorkspaceId, String)>,
    query: Query<At>,
) -> Result<HttpResponse, Refusal> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let issue = own(&stores, &workspace, &name).await?;
    if issue.trashed_at.is_some() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, TRASHED));
    }
    let gone = stores.links.delete(id, workspace.member, issue.id, query.url.trim()).await.map_err(|e| match e {
        StoreError::NotFound => not_found(),
        e => refusal(e),
    })?;
    for attachment in gone {
        files.delete(&attachment_key(id, attachment)).await;
    }
    Ok(HttpResponse::NoContent().finish())
}

/// Merge a merge request
///
/// Asks the integration that writes the link to merge the commit that was approved. Only people ask: no API key
/// does, and an OAuth token only with the scope `review`.
/// What becomes of it is in the `merge` of the link, and the forge keeps the last word.
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Asked", body = ExternalLink),
    (status = 403, description = "Not a member of this team, the issue is in the trash, or a key without the scope `review`", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
    (status = 409, description = "Not open, at another commit or with another diff than the one approved, not approved, its CI has not passed, or Bento may not merge there", body = Problem),
    (status = 422, description = "No such merge request on this issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/external_links/merge")]
pub async fn ask_merge(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    sent: Json<AskMerge>,
) -> Answer<ExternalLink> {
    let (id, name) = path.into_inner();
    let (workspace, via) = deciding(&req, &stores, id).await?;
    merge_as(&stores, &workspace, &name, via, &sent).await
}

/// What the route above does once it knows who asks; MCP's `merge` too.
pub(super) async fn merge_as(
    stores: &Stores,
    workspace: &Workspace,
    name: &str,
    via: Option<String>,
    sent: &AskMerge,
) -> Answer<ExternalLink> {
    let issue = own(stores, workspace, name).await?;
    let members = stores.members.members(workspace.id).await.map_err(|e| Refusal::failed(&e))?;
    let person = members.into_iter().find(|m| m.id == workspace.member).ok_or_else(not_found)?;
    let through = via.as_ref().map(|via| format!(", through {via}")).unwrap_or_default();
    let base = crate::workspace::public_url();
    let message = format!(
        "Merged from Bento, asked by {}{through}.\n\n{}/{}/issue/{}",
        person.name,
        base.trim_end_matches('/'),
        workspace.url_key,
        issue.identifier()
    );
    let at = (issue.id, sent.url.trim(), sent.head.as_str());
    let link = stores
        .links
        .ask_merge(workspace.id, workspace.member, at, (&message, via.as_deref()))
        .await
        .map_err(merge_refusal)?;
    Ok(Json(body(link)?))
}

/// Say that a merge was not done
///
/// For the integration that was to do it: the forge refused. Who asked is told. Without effect when it was called off or
/// asked again since.
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 204, description = "Kept"),
    (status = 403, description = "Not a member of this team, or the issue is in the trash", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
    (status = 422, description = "No reason, or one that is too long", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issues/{issue}/external_links/merge/refusal")]
pub async fn refuse_merge(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    sent: Json<RefuseMerge>,
) -> Result<HttpResponse, Refusal> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let issue = own(&stores, &workspace, &name).await?;
    let why = sent.reason.trim();
    if why.is_empty() || why.chars().count() > rules::MERGE_REFUSAL_MAX {
        return Err(Refusal::invalid(rules::MERGE_REFUSAL_INVALID));
    }
    let at = (issue.id, sent.url.trim(), sent.head.as_str());
    stores.links.refuse_merge(id, workspace.member, at, why).await.map_err(refusal)?;
    Ok(HttpResponse::NoContent().finish())
}

fn external_ref(sent: ExternalRef) -> Result<bento_domain::ExternalRef, Refusal> {
    let repository = sent.repository.trim();
    let number = i64::try_from(sent.number).ok().filter(|n| *n > 0);
    match number {
        Some(number) if rules::valid_repository(repository) => Ok(bento_domain::ExternalRef {
            provider: to_domain(sent.provider, LinkProvider::parse)?,
            repository: repository.to_owned(),
            number,
        }),
        _ => Err(Refusal::invalid(rules::REPOSITORY_INVALID)),
    }
}

fn ref_body(r: bento_domain::ExternalRef) -> Result<ExternalRef, Refusal> {
    Ok(ExternalRef {
        provider: to_api(r.provider.as_str())?,
        repository: r.repository,
        number: u64::try_from(r.number).unwrap_or_default(),
    })
}

/// Read where an issue is on a forge
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Where it is", body = ExternalRef),
    (status = 404, description = "No such issue, or it has none", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/external_ref")]
pub async fn read_external_ref(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<ExternalRef> {
    let (id, name) = path.into_inner();
    let (issue, ..) = find(&stores, &own_workspace(&req, &stores, id).await?, &name).await?;
    let found = stores.links.external_ref(id, issue.id).await.map_err(|e| Refusal::failed(&e))?;
    let found = found.ok_or_else(|| Refusal::new(StatusCode::NOT_FOUND, "This issue has no external reference."))?;
    Ok(Json(ref_body(found)?))
}

/// Say where an issue is on a forge
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), request_body = ExternalRef, responses(
    (status = 200, description = "Saved", body = ExternalRef),
    (status = 403, description = "Not a member of this team, or the issue is in the trash", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
    (status = 409, description = "Another issue of the workspace has it", body = Problem),
    (status = 422, description = "Not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/issues/{issue}/external_ref")]
pub async fn set_external_ref(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
    sent: Json<ExternalRef>,
) -> Answer<ExternalRef> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let issue = own(&stores, &workspace, &name).await?;
    let at = external_ref(sent.into_inner())?;
    stores.links.set_external_ref(id, workspace.member, issue.id, Some(&at)).await.map_err(|e| match e {
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, "Another issue is there already."),
        e => refusal(e),
    })?;
    Ok(Json(ref_body(at)?))
}

/// Forget where an issue is on a forge
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 204, description = "It has none now"),
    (status = 403, description = "Not a member of this team, or the issue is in the trash", body = Problem),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/issues/{issue}/external_ref")]
pub async fn delete_external_ref(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Result<HttpResponse, Refusal> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let issue = own(&stores, &workspace, &name).await?;
    stores.links.set_external_ref(id, workspace.member, issue.id, None).await.map_err(refusal)?;
    Ok(HttpResponse::NoContent().finish())
}

#[derive(Deserialize)]
pub struct Lookup {
    provider: bento_api::LinkProvider,
    repository: String,
    number: u64,
}

/// Find the issue at a place on a forge
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("provider" = bento_api::LinkProvider, Query, description = "The forge"),
    ("repository" = String, Query, description = "Such as `owner/name`"),
    ("number" = u64, Query, description = "The number of the issue there"),
), responses(
    (status = 200, description = "The issue, in the trash or not", body = Issue),
    (status = 404, description = "None, or in a team they do not see", body = Problem),
    (status = 422, description = "Not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/external_refs")]
pub async fn find_external_ref(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    query: Query<Lookup>,
) -> Answer<Issue> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    let Lookup { provider, repository, number } = query.into_inner();
    let at = external_ref(ExternalRef { provider, repository, number })?;
    let issue = stores.links.find_external_ref(workspace.id, &at).await.map_err(|e| match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(&e),
    })?;
    let (issue, description, _) = find(&stores, &workspace, &issue.to_string()).await?;
    Ok(Json(full(issue, description)))
}

fn forges_body(list: Vec<bento_domain::Forge>) -> Result<Vec<Forge>, Refusal> {
    list.into_iter().map(|f| Ok(Forge { host: f.host, provider: to_api(f.provider.as_str())? })).collect()
}

/// List the forges of the workspace on domains of their own
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
), responses(
    (status = 200, description = "By host", body = Vec<Forge>),
    (status = 404, description = "No such workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/forges")]
pub async fn read_forges(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Forge>> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    let list = stores.links.forges(workspace.id).await.map_err(|e| Refusal::failed(&e))?;
    Ok(Json(forges_body(list)?))
}

/// Name the forges of the workspace on domains of their own
///
/// Links to them get their provider when none is given, as those of the sessions do. Replaces the whole list.
#[utoipa::path(tag = "external-links", params(
    ("id" = String, Path, description = "Id of the workspace"),
), request_body = Vec<Forge>, responses(
    (status = 200, description = "By host", body = Vec<Forge>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 422, description = "Not valid", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/workspaces/{id}/forges")]
pub async fn set_forges(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    sent: Json<Vec<Forge>>,
) -> Answer<Vec<Forge>> {
    let workspace = admin(&req, &stores, *id).await?;
    let mut list = Vec::new();
    for forge in sent.into_inner() {
        let host = forge.host.trim().to_ascii_lowercase();
        let provider = to_domain(forge.provider, LinkProvider::parse)?;
        let taken = list.iter().any(|f: &bento_domain::Forge| f.host == host);
        if !rules::valid_host(&host) || provider == LinkProvider::Other || taken {
            return Err(Refusal::invalid(rules::FORGES_INVALID));
        }
        list.push(bento_domain::Forge { host, provider });
    }
    if list.len() > rules::FORGES_MAX {
        return Err(Refusal::invalid(rules::FORGES_INVALID));
    }
    list.sort_by(|a, b| a.host.cmp(&b.host));
    stores.links.set_forges(workspace.id, workspace.member, &list).await.map_err(|e| Refusal::failed(&e))?;
    Ok(Json(forges_body(list)?))
}

#[cfg(test)]
mod tests {
    use bento_domain::{CiStatus, LinkKind, LinkProvider, LinkState};

    use super::{to_api, to_domain};

    #[test]
    fn the_api_and_the_domain_have_the_same_values() {
        fn both<A: serde::Serialize + serde::de::DeserializeOwned, D: Copy + PartialEq + std::fmt::Debug>(
            all: &[D],
            name: fn(D) -> &'static str,
            parse: fn(&str) -> Option<D>,
        ) {
            for value in all {
                let api: A = to_api(name(*value)).unwrap();
                assert_eq!(to_domain(api, parse).ok(), Some(*value));
            }
        }
        both::<bento_api::LinkKind, _>(LinkKind::ALL, LinkKind::as_str, LinkKind::parse);
        both::<bento_api::LinkProvider, _>(LinkProvider::ALL, LinkProvider::as_str, LinkProvider::parse);
        both::<bento_api::LinkState, _>(LinkState::ALL, LinkState::as_str, LinkState::parse);
        both::<bento_api::CiStatus, _>(CiStatus::ALL, CiStatus::as_str, CiStatus::parse);
    }
}
