//! Sign-in with OpenID Connect: the providers an instance admin sets up, and the way there and back.

use actix_web::cookie::{Cookie, SameSite, time::Duration};
use actix_web::http::header::{CACHE_CONTROL, LOCATION};
use actix_web::web::{Data, Json, Path, Query};
use actix_web::{HttpRequest, HttpResponse, delete, get, post, put};
use bento_api::{IdentityProvider, IdentityProviderDetails, IdentityProviders, Problem, Role, rules};
use bento_domain::ports::StoreError;
use bento_domain::{ExternalIdentity, IdentityProviderId, SignInAttempt, User, UserId, WorkspaceId};
use serde::Deserialize;

use super::members::{domain_role, role};
use super::teams::not_found;
use super::{Answer, Refusal, instance_admin};
use crate::{Stores, auth, workspace};

/// What the browser keeps while it is at the provider: it ties the way back to who started.
const ATTEMPT: &str = "bento_sign_in";
const ATTEMPT_MINUTES: i64 = 10;

fn redirect_uri() -> String {
    format!("{}/auth/callback", workspace::public_url().trim_end_matches('/'))
}

fn failed(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(e),
    }
}

async fn body(stores: &Stores) -> Answer<IdentityProviders> {
    let providers = stores.identities.providers().await.map_err(|e| Refusal::failed(&e))?;
    let providers = providers.into_iter().map(|p| IdentityProvider {
        id: p.id.to_string(),
        name: p.details.name,
        issuer: p.details.issuer,
        client_id: p.details.client_id,
        link_by_email: p.details.link_by_email,
        create_accounts: p.details.create_accounts,
        workspace: p.details.workspace.map(|id| id.to_string()),
        workspace_name: p.workspace_name,
        role: role(p.details.role),
        password_off: p.details.password_off,
    });
    Ok(Json(IdentityProviders { redirect_uri: redirect_uri(), providers: providers.collect() }))
}

/// Checks what was typed, then that a provider answers at the issuer. `old`: what it replaces.
async fn checked(
    stores: &Stores,
    admin: &User,
    typed: IdentityProviderDetails,
    old: Option<&bento_domain::IdentityProviderDetails>,
) -> Result<bento_domain::IdentityProviderDetails, Refusal> {
    let trimmed = |text: &str| text.trim().to_owned();
    let (name, issuer, client_id) = (trimmed(&typed.name), trimmed(&typed.issuer), trimmed(&typed.client_id));
    if !rules::valid_name(&name) {
        return Err(Refusal::invalid(rules::NAME_INVALID));
    }
    if !rules::valid_issuer(&issuer) {
        return Err(Refusal::invalid(rules::ISSUER_INVALID));
    }
    if client_id.is_empty() || client_id.len() > 255 {
        return Err(Refusal::invalid(rules::CLIENT_ID_INVALID));
    }
    let client_secret = match (trimmed(&typed.client_secret), old) {
        // The saved secret is only ever sent to the issuer it was typed for.
        (typed, Some(old)) if typed.is_empty() && old.issuer == issuer => old.client_secret.clone(),
        (typed, _) if typed.is_empty() || typed.len() > 1024 => {
            return Err(Refusal::invalid(rules::CLIENT_SECRET_INVALID));
        }
        (typed, _) => typed,
    };
    if typed.role == Role::Owner {
        return Err(Refusal::invalid("A new account cannot start as an owner."));
    }
    let workspace = match typed.workspace.as_deref() {
        None => None,
        Some(id) => {
            let id = id.parse().map(WorkspaceId).map_err(|_| Refusal::invalid("The workspace was not found."))?;
            let mine = stores.workspaces.of(admin.id).await.map_err(|e| Refusal::failed(&e))?;
            // Another instance admin may have picked one this one is not in: it can stay.
            if old.and_then(|old| old.workspace) != Some(id) && !mine.iter().any(|w| w.id == id && w.is_admin()) {
                return Err(Refusal::invalid("Pick a workspace you are an admin of."));
            }
            Some(id)
        }
    };
    stores.openid.check(&issuer).await.map_err(|e| match e {
        StoreError::Invalid(why) => Refusal::invalid(format!("No provider answers at this issuer. {why}")),
        e => Refusal::failed(&e),
    })?;
    Ok(bento_domain::IdentityProviderDetails {
        name,
        issuer,
        client_id,
        client_secret,
        link_by_email: typed.link_by_email,
        create_accounts: typed.create_accounts,
        workspace,
        role: domain_role(typed.role),
        password_off: typed.password_off,
    })
}

/// List the providers people sign in with
///
/// Instance admins only. The client secrets are never returned.
#[utoipa::path(tag = "instance", responses(
    (status = 200, description = "The providers", body = IdentityProviders),
    (status = 404, description = "Not an instance admin", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/admin/identity-providers")]
pub async fn read_providers(req: HttpRequest, stores: Data<Stores>) -> Answer<IdentityProviders> {
    instance_admin(&req, &stores).await?;
    body(&stores).await
}

/// Add a provider
///
/// Reads its configuration first: nothing is saved when it does not answer.
#[utoipa::path(tag = "instance", responses(
    (status = 200, description = "The providers", body = IdentityProviders),
    (status = 404, description = "Not an instance admin", body = Problem),
    (status = 422, description = "A field is not valid, or the provider does not answer", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/admin/identity-providers")]
pub async fn add_provider(
    req: HttpRequest,
    stores: Data<Stores>,
    typed: Json<IdentityProviderDetails>,
) -> Answer<IdentityProviders> {
    let admin = instance_admin(&req, &stores).await?;
    let details = checked(&stores, &admin, typed.into_inner(), None).await?;
    stores.identities.add_provider(admin.id, &details).await.map_err(|e| failed(&e))?;
    body(&stores).await
}

/// Change a provider
///
/// An empty secret keeps the current one, unless the issuer changes.
#[utoipa::path(tag = "instance", params(("id" = String, Path, description = "Id of the provider")), responses(
    (status = 200, description = "The providers", body = IdentityProviders),
    (status = 404, description = "Not an instance admin, or no such provider", body = Problem),
    (status = 422, description = "A field is not valid, or the provider does not answer", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/admin/identity-providers/{id}")]
pub async fn change_provider(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<IdentityProviderId>,
    typed: Json<IdentityProviderDetails>,
) -> Answer<IdentityProviders> {
    let admin = instance_admin(&req, &stores).await?;
    let old = provider(&stores, *id).await.map_err(|e| failed(&e))?;
    let details = checked(&stores, &admin, typed.into_inner(), Some(&old)).await?;
    stores.identities.change_provider(admin.id, *id, &details).await.map_err(|e| failed(&e))?;
    body(&stores).await
}

/// Remove a provider
///
/// Its accounts stay, and may sign in with a password again if they have one.
#[utoipa::path(tag = "instance", params(("id" = String, Path, description = "Id of the provider")), responses(
    (status = 200, description = "The providers left", body = IdentityProviders),
    (status = 404, description = "Not an instance admin, or no such provider", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/admin/identity-providers/{id}")]
pub async fn remove_provider(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<IdentityProviderId>,
) -> Answer<IdentityProviders> {
    let admin = instance_admin(&req, &stores).await?;
    stores.identities.remove_provider(admin.id, *id).await.map_err(|e| failed(&e))?;
    body(&stores).await
}

async fn provider(
    stores: &Stores,
    id: IdentityProviderId,
) -> Result<bento_domain::IdentityProviderDetails, StoreError> {
    let all = stores.identities.providers().await?;
    all.into_iter().find(|p| p.id == id).map(|p| p.details).ok_or(StoreError::NotFound)
}

fn attempt_cookie(value: String, max_age: Duration) -> Cookie<'static> {
    Cookie::build(ATTEMPT, value)
        .path("/auth")
        .http_only(true)
        .secure(workspace::public_url().starts_with("https://"))
        // Not Strict: it must come along when the provider sends the browser back.
        .same_site(SameSite::Lax)
        .max_age(max_age)
        .finish()
}

fn redirect(to: &str, cookies: impl IntoIterator<Item = Cookie<'static>>) -> HttpResponse {
    let mut answer = HttpResponse::SeeOther();
    answer.insert_header((LOCATION, to)).insert_header((CACHE_CONTROL, "no-store"));
    cookies.into_iter().for_each(|cookie| {
        answer.cookie(cookie);
    });
    answer.finish()
}

/// Back to the login screen, which says why. `problem` is one of `rules::SIGN_IN_PROBLEMS`.
fn refused(problem: &str) -> HttpResponse {
    redirect(&format!("/login?problem={problem}"), [attempt_cookie(String::new(), Duration::ZERO)])
}

/// Sign in with a provider
///
/// For a browser to open: it goes to the provider, then comes back to `/auth/callback`.
#[utoipa::path(tag = "account", params(("id" = String, Path, description = "Id of the provider")), responses(
    (status = 303, description = "To the provider, or to the login screen when it does not answer"),
), security(()))]
#[get("/auth/start/{id}")]
pub async fn start(stores: Data<Stores>, id: Path<IdentityProviderId>) -> HttpResponse {
    let begun = match provider(&stores, *id).await {
        Ok(provider) => stores.openid.begin(&provider, &redirect_uri()).await,
        Err(e) => Err(e),
    };
    match begun {
        Ok(attempt) => {
            // None of these has a dot.
            let value = [id.to_string(), attempt.state, attempt.nonce, attempt.verifier].join(".");
            redirect(&attempt.url, [attempt_cookie(value, Duration::minutes(ATTEMPT_MINUTES))])
        }
        Err(e) => {
            tracing::error!(error = ?e, provider = %id, "cannot start a sign-in");
            refused("failed")
        }
    }
}

/// What a provider adds to the address it sends the browser back to.
#[derive(Deserialize)]
pub struct Return {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    /// Who answers, when the provider says it (RFC 9207).
    iss: Option<String>,
}

/// The provider the attempt went to, and what it must match.
fn attempt(req: &HttpRequest) -> Option<(IdentityProviderId, SignInAttempt)> {
    let cookie = req.cookie(ATTEMPT)?;
    let mut parts = cookie.value().split('.').map(str::to_owned);
    let id = parts.next()?.parse().ok().map(IdentityProviderId)?;
    let (state, nonce, verifier) = (parts.next()?, parts.next()?, parts.next()?);
    Some((id, SignInAttempt { url: String::new(), state, nonce, verifier }))
}

/// `Err` is one of `rules::SIGN_IN_PROBLEMS`.
async fn who_came_back(req: &HttpRequest, stores: &Stores, query: &Return) -> Result<UserId, &'static str> {
    let (id, attempt) = attempt(req).ok_or("expired")?;
    // Hashed, so the time it takes says nothing of the state.
    if query.state.as_deref().map(auth::sha256) != Some(auth::sha256(&attempt.state)) {
        return Err("expired");
    }
    if let Some(error) = &query.error {
        tracing::warn!(provider = %id, %error, "a provider refused a sign-in");
        return Err(if error == "access_denied" { "cancelled" } else { "failed" });
    }
    let failed = |e: StoreError| {
        tracing::error!(error = ?e, provider = %id, "a sign-in with a provider failed");
        "failed"
    };
    let provider = provider(stores, id).await.map_err(failed)?;
    if query.iss.as_ref().is_some_and(|iss| *iss != provider.issuer) {
        tracing::error!(provider = %id, "another provider answered");
        return Err("failed");
    }
    let code = query.code.as_deref().ok_or("failed")?;
    let who = stores.openid.finish(&provider, &redirect_uri(), code, &attempt).await.map_err(failed)?;
    stores.identities.sign_in_with(id, &tidy(who)).await.map_err(|e| match e {
        StoreError::Invalid(_) => "unverified",
        StoreError::Conflict(_) => "taken",
        StoreError::NotFound => "no_account",
        e => failed(e),
    })
}

/// In the form accounts are kept: the email in lower case, and a name for everyone.
fn tidy(who: ExternalIdentity) -> ExternalIdentity {
    let email = who.email.map(|email| email.trim().to_lowercase()).filter(|email| rules::valid_email(email));
    let short = |name: &str| name.trim().chars().filter(|c| !c.is_control()).take(64).collect::<String>();
    let mut name = short(&who.name);
    if name.is_empty() {
        name = short(email.as_deref().and_then(|email| email.split('@').next()).unwrap_or_default());
    }
    ExternalIdentity { subject: who.subject, email, name }
}

/// Come back from a provider
///
/// Opens the session of a password sign-in, as the same HttpOnly cookie.
#[utoipa::path(tag = "account", params(
    ("code" = Option<String>, Query, description = "What the provider gives for who they are"),
    ("state" = Option<String>, Query, description = "What the attempt started with"),
    ("error" = Option<String>, Query, description = "Why the provider refused"),
    ("iss" = Option<String>, Query, description = "The issuer that answers"),
), responses(
    (status = 303, description = "To the app, signed in, or to the login screen that says why not"),
), security(()))]
#[get("/auth/callback")]
pub async fn come_back(req: HttpRequest, stores: Data<Stores>, query: Query<Return>) -> HttpResponse {
    let user = match who_came_back(&req, &stores, &query).await {
        Ok(user) => user,
        Err(problem) => return refused(problem),
    };
    match auth::start_session(&stores, user).await {
        Ok((_, session)) => redirect("/", [session, attempt_cookie(String::new(), Duration::ZERO)]),
        Err(_) => refused("failed"),
    }
}
