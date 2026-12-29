//! The keys programs call the API with (ADR-0009). Only a person makes, lists and revokes them: theirs, and everyone's
//! for an admin of the workspace.

use actix_web::HttpRequest;
use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{delete, get, post};
use bento_api::{ApiKey, ApiKeyCreated, ErrorTarget, KeyScope, NewApiKey, NewError, Problem, ReportedError, rules};
use bento_domain::ports::StoreError;
use bento_domain::{ApiKeyId, TeamId, Workspace, WorkspaceId};
use chrono::{TimeDelta, Utc};

use super::issues::{self, date, members_only};
use super::teams::{self, not_found, own_workspace};
use super::{Answer, Refusal, signed_in, too_many};
use crate::limits::{self, Limiter};
use crate::{Stores, auth};

const ERRORS_INVALID: &str = "A key that reports errors names a team and a project, and no other key does.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(e),
    }
}

pub(super) async fn manager(req: &HttpRequest, stores: &Stores, id: WorkspaceId) -> Result<Workspace, Refusal> {
    signed_in(req, stores).await?;
    own_workspace(req, stores, id).await
}

fn body(key: bento_domain::ApiKey) -> ApiKey {
    ApiKey {
        id: key.id.to_string(),
        name: key.name,
        scope: match (key.errors, key.writes) {
            (Some(_), _) => KeyScope::Errors,
            (None, true) => KeyScope::Write,
            (None, false) => KeyScope::Read,
        },
        errors: key.errors.map(|to| ErrorTarget { team: to.team.to_string(), project: to.project.to_string() }),
        member: key.member.to_string(),
        owner: key.owner,
        created_at: date(key.created_at),
        expires_at: key.expires_at.map(date),
        expired: key.expires_at.is_some_and(|at| at <= Utc::now()),
        last_used_at: key.last_used_at.map(date),
    }
}

/// Theirs, or everyone's for an admin.
async fn seen(stores: &Stores, workspace: &Workspace) -> Result<Vec<bento_domain::ApiKey>, Refusal> {
    let of = (!workspace.is_admin()).then_some(workspace.member);
    stores.keys.keys(workspace.id, of).await.map_err(|e| refusal(&e))
}

/// A team they are in and a project they see.
async fn target(
    stores: &Stores,
    workspace: &Workspace,
    to: &ErrorTarget,
) -> Result<bento_domain::ErrorTarget, Refusal> {
    let team: TeamId = to.team.parse().map(TeamId).map_err(|_| not_found())?;
    members_only(&teams::seen(stores, workspace, team).await?)?;
    let project = issues::project(stores, workspace, Some(&to.project)).await?;
    Ok(bento_domain::ErrorTarget { team, project: project.ok_or_else(not_found)? })
}

/// List the API keys
///
/// Yours; an admin of the workspace sees everyone's.
#[utoipa::path(tag = "api-keys", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Those not revoked, the last first", body = Vec<ApiKey>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/api-keys")]
pub async fn read_api_keys(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<ApiKey>> {
    let workspace = manager(&req, &stores, *id).await?;
    Ok(Json(seen(&stores, &workspace).await?.into_iter().map(body).collect()))
}

/// Create an API key
///
/// It acts as you, in this workspace only, and stops working if you leave it. It cannot manage members, invitations,
/// API keys, the workspace itself or your account. With the `errors` scope, it only reports errors, in one project.
#[utoipa::path(tag = "api-keys", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Created, with its token", body = ApiKeyCreated),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/api-keys")]
pub async fn create_api_key(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    sent: Json<NewApiKey>,
) -> Answer<ApiKeyCreated> {
    let workspace = manager(&req, &stores, *id).await?;
    let name = sent.name.trim().to_owned();
    if !rules::valid_name(&name) {
        return Err(Refusal::invalid(rules::NAME_INVALID));
    }
    let expires_at = match sent.days {
        None => None,
        Some(days @ 1..=rules::KEY_DAYS_MAX) => Some(
            Utc::now()
                .checked_add_signed(TimeDelta::days(days.into()))
                .ok_or_else(|| Refusal::failed(&StoreError::backend("date")))?,
        ),
        Some(_) => return Err(Refusal::invalid(rules::KEY_DAYS_INVALID)),
    };
    let errors = match (&sent.errors, sent.scope) {
        (Some(to), KeyScope::Errors) => Some(target(&stores, &workspace, to).await?),
        (None, KeyScope::Read | KeyScope::Write) => None,
        _ => return Err(Refusal::invalid(ERRORS_INVALID)),
    };
    let prefix = if errors.is_some() { auth::ERRORS_PREFIX } else { auth::KEY_PREFIX };
    let token = format!("{prefix}{}", auth::random_token());
    let writes = sent.scope == KeyScope::Write;
    let new = bento_domain::NewApiKey { name, writes, token_hash: auth::sha256(&token), expires_at };
    let made = match errors {
        Some(to) => stores.keys.add_error_key(*id, workspace.member, &new, to).await,
        None => stores.keys.add_key(*id, workspace.member, &new).await,
    }
    .map_err(|e| refusal(&e))?;
    let key = seen(&stores, &workspace).await?.into_iter().find(|key| key.id == made).ok_or_else(not_found)?;
    Ok(Json(ApiKeyCreated { key: body(key), token }))
}

/// Revoke an API key
///
/// It stops working at once. Yours, or anyone's for an admin of the workspace.
#[utoipa::path(tag = "api-keys", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("key" = String, Path, description = "Id of the key"),
), responses(
    (status = 200, description = "Revoked: the keys left", body = Vec<ApiKey>),
    (status = 404, description = "No such key", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/api-keys/{key}")]
pub async fn revoke_api_key(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ApiKeyId)>,
) -> Answer<Vec<ApiKey>> {
    let (id, key) = path.into_inner();
    let workspace = manager(&req, &stores, id).await?;
    if !seen(&stores, &workspace).await?.iter().any(|k| k.id == key) {
        return Err(not_found());
    }
    stores.keys.revoke_key(id, workspace.member, key).await.map_err(|e| refusal(&e))?;
    Ok(Json(seen(&stores, &workspace).await?.into_iter().map(body).collect()))
}

/// Report an error
///
/// For a program to say that something is broken, with a key of the `errors` scope, which does nothing else. It makes
/// an issue in the project of the key, with the label `external-error` and the name of the key before its title. While
/// that issue is open, the same title makes no other.
#[utoipa::path(tag = "issues", responses(
    (status = 200, description = "Its issue, new or open already", body = ReportedError),
    (status = 401, description = "Not a key that reports errors, or it no longer works", body = Problem),
    (status = 422, description = "The title is empty, or the project of the key is deleted", body = Problem),
    (status = 429, description = "Too many new issues in an hour: the message says how long to wait", body = Problem),
), security(("api_key" = [])))]
#[post("/api/v1/errors")]
pub async fn report_error(
    req: HttpRequest,
    stores: Data<Stores>,
    limiter: Data<Limiter>,
    sent: Json<NewError>,
) -> Answer<ReportedError> {
    let key = match auth::key_token(&req) {
        Some(token) => stores.keys.error_key(&auth::sha256(token)).await.map_err(|e| refusal(&e))?,
        None => None,
    };
    let key =
        key.ok_or_else(|| Refusal::new(StatusCode::UNAUTHORIZED, "Send a key that reports errors, still working."))?;
    let tries = format!("errors:{key}");
    limiter.hit(&tries, limits::ERRORS).map_err(too_many)?;
    // A stack may hold anything: better an issue without its NULs than none.
    let text = sent.description.replace('\0', "");
    let said = stores.keys.report_error(key, &sent.title, &text).await;
    if !said.as_ref().is_ok_and(|said| said.created) {
        limiter.forgive(&tries);
    }
    let said = said.map_err(|e| match e {
        StoreError::Invalid(what) if what == "title" => Refusal::invalid(rules::TITLE_INVALID),
        e => issues::refusal(&e),
    })?;
    Ok(Json(ReportedError { issue: said.identifier, created: said.created }))
}
