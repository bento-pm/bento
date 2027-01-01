use actix_web::cookie_0_18::{Cookie, SameSite, time::Duration};
use actix_web::http::header::AUTHORIZATION;
use actix_web::{HttpRequest, HttpResponse, get, web};
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use argon2::Argon2;
use bento_domain::ports::StoreError;
use bento_domain::{KeyBearer, RegisteredRunner, User, UserId};
use chrono::{TimeDelta, Utc};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::webhooks::Seal;
use crate::{Stores, device, two_factor};
use crate::storage::{Storage, image_response};

const COOKIE: &str = "bento_session";
const SESSION_DAYS: i64 = 30;

/// 244 bits of OS randomness, hex. Two v4 UUIDs avoid pulling `rand` in.
pub fn random_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

pub fn sha256(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

pub fn hash_password(pw: &str) -> Result<String, argon2::password_hash::Error> {
    Ok(Argon2::default().hash_password(pw.as_bytes())?.to_string())
}

fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

/// No sign-up yet: the first boot on an empty `users` table creates the admin.
pub async fn ensure_admin(stores: &Stores) -> Result<(), Box<dyn std::error::Error>> {
    if stores.accounts.has_users().await? {
        return Ok(());
    }
    let email = std::env::var("ADMIN_EMAIL").unwrap_or_else(|_| "admin@bento.local".into());
    let chosen = std::env::var("ADMIN_PASSWORD").ok().filter(|p| !p.is_empty());
    let password = chosen.clone().unwrap_or_else(|| random_token().chars().take(20).collect());
    stores.accounts.create_first_admin(&email.to_lowercase(), &hash_password(&password)?).await?;
    if chosen.is_none() {
        tracing::warn!("admin created: {email} / {password} (shown once, change it)");
    }
    tracing::info!("admin account {email} created");
    Ok(())
}

/// How the token of an API key starts, for secret scanners to find a leaked one.
pub const KEY_PREFIX: &str = "bento_";
/// OAuth tokens (ADR-0013). A key goes on in hexadecimal, which has no `t`.
pub const ACCESS_PREFIX: &str = "bento_at_";
pub const REFRESH_PREFIX: &str = "bento_rt_";
/// The key of a registered runner (ADR-0034).
pub const RUNNER_PREFIX: &str = "bento_run_";

/// A key that only reports errors. No hexadecimal has an `r` either.
pub const ERRORS_PREFIX: &str = "bento_err_";

/// Who a request comes from.
pub enum Caller {
    Person(User),
    /// A program, acting as someone in the workspaces it was given: with an API key or an OAuth access token.
    Key(KeyBearer),
    /// An application that may only run the sessions its member started (#285): no scope to read the workspace. It is
    /// refused by every route but those of these sessions.
    Sessions(KeyBearer),
    /// A machine an admin registered. It acts as no one: only the routes of its sessions take it.
    Runner(RegisteredRunner),
}

/// The token of an API key. Another `Authorization` is none of ours: a proxy in front may have its own.
pub fn key_token(req: &HttpRequest) -> Option<&str> {
    let (scheme, token) = req.headers().get(AUTHORIZATION)?.to_str().ok()?.split_once(' ')?;
    Some(token.trim()).filter(|token| scheme.eq_ignore_ascii_case("bearer") && token.starts_with(KEY_PREFIX))
}

/// What the session of a request is kept under. Never to be shown or logged.
pub fn session_hash(req: &HttpRequest) -> Option<String> {
    Some(sha256(req.cookie_0_18(COOKIE)?.value()))
}

/// A request with a key is its key's, whatever its cookies.
pub async fn caller(req: &HttpRequest, stores: &Stores) -> Option<Caller> {
    let found = match key_token(req) {
        Some(token) if token.starts_with(ACCESS_PREFIX) => stores.oauth.token_bearer(&sha256(token)).await.map(|bearer| {
            bearer.map(|key| if key.scopes.read { Caller::Key(key) } else { Caller::Sessions(key) })
        }),
        Some(token) if token.starts_with(RUNNER_PREFIX) => stores.runners.runner_bearer(&sha256(token)).await.map(|runner| runner.map(Caller::Runner)),
        // Only `api_keys::report_error` takes it: everywhere else it is no one's.
        Some(token) if token.starts_with(ERRORS_PREFIX) => return None,
        Some(token) => stores.keys.key_bearer(&sha256(token)).await.map(|bearer| bearer.map(Caller::Key)),
        None => stores.accounts.session_user(&session_hash(req)?).await.map(|user| user.map(Caller::Person)),
    };
    found.inspect_err(|e| tracing::error!(error = ?e, "cannot read who is asking")).ok()?
}

/// The person signed in; never an API key.
pub async fn current_user(req: &HttpRequest, stores: &Stores) -> Option<User> {
    match caller(req, stores).await? {
        Caller::Person(user) => Some(user),
        Caller::Key(_) | Caller::Sessions(_) | Caller::Runner(_) => None,
    }
}

fn session_cookie(value: String, max_age: Duration) -> Cookie<'static> {
    let secure = crate::config::PUBLIC_URL.get().is_some_and(|u| u.starts_with("https://"));
    Cookie::build((COOKIE, value))
        .path("/")
        .http_only(true)
        .secure(secure)
        .same_site(SameSite::Lax)
        .max_age(max_age)
        .build()
}

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("Incorrect email or password.")]
    Refused,
    /// The password is right, and the account has a second factor.
    #[error("Enter the code from your authenticator app, or a recovery code.")]
    CodeNeeded,
    #[error("Incorrect code. Enter the one your app shows now, or a recovery code.")]
    WrongCode,
    #[error("Something went wrong, try again.")]
    Failed,
}

// Same cost for unknown emails as for wrong passwords: no account enumeration by timing.
static DUMMY_HASH: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| hash_password("bento-dummy").unwrap_or_default());

/// Whose email and password these are, with the code of their second factor if they have one.
pub async fn check_both(
    stores: &Stores,
    seal: Option<&Seal>,
    email: &str,
    password: &str,
    code: Option<&str>,
) -> Result<UserId, SignInError> {
    let user = check_password(stores, email, password).await?;
    check_code(stores, seal, user, code).await?;
    Ok(user)
}

/// Takes a code of the app or a recovery code, each once. Right without any for an account with no second factor.
pub async fn check_code(
    stores: &Stores,
    seal: Option<&Seal>,
    user: UserId,
    code: Option<&str>,
) -> Result<(), SignInError> {
    let failed = |e: StoreError| {
        tracing::error!(error = ?e, "cannot check a second factor");
        SignInError::Failed
    };
    let Some(kept) = stores.accounts.two_factor(user).await.map_err(failed)?.filter(|kept| kept.enabled) else {
        return Ok(());
    };
    let typed = code.map(two_factor::tidy).filter(|code| !code.is_empty()).ok_or(SignInError::CodeNeeded)?;
    let right = if two_factor::is_code(&typed) {
        let Some(secret) = seal.and_then(|seal| seal.open(&kept.secret)) else {
            tracing::error!("cannot open the secret of a second factor: was server.instance_key changed?");
            return Err(SignInError::WrongCode);
        };
        match two_factor::step_of(&secret, &typed) {
            Some(step) => stores.accounts.use_step(user, step).await.map_err(failed)?,
            None => false,
        }
    } else {
        stores.accounts.use_recovery(user, &sha256(&typed)).await.map_err(failed)?
    };
    if right { Ok(()) } else { Err(SignInError::WrongCode) }
}

/// Whose email and password these are.
pub async fn check_password(stores: &Stores, email: &str, password: &str) -> Result<UserId, SignInError> {
    let found = stores.accounts.credentials(&email.trim().to_lowercase()).await
        .inspect_err(|e| tracing::error!(error = ?e, "cannot read the account")).unwrap_or(None);

    let ok = verify_password(password, found.as_ref().map_or(DUMMY_HASH.as_str(), |c| &c.password_hash));
    found.filter(|_| ok).map(|c| c.user).ok_or(SignInError::Refused)
}

/// Opens a session for someone known, on the device that asks, and returns the cookie that carries it.
pub async fn start_session(req: &HttpRequest, stores: &Stores, user: UserId) -> Result<(User, Cookie<'static>), SignInError> {
    let token = random_token();
    let hash = sha256(&token);
    let saved = match Utc::now().checked_add_signed(TimeDelta::days(SESSION_DAYS)) {
        Some(expires_at) => stores.accounts.open_session(&hash, user, &device::of(req), expires_at).await,
        None => Err(StoreError::backend("the clock is out of range")),
    };
    if let Err(e) = saved {
        tracing::error!(error = ?e, "cannot open a session");
        return Err(SignInError::Failed);
    }
    match stores.accounts.session_user(&hash).await {
        Ok(Some(user)) => Ok((user, session_cookie(token, Duration::days(SESSION_DAYS)))),
        other => {
            tracing::error!(session = ?other, "cannot read the new session");
            Err(SignInError::Failed)
        }
    }
}

/// Closes the session, and returns the cookie that clears it.
pub async fn sign_out(req: &HttpRequest, stores: &Stores) -> Cookie<'static> {
    if let Some(hash) = session_hash(req)
        && let Err(e) = stores.accounts.close_session(&hash).await
    {
        tracing::error!(error = ?e, "cannot close the session");
    }
    session_cookie(String::new(), Duration::ZERO)
}

/// The key is a fresh UUID per upload: a perfect cache-buster.
pub fn avatar_path(id: UserId, key: &str) -> String {
    format!("/users/{id}/avatar?v={}", key.rsplit('/').next().unwrap_or(key))
}

/// Profile photo, for the user and the people who share a workspace with them.
#[get("/users/{id}/avatar")]
async fn avatar_file(req: HttpRequest, stores: web::Data<Stores>, files: web::Data<Storage>, id: web::Path<UserId>) -> HttpResponse {
    let Some(viewer) = current_user(&req, &stores).await else {
        return HttpResponse::NotFound().finish();
    };
    let Some(image) = stores.accounts.avatar(*id, viewer.id).await.ok().flatten() else {
        return HttpResponse::NotFound().finish();
    };
    image_response(files.get(&image.key).await, &image.content_type)
}
