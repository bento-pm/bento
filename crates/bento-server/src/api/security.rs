//! How a person signs in, as they change it themselves: their password, their second factor and their email (ADR-0060).
//! Each asks the password again: a session left open is not enough to take an account.

use actix_web::http::StatusCode;
use actix_web::http::header::CACHE_CONTROL;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, HttpResponse, delete, get, post, put};
use bento_api::{
    Account, EmailAddressChange, PasswordChange, PasswordProof, Problem, RecoveryCodes, Security, TwoFactorCode,
    TwoFactorSecret, rules,
};
use bento_domain::User;
use bento_domain::ports::StoreError;

use super::{Answer, Refusal, account_of, signed_in, too_many, with_tries};
use crate::auth::{self, SignInError};
use crate::limits::{self, Limiter};
use crate::mail::Mail;
use crate::webhooks::Seal;
use crate::{Stores, two_factor, words, workspace};

const NO_PASSWORD: &str = "You sign in with a provider: there is no password here to change.";
const NO_KEY: &str = "A second factor needs an instance key: ask the admin of this server to set server.instance_key.";
const NO_EMAIL: &str = "This server sends no email, so a new one cannot be confirmed. Ask your admin.";
const LINK_GONE: &str = "This link has expired, was already used, or is for another account.";

fn failed(e: StoreError) -> Refusal {
    Refusal::failed(&e)
}

pub fn hashed(password: &str) -> Result<String, Refusal> {
    auth::hash_password(password).map_err(|e| {
        tracing::error!("cannot hash a password: {e}");
        Refusal::failed(&StoreError::backend("hash"))
    })
}

/// Checks the password of someone signed in, and their code when `code` asks for it. Limited as at sign-in. Never a 401
/// nor a 428: their session is fine.
async fn prove(
    req: &HttpRequest,
    stores: &Stores,
    limiter: &Limiter,
    user: &User,
    password: &str,
    code: Option<(Option<&Seal>, &str)>,
) -> Result<(), Refusal> {
    if stores.accounts.credentials(&user.email).await.map_err(failed)?.is_none() {
        return Err(Refusal::new(StatusCode::CONFLICT, NO_PASSWORD));
    }
    let check = async {
        match code {
            Some((seal, code)) => auth::check_both(stores, seal, &user.email, password, Some(code)).await,
            None => auth::check_password(stores, &user.email, password).await,
        }
    };
    with_tries(req, limiter, &user.email, check).await.map(drop).map_err(|refusal| match refusal.status {
        StatusCode::UNAUTHORIZED if refusal.message == SignInError::Refused.to_string() => {
            Refusal::invalid("Incorrect password.")
        }
        StatusCode::UNAUTHORIZED | StatusCode::PRECONDITION_REQUIRED => Refusal::invalid(refusal.message),
        _ => refusal,
    })
}

async fn body(stores: &Stores, mail: &Mail, seal: Option<&Seal>, user: &User) -> Answer<Security> {
    let kept = stores.accounts.two_factor(user.id).await.map_err(failed)?.filter(|kept| kept.enabled);
    Ok(Json(Security {
        password: stores.accounts.credentials(&user.email).await.map_err(failed)?.is_some(),
        two_factor: kept.is_some(),
        two_factor_ready: seal.is_some(),
        recovery_codes: kept.map_or(0, |kept| kept.recovery_left),
        sends_email: mail.mailer().is_some(),
        pending_email: stores.accounts.pending_email(user.id).await.map_err(failed)?,
    }))
}

/// Read how you sign in
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "How you sign in", body = Security),
    (status = 401, description = "Not signed in", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/me/security")]
pub async fn read_security(
    req: HttpRequest,
    stores: Data<Stores>,
    mail: Data<Mail>,
    seal: Data<Option<Seal>>,
) -> Answer<Security> {
    let user = signed_in(&req, &stores).await?;
    body(&stores, &mail, seal.as_ref().as_ref(), &user).await
}

/// Change your password
///
/// Your other sessions close, and links sent before to reset the password or to confirm an email work no more.
#[utoipa::path(tag = "account", responses(
    (status = 204, description = "Changed"),
    (status = 401, description = "Not signed in", body = Problem),
    (status = 409, description = "You sign in with a provider, without a password", body = Problem),
    (status = 422, description = "The current password is wrong, or the new one is not valid", body = Problem),
    (status = 429, description = "Too many wrong passwords: the message says how long to wait", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/me/password")]
pub async fn change_password(
    req: HttpRequest,
    stores: Data<Stores>,
    limiter: Data<Limiter>,
    typed: Json<PasswordChange>,
) -> Result<HttpResponse, Refusal> {
    let user = signed_in(&req, &stores).await?;
    if !rules::valid_password(&typed.password) {
        return Err(Refusal::invalid(rules::PASSWORD_INVALID));
    }
    prove(&req, &stores, &limiter, &user, &typed.current, None).await?;
    let current = auth::session_hash(&req).unwrap_or_default();
    stores.accounts.change_password(user.id, &hashed(&typed.password)?, &current).await.map_err(failed)?;
    Ok(HttpResponse::NoContent().finish())
}

/// Start to set up a second factor
///
/// Gives the secret for an authenticator app. Nothing is asked at sign-in until a first code turns it on.
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "What the app needs", body = TwoFactorSecret),
    (status = 401, description = "Not signed in", body = Problem),
    (status = 409, description = "On already, no password, or the server has no `server.instance_key`", body = Problem),
    (status = 422, description = "Wrong password", body = Problem),
    (status = 429, description = "Too many wrong passwords: the message says how long to wait", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/me/two-factor")]
pub async fn start_two_factor(
    req: HttpRequest,
    stores: Data<Stores>,
    limiter: Data<Limiter>,
    seal: Data<Option<Seal>>,
    typed: Json<PasswordProof>,
) -> Result<HttpResponse, Refusal> {
    let user = signed_in(&req, &stores).await?;
    let Some(seal) = seal.as_ref() else { return Err(Refusal::new(StatusCode::CONFLICT, NO_KEY)) };
    prove(&req, &stores, &limiter, &user, &typed.password, None).await?;
    let broken = || Refusal::failed(&StoreError::backend("cannot make a secret"));
    let secret = two_factor::new_secret().ok_or_else(broken)?;
    let sealed = seal.seal(&secret).ok_or_else(broken)?;
    stores.accounts.start_two_factor(user.id, &sealed).await.map_err(|e| match e {
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, "Two-factor authentication is on already."),
        e => failed(e),
    })?;
    let secret = two_factor::base32(&secret);
    let uri = two_factor::uri(&secret, &user.email).ok_or_else(broken)?;
    let qr = two_factor::qr(&uri).ok_or_else(broken)?;
    Ok(HttpResponse::Ok().insert_header((CACHE_CONTROL, "no-store")).json(TwoFactorSecret { secret, uri, qr }))
}

/// Turn the second factor on
///
/// With a first code of the app. From then on a code is asked after the password, at each sign-in.
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "On. The recovery codes are never shown again", body = RecoveryCodes),
    (status = 401, description = "Not signed in", body = Problem),
    (status = 409, description = "Nothing was started, or it is on already", body = Problem),
    (status = 422, description = "Wrong code", body = Problem),
    (status = 429, description = "Too many wrong codes: the message says how long to wait", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/me/two-factor")]
pub async fn enable_two_factor(
    req: HttpRequest,
    stores: Data<Stores>,
    limiter: Data<Limiter>,
    seal: Data<Option<Seal>>,
    typed: Json<TwoFactorCode>,
) -> Result<HttpResponse, Refusal> {
    let user = signed_in(&req, &stores).await?;
    let stale = || Refusal::new(StatusCode::CONFLICT, "Start again: this setup is over.");
    let kept = stores.accounts.two_factor(user.id).await.map_err(failed)?.filter(|kept| !kept.enabled);
    let secret = kept.and_then(|kept| seal.as_ref().as_ref()?.open(&kept.secret)).ok_or_else(stale)?;
    let check = async { two_factor::step_of(&secret, &two_factor::tidy(&typed.code)).ok_or(SignInError::WrongCode) };
    let step = with_tries(&req, &limiter, &user.email, check).await.map_err(|refusal| match refusal.status {
        StatusCode::UNAUTHORIZED => Refusal::invalid("Incorrect code. Enter the one your app shows now."),
        _ => refusal,
    })?;
    let (codes, hashes) = two_factor::recovery_codes();
    stores.accounts.enable_two_factor(user.id, step, &hashes).await.map_err(|e| match e {
        StoreError::NotFound => stale(),
        e => failed(e),
    })?;
    Ok(HttpResponse::Ok().insert_header((CACHE_CONTROL, "no-store")).json(RecoveryCodes { codes }))
}

/// Turn the second factor off
///
/// With the password, and a code of the app or a recovery code.
#[utoipa::path(tag = "account", responses(
    (status = 204, description = "Off"),
    (status = 401, description = "Not signed in", body = Problem),
    (status = 422, description = "Wrong password or code", body = Problem),
    (status = 429, description = "Too many wrong passwords or codes: the message says how long to wait", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/me/two-factor")]
pub async fn disable_two_factor(
    req: HttpRequest,
    stores: Data<Stores>,
    limiter: Data<Limiter>,
    seal: Data<Option<Seal>>,
    typed: Json<PasswordProof>,
) -> Result<HttpResponse, Refusal> {
    let user = signed_in(&req, &stores).await?;
    let code = typed.code.as_deref().unwrap_or_default();
    prove(&req, &stores, &limiter, &user, &typed.password, Some((seal.as_ref().as_ref(), code))).await?;
    stores.accounts.remove_two_factor(user.id).await.map_err(failed)?;
    Ok(HttpResponse::NoContent().finish())
}

/// Ask to change your email
///
/// Sends a link to the new one, good for an hour. Your email stays as it is until you open it, signed in. The answer is the
/// same when another account has this email.
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "A link is on its way", body = Security),
    (status = 401, description = "Not signed in", body = Problem),
    (status = 409, description = "You sign in with a provider, without a password", body = Problem),
    (status = 422, description = "Wrong password, or not a new email address", body = Problem),
    (status = 429, description = "Asked too often", body = Problem),
    (status = 503, description = "This server sends no email", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/me/email")]
pub async fn ask_email_change(
    req: HttpRequest,
    stores: Data<Stores>,
    mail: Data<Mail>,
    limiter: Data<Limiter>,
    seal: Data<Option<Seal>>,
    typed: Json<EmailAddressChange>,
) -> Answer<Security> {
    let user = signed_in(&req, &stores).await?;
    let Some(mailer) = mail.mailer() else { return Err(Refusal::new(StatusCode::SERVICE_UNAVAILABLE, NO_EMAIL)) };
    let email = typed.email.trim().to_lowercase();
    if !rules::valid_email(&email) {
        return Err(Refusal::invalid(rules::EMAIL_INVALID));
    }
    if email == user.email {
        return Err(Refusal::invalid("This is your email already."));
    }
    prove(&req, &stores, &limiter, &user, &typed.password, None).await?;
    limiter.hit(&format!("email-change:{}", user.id), limits::RESET_ACCOUNT).map_err(too_many)?;
    limiter.hit(&format!("reset:{email}"), limits::RESET_ACCOUNT).map_err(too_many)?;
    let token = auth::random_token();
    let free = stores.accounts.ask_email_change(user.id, &email, &auth::sha256(&token)).await.map_err(failed)?;
    let language = words::known(user.language.as_deref());
    let base = workspace::public_url();
    let base = base.trim_end_matches('/');
    let text = if free {
        let link = format!("{base}/confirm-email/{token}");
        words::text(language, "email-change.text", &[("old", &user.email), ("link", &link)])
    } else {
        words::text(language, "email-change.taken-text", &[("base", &base)])
    };
    // The name of who asks is not for the one who already has this email.
    let hi = if free {
        words::text(language, "hi", &[("name", &user.name)])
    } else {
        words::text(language, "hi-nobody", &[])
    };
    let subject = words::text(language, "email-change.subject", &[]);
    // After the answer, which then takes as long either way.
    actix_web::rt::spawn(async move {
        if let Err(e) = mailer.send(&email, &subject, &format!("{hi}\n\n{text}\n"), None).await {
            tracing::error!(error = ?e, "cannot send the email of an email change");
        }
    });
    body(&stores, &mail, seal.as_ref().as_ref(), &user).await
}

/// Confirm your new email
///
/// With the link sent to it, signed in to the account that asked: a link opened by someone else changes nothing. The old
/// email is told.
#[utoipa::path(tag = "account", params(("token" = String, Path, description = "What the link ends with")), responses(
    (status = 200, description = "Changed", body = Account),
    (status = 401, description = "Not signed in", body = Problem),
    (status = 404, description = "The link was used, is too old, or is for another account", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/me/email/{token}")]
pub async fn confirm_email_change(
    req: HttpRequest,
    stores: Data<Stores>,
    mail: Data<Mail>,
    token: Path<String>,
) -> Answer<Account> {
    let user = signed_in(&req, &stores).await?;
    stores.accounts.confirm_email_change(user.id, &auth::sha256(&token)).await.map_err(|e| match e {
        StoreError::NotFound => Refusal::new(StatusCode::NOT_FOUND, LINK_GONE),
        e => failed(e),
    })?;
    let answer = account_of(&req, &stores).await?;
    if let Some(mailer) = mail.mailer() {
        let language = words::known(user.language.as_deref());
        let hi = words::text(language, "hi", &[("name", &user.name)]);
        let text = words::text(language, "email-change.done-text", &[("new", &answer.email)]);
        let subject = words::text(language, "email-change.done-subject", &[]);
        actix_web::rt::spawn(async move {
            if let Err(e) = mailer.send(&user.email, &subject, &format!("{hi}\n\n{text}\n"), None).await {
                tracing::error!(error = ?e, "cannot tell an old email that it was changed");
            }
        });
    }
    Ok(answer)
}
