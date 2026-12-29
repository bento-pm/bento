//! Bento is the OAuth 2.1 authorization server of its `/mcp` (ADR-0013): metadata, client registration, the code
//! with PKCE, and the tokens. A token acts as a key of the member who allowed it (ADR-0009), in each workspace they chose
//! (ADR-0042).

use std::sync::LazyLock;

use actix_web::http::StatusCode;
use actix_web::http::header::{CACHE_CONTROL, LOCATION};
use actix_web::web::{self, Data, Form, Json, Path, Query, ServiceConfig};
use actix_web::{HttpRequest, HttpResponse, delete, get, post};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bento_api::{KeyScope, OAuthConsent, OAuthGrant, OAuthRedirect, OAuthRequest, Problem};
use bento_domain::ports::StoreError;
use bento_domain::{Allowed, AuthRequest, NewTokens, OAuthClient, OAuthGrantId, Scopes, WorkspaceId};
use chrono::{TimeDelta, Utc};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::api_keys::manager;
use super::issues::date;
use super::teams::not_found;
use super::{Answer, Refusal, extensions, signed_in, workspace_body};
use crate::limits::{self, Limiter};
use crate::{Stores, auth, webhooks, workspace};

const ACCESS_SECONDS: i64 = 3600;
const REFRESH_DAYS: i64 = 30;
const REQUEST_MINUTES: i64 = 10;
/// The client trades its code at once.
const CODE_MINUTES: i64 = 1;
/// A metadata document is a few hundred bytes.
const DOCUMENT_MAX: usize = 5 * 1024;
const REDIRECT_URIS_MAX: usize = 10;
const SCOPES_WAIT: &str = "An admin of each workspace has to approve this first, in Settings → Extensions.";
const WORKSPACE_MISSING: &str = "Choose a workspace at least.";
const SCOPES_INVALID: &str = "Allow something, and no more than the application asks for.";

static OUTSIDE: LazyLock<reqwest::Result<Client>> = LazyLock::new(|| webhooks::outside(true, "Bento-OAuth"));
/// For the services on Bento's own address.
static BESIDE: LazyLock<reqwest::Result<Client>> = LazyLock::new(|| webhooks::outside(false, "Bento-OAuth"));

pub fn routes(cfg: &mut ServiceConfig) {
    cfg.route("/.well-known/oauth-protected-resource", web::get().to(resource_metadata))
        .route("/.well-known/oauth-protected-resource/mcp", web::get().to(resource_metadata))
        .route("/.well-known/oauth-authorization-server", web::get().to(server_metadata))
        .route("/oauth/register", web::post().to(register))
        .route("/oauth/authorize", web::get().to(authorize))
        .route("/oauth/token", web::post().to(token));
}

/// Who issues the tokens: this server.
pub fn issuer() -> String {
    workspace::public_url().trim_end_matches('/').to_owned()
}

/// What the tokens are for (RFC 8707).
fn resource() -> String {
    format!("{}/mcp", issuer())
}

async fn resource_metadata() -> HttpResponse {
    HttpResponse::Ok().json(json!({
        "resource": resource(),
        "authorization_servers": [issuer()],
        "bearer_methods_supported": ["header"],
        // Those of `/mcp` only: clients ask for all they read here. `review` too, or nobody could ever choose it.
        "scopes_supported": ["read", "write", "review"],
        "resource_name": "Bento",
    }))
}

async fn server_metadata() -> HttpResponse {
    let at = issuer();
    HttpResponse::Ok().json(json!({
        "issuer": at,
        "authorization_endpoint": format!("{at}/oauth/authorize"),
        "token_endpoint": format!("{at}/oauth/token"),
        "registration_endpoint": format!("{at}/oauth/register"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": ["read", "write", "sessions", "review"],
        "client_id_metadata_document_supported": true,
        "authorization_response_iss_parameter_supported": true,
    }))
}

/// Why a client may not be sent back there, or `None`. Loopback is for desktop clients, other schemes for native
/// apps (RFC 8252).
fn redirect_problem(uri: &str) -> Option<&'static str> {
    let Ok(url) = Url::parse(uri) else { return Some("A redirect URI is not a URL.") };
    if url.fragment().is_some() || !url.username().is_empty() || url.password().is_some() {
        return Some("A redirect URI has no fragment, user name or password.");
    }
    match url.scheme() {
        "https" if url.host().is_some() => None,
        "http" if is_loopback(&url) => None,
        "http" | "https" => Some("A redirect URI is https://, or http:// on this computer."),
        "javascript" | "data" | "file" | "vbscript" | "blob" | "about" | "ws" | "wss" | "ftp" => {
            Some("A redirect URI cannot use this scheme.")
        }
        _ => None,
    }
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// The very URI registered, or, on this computer, the same one on any port (RFC 8252).
fn same_redirect(registered: &str, sent: &str) -> bool {
    if registered == sent {
        return true;
    }
    let (Ok(mut registered), Ok(mut sent)) = (Url::parse(registered), Url::parse(sent)) else { return false };
    if registered.scheme() != "http" || !is_loopback(&registered) {
        return false;
    }
    registered.set_port(None).is_ok() && sent.set_port(None).is_ok() && registered == sent
}

/// What the person sees: no control characters, not too long.
fn display(name: &str) -> String {
    name.trim().chars().filter(|c| !c.is_control()).take(64).collect()
}

/// A Client ID Metadata Document, at the URL that is its client id.
#[derive(Deserialize)]
struct Document {
    client_id: String,
    client_name: Option<String>,
    #[serde(default)]
    redirect_uris: Vec<String>,
    token_endpoint_auth_method: Option<String>,
}

/// The client a document describes, read from `url`. `Err` says why not.
pub(super) fn described(url: &Url, body: &[u8], signs_in: bool) -> Result<OAuthClient, &'static str> {
    let doc: Document = serde_json::from_slice(body).map_err(|_| "The client's metadata document is not valid.")?;
    if doc.client_id != url.as_str() {
        return Err("The client's metadata document is for another client_id.");
    }
    if doc.token_endpoint_auth_method.as_deref().is_some_and(|m| m != "none") {
        return Err("Only public clients are supported: token_endpoint_auth_method must be none.");
    }
    if (signs_in && doc.redirect_uris.is_empty()) || doc.redirect_uris.len() > REDIRECT_URIS_MAX {
        return Err("The client's metadata document has no redirect_uris.");
    }
    if let Some(problem) = doc.redirect_uris.iter().find_map(|uri| redirect_problem(uri)) {
        return Err(problem);
    }
    let site = url.origin().ascii_serialization();
    let name = display(doc.client_name.as_deref().unwrap_or_default());
    Ok(OAuthClient {
        id: doc.client_id,
        name: if name.is_empty() { url.host_str().unwrap_or_default().to_owned() } else { name },
        site: Some(site),
        redirect_uris: doc.redirect_uris,
    })
}

#[cfg(test)]
thread_local! {
    /// What the documents answer in tests, by URL: nothing is read from the internet.
    pub(super) static SERVED: std::cell::RefCell<std::collections::HashMap<String, Vec<u8>>> = std::cell::RefCell::default();
}

/// What is served at `url`. `own`: on Bento's own address, which may be private. Anywhere else, only at a public one
/// (as webhooks do).
pub(super) async fn document(url: &Url, own: bool, max: usize) -> Result<Vec<u8>, &'static str> {
    const UNREACHABLE: &str = "The client's metadata document cannot be read.";
    #[cfg(test)]
    if let Some(body) = SERVED.with_borrow(|served| served.get(url.as_str()).cloned()) {
        return Ok(body);
    }
    let client = if own { &BESIDE } else { &OUTSIDE };
    let client = client.as_ref().map_err(|_| UNREACHABLE)?;
    let mut answer = client.get(url.clone()).send().await.map_err(|_| UNREACHABLE)?;
    if !answer.status().is_success() {
        return Err(UNREACHABLE);
    }
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(|_| UNREACHABLE)? {
        body.extend_from_slice(&chunk);
        if body.len() > max {
            return Err("The client's metadata document is too long.");
        }
    }
    Ok(body)
}

/// Reads the document of a client: the manifest of an extension, or its metadata only.
async fn fetch(id: &str) -> Result<OAuthClient, &'static str> {
    let url = Url::parse(id).map_err(|_| "The client_id is not a URL.")?;
    let own = extensions::beside_bento(&url);
    let outside = url.scheme() == "https" && webhooks::url_problem(id).is_none();
    if url.path() == "/" || url.fragment().is_some() || !(own || outside) {
        return Err("The client_id is not the URL of a metadata document.");
    }
    let max = if extensions::is_manifest(&url) { extensions::MANIFEST_MAX } else { DOCUMENT_MAX };
    described(&url, &document(&url, own, max).await?, true)
}

/// A client by its metadata document, or one that registered itself.
async fn known_client(stores: &Stores, id: &str) -> Result<OAuthClient, &'static str> {
    if id.starts_with("https://") || id.starts_with("http://") {
        return fetch(id).await;
    }
    match stores.oauth.client(id).await {
        Ok(Some(client)) => Ok(client),
        Ok(None) => Err("This client is not known: register it first."),
        Err(e) => {
            tracing::error!(error = ?e, "cannot read an OAuth client");
            Err("Something went wrong, try again.")
        }
    }
}

/// What a client sends to register itself (RFC 7591). The rest is ignored.
#[derive(Deserialize)]
pub struct Registration {
    #[serde(default)]
    redirect_uris: Vec<String>,
    client_name: Option<String>,
    client_uri: Option<String>,
}

fn oauth_error(status: StatusCode, error: &str, description: &str) -> HttpResponse {
    HttpResponse::build(status)
        .insert_header((CACHE_CONTROL, "no-store"))
        .json(json!({ "error": error, "error_description": description }))
}

async fn register(
    req: HttpRequest,
    stores: Data<Stores>,
    limiter: Data<Limiter>,
    sent: Result<Json<Registration>, actix_web::Error>,
) -> HttpResponse {
    let invalid = |error, why| oauth_error(StatusCode::BAD_REQUEST, error, why);
    let Ok(Json(sent)) = sent else { return invalid("invalid_client_metadata", "Send the metadata as JSON.") };
    if let Err(left) = limiter.hit(&format!("oauth-register@{}", limits::address(&req)), limits::OAUTH_REGISTER) {
        return oauth_error(StatusCode::TOO_MANY_REQUESTS, "invalid_client_metadata", &limits::wait(left));
    }
    if sent.redirect_uris.is_empty() || sent.redirect_uris.len() > REDIRECT_URIS_MAX {
        return invalid("invalid_redirect_uri", "Send between 1 and 10 redirect_uris.");
    }
    if let Some(problem) = sent.redirect_uris.iter().find_map(|uri| redirect_problem(uri)) {
        return invalid("invalid_redirect_uri", problem);
    }
    let name = display(sent.client_name.as_deref().unwrap_or_default());
    let site = sent.client_uri.filter(|uri| uri.len() <= 255 && Url::parse(uri).is_ok_and(|u| u.scheme() == "https"));
    let client = OAuthClient {
        id: uuid::Uuid::new_v4().to_string(),
        name: if name.is_empty() { "An application".into() } else { name },
        site,
        redirect_uris: sent.redirect_uris,
    };
    if let Err(e) = stores.oauth.register(&client).await {
        tracing::error!(error = ?e, "cannot register an OAuth client");
        return oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "Something went wrong, try again.");
    }
    HttpResponse::Created().insert_header((CACHE_CONTROL, "no-store")).json(json!({
        "client_id": client.id,
        "client_id_issued_at": Utc::now().timestamp(),
        "client_name": client.name,
        "client_uri": client.site,
        "redirect_uris": client.redirect_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    }))
}

/// What a client sends the browser to `/oauth/authorize` with.
#[derive(Deserialize)]
pub struct Authorize {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    scope: Option<String>,
    resource: Option<String>,
}

/// What a client asks for. One that asks for nothing Bento knows is one from before the scopes: it reads or writes.
fn asked_scopes(scope: Option<&str>) -> Scopes {
    let names: Vec<&str> = scope.unwrap_or_default().split_whitespace().collect();
    let mut asked = Scopes::of(&names);
    // One reviews what one reads.
    asked.read |= asked.review;
    if asked == Scopes::default() { Scopes::key(true) } else { asked }
}

/// `uri` with these added to its query.
fn back_to(uri: &str, pairs: &[(&str, Option<&str>)]) -> String {
    let Ok(mut url) = Url::parse(uri) else { return uri.to_owned() };
    for (name, value) in pairs {
        if let Some(value) = value {
            url.query_pairs_mut().append_pair(name, value);
        }
    }
    url.into()
}

fn see_other(to: &str) -> HttpResponse {
    HttpResponse::SeeOther().insert_header((LOCATION, to)).insert_header((CACHE_CONTROL, "no-store")).finish()
}

/// A broken request that cannot go back to the client: said to the person, never sent anywhere.
fn refused(why: &str) -> HttpResponse {
    HttpResponse::BadRequest()
        .content_type("text/plain; charset=utf-8")
        .body(format!("This application cannot sign in: {why}"))
}

/// 43 characters of base64url: a SHA-256.
fn valid_challenge(challenge: &str) -> bool {
    challenge.len() == 43 && challenge.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

async fn authorize(
    req: HttpRequest,
    stores: Data<Stores>,
    limiter: Data<Limiter>,
    query: Query<Authorize>,
) -> HttpResponse {
    let asked = query.into_inner();
    let client = match known_client(&stores, asked.client_id.as_deref().unwrap_or_default()).await {
        Ok(client) => client,
        Err(why) => return refused(why),
    };
    let Some(redirect_uri) =
        asked.redirect_uri.filter(|sent| client.redirect_uris.iter().any(|r| same_redirect(r, sent)))
    else {
        return refused("the redirect_uri is not one of the client's.");
    };
    let (state, at) = (asked.state.as_deref(), issuer());
    let back = |error: &str, why: &str| {
        let pairs = [("error", Some(error)), ("error_description", Some(why)), ("state", state), ("iss", Some(&at))];
        see_other(&back_to(&redirect_uri, &pairs))
    };
    if asked.response_type.as_deref() != Some("code") {
        return back("unsupported_response_type", "Only the code flow is supported.");
    }
    let challenge = asked.code_challenge.filter(|c| valid_challenge(c));
    let Some(challenge) = challenge.filter(|_| asked.code_challenge_method.as_deref() == Some("S256")) else {
        return back("invalid_request", "PKCE with S256 is required.");
    };
    if asked.resource.is_some_and(|r| r.trim_end_matches('/') != resource()) {
        return back("invalid_target", "Tokens are only for this server's /mcp.");
    }
    if limiter.hit(&format!("oauth@{}", limits::address(&req)), limits::OAUTH_ADDRESS).is_err() {
        return back("temporarily_unavailable", "Too many attempts, try again later.");
    }
    let request = AuthRequest {
        client_id: client.id,
        client_name: client.name,
        client_site: client.site,
        redirect_uri: redirect_uri.clone(),
        challenge,
        state: asked.state.clone(),
        scopes: asked_scopes(asked.scope.as_deref()),
    };
    let token = auth::random_token();
    let kept = match Utc::now().checked_add_signed(TimeDelta::minutes(REQUEST_MINUTES)) {
        Some(expires_at) => stores.oauth.ask(&auth::sha256(&token), &request, expires_at).await,
        None => Err(StoreError::backend("the clock is out of range")),
    };
    if let Err(e) = kept {
        tracing::error!(error = ?e, "cannot keep an OAuth request");
        return back("server_error", "Something went wrong, try again.");
    }
    let consent = format!("/oauth/consent?request={token}");
    // The consent page brings them back here once they are signed in.
    match auth::current_user(&req, &stores).await {
        Some(_) => see_other(&consent),
        None => see_other(&back_to(&format!("{}/login", issuer()), &[("next", Some(&consent))])),
    }
}

/// What a client sends to `/oauth/token`, as a form.
#[derive(Deserialize)]
pub struct TokenAsk {
    grant_type: String,
    code: Option<String>,
    redirect_uri: Option<String>,
    client_id: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    resource: Option<String>,
}

/// RFC 7636: 43 to 128 unreserved characters, whose SHA-256 is the challenge.
fn verified(verifier: &str, challenge: &str) -> bool {
    let unreserved = verifier.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b));
    (43..=128).contains(&verifier.len()) && unreserved && URL_SAFE_NO_PAD.encode(Sha256::digest(verifier)) == challenge
}

/// Fresh tokens, and what is kept of them.
fn new_tokens() -> Option<(String, String, NewTokens)> {
    let now = Utc::now();
    let access = format!("{}{}", auth::ACCESS_PREFIX, auth::random_token());
    let refresh = format!("{}{}", auth::REFRESH_PREFIX, auth::random_token());
    let tokens = NewTokens {
        access_hash: auth::sha256(&access),
        access_expires_at: now.checked_add_signed(TimeDelta::seconds(ACCESS_SECONDS))?,
        refresh_hash: auth::sha256(&refresh),
        refresh_expires_at: now.checked_add_signed(TimeDelta::days(REFRESH_DAYS))?,
    };
    Some((access, refresh, tokens))
}

fn issued(access: &str, refresh: &str, scopes: Scopes) -> HttpResponse {
    HttpResponse::Ok().insert_header((CACHE_CONTROL, "no-store")).json(json!({
        "access_token": access,
        "token_type": "Bearer",
        "expires_in": ACCESS_SECONDS,
        "refresh_token": refresh,
        "scope": scopes.names().join(" "),
    }))
}

async fn token(stores: Data<Stores>, sent: Result<Form<TokenAsk>, actix_web::Error>) -> HttpResponse {
    let invalid = |error, why| oauth_error(StatusCode::BAD_REQUEST, error, why);
    let failed = |e: &StoreError| {
        tracing::error!(error = ?e, "cannot issue OAuth tokens");
        oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "Something went wrong, try again.")
    };
    let Ok(Form(sent)) = sent else { return invalid("invalid_request", "Send a form with a grant_type.") };
    if sent.resource.as_deref().is_some_and(|r| r.trim_end_matches('/') != resource()) {
        return invalid("invalid_target", "Tokens are only for this server's /mcp.");
    }
    let Some(client_id) = sent.client_id.as_deref() else { return invalid("invalid_request", "Send the client_id.") };
    let Some((access, refresh, tokens)) = new_tokens() else {
        return failed(&StoreError::backend("the clock is out of range"));
    };
    match sent.grant_type.as_str() {
        "authorization_code" => {
            let (Some(code), Some(verifier)) = (sent.code.as_deref(), sent.code_verifier.as_deref()) else {
                return invalid("invalid_request", "Send the code and its code_verifier.");
            };
            // Taken whatever comes next: a code works once, even a wrong try.
            let allowed = match stores.oauth.take_code(&auth::sha256(code)).await {
                Ok(Some(allowed)) => allowed,
                Ok(None) => return invalid("invalid_grant", "The code was used, is too old, or is not known."),
                Err(e) => return failed(&e),
            };
            let asked = &allowed.request;
            if asked.client_id != client_id
                || sent.redirect_uri.as_deref() != Some(asked.redirect_uri.as_str())
                || !verified(verifier, &asked.challenge)
            {
                return invalid("invalid_grant", "The code is not for this client, redirect_uri or code_verifier.");
            }
            match stores.oauth.open_grant(&allowed, &tokens).await {
                Ok(_) => issued(&access, &refresh, allowed.scopes),
                Err(StoreError::NotFound) => {
                    invalid("invalid_grant", "The member is no longer in any of the workspaces.")
                }
                Err(e) => failed(&e),
            }
        }
        "refresh_token" => {
            let Some(old) = sent.refresh_token.as_deref() else {
                return invalid("invalid_request", "Send the refresh_token.");
            };
            match stores.oauth.refresh(client_id, &auth::sha256(old), &tokens).await {
                Ok(scopes) => issued(&access, &refresh, scopes),
                Err(StoreError::NotFound | StoreError::Invalid(_)) => {
                    invalid("invalid_grant", "The refresh token was used, revoked, or is too old: sign in again.")
                }
                Err(e) => failed(&e),
            }
        }
        _ => invalid("unsupported_grant_type", "Only authorization_code and refresh_token are supported."),
    }
}

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(e),
    }
}

async fn pending(stores: &Stores, token: &str) -> Result<AuthRequest, Refusal> {
    stores.oauth.request(&auth::sha256(token)).await.map_err(|e| refusal(&e))?.ok_or_else(not_found)
}

/// Read what an application asks for
///
/// For the consent page, with the workspaces it may be given. `token` is the `request` of `/oauth/consent`.
#[utoipa::path(tag = "oauth", params(("token" = String, Path, description = "The request, from the consent page's URL")), responses(
    (status = 200, description = "What it asks for", body = OAuthRequest),
    (status = 404, description = "No such request, answered or too old", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/oauth/requests/{token}")]
pub async fn read_oauth_request(req: HttpRequest, stores: Data<Stores>, token: Path<String>) -> Answer<OAuthRequest> {
    let user = signed_in(&req, &stores).await?;
    let asked = pending(&stores, &token).await?;
    let workspaces = stores.workspaces.of(user.id).await.map_err(|e| Refusal::failed(&e))?;
    Ok(Json(OAuthRequest {
        client_id: asked.client_id,
        client_name: asked.client_name,
        client_site: asked.client_site,
        redirect_uri: asked.redirect_uri,
        access: asked.scopes.read,
        sessions: asked.scopes.sessions,
        review: asked.scopes.review,
        workspaces: workspaces.into_iter().map(workspace_body).collect(),
    }))
}

/// Allow an application
///
/// It acts as you in the workspaces you choose, as an API key would: never on their members, keys, settings, or your
/// account.
#[utoipa::path(tag = "oauth", params(("token" = String, Path, description = "The request, from the consent page's URL")), responses(
    (status = 200, description = "Where to send the browser: back to the application, with a code", body = OAuthRedirect),
    (status = 404, description = "No such request, or not a member of one of these workspaces", body = Problem),
    (status = 422, description = "No workspace, nothing allowed, or more than it asks for", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/oauth/requests/{token}/allow")]
pub async fn allow_oauth_request(
    req: HttpRequest,
    stores: Data<Stores>,
    token: Path<String>,
    sent: Json<OAuthConsent>,
) -> Answer<OAuthRedirect> {
    let user = signed_in(&req, &stores).await?;
    let asked = pending(&stores, &token).await?;
    if sent.workspaces.is_empty() {
        return Err(Refusal::invalid(WORKSPACE_MISSING));
    }
    let list = stores.workspaces.of(user.id).await.map_err(|e| Refusal::failed(&e))?;
    if !sent.workspaces.iter().all(|id| list.iter().any(|w| w.id.to_string() == *id)) {
        return Err(not_found());
    }
    let chosen: Vec<_> = list.into_iter().filter(|w| sent.workspaces.contains(&w.id.to_string())).collect();
    let code = auth::random_token();
    let expires_at = Utc::now()
        .checked_add_signed(TimeDelta::minutes(CODE_MINUTES))
        .ok_or_else(|| Refusal::failed(&StoreError::backend("date")))?;
    let scopes = Scopes {
        read: sent.scope.is_some(),
        write: sent.scope == Some(KeyScope::Write),
        sessions: sent.sessions,
        review: sent.review,
    };
    if scopes == Scopes::default()
        || sent.scope == Some(KeyScope::Errors)
        || (scopes.read && !asked.scopes.read)
        || (scopes.sessions && !asked.scopes.sessions)
        || (scopes.review && !(asked.scopes.review && scopes.read))
    {
        return Err(Refusal::invalid(SCOPES_INVALID));
    }
    // An extension gets no more than what an admin approved, whatever the person ticked. A grant has the same scopes
    // everywhere: those approved in every workspace that has the extension.
    let mut scopes = scopes;
    for workspace in &chosen {
        let extensions = stores.extensions.extensions(workspace.id).await.map_err(|e| Refusal::failed(&e))?;
        if let Some(extension) = extensions.into_iter().find(|e| e.manifest.client_id == asked.client_id) {
            scopes = scopes.both(extension.approved);
        }
    }
    if scopes == Scopes::default() {
        return Err(Refusal::invalid(SCOPES_WAIT));
    }
    let members = chosen.iter().map(|workspace| workspace.member).collect();
    let allowed = Allowed { request: asked.clone(), members, scopes };
    stores
        .oauth
        .allow(&auth::sha256(&token), &auth::sha256(&code), &allowed, expires_at)
        .await
        .map_err(|e| refusal(&e))?;
    let pairs = [("code", Some(code.as_str())), ("state", asked.state.as_deref()), ("iss", Some(&issuer()))];
    Ok(Json(OAuthRedirect { redirect_to: back_to(&asked.redirect_uri, &pairs) }))
}

/// Deny an application
#[utoipa::path(tag = "oauth", params(("token" = String, Path, description = "The request, from the consent page's URL")), responses(
    (status = 200, description = "Where to send the browser: back to the application, told no", body = OAuthRedirect),
    (status = 404, description = "No such request, answered or too old", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/oauth/requests/{token}")]
pub async fn deny_oauth_request(req: HttpRequest, stores: Data<Stores>, token: Path<String>) -> Answer<OAuthRedirect> {
    signed_in(&req, &stores).await?;
    let asked = stores.oauth.deny(&auth::sha256(&token)).await.map_err(|e| refusal(&e))?;
    let pairs = [("error", Some("access_denied")), ("state", asked.state.as_deref()), ("iss", Some(&issuer()))];
    Ok(Json(OAuthRedirect { redirect_to: back_to(&asked.redirect_uri, &pairs) }))
}

fn grant_body(grant: bento_domain::OAuthGrant) -> OAuthGrant {
    OAuthGrant {
        id: grant.id.to_string(),
        client_name: grant.client_name,
        client_site: grant.client_site,
        others: grant.others,
        scope: match grant.scopes {
            Scopes { write: true, .. } => Some(KeyScope::Write),
            Scopes { read: true, .. } => Some(KeyScope::Read),
            _ => None,
        },
        sessions: grant.scopes.sessions,
        review: grant.scopes.review,
        created_at: date(grant.created_at),
        last_used_at: grant.last_used_at.map(date),
    }
}

async fn grants(stores: &Stores, workspace: &bento_domain::Workspace) -> Answer<Vec<OAuthGrant>> {
    let list = stores.oauth.grants(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    Ok(Json(list.into_iter().map(grant_body).collect()))
}

/// List the applications you allowed
#[utoipa::path(tag = "oauth", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Those not revoked, the last first", body = Vec<OAuthGrant>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/oauth-grants")]
pub async fn read_oauth_grants(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
) -> Answer<Vec<OAuthGrant>> {
    grants(&stores, &manager(&req, &stores, *id).await?).await
}

/// Revoke an application
///
/// Its tokens stop working at once, in every workspace it was given.
#[utoipa::path(tag = "oauth", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("grant" = String, Path, description = "Id of the grant"),
), responses(
    (status = 200, description = "Revoked: the applications left", body = Vec<OAuthGrant>),
    (status = 404, description = "No such grant of yours", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/oauth-grants/{grant}")]
pub async fn revoke_oauth_grant(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, OAuthGrantId)>,
) -> Answer<Vec<OAuthGrant>> {
    let (id, grant) = path.into_inner();
    let workspace = manager(&req, &stores, id).await?;
    stores.oauth.revoke_grant(id, workspace.member, grant).await.map_err(|e| refusal(&e))?;
    grants(&stores, &workspace).await
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn redirect_uris_are_https_loopback_or_an_apps_own() {
        for ok in [
            "https://claude.ai/api/mcp/auth_callback",
            "http://localhost:33418/callback",
            "http://127.0.0.1/cb",
            "http://[::1]:8000/cb",
            "cursor://anysphere.cursor-retrieval/oauth/callback",
        ] {
            assert_eq!(redirect_problem(ok), None, "{ok}");
        }
        for bad in ["http://evil.example/cb", "javascript:alert(1)", "https://a.b/cb#x", "https://u:p@a.b/", "nope"] {
            assert!(redirect_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn a_redirect_uri_matches_exactly_but_for_a_loopback_port() {
        assert!(same_redirect("https://a.b/cb", "https://a.b/cb"));
        assert!(!same_redirect("https://a.b/cb", "https://a.b/cb/"));
        assert!(!same_redirect("https://a.b/cb", "https://a.b:444/cb"));
        assert!(same_redirect("http://127.0.0.1/cb", "http://127.0.0.1:51234/cb"));
        assert!(same_redirect("http://localhost:3000/cb", "http://localhost:4000/cb"));
        assert!(!same_redirect("http://localhost:3000/cb", "http://localhost:4000/other"));
        assert!(!same_redirect("http://localhost/cb", "http://127.0.0.1/cb"));
    }

    #[test]
    fn pkce_is_s256_of_the_verifier() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r7Ry4T3t3z7G4Q";
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier));
        assert!(valid_challenge(&challenge) && verified(verifier, &challenge));
        assert!(!verified(&"x".repeat(43), &challenge));
        let short = &verifier[..42];
        assert!(!verified(short, &URL_SAFE_NO_PAD.encode(Sha256::digest(short))), "42 characters");
    }

    #[test]
    fn a_metadata_document_names_itself_and_where_to_go_back() {
        let url = Url::parse("https://app.example/oauth/client.json").unwrap();
        let doc = |v: Value| serde_json::to_vec(&v).unwrap();
        let good =
            json!({ "client_id": url.as_str(), "client_name": "App\u{7}", "redirect_uris": ["http://localhost/cb"] });
        let client = described(&url, &doc(good), true).unwrap();
        assert_eq!((client.name.as_str(), client.site.as_deref()), ("App", Some("https://app.example")));
        let other = json!({ "client_id": "https://evil.example/c.json", "redirect_uris": ["http://localhost/cb"] });
        assert!(described(&url, &doc(other), true).is_err());
        let secret = json!({ "client_id": url.as_str(), "redirect_uris": ["http://localhost/cb"], "token_endpoint_auth_method": "client_secret_basic" });
        assert!(described(&url, &doc(secret), true).is_err());
        let open = json!({ "client_id": url.as_str(), "redirect_uris": ["http://evil.example/cb"] });
        assert!(described(&url, &doc(open), true).is_err());
        assert!(described(&url, b"<html>", true).is_err());
    }

    #[actix_web::test]
    async fn a_document_of_the_private_network_is_not_read() {
        for id in
            ["https://127.0.0.1/c.json", "https://localhost/c.json", "https://app.example/", "http://app.example/c"]
        {
            assert!(fetch(id).await.is_err(), "{id}");
        }
    }
}
