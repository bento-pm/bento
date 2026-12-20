use std::sync::{Arc, LazyLock};

use actix_web::cookie::{Cookie, SameSite, time::Duration};
use actix_web::{HttpRequest, HttpResponse, post, web};
use argon2::Argon2;
use argon2::password_hash::{self, PasswordHasher, PasswordVerifier, phc::PasswordHash};
use bento_domain::ports::{AccountStore, NewAdmin, NewWorkspace, StoreError, User};
use chrono::{TimeDelta, Utc};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::config::{Bootstrap, Config};

const COOKIE: &str = "bento_session";

pub type Accounts = web::Data<dyn AccountStore>;

pub struct SessionSettings {
    days: u16,
    secure: bool,
}

impl SessionSettings {
    pub fn new(config: &Config) -> Self {
        Self { days: config.sessions.days.get(), secure: config.server.public_url.starts_with("https://") }
    }

    fn cookie(&self, value: String, max_age: Duration) -> Cookie<'static> {
        Cookie::build(COOKIE, value)
            .path("/")
            .http_only(true)
            .secure(self.secure)
            .same_site(SameSite::Lax)
            .max_age(max_age)
            .finish()
    }
}

/// 244 bits of OS randomness, hex. Two v4 UUIDs avoid pulling `rand` in.
fn random_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn sha256(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

fn hash_password(pw: &str) -> Result<String, password_hash::Error> {
    Ok(Argon2::default().hash_password(pw.as_bytes())?.to_string())
}

fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
}

#[derive(Debug, thiserror::Error)]
pub enum BootstrapError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("cannot hash the admin password: {0}")]
    Hash(password_hash::Error),
}

/// No sign-up yet: the first boot creates the admin, a workspace and its team. An instance from
/// before workspaces gets its workspace on the next boot.
pub async fn first_boot(accounts: &Arc<dyn AccountStore>, new: Bootstrap) -> Result<(), BootstrapError> {
    if !accounts.has_users().await? {
        let email = new.admin_email.to_lowercase();
        let password = new.admin_password.unwrap_or_else(|| {
            let mut password = random_token();
            password.truncate(20);
            tracing::warn!("admin created: {email} / {password} (shown once, change it)");
            password
        });
        let password_hash = hash_password(&password).map_err(BootstrapError::Hash)?;
        accounts.create_first_admin(NewAdmin { email: email.clone(), password_hash }).await?;
        tracing::info!("admin account {email} created");
    }
    let workspace = NewWorkspace {
        slug: new.workspace_slug,
        name: new.workspace_name,
        team_key: new.team_key,
        team_name: new.team_name,
    };
    if accounts.create_first_workspace(workspace).await?.is_some() {
        tracing::info!("first workspace created");
    }
    Ok(())
}

pub async fn current_user(req: &HttpRequest, accounts: &Accounts) -> Option<User> {
    let token = req.cookie(COOKIE)?;
    accounts
        .session_user(&sha256(token.value()))
        .await
        .inspect_err(|e| tracing::error!(error = ?e, "cannot read the session, the user is signed out"))
        .ok()?
}

fn redirect(to: &str) -> HttpResponse {
    HttpResponse::SeeOther().insert_header(("Location", to)).finish()
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct LoginForm {
    email: String,
    #[schema(format = Password)]
    password: String,
}

// Same cost for unknown emails as for wrong passwords: no account enumeration by timing.
#[expect(clippy::expect_used, reason = "default parameters and a literal, run by the login test")]
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| hash_password("bento-dummy").expect("argon2 hash"));

/// Open a session
///
/// Sets the session cookie and redirects to `/`, or to `/login?error=…` when refused.
#[utoipa::path(
    tag = "auth",
    request_body(content = LoginForm, content_type = "application/x-www-form-urlencoded"),
    responses((status = 303, description = "Signed in, or refused: see `Location`")),
    security(()),
)]
#[post("/api/v1/auth/login")]
pub async fn login(
    accounts: Accounts,
    settings: web::Data<SessionSettings>,
    form: web::Form<LoginForm>,
) -> HttpResponse {
    let found = match accounts.credentials(&form.email.trim().to_lowercase()).await {
        Ok(found) => found,
        Err(e) => {
            tracing::error!(error = ?e, "cannot read credentials");
            return redirect("/login?error=2");
        }
    };
    let ok = verify_password(&form.password, found.as_ref().map_or(DUMMY_HASH.as_str(), |c| &c.password_hash));
    let Some(credentials) = found.filter(|_| ok) else {
        return redirect("/login?error=1");
    };

    let token = random_token();
    let expires_at = Utc::now().checked_add_signed(TimeDelta::days(settings.days.into())).unwrap_or_else(Utc::now);
    if let Err(e) = accounts.open_session(&sha256(&token), credentials.user_id, expires_at).await {
        tracing::error!(error = ?e, "cannot open a session");
        return redirect("/login?error=2");
    }
    with_cookie(redirect("/"), &settings.cookie(token, Duration::days(settings.days.into())))
}

/// Close the session
#[utoipa::path(
    tag = "auth",
    responses((status = 303, description = "Signed out, redirects to `/login`")),
    security(("session" = [])),
)]
#[post("/api/v1/auth/logout")]
pub async fn logout(req: HttpRequest, accounts: Accounts, settings: web::Data<SessionSettings>) -> HttpResponse {
    if let Some(c) = req.cookie(COOKIE)
        && let Err(e) = accounts.close_session(&sha256(c.value())).await
    {
        tracing::error!(error = ?e, "cannot close a session, it lives on until it expires");
    }
    with_cookie(redirect("/login"), &settings.cookie(String::new(), Duration::ZERO))
}

fn with_cookie(mut res: HttpResponse, cookie: &Cookie<'_>) -> HttpResponse {
    if let Err(e) = res.add_cookie(cookie) {
        tracing::error!(error = %e, "cannot set the session cookie");
        return HttpResponse::InternalServerError().finish();
    }
    res
}
