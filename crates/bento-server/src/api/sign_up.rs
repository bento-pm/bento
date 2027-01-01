//! Accounts made without an invitation (#246), when an instance admin opens sign-up in Settings → Sign-in. The
//! account is made once the link sent to its email is opened, so it needs email; nothing said here tells whether an
//! email already has an account.

use std::collections::HashMap;

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, HttpResponse, get, post, put};
use bento_api::{Account, NewPassword, NewSignUp, Problem, SignUpMode, SignUpSettings, rules};
use bento_domain::ports::{InstanceStore, StoreError};
use chrono::{TimeDelta, Utc};

use super::{Answer, Refusal, account_body, instance_admin, too_many};
use crate::limits::{self, Limiter};
use crate::mail::Mail;
use crate::{Stores, auth, words, workspace};

const MODE: &str = "sign_up";
const DOMAINS: &str = "sign_up_domains";
const CLOSED: &str = "Accounts are made by invitation on this server.";
const LINK_GONE: &str = "This link has expired or was already used. Sign up again, or log in if you have an account.";
const HOURS: i64 = 24;

/// What the admin chose; closed while the server sends no email.
pub async fn settings(instance: &dyn InstanceStore, mail: &Mail) -> SignUpSettings {
    let saved = instance.settings().await.unwrap_or_else(|e| {
        tracing::error!(error = ?e, "cannot read the sign-up settings, so sign-up is closed");
        HashMap::new()
    });
    let mode = match saved.get(MODE).map(String::as_str) {
        Some("open") => SignUpMode::Open,
        Some("domains") => SignUpMode::Domains,
        _ => SignUpMode::Closed,
    };
    let domains = saved.get(DOMAINS).and_then(|list| rules::domains(list)).unwrap_or_default();
    let mode = if mail.mailer().is_some() { mode } else { SignUpMode::Closed };
    SignUpSettings { mode, domains }
}

/// Read who may sign up
#[utoipa::path(tag = "instance", responses(
    (status = 200, description = "Who may sign up", body = SignUpSettings),
    (status = 404, description = "Not an instance admin", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/admin/sign-up")]
pub async fn read_settings(req: HttpRequest, stores: Data<Stores>, mail: Data<Mail>) -> Answer<SignUpSettings> {
    instance_admin(&req, &stores).await?;
    Ok(Json(settings(stores.instance.as_ref(), &mail).await))
}

/// Change who may sign up
#[utoipa::path(tag = "instance", responses(
    (status = 200, description = "Saved", body = SignUpSettings),
    (status = 404, description = "Not an instance admin", body = Problem),
    (status = 422, description = "No email to confirm accounts with, or a domain is not valid", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/admin/sign-up")]
pub async fn change_settings(
    req: HttpRequest,
    stores: Data<Stores>,
    mail: Data<Mail>,
    typed: Json<SignUpSettings>,
) -> Answer<SignUpSettings> {
    instance_admin(&req, &stores).await?;
    let domains = rules::domains(&typed.domains.join(",")).ok_or_else(|| Refusal::invalid(rules::DOMAIN_INVALID))?;
    let mode = match typed.mode {
        SignUpMode::Closed => "closed",
        SignUpMode::Open => "open",
        SignUpMode::Domains => "domains",
    };
    if typed.mode != SignUpMode::Closed && mail.mailer().is_none() {
        return Err(Refusal::invalid("Set up email first: a new account is confirmed by a link sent to it."));
    }
    if typed.mode == SignUpMode::Domains && domains.is_empty() {
        return Err(Refusal::invalid(rules::DOMAIN_INVALID));
    }
    let saved = HashMap::from([(MODE.to_owned(), mode.to_owned()), (DOMAINS.to_owned(), domains.join(","))]);
    stores.instance.save_settings(&saved).await.map_err(|e| Refusal::failed(&e))?;
    Ok(Json(settings(stores.instance.as_ref(), &mail).await))
}

/// Ask for an account
///
/// Sends a link to the email, to choose a password and make the account with, within 24 hours. The answer is the same whether
/// the email has an account or not, and comes before the email is sent.
#[utoipa::path(tag = "account", responses(
    (status = 202, description = "A link is on its way"),
    (status = 403, description = "Sign-up is closed, or not to this email's domain", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
    (status = 429, description = "Asked too often", body = Problem),
), security(()))]
#[post("/api/v1/sign-ups")]
pub async fn ask(
    req: HttpRequest,
    stores: Data<Stores>,
    mail: Data<Mail>,
    limiter: Data<Limiter>,
    typed: Json<NewSignUp>,
) -> Result<HttpResponse, Refusal> {
    let open = settings(stores.instance.as_ref(), &mail).await;
    let Some(mailer) = mail.mailer().filter(|_| open.mode != SignUpMode::Closed) else {
        return Err(Refusal::new(StatusCode::FORBIDDEN, CLOSED));
    };
    let (name, email) = (typed.name.trim().to_owned(), typed.email.trim().to_lowercase());
    if !rules::valid_name(&name) {
        return Err(Refusal::invalid(rules::NAME_INVALID));
    }
    if !rules::valid_email(&email) {
        return Err(Refusal::invalid(rules::EMAIL_INVALID));
    }
    let domain = email.rsplit_once('@').map(|(_, domain)| domain).unwrap_or_default();
    if open.mode == SignUpMode::Domains && !open.domains.iter().any(|d| d == domain) {
        return Err(Refusal::new(StatusCode::FORBIDDEN, rules::DOMAIN_REFUSED));
    }
    limiter.hit(&format!("sign-up@{}", limits::address(&req)), limits::SIGN_UP_ADDRESS).map_err(too_many)?;
    limiter.hit(&format!("sign-up:{email}"), limits::SIGN_UP_ACCOUNT).map_err(too_many)?;
    let token = auth::random_token();
    let expires_at = Utc::now().checked_add_signed(TimeDelta::hours(HOURS)).unwrap_or_else(Utc::now);
    let language = words::known(typed.language.as_deref());
    actix_web::rt::spawn(async move {
        let token_hash = auth::sha256(&token);
        let kept = stores.accounts.ask_sign_up(&email, &name, &token_hash, expires_at, language);
        let (subject, text) = match kept.await {
            Ok(true) => ("sign-up.subject", confirm_message(language, &name, &link(&token))),
            Ok(false) => ("sign-up.taken-subject", taken_message(language, &name)),
            Err(e) => return tracing::error!(error = ?e, "cannot keep a sign-up"),
        };
        if let Err(e) = mailer.send(&email, &words::text(language, subject, &[]), &text, None).await {
            tracing::error!(error = ?e, "cannot send the email of a sign-up");
        }
    });
    Ok(HttpResponse::Accepted().finish())
}

/// Confirm an account with the link sent to its email
///
/// Makes the account with this password, which joins the workspaces that let in its email's domain, and signs it in, as the same
/// HttpOnly cookie as a sign-in. The link then works no more.
#[utoipa::path(tag = "account", params(("token" = String, Path, description = "What the link ends with")), responses(
    (status = 200, description = "Made and signed in", body = Account),
    (status = 404, description = "The link was used, is too old, or the email has an account by now", body = Problem),
    (status = 422, description = "The password is too short or too long", body = Problem),
), security(()))]
#[put("/api/v1/sign-ups/{token}")]
pub async fn confirm(
    req: HttpRequest,
    stores: Data<Stores>,
    token: Path<String>,
    typed: Json<NewPassword>,
) -> Result<HttpResponse, Refusal> {
    // Not at the request: whoever types an email there may not be the one who reads it.
    if !rules::valid_password(&typed.password) {
        return Err(Refusal::invalid(rules::PASSWORD_INVALID));
    }
    let hash = auth::hash_password(&typed.password).map_err(|e| {
        tracing::error!("cannot hash a password: {e}");
        Refusal::failed(&StoreError::backend("hash"))
    })?;
    let user = stores.accounts.confirm_sign_up(&auth::sha256(&token), &hash).await.map_err(|e| match e {
        StoreError::NotFound => Refusal::new(StatusCode::NOT_FOUND, LINK_GONE),
        e => Refusal::failed(&e),
    })?;
    let (user, cookie) = auth::start_session(&req, &stores, user)
        .await
        .map_err(|e| Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let Json(account) = account_body(&user, &stores).await?;
    Ok(HttpResponse::Ok().cookie_0_18(cookie).json(account))
}

fn link(token: &str) -> String {
    format!("{}/sign-up/{token}", workspace::public_url().trim_end_matches('/'))
}

fn confirm_message(language: Option<&str>, name: &str, link: &str) -> String {
    let hi = words::text(language, "hi", &[("name", &name)]);
    format!("{hi}\n\n{}\n", words::text(language, "sign-up.text", &[("hours", &HOURS), ("link", &link)]))
}

fn taken_message(language: Option<&str>, name: &str) -> String {
    let base = workspace::public_url();
    let base = base.trim_end_matches('/');
    let hi = words::text(language, "hi-nobody", &[]);
    format!("{hi}\n\n{}\n", words::text(language, "sign-up.taken-text", &[("name", &name), ("base", &base)]))
}
