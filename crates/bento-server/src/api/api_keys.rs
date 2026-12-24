//! The keys programs call the API with (ADR-0009). Only a person makes, lists and revokes them: theirs, and everyone's
//! for an admin of the workspace.

use actix_web::HttpRequest;
use actix_web::web::{Data, Json, Path};
use actix_web::{delete, get, post};
use bento_api::{ApiKey, ApiKeyCreated, KeyScope, NewApiKey, Problem, rules};
use bento_domain::ports::StoreError;
use bento_domain::{ApiKeyId, Workspace, WorkspaceId};
use chrono::{TimeDelta, Utc};

use super::issues::date;
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal, signed_in};
use crate::{Stores, auth};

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
        scope: if key.writes { KeyScope::Write } else { KeyScope::Read },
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
/// API keys, the workspace itself or your account.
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
    let token = format!("{}{}", auth::KEY_PREFIX, auth::random_token());
    let writes = sent.scope == KeyScope::Write;
    let new = bento_domain::NewApiKey { name, writes, token_hash: auth::sha256(&token), expires_at };
    let made = stores.keys.add_key(*id, workspace.member, &new).await.map_err(|e| refusal(&e))?;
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
