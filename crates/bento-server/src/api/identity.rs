//! Sign-in with OpenID Connect: the providers an instance admin sets up, and the way there and back.

use actix_web::cookie_0_18::{Cookie, SameSite, time::Duration};
use actix_web::http::StatusCode;
use actix_web::http::header::{CACHE_CONTROL, LOCATION};
use actix_web::web::{Data, Json, Path, Query};
use actix_web::{HttpRequest, HttpResponse, delete, get, post, put};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bento_api::{
    Account, GoTo, IdentityProvider, IdentityProviderDetails, IdentityProviders, LinkAnswer, PendingLink, Problem,
    Role, SignInCode, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{
    ExternalIdentity, GroupRules, IdentityProviderId, LinkAsks, SignInAttempt, SignedIn, User, UserId, WorkspaceId,
};
use serde::Deserialize;

use super::members::{domain_role, role};
use super::teams::not_found;
use super::{Answer, Refusal, account_body, instance_admin, with_tries};
use crate::limits::Limiter;
use crate::webhooks::Seal;
use crate::{Stores, auth, workspace};

/// What the browser keeps while it is at the provider: it ties the way back to who started.
const ATTEMPT: &str = "bento_sign_in";
const ATTEMPT_MINUTES: i64 = 10;
/// What the browser keeps while a sign-in asks something. In a cookie and not in the address: a link sent by someone
/// else would make people agree to a sign-in that is not theirs.
const LINK: &str = "bento_link";
const LINK_PATH: &str = "/api/v1/session/link";
const LINK_GONE: &str = "This sign-in took too long, or was started in another browser. Start again.";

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
    Cookie::build((ATTEMPT, value))
        .path("/auth")
        .http_only(true)
        .secure(workspace::public_url().starts_with("https://"))
        // Not Strict: it must come along when the provider sends the browser back.
        .same_site(SameSite::Lax)
        .max_age(max_age)
        .build()
}

fn link_cookie(value: String, max_age: Duration) -> Cookie<'static> {
    Cookie::build((LINK, value))
        .path(LINK_PATH)
        .http_only(true)
        .secure(workspace::public_url().starts_with("https://"))
        .same_site(SameSite::Strict)
        .max_age(max_age)
        .build()
}

fn redirect(to: &str, cookies: impl IntoIterator<Item = Cookie<'static>>) -> HttpResponse {
    let mut answer = HttpResponse::SeeOther();
    answer.insert_header((LOCATION, to)).insert_header((CACHE_CONTROL, "no-store"));
    cookies.into_iter().for_each(|cookie| {
        answer.cookie_0_18(cookie);
    });
    answer.finish()
}

/// The desktop app that started a sign-in, and waits for the browser on this computer (ADR-0008).
#[derive(Clone)]
struct Desktop {
    port: u16,
    challenge: String,
}

impl Desktop {
    /// Only ever this computer: nothing else of the address comes from outside.
    fn address(&self, key: &str, value: &str) -> String {
        format!("http://127.0.0.1:{}/?{key}={value}&state={}", self.port, self.challenge)
    }
}

/// The login screen, which says why, and still knows where to go after. `problem` is one of `rules::SIGN_IN_PROBLEMS`.
fn refusal(problem: &str, desktop: Option<&Desktop>, next: Option<&str>) -> String {
    let web = || {
        let next = next.map(|next| url::form_urlencoded::byte_serialize(next.as_bytes()).collect::<String>());
        format!("/login?problem={problem}{}", next.map(|next| format!("&next={next}")).unwrap_or_default())
    };
    desktop.map_or_else(web, |app| app.address("problem", problem))
}

fn refused(problem: &str, desktop: Option<&Desktop>, next: Option<&str>) -> HttpResponse {
    redirect(&refusal(problem, desktop, next), [attempt_cookie(String::new(), Duration::ZERO)])
}

/// Where the desktop app waits. A browser that signs in for itself gives none.
#[derive(Deserialize)]
pub struct Start {
    port: Option<u16>,
    challenge: Option<String>,
    /// A browser: the path of this site to open once signed in, such as the consent page of an application.
    next: Option<String>,
}

impl Start {
    /// `Err`: half of it is missing, or it is not what the app sends.
    fn desktop(&self) -> Result<Option<Desktop>, ()> {
        match (self.port, &self.challenge) {
            (None, None) => Ok(None),
            (Some(port @ 1..), Some(challenge))
                if challenge.len() == 64 && challenge.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                Ok(Some(Desktop { port, challenge: challenge.clone() }))
            }
            _ => Err(()),
        }
    }
}

/// Sign in with a provider
///
/// For a browser to open: it goes to the provider, then comes back to `/auth/callback`. The desktop app opens it in the
/// system's browser, with where it waits: the browser ends at `http://127.0.0.1:{port}/`, with a `code` for
/// `/api/v1/session/code` or a `problem`, and the challenge as `state`.
#[utoipa::path(tag = "account", params(
    ("id" = String, Path, description = "Id of the provider"),
    ("port" = Option<u16>, Query, description = "Desktop app: the port it listens on"),
    ("challenge" = Option<String>, Query, description = "Desktop app: the SHA-256 of a secret it keeps, in hexadecimal"),
    ("next" = Option<String>, Query, description = "Browser: a path of this site to open once signed in, else `/`"),
), responses(
    (status = 303, description = "To the provider, or to the login screen when it does not answer"),
), security(()))]
#[get("/auth/start/{id}")]
pub async fn start(stores: Data<Stores>, id: Path<IdentityProviderId>, query: Query<Start>) -> HttpResponse {
    let Ok(desktop) = query.desktop() else { return refused("failed", None, None) };
    let next = query.into_inner().next.filter(|next| rules::safe_next(next));
    let begun = match provider(&stores, *id).await {
        Ok(provider) => stores.openid.begin(&provider, &redirect_uri()).await,
        Err(e) => Err(e),
    };
    match begun {
        Ok(attempt) => {
            // None of these has a dot.
            let mut value = [id.to_string(), attempt.state, attempt.nonce, attempt.verifier].join(".");
            if let Some(Desktop { port, challenge }) = desktop {
                value = format!("{value}.{port}.{challenge}");
            } else if let Some(next) = &next {
                value = format!("{value}.{}", URL_SAFE_NO_PAD.encode(next));
            }
            redirect(&attempt.url, [attempt_cookie(value, Duration::minutes(ATTEMPT_MINUTES))])
        }
        Err(e) => {
            tracing::error!(error = ?e, provider = %id, "cannot start a sign-in");
            refused("failed", desktop.as_ref(), next.as_deref())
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

/// What a sign-in started with: who it goes to, what it must match, and where it ends.
struct Started {
    id: IdentityProviderId,
    attempt: SignInAttempt,
    desktop: Option<Desktop>,
    next: Option<String>,
}

/// The provider the attempt went to, what it must match, and the app or the page it is for.
fn attempt(req: &HttpRequest) -> Option<Started> {
    let cookie = req.cookie_0_18(ATTEMPT)?;
    let mut parts = cookie.value().split('.').map(str::to_owned);
    let id = parts.next()?.parse().ok().map(IdentityProviderId)?;
    let (state, nonce, verifier) = (parts.next()?, parts.next()?, parts.next()?);
    let (desktop, next) = match (parts.next(), parts.next()) {
        (Some(port), Some(challenge)) => (Some(Desktop { port: port.parse().ok()?, challenge }), None),
        (Some(next), None) => {
            let next = String::from_utf8(URL_SAFE_NO_PAD.decode(next).ok()?).ok()?;
            (None, Some(next).filter(|next| rules::safe_next(next)))
        }
        _ => (None, None),
    };
    let attempt = SignInAttempt { url: String::new(), state, nonce, verifier };
    Some(Started { id, attempt, desktop, next })
}

fn rules_of<'a>(rules: &'a [GroupRules], issuer: &str) -> Option<&'a GroupRules> {
    rules.iter().find(|rules| rules.issuer == issuer)
}

/// `Err` is one of `rules::SIGN_IN_PROBLEMS`.
async fn who_came_back(
    stores: &Stores,
    rules: &[GroupRules],
    id: IdentityProviderId,
    attempt: &SignInAttempt,
    query: &Return,
) -> Result<(ExternalIdentity, SignedIn), &'static str> {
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
    let rules = rules_of(rules, &provider.issuer);
    let claim = rules.map(|rules| rules.claim.as_str());
    let who = tidy(stores.openid.finish(&provider, &redirect_uri(), code, attempt, claim).await.map_err(failed)?);
    let granted = rules.map(|rules| rules.granted(&who.groups)).unwrap_or_default();
    let signed = stores.identities.sign_in_with(id, &who, None, &granted).await.map_err(|e| problem(id, &e))?;
    Ok((who, signed))
}

fn problem(id: IdentityProviderId, e: &StoreError) -> &'static str {
    match e {
        StoreError::Invalid(_) => "unverified",
        StoreError::Conflict(_) => "taken",
        StoreError::NotFound => "no_account",
        e => {
            tracing::error!(error = ?e, provider = %id, "a sign-in with a provider failed");
            "failed"
        }
    }
}

/// Where the browser goes once someone is signed in, and its session. The desktop app opens its own, with a code.
async fn arrive(
    req: &HttpRequest,
    stores: &Stores,
    user: UserId,
    desktop: Option<&Desktop>,
    next: Option<&str>,
) -> Result<(String, Option<Cookie<'static>>), String> {
    if let Some(app) = desktop {
        let code = auth::random_token();
        return match stores.identities.keep_code(&auth::sha256(&code), user, &app.challenge).await {
            Ok(()) => Ok((app.address("code", &code), None)),
            Err(e) => {
                tracing::error!(error = ?e, "cannot keep the code of a sign-in");
                Err(refusal("failed", desktop, None))
            }
        };
    }
    match auth::start_session(req, stores, user).await {
        Ok((_, session)) => Ok((next.unwrap_or("/").to_owned(), Some(session))),
        Err(_) => Err(refusal("failed", None, next)),
    }
}

/// In the form accounts are kept: the email in lower case, and a name for everyone.
fn tidy(who: ExternalIdentity) -> ExternalIdentity {
    let email = who.email.map(|email| email.trim().to_lowercase()).filter(|email| rules::valid_email(email));
    let short = |name: &str| name.trim().chars().filter(|c| !c.is_control()).take(64).collect::<String>();
    let mut name = short(&who.name);
    if name.is_empty() {
        name = short(email.as_deref().and_then(|email| email.split('@').next()).unwrap_or_default());
    }
    ExternalIdentity { email, name, ..who }
}

/// Come back from a provider
///
/// Opens the session of a password sign-in, as the same HttpOnly cookie. For the desktop app, the browser gets no
/// session: it takes a code to the app. When an account already has the email, and linking it asks something, the
/// browser goes to `/link-account`.
#[utoipa::path(tag = "account", params(
    ("code" = Option<String>, Query, description = "What the provider gives for who they are"),
    ("state" = Option<String>, Query, description = "What the attempt started with"),
    ("error" = Option<String>, Query, description = "Why the provider refused"),
    ("iss" = Option<String>, Query, description = "The issuer that answers"),
), responses(
    (status = 303, description = "To the app, signed in, or to the login screen that says why not"),
), security(()))]
#[get("/auth/callback")]
pub async fn come_back(
    req: HttpRequest,
    stores: Data<Stores>,
    rules: Data<Vec<GroupRules>>,
    query: Query<Return>,
) -> HttpResponse {
    let Some(Started { id, attempt, desktop, next }) = attempt(&req) else { return refused("expired", None, None) };
    let used = attempt_cookie(String::new(), Duration::ZERO);
    let (who, signed) = match who_came_back(&stores, &rules, id, &attempt, &query).await {
        Ok(back) => back,
        Err(problem) => return refused(problem, desktop.as_ref(), next.as_deref()),
    };
    match signed {
        SignedIn::As(user) => {
            let (to, session) = match arrive(&req, &stores, user, desktop.as_ref(), next.as_deref()).await {
                Ok(there) => there,
                Err(to) => (to, None),
            };
            redirect(&to, session.into_iter().chain([used]))
        }
        SignedIn::Asks(asks) => {
            let token = auth::random_token();
            let waiting = desktop.as_ref().map(|app| (app.port, app.challenge.clone()));
            let link = bento_domain::PendingLink { provider: id, who, asks, desktop: waiting, next: next.clone() };
            match stores.identities.keep_link(&auth::sha256(&token), &link).await {
                Ok(()) => redirect("/link-account", [link_cookie(token, Duration::minutes(ATTEMPT_MINUTES)), used]),
                Err(e) => refused(problem(id, &e), desktop.as_ref(), next.as_deref()),
            }
        }
    }
}

/// The sign-in this browser left waiting, and the hash it is kept under.
async fn waiting(req: &HttpRequest, stores: &Stores) -> Result<(String, bento_domain::PendingLink), Refusal> {
    let gone = || Refusal::new(StatusCode::NOT_FOUND, LINK_GONE);
    let hash = req.cookie_0_18(LINK).map(|cookie| auth::sha256(cookie.value())).ok_or_else(gone)?;
    let link = stores.identities.pending_link(&hash).await.map_err(|e| Refusal::failed(&e))?.ok_or_else(gone)?;
    Ok((hash, link))
}

fn app_of(link: &bento_domain::PendingLink) -> Option<Desktop> {
    link.desktop.clone().map(|(port, challenge)| Desktop { port, challenge })
}

fn go_to(url: String, cookies: impl IntoIterator<Item = Cookie<'static>>) -> HttpResponse {
    let mut answer = HttpResponse::Ok();
    answer.insert_header((CACHE_CONTROL, "no-store")).cookie_0_18(link_cookie(String::new(), Duration::ZERO));
    cookies.into_iter().for_each(|cookie| {
        answer.cookie_0_18(cookie);
    });
    answer.json(GoTo { url })
}

/// Read what a sign-in with a provider asks
///
/// For the browser that came back from the provider, for ten minutes.
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "What it asks before it links the account", body = PendingLink),
    (status = 404, description = "No sign-in waits in this browser", body = Problem),
), security(()))]
#[get("/api/v1/session/link")]
pub async fn read_link(req: HttpRequest, stores: Data<Stores>) -> Answer<PendingLink> {
    let (_, link) = waiting(&req, &stores).await?;
    let provider = provider(&stores, link.provider).await.map_err(|e| failed(&e))?;
    Ok(Json(PendingLink {
        provider: provider.name,
        email: link.who.email.unwrap_or_default(),
        asks_password: link.asks == LinkAsks::Password,
    }))
}

/// Link the account, and sign in
///
/// An account whose email nobody proved loses its password, sessions, API keys and connected apps. The account of an
/// instance admin loses nothing, and asks its password: wrong ones are limited as at sign-in.
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "Linked. A browser has its session, as an HttpOnly cookie", body = GoTo),
    (status = 401, description = "Wrong password or code", body = Problem),
    (status = 404, description = "No sign-in waits in this browser", body = Problem),
    (status = 428, description = "The password is right, and a code is needed too", body = Problem),
    (status = 429, description = "Too many wrong passwords: the message says how long to wait", body = Problem),
), security(()))]
#[post("/api/v1/session/link")]
pub async fn accept_link(
    req: HttpRequest,
    stores: Data<Stores>,
    limiter: Data<Limiter>,
    seal: Data<Option<Seal>>,
    rules: Data<Vec<GroupRules>>,
    body: Json<LinkAnswer>,
) -> Result<HttpResponse, Refusal> {
    let (hash, link) = waiting(&req, &stores).await?;
    if link.asks == LinkAsks::Password {
        let email = link.who.email.as_deref().unwrap_or_default();
        let password = body.password.as_deref().unwrap_or_default();
        let check = auth::check_both(&stores, seal.as_ref().as_ref(), email, password, body.code.as_deref());
        with_tries(&req, &limiter, email, check).await?;
    }
    let issuer = provider(&stores, link.provider).await.map_err(|e| failed(&e))?.issuer;
    let granted = rules_of(&rules, &issuer).map(|rules| rules.granted(&link.who.groups)).unwrap_or_default();
    let signed = stores.identities.sign_in_with(link.provider, &link.who, Some(link.asks), &granted).await;
    stores.identities.drop_link(&hash).await.map_err(|e| Refusal::failed(&e))?;
    let (desktop, next) = (app_of(&link), link.next.as_deref());
    let there = match signed {
        Ok(SignedIn::As(user)) => arrive(&req, &stores, user, desktop.as_ref(), next).await,
        // The account changed meanwhile, such as one made an admin.
        Ok(SignedIn::Asks(_)) => Err(refusal("expired", desktop.as_ref(), next)),
        Err(e) => Err(refusal(problem(link.provider, &e), desktop.as_ref(), next)),
    };
    let (url, session) = there.unwrap_or_else(|url| (url, None));
    Ok(go_to(url, session))
}

/// Leave the account as it is
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "Nothing changed", body = GoTo),
    (status = 404, description = "No sign-in waits in this browser", body = Problem),
), security(()))]
#[delete("/api/v1/session/link")]
pub async fn refuse_link(req: HttpRequest, stores: Data<Stores>) -> Result<HttpResponse, Refusal> {
    let (hash, link) = waiting(&req, &stores).await?;
    stores.identities.drop_link(&hash).await.map_err(|e| Refusal::failed(&e))?;
    Ok(go_to(refusal("cancelled", app_of(&link).as_ref(), link.next.as_deref()), None))
}

/// Sign in with a code
///
/// How the desktop app opens its session, with what the browser brought back from a provider. The session comes back as
/// an HttpOnly cookie, never in the body.
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "Signed in", body = Account),
    (status = 401, description = "The code was used, is too old, or is not for this secret", body = Problem),
), security(()))]
#[post("/api/v1/session/code")]
pub async fn sign_in_with_code(
    req: HttpRequest,
    stores: Data<Stores>,
    body: Json<SignInCode>,
) -> Result<HttpResponse, Refusal> {
    let taken = stores.identities.take_code(&auth::sha256(&body.code), &auth::sha256(&body.secret)).await;
    let user = taken.map_err(|e| match e {
        StoreError::NotFound => {
            Refusal::new(StatusCode::UNAUTHORIZED, rules::sign_in_problem("expired").unwrap_or_default())
        }
        e => Refusal::failed(&e),
    })?;
    let (user, cookie) = auth::start_session(&req, &stores, user)
        .await
        .map_err(|e| Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let Json(account) = account_body(&user, &stores).await?;
    Ok(HttpResponse::Ok().cookie_0_18(cookie).json(account))
}
