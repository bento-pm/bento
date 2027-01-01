//! Where a person is signed in (ADR-0059). Each sees and closes their own, whatever their role. Not the sessions of
//! agents.

use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, delete, get};
use bento_api::{OpenSession, Problem};
use bento_domain::ports::StoreError;
use bento_domain::{SessionId, UserId};

use super::issues::date;
use super::teams::not_found;
use super::{Answer, Refusal, signed_in};
use crate::{Stores, auth};

/// Who asks, and the hash of the session they ask with.
async fn asker(req: &HttpRequest, stores: &Stores) -> Result<(UserId, String), Refusal> {
    let user = signed_in(req, stores).await?;
    Ok((user.id, auth::session_hash(req).ok_or_else(not_found)?))
}

async fn list(stores: &Stores, user: UserId, current: &str) -> Answer<Vec<OpenSession>> {
    let open = stores.accounts.open_sessions(user, current).await.map_err(|e| Refusal::failed(&e))?;
    let body = |session: bento_domain::OpenSession| OpenSession {
        id: session.id.to_string(),
        app: session.device.app,
        system: session.device.system,
        opened_at: session.opened_at.map(date),
        last_used_at: session.last_used_at.map(date),
        current: session.current,
    };
    Ok(Json(open.into_iter().map(body).collect()))
}

/// List your open sessions
///
/// Where you are signed in: the one that asks first, then the last used.
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "Your open sessions", body = Vec<OpenSession>),
    (status = 401, description = "Not signed in", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/me/sessions")]
pub async fn read_open_sessions(req: HttpRequest, stores: Data<Stores>) -> Answer<Vec<OpenSession>> {
    let (user, current) = asker(&req, &stores).await?;
    list(&stores, user, &current).await
}

/// Sign out of your other sessions
///
/// Only the one that asks stays open. The others stop working at once, and their live connections are closed.
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "Signed out: the session left", body = Vec<OpenSession>),
    (status = 401, description = "Not signed in", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/me/sessions")]
pub async fn close_other_sessions(req: HttpRequest, stores: Data<Stores>) -> Answer<Vec<OpenSession>> {
    let (user, current) = asker(&req, &stores).await?;
    stores.accounts.close_other_sessions(user, &current).await.map_err(|e| Refusal::failed(&e))?;
    list(&stores, user, &current).await
}

/// Sign out of one of your sessions
///
/// It stops working at once, and its live connections are closed.
#[utoipa::path(tag = "account", params(("id" = String, Path, description = "Id of the session")), responses(
    (status = 200, description = "Signed out: the sessions left", body = Vec<OpenSession>),
    (status = 401, description = "Not signed in", body = Problem),
    (status = 404, description = "No such session of yours", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/me/sessions/{id}")]
pub async fn close_open_session(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<SessionId>,
) -> Answer<Vec<OpenSession>> {
    let (user, current) = asker(&req, &stores).await?;
    stores.accounts.close_open_session(user, *id).await.map_err(|e| match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(&e),
    })?;
    list(&stores, user, &current).await
}
