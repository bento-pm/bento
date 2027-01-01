//! Email: how the server sends it, and the links to reset a password that it sends (#124).

use std::collections::HashMap;

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, HttpResponse, get, post, put};
use bento_api::{
    Account, Email, EmailChange, NewPassword, PasswordReset, PasswordResetRequest, Problem, StorageSetting, rules,
};
use bento_domain::UserId;
use bento_domain::ports::StoreError;

use super::security::hashed;
use super::{Answer, Refusal, account_body, instance_admin, too_many, with_tries};
use crate::limits::{self, Limiter};
use crate::mail::{self, FIELDS, Mail, PASSWORD};
use crate::webhooks::Seal;
use crate::{Stores, auth, words, workspace};

pub const NO_EMAIL: &str = "This server cannot send email. Ask your admin to reset your password.";
pub const LINK_GONE: &str = "This link has expired or was already used. Ask for a new one from the login screen.";

async fn body(mail: &Mail) -> Email {
    let config = mail.config();
    let error = match mail.mailer() {
        Some(mailer) => mailer.check().await.err().map(|e| mail::why(&e)),
        None => None,
    };
    Email {
        configured: mail.mailer().is_some(),
        error,
        settings: FIELDS
            .iter()
            .map(|(key, _, _)| StorageSetting {
                key: (*key).into(),
                value: if *key == PASSWORD { String::new() } else { config.get(key).into() },
                is_set: !config.get(key).is_empty(),
                set_by: config.env_var(key).map(Into::into),
            })
            .collect(),
    }
}

/// Read how the server sends email, and whether it works
///
/// Instance admins only. The password is never returned.
#[utoipa::path(tag = "instance", responses(
    (status = 200, description = "The email settings", body = Email),
    (status = 404, description = "Not an instance admin", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/admin/email")]
pub async fn read_email(req: HttpRequest, stores: Data<Stores>, mail: Data<Mail>) -> Answer<Email> {
    instance_admin(&req, &stores).await?;
    Ok(Json(body(&mail).await))
}

/// Change how the server sends email
///
/// Signs in to the server first: on any failure nothing changes. All empty turns email off.
#[utoipa::path(tag = "instance", responses(
    (status = 200, description = "Saved", body = Email),
    (status = 404, description = "Not an instance admin", body = Problem),
    (status = 422, description = "A setting is not valid, or the server refuses them", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/admin/email")]
pub async fn change_email(
    req: HttpRequest,
    stores: Data<Stores>,
    mail: Data<Mail>,
    typed: Json<EmailChange>,
) -> Answer<Email> {
    instance_admin(&req, &stores).await?;
    let EmailChange { smtp_host, smtp_port, smtp_security, smtp_username, smtp_password, smtp_from } =
        typed.into_inner();
    let change = [
        ("smtp_host", smtp_host),
        ("smtp_port", smtp_port),
        ("smtp_security", smtp_security),
        ("smtp_username", smtp_username),
        (PASSWORD, smtp_password),
        ("smtp_from", smtp_from),
    ];
    let change: HashMap<String, String> =
        change.into_iter().filter_map(|(key, value)| Some((key.to_owned(), value?))).collect();
    mail.change(stores.instance.as_ref(), &change).await.map_err(Refusal::invalid)?;
    Ok(Json(body(&mail).await))
}

fn message(language: Option<&str>, name: &str, email: &str, link: &str) -> String {
    let hi = words::text(language, "hi", &[("name", &name)]);
    format!("{hi}\n\n{}\n", words::text(language, "reset.text", &[("email", &email), ("link", &link)]))
}

/// Where a link to choose a new password opens.
pub fn reset_link(token: &str) -> String {
    format!("{}/reset-password/{token}", workspace::public_url().trim_end_matches('/'))
}

/// Ask for a link to choose a new password
///
/// Sends it by email when an account that signs in with a password has this address. The answer is the same either
/// way, and comes before the email is sent: it says nothing of who has an account.
#[utoipa::path(tag = "account", responses(
    (status = 202, description = "Sent, if the email has an account"),
    (status = 422, description = "Not an email address", body = Problem),
    (status = 429, description = "Asked too often", body = Problem),
    (status = 503, description = "This server sends no email", body = Problem),
), security(()))]
#[post("/api/v1/password-resets")]
pub async fn ask_reset(
    req: HttpRequest,
    stores: Data<Stores>,
    mail: Data<Mail>,
    limiter: Data<Limiter>,
    typed: Json<PasswordResetRequest>,
) -> Result<HttpResponse, Refusal> {
    let Some(mailer) = mail.mailer() else { return Err(Refusal::new(StatusCode::SERVICE_UNAVAILABLE, NO_EMAIL)) };
    let email = typed.email.trim().to_lowercase();
    if !rules::valid_email(&email) {
        return Err(Refusal::invalid(rules::EMAIL_INVALID));
    }
    limiter.hit(&format!("reset@{}", limits::address(&req)), limits::RESET_ADDRESS).map_err(too_many)?;
    limiter.hit(&format!("reset:{email}"), limits::RESET_ACCOUNT).map_err(too_many)?;
    let token = auth::random_token();
    actix_web::rt::spawn(async move {
        match stores.accounts.ask_reset(&email, &auth::sha256(&token)).await {
            Ok(Some((name, language))) => {
                let language = words::known(language.as_deref());
                let text = message(language, &name, &email, &reset_link(&token));
                let subject = words::text(language, "reset.subject", &[]);
                if let Err(e) = mailer.send(&email, &subject, &text, None).await {
                    tracing::error!(error = ?e, "cannot send the email of a password reset");
                }
            }
            Ok(None) => {}
            Err(e) => tracing::error!(error = ?e, "cannot keep a password reset"),
        }
    });
    Ok(HttpResponse::Accepted().finish())
}

/// Read who a link to choose a new password is for
#[utoipa::path(tag = "account", params(("token" = String, Path, description = "What the link ends with")), responses(
    (status = 200, description = "The account", body = PasswordReset),
    (status = 404, description = "The link was used, or is too old", body = Problem),
), security(()))]
#[get("/api/v1/password-resets/{token}")]
pub async fn read_reset(stores: Data<Stores>, token: Path<String>) -> Answer<PasswordReset> {
    match stores.accounts.reset_email(&auth::sha256(&token)).await {
        Ok(Some(email)) => {
            let two_factor = reset_user(&stores, &email).await?.is_some_and(|(_, two_factor)| two_factor);
            Ok(Json(PasswordReset { email, two_factor }))
        }
        Ok(None) => Err(Refusal::new(StatusCode::NOT_FOUND, LINK_GONE)),
        Err(e) => Err(Refusal::failed(&e)),
    }
}

/// Whose email this is, and whether they have a second factor.
async fn reset_user(stores: &Stores, email: &str) -> Result<Option<(UserId, bool)>, Refusal> {
    let failed = |e: StoreError| Refusal::failed(&e);
    let Some(found) = stores.accounts.credentials(email).await.map_err(failed)? else { return Ok(None) };
    let kept = stores.accounts.two_factor(found.user).await.map_err(failed)?;
    Ok(Some((found.user, kept.is_some_and(|kept| kept.enabled))))
}

/// Choose a new password
///
/// The link then works no more, every session of the account closes, and a new one opens here, as the same HttpOnly
/// cookie as a sign-in. An account with a second factor needs a `code` too: a wrong one leaves the link as it is.
#[utoipa::path(tag = "account", params(("token" = String, Path, description = "What the link ends with")), responses(
    (status = 200, description = "Saved and signed in", body = Account),
    (status = 401, description = "Wrong code", body = Problem),
    (status = 404, description = "The link was used, or is too old", body = Problem),
    (status = 422, description = "The password is not valid", body = Problem),
    (status = 428, description = "A code is needed too", body = Problem),
    (status = 429, description = "Too many wrong codes: the message says how long to wait", body = Problem),
), security(()))]
#[put("/api/v1/password-resets/{token}")]
pub async fn reset(
    req: HttpRequest,
    stores: Data<Stores>,
    limiter: Data<Limiter>,
    seal: Data<Option<Seal>>,
    token: Path<String>,
    typed: Json<NewPassword>,
) -> Result<HttpResponse, Refusal> {
    if !rules::valid_password(&typed.password) {
        return Err(Refusal::invalid(rules::PASSWORD_INVALID));
    }
    let gone = || Refusal::new(StatusCode::NOT_FOUND, LINK_GONE);
    let token = auth::sha256(&token);
    let email = stores.accounts.reset_email(&token).await.map_err(|e| Refusal::failed(&e))?.ok_or_else(gone)?;
    // Before the link is used up: whoever reads the mailbox does not hold the second factor.
    if let Some((user, true)) = reset_user(&stores, &email).await? {
        let check = auth::check_code(&stores, seal.as_ref().as_ref(), user, typed.code.as_deref());
        with_tries(&req, &limiter, &email, check).await?;
    }
    let hash = hashed(&typed.password)?;
    let user = stores.accounts.reset_password(&token, &hash).await.map_err(|e| match e {
        StoreError::NotFound => gone(),
        e => Refusal::failed(&e),
    })?;
    let (user, cookie) = auth::start_session(&req, &stores, user)
        .await
        .map_err(|e| Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let Json(account) = account_body(&user, &stores).await?;
    Ok(HttpResponse::Ok().cookie_0_18(cookie).json(account))
}

/// Stop the emails of notifications
///
/// The one-click link of every such email (RFC 8058), so a plain form may send it. Sets the choice to `none`.
#[utoipa::path(tag = "account", params(("token" = String, Path, description = "What the link ends with")), responses(
    (status = 204, description = "No more emails"),
    (status = 404, description = "No account has this link", body = Problem),
), security(()))]
#[post("/api/v1/unsubscribe/{token}")]
pub async fn unsubscribe(stores: Data<Stores>, token: Path<String>) -> Result<HttpResponse, Refusal> {
    match stores.accounts.unsubscribe(&token).await {
        Ok(()) => Ok(HttpResponse::NoContent().finish()),
        Err(StoreError::NotFound) => Err(Refusal::new(StatusCode::NOT_FOUND, "This link stops no emails.")),
        Err(e) => Err(Refusal::failed(&e)),
    }
}

/// The one-click link that stops the emails of notifications.
pub fn unsubscribe_link(token: &str) -> String {
    format!("{}/api/v1/unsubscribe/{token}", workspace::public_url().trim_end_matches('/'))
}
