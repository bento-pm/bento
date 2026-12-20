use actix_web::cookie::{Cookie, SameSite, time::Duration};
use actix_web::{HttpRequest, HttpResponse, get, web};
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use argon2::Argon2;
use bento_domain::ports::StoreError;
use bento_domain::{User, UserId};
use chrono::{TimeDelta, Utc};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::Stores;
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

pub async fn current_user(req: &HttpRequest, stores: &Stores) -> Option<User> {
    let token = req.cookie(COOKIE)?;
    stores.accounts.session_user(&sha256(token.value())).await
        .inspect_err(|e| tracing::error!(error = ?e, "cannot read the session")).ok()?
}

fn session_cookie(value: String, max_age: Duration) -> Cookie<'static> {
    let secure = crate::config::PUBLIC_URL.get().is_some_and(|u| u.starts_with("https://"));
    Cookie::build(COOKIE, value)
        .path("/")
        .http_only(true)
        .secure(secure)
        .same_site(SameSite::Lax)
        .max_age(max_age)
        .finish()
}

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("Incorrect email or password.")]
    Refused,
    #[error("Something went wrong, try again.")]
    Failed,
}

// Same cost for unknown emails as for wrong passwords: no account enumeration by timing.
static DUMMY_HASH: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| hash_password("bento-dummy").unwrap_or_default());

/// Opens a session, and returns the cookie that carries it.
pub async fn sign_in(stores: &Stores, email: &str, password: &str) -> Result<(User, Cookie<'static>), SignInError> {
    let found = stores.accounts.credentials(&email.trim().to_lowercase()).await
        .inspect_err(|e| tracing::error!(error = ?e, "cannot read the account")).unwrap_or(None);

    let ok = verify_password(password, found.as_ref().map_or(DUMMY_HASH.as_str(), |c| &c.password_hash));
    let Some(user) = found.filter(|_| ok).map(|c| c.user) else {
        return Err(SignInError::Refused);
    };
    start_session(stores, user).await
}

/// Opens a session for someone known, and returns the cookie that carries it.
pub async fn start_session(stores: &Stores, user: UserId) -> Result<(User, Cookie<'static>), SignInError> {
    let token = random_token();
    let hash = sha256(&token);
    let saved = match Utc::now().checked_add_signed(TimeDelta::days(SESSION_DAYS)) {
        Some(expires_at) => stores.accounts.open_session(&hash, user, expires_at).await,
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
    if let Some(c) = req.cookie(COOKIE)
        && let Err(e) = stores.accounts.close_session(&sha256(c.value())).await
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
