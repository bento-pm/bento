//! The JSON API. Handlers check who asks and what they send, then call the ports.
//!
//! Nothing here accepts what a plain HTML form can send: a write is a PUT, PATCH or DELETE, or a POST
//! whose content type must be JSON. Another site therefore needs a CORS preflight, which is never granted.

use actix_web::cookie_0_18::Cookie;
use actix_web::http::StatusCode;
use actix_web::web::{Bytes, Data, Json, Path};
use actix_web::{HttpRequest, HttpResponse, ResponseError, delete, get, patch, post, put};
use bento_api::{
    Account, Credentials, CurrentWorkspace, DeleteWorkspace, EmailNotifications, Instance, Preferences, Problem,
    Profile, Readiness, SignInProvider, SignUpMode, Storage as StorageBody, StorageChange, StorageSaved,
    StorageSetting, Workspace, WorkspaceDetails, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{KeyBearer, User, WorkspaceId};

use crate::Stores;
use crate::auth::{self, Caller, SignInError};
use crate::limits::{self, Limiter};
use crate::mail::Mail;
use crate::storage::{self, FIELDS, ImageChange, SECRET, Storage};
use crate::webhooks::Seal;
use crate::{words, workspace};

pub mod agent_sessions;
pub mod agents;
pub mod api_keys;
pub mod attachments;
pub mod budgets;
pub mod comments;
mod conditions;
pub mod cycles;
pub mod drafts;
pub mod exports;
pub mod extension_actions;
pub mod extensions;
pub mod first_steps;
pub mod flow;
pub mod github;
pub mod identity;
pub mod inbox;
pub mod initiatives;
pub mod insights;
pub mod issue_templates;
pub mod issues;
pub mod labels;
pub mod links;
pub mod live;
pub mod mail;
pub mod mcp;
pub mod members;
pub mod merge_rules;
pub mod oauth;
pub mod open_sessions;
pub mod project_updates;
pub mod projects;
pub mod pull_requests;
pub mod recurring_tasks;
pub mod reviews;
pub mod runners;
pub mod search;
pub mod security;
pub mod sign_up;
pub mod snoozes;
pub mod states;
pub mod teams;
pub mod views;
pub mod webhooks;
pub mod why;

const SAVE_FAILED: &str = "Something went wrong, nothing was saved. Try again.";

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct Refusal {
    status: StatusCode,
    message: String,
}

impl Refusal {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }

    fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, message)
    }

    /// The cause goes to the log, not to the person.
    fn failed(e: &StoreError) -> Self {
        tracing::error!(error = ?e, "the request failed");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, SAVE_FAILED)
    }
}

impl ResponseError for Refusal {
    fn status_code(&self) -> StatusCode {
        self.status
    }

    fn error_response(&self) -> HttpResponse {
        HttpResponse::build(self.status).json(Problem { message: self.message.clone() })
    }
}

type Answer<T> = Result<Json<T>, Refusal>;

/// Over a limit of `limits`: `left` is how long until the next try.
fn too_many(left: std::time::Duration) -> Refusal {
    Refusal::new(StatusCode::TOO_MANY_REQUESTS, limits::wait(left))
}

async fn caller(req: &HttpRequest, stores: &Stores) -> Result<Caller, Refusal> {
    auth::caller(req, stores).await.ok_or_else(|| Refusal::new(StatusCode::UNAUTHORIZED, "Sign in first."))
}

/// A person. API keys only go where `teams::own_workspace` lets them (ADR-0009).
async fn signed_in(req: &HttpRequest, stores: &Stores) -> Result<User, Refusal> {
    match caller(req, stores).await? {
        Caller::Person(user) => Ok(user),
        Caller::Key(_) => Err(Refusal::new(StatusCode::FORBIDDEN, "An API key cannot do this.")),
        Caller::Sessions(_) => Err(sessions_refused()),
        Caller::Runner(_) => Err(runner_refused()),
    }
}

/// Whether a person signed in does this, and not a key or an application in their name (ADR-0040).
async fn by_hand(req: &HttpRequest, stores: &Stores) -> Result<bool, Refusal> {
    Ok(matches!(caller(req, stores).await?, Caller::Person(_)))
}

/// A registered runner's key on a route that is not about its sessions.
fn runner_refused() -> Refusal {
    Refusal::new(StatusCode::FORBIDDEN, "A runner's key only runs the sessions it takes.")
}

/// A grant with the `sessions` scope alone, on a route that is not about them.
fn sessions_refused() -> Refusal {
    Refusal::new(StatusCode::FORBIDDEN, "This application may only run the agent sessions you start.")
}

/// Instance admins only; anyone else gets the same 404 as an unknown page.
async fn instance_admin(req: &HttpRequest, stores: &Stores) -> Result<User, Refusal> {
    match signed_in(req, stores).await? {
        user if user.is_admin => Ok(user),
        _ => Err(Refusal::new(StatusCode::NOT_FOUND, "Not found.")),
    }
}

async fn workspace_admin(req: &HttpRequest, stores: &Stores, id: WorkspaceId) -> Result<User, Refusal> {
    let user = signed_in(req, stores).await?;
    let list = stores.workspaces.of(user.id).await.map_err(|e| Refusal::failed(&e))?;
    if list.iter().any(|w| w.id == id && w.is_admin()) {
        Ok(user)
    } else {
        Err(Refusal::new(StatusCode::FORBIDDEN, "Only an admin of this workspace can do this."))
    }
}

/// Those a key works in, as who it acts as in each sees them.
async fn workspaces_of(stores: &Stores, key: &KeyBearer) -> Result<Vec<bento_domain::Workspace>, Refusal> {
    let mut list = Vec::new();
    for (_, member) in &key.members {
        list.extend(stores.workspaces.of_member(*member).await.map_err(|e| Refusal::failed(&e))?);
    }
    Ok(list)
}

/// Reads the account again, so the answer shows what was really saved.
async fn account_of(req: &HttpRequest, stores: &Stores) -> Answer<Account> {
    let user = signed_in(req, stores).await?;
    account_body(&user, stores).await
}

async fn account_body(user: &User, stores: &Stores) -> Answer<Account> {
    let list = stores.workspaces.of(user.id).await.map_err(|e| Refusal::failed(&e))?;
    Ok(Json(Account {
        id: user.id.to_string(),
        email: user.email.clone(),
        name: user.name.clone(),
        is_admin: user.is_admin,
        avatar: user.avatar_key.as_deref().map(|key| auth::avatar_path(user.id, key)),
        current_workspace: workspace::current(&list, user).map(|w| w.id.to_string()),
        workspaces: list.into_iter().map(workspace_body).collect(),
        email_notifications: email_notifications(user.email_notifications),
        language: user.language.clone(),
    }))
}

fn email_notifications(choice: bento_domain::EmailNotifications) -> EmailNotifications {
    use bento_domain::EmailNotifications as Domain;
    match choice {
        Domain::All => EmailNotifications::All,
        Domain::Hourly => EmailNotifications::Hourly,
        Domain::Daily => EmailNotifications::Daily,
        Domain::None => EmailNotifications::None,
    }
}

fn workspace_body(w: bento_domain::Workspace) -> Workspace {
    Workspace {
        id: w.id.to_string(),
        icon: w.has_icon.then(|| workspace::icon_path(&w)),
        role: members::role(w.role),
        first_steps: w.first_steps && w.is_admin(),
        name: w.name,
        url_key: w.url_key,
        color: w.color,
        member: w.member.to_string(),
        create_agents: w.create_agents,
        members: w.members,
        last_change: w.last_change,
        join_domains: w.join_domains,
    }
}

/// Describe this server
#[utoipa::path(tag = "instance", responses((status = 200, description = "This server", body = Instance)), security(()))]
#[get("/api/v1/instance")]
pub async fn instance(stores: Data<Stores>, mail: Data<Mail>) -> Answer<Instance> {
    let providers = stores.identities.providers().await.map_err(|e| Refusal::failed(&e))?;
    let providers = providers.into_iter().map(|p| SignInProvider { id: p.id.to_string(), name: p.details.name });
    Ok(Json(Instance {
        version: env!("CARGO_PKG_VERSION").into(),
        host: workspace::public_host(),
        providers: providers.collect(),
        password_reset: mail.mailer().is_some(),
        sign_up: sign_up::settings(stores.instance.as_ref(), &mail).await.mode != SignUpMode::Closed,
    }))
}

/// Whether the process answers
///
/// No database and no sign-in: for liveness probes and the image's health check.
#[utoipa::path(tag = "instance", responses((status = 204, description = "The process answers")), security(()))]
#[get("/health")]
pub async fn health() -> HttpResponse {
    HttpResponse::NoContent().finish()
}

/// Whether this replica can serve
///
/// Postgres answers with every migration applied, and the file storage answers a read. Nothing is written.
#[utoipa::path(tag = "instance", responses(
    (status = 200, description = "Ready", body = Readiness),
    (status = 503, description = "Not ready: the failed part says `failed`, the server's log says why", body = Readiness),
), security(()))]
#[get("/ready")]
pub async fn readiness(stores: Data<Stores>, files: Data<Storage>) -> HttpResponse {
    let database = async {
        match tokio::time::timeout(std::time::Duration::from_secs(5), stores.instance.ready()).await {
            Ok(answer) => answer.map_err(|e| storage::explain(&e)),
            Err(_) => Err("No answer within 5 seconds.".to_owned()),
        }
    };
    let store = files.store();
    let (database, storage) = tokio::join!(database, storage::reachable(store.as_ref()));
    let part = |name: &str, answer: Result<(), String>| match answer {
        Ok(()) => "ok".to_owned(),
        Err(e) => {
            tracing::warn!("not ready, {name}: {e}");
            "failed".to_owned()
        }
    };
    let body = Readiness { database: part("database", database), storage: part("storage", storage) };
    let status =
        if body.database == "ok" && body.storage == "ok" { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
    HttpResponse::build(status).json(body)
}

/// Checks a password, a few times only for an account and for an address.
async fn with_tries<T>(
    req: &HttpRequest,
    limiter: &Limiter,
    email: &str,
    check: impl Future<Output = Result<T, SignInError>>,
) -> Result<T, Refusal> {
    let tries = [
        (format!("sign-in:{}", email.trim().to_lowercase()), limits::SIGN_IN_ACCOUNT),
        (format!("sign-in@{}", limits::address(req)), limits::SIGN_IN_ADDRESS),
    ];
    // Counted before the password is checked, so tries sent all at once count too; a right one is given back.
    for (key, limit) in &tries {
        limiter.hit(key, *limit).map_err(too_many)?;
    }
    let checked = check.await;
    // Asked for a code, they have typed nothing wrong.
    if matches!(checked, Ok(_) | Err(SignInError::CodeNeeded)) {
        for (key, _) in &tries {
            limiter.forgive(key);
        }
    }
    checked.map_err(|e| {
        let status = match e {
            SignInError::Refused | SignInError::WrongCode => StatusCode::UNAUTHORIZED,
            SignInError::CodeNeeded => StatusCode::PRECONDITION_REQUIRED,
            SignInError::Failed => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Refusal::new(status, e.to_string())
    })
}

/// Sign in
///
/// The session comes back as an HttpOnly cookie, never in the body: a script in the page cannot read it. Wrong
/// passwords are limited, per account and per address. An account with a second factor answers 428 to its right password
/// alone: send both again with a `code`.
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "Signed in", body = Account),
    (status = 401, description = "Wrong email, password or code", body = Problem),
    (status = 428, description = "The password is right, and a code is needed too", body = Problem),
    (status = 429, description = "Too many wrong passwords: the message says how long to wait", body = Problem),
), security(()))]
#[post("/api/v1/session")]
pub async fn sign_in(
    req: HttpRequest,
    stores: Data<Stores>,
    limiter: Data<Limiter>,
    seal: Data<Option<Seal>>,
    body: Json<Credentials>,
) -> Result<HttpResponse, Refusal> {
    let Credentials { email, password, code } = body.into_inner();
    let check = auth::check_both(&stores, seal.as_ref().as_ref(), &email, &password, code.as_deref());
    let user = with_tries(&req, &limiter, &email, check).await?;
    let (user, cookie) = auth::start_session(&req, &stores, user)
        .await
        .map_err(|e| Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let Json(account) = account_body(&user, &stores).await?;
    Ok(HttpResponse::Ok().cookie_0_18(cookie).json(account))
}

/// Sign out
#[utoipa::path(tag = "account", responses((status = 204, description = "Signed out")), security(("session" = [])))]
#[delete("/api/v1/session")]
pub async fn sign_out(req: HttpRequest, stores: Data<Stores>) -> HttpResponse {
    let cookie: Cookie = auth::sign_out(&req, &stores).await;
    HttpResponse::NoContent().cookie_0_18(cookie).finish()
}

/// Read the signed-in account and its workspaces
///
/// With an API key: the member it acts as, and its workspace only. With an OAuth token: those it was given, and
/// `current_workspace` is null when there are several. An agent has no account: `id` is its membership and `email` is
/// empty.
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "The account", body = Account),
    (status = 401, description = "Not signed in", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/me")]
pub async fn read_account(req: HttpRequest, stores: Data<Stores>) -> Answer<Account> {
    let bearer = match caller(&req, &stores).await? {
        Caller::Person(user) => return account_body(&user, &stores).await,
        Caller::Key(bearer) => bearer,
        Caller::Sessions(_) => return Err(sessions_refused()),
        Caller::Runner(_) => return Err(runner_refused()),
    };
    let list = workspaces_of(&stores, &bearer).await?;
    let first = list.first().ok_or_else(|| Refusal::new(StatusCode::UNAUTHORIZED, "Sign in first."))?;
    let member = first.member;
    // Of several, none is the one: whoever asks has to say which.
    let current_workspace = (list.len() == 1).then(|| first.id.to_string());
    let workspaces = list.into_iter().map(workspace_body).collect();
    let Some(user) = bearer.user else {
        // An agent: no account of its own, only its membership.
        return Ok(Json(Account {
            id: member.to_string(),
            email: String::new(),
            name: bearer.name,
            is_admin: false,
            avatar: None,
            current_workspace,
            workspaces,
            email_notifications: EmailNotifications::None,
            language: None,
        }));
    };
    let Json(mut account) = account_body(&user, &stores).await?;
    account.workspaces = workspaces;
    account.current_workspace = current_workspace;
    // The key cannot manage the instance.
    account.is_admin = false;
    Ok(Json(account))
}

/// Change the signed-in account's name
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "Saved", body = Account),
    (status = 422, description = "The name is not valid", body = Problem),
), security(("session" = [])))]
#[patch("/api/v1/me")]
pub async fn change_profile(req: HttpRequest, stores: Data<Stores>, body: Json<Profile>) -> Answer<Account> {
    let user = signed_in(&req, &stores).await?;
    let name = body.name.trim();
    if !rules::valid_name(name) {
        return Err(Refusal::invalid(rules::NAME_INVALID));
    }
    stores.accounts.rename(user.id, name).await.map_err(|e| Refusal::failed(&e))?;
    account_of(&req, &stores).await
}

/// Change what the signed-in person chose for themselves
#[utoipa::path(tag = "account", responses(
    (status = 200, description = "Saved", body = Account),
    (status = 422, description = "A language this server does not know", body = Problem),
), security(("session" = [])))]
#[patch("/api/v1/me/preferences")]
pub async fn change_preferences(req: HttpRequest, stores: Data<Stores>, body: Json<Preferences>) -> Answer<Account> {
    use bento_domain::EmailNotifications as Domain;
    let user = signed_in(&req, &stores).await?;
    if let Some(choice) = body.email_notifications {
        let choice = match choice {
            EmailNotifications::All => Domain::All,
            EmailNotifications::Hourly => Domain::Hourly,
            EmailNotifications::Daily => Domain::Daily,
            EmailNotifications::None => Domain::None,
        };
        stores.accounts.set_email_notifications(user.id, choice).await.map_err(|e| Refusal::failed(&e))?;
    }
    if let Some(language) = body.language.as_deref() {
        let language = match language {
            "" => None,
            id => Some(words::known(Some(id)).ok_or_else(|| Refusal::invalid(rules::LANGUAGE_UNKNOWN))?),
        };
        stores.accounts.set_language(user.id, language).await.map_err(|e| Refusal::failed(&e))?;
    }
    account_of(&req, &stores).await
}

/// The image, made to fit the size it is drawn at.
async fn uploaded(body: Result<Bytes, actix_web::Error>) -> Result<ImageChange, Refusal> {
    let too_big = || Refusal::new(StatusCode::PAYLOAD_TOO_LARGE, rules::IMAGE_TOO_BIG);
    let data = body.map_err(|e| match e.as_response_error().status_code() {
        StatusCode::PAYLOAD_TOO_LARGE => too_big(),
        status => Refusal::new(status, "The image could not be read."),
    })?;
    let kind = rules::check_image(&data).map_err(Refusal::invalid)?;
    match crate::images::shrink(data.clone(), crate::images::PHOTO_SIDE).await {
        Ok(Some((small, kind))) => Ok(ImageChange::Set(small, kind)),
        Ok(None) => Ok(ImageChange::Set(data, kind)),
        Err(_) => Err(Refusal::invalid(rules::IMAGE_UNKNOWN)),
    }
}

async fn set_avatar(req: &HttpRequest, stores: &Stores, files: &Storage, change: ImageChange) -> Answer<Account> {
    let user = signed_in(req, stores).await?;
    storage::apply_image(files, change, &format!("users/{}", user.id), async |image| {
        stores.accounts.set_avatar(user.id, image.as_ref()).await
    })
    .await
    .map_err(|e| {
        tracing::warn!("user {} avatar: {e}", user.id);
        Refusal::new(StatusCode::BAD_GATEWAY, "The photo could not be stored.")
    })?;
    account_of(req, stores).await
}

/// Set the profile photo
#[utoipa::path(tag = "account", request_body(content = Vec<u8>, description = "PNG, JPEG, WebP or GIF, 512 KB at most; kept shrunk to fit in 128 px", content_type = "application/octet-stream"), responses(
    (status = 200, description = "Saved", body = Account),
    (status = 413, description = "Over 512 KB", body = Problem),
    (status = 422, description = "Not an image", body = Problem),
    (status = 502, description = "The file storage refused it", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/me/avatar")]
pub async fn put_avatar(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    body: Result<Bytes, actix_web::Error>,
) -> Answer<Account> {
    signed_in(&req, &stores).await?;
    set_avatar(&req, &stores, &files, uploaded(body).await?).await
}

/// Remove the profile photo
#[utoipa::path(tag = "account", responses((status = 200, description = "Removed", body = Account)), security(("session" = [])))]
#[delete("/api/v1/me/avatar")]
pub async fn delete_avatar(req: HttpRequest, stores: Data<Stores>, files: Data<Storage>) -> Answer<Account> {
    set_avatar(&req, &stores, &files, ImageChange::Remove).await
}

/// Switch to another workspace
///
/// Asking for one the account does not belong to changes nothing.
#[utoipa::path(tag = "account", responses((status = 200, description = "The account", body = Account)), security(("session" = [])))]
#[put("/api/v1/me/current-workspace")]
pub async fn switch_workspace(req: HttpRequest, stores: Data<Stores>, body: Json<CurrentWorkspace>) -> Answer<Account> {
    let user = signed_in(&req, &stores).await?;
    if let Ok(id) = body.id.parse() {
        stores.workspaces.switch(user.id, WorkspaceId(id)).await.map_err(|e| Refusal::failed(&e))?;
    }
    account_of(&req, &stores).await
}

fn checked(body: &WorkspaceDetails, kept: Option<&str>) -> Result<bento_domain::WorkspaceDetails, Refusal> {
    let join = rules::domains(&body.join_domains.join(",")).ok_or_else(|| Refusal::invalid(rules::DOMAIN_INVALID))?;
    let details = workspace::details(&body.name, &body.url_key, &body.color, join);
    workspace::check(&details, kept).map_err(Refusal::invalid)?;
    Ok(details)
}

fn not_saved(e: &StoreError) -> Refusal {
    match e {
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, workspace::URL_TAKEN),
        e => Refusal::failed(e),
    }
}

/// Create a workspace
///
/// The account becomes its admin and switches to it. It starts with one team, named after it.
#[utoipa::path(tag = "workspaces", responses(
    (status = 200, description = "Created", body = Account),
    (status = 409, description = "The URL is taken", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces")]
pub async fn create_workspace(req: HttpRequest, stores: Data<Stores>, body: Json<WorkspaceDetails>) -> Answer<Account> {
    let user = signed_in(&req, &stores).await?;
    let details = checked(&body, None)?;
    let team = teams::details("", &details.name, false)?;
    stores.workspaces.create(&details, &team, user.id).await.map_err(|e| not_saved(&e))?;
    account_of(&req, &stores).await
}

/// Change a workspace
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Saved", body = Account),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 409, description = "The URL is taken", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = [])))]
#[patch("/api/v1/workspaces/{id}")]
pub async fn change_workspace(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    body: Json<WorkspaceDetails>,
) -> Answer<Account> {
    let user = workspace_admin(&req, &stores, *id).await?;
    let list = stores.workspaces.of(user.id).await.map_err(|e| Refusal::failed(&e))?;
    let kept = list.iter().find(|w| w.id == *id).map(|w| w.url_key.as_str());
    stores.workspaces.update(*id, &checked(&body, kept)?).await.map_err(|e| not_saved(&e))?;
    account_of(&req, &stores).await
}

/// Delete a workspace and every membership in it
///
/// Owners only.
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Deleted", body = Account),
    (status = 403, description = "Not an owner of this workspace", body = Problem),
    (status = 422, description = "The name typed is not the workspace's", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}")]
pub async fn delete_workspace(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    id: Path<WorkspaceId>,
    body: Json<DeleteWorkspace>,
) -> Answer<Account> {
    let user = workspace_admin(&req, &stores, *id).await?;
    let list = stores.workspaces.of(user.id).await.map_err(|e| Refusal::failed(&e))?;
    if !list.iter().any(|w| w.id == *id && w.is_owner()) {
        return Err(Refusal::new(StatusCode::FORBIDDEN, "Only an owner of this workspace can delete it."));
    }
    if !list.iter().any(|w| w.id == *id && w.name == body.confirm.trim()) {
        return Err(Refusal::invalid("The name did not match, nothing was deleted."));
    }
    for key in stores.workspaces.delete(*id).await.map_err(|e| Refusal::failed(&e))? {
        files.delete(&key).await;
    }
    account_of(&req, &stores).await
}

async fn set_icon(
    req: &HttpRequest,
    stores: &Stores,
    files: &Storage,
    id: WorkspaceId,
    change: ImageChange,
) -> Answer<Account> {
    workspace::apply_icon(stores, files, change, id).await.map_err(|e| {
        tracing::warn!("workspace {id} logo: {e}");
        Refusal::new(StatusCode::BAD_GATEWAY, "The logo could not be stored.")
    })?;
    account_of(req, stores).await
}

/// Set a workspace's logo
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), request_body(content = Vec<u8>, description = "PNG, JPEG, WebP or GIF, 512 KB at most; kept shrunk to fit in 128 px", content_type = "application/octet-stream"), responses(
    (status = 200, description = "Saved", body = Account),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 413, description = "Over 512 KB", body = Problem),
    (status = 422, description = "Not an image", body = Problem),
    (status = 502, description = "The file storage refused it", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/workspaces/{id}/icon")]
pub async fn put_icon(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    id: Path<WorkspaceId>,
    body: Result<Bytes, actix_web::Error>,
) -> Answer<Account> {
    workspace_admin(&req, &stores, *id).await?;
    set_icon(&req, &stores, &files, *id, uploaded(body).await?).await
}

/// Remove a workspace's logo
#[utoipa::path(tag = "workspaces", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Removed", body = Account),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/icon")]
pub async fn delete_icon(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    id: Path<WorkspaceId>,
) -> Answer<Account> {
    workspace_admin(&req, &stores, *id).await?;
    set_icon(&req, &stores, &files, *id, ImageChange::Remove).await
}

async fn storage_body(stores: &Stores, files: &Storage) -> Result<StorageBody, Refusal> {
    let config = files.config();
    let count = stores.instance.files().await.map_err(|e| Refusal::failed(&e))?.len();
    Ok(StorageBody {
        description: config.describe(),
        error: storage::probe(files.store().as_ref()).await.err(),
        files: u64::try_from(count).unwrap_or(u64::MAX),
        settings: FIELDS
            .iter()
            .map(|(key, _, _)| StorageSetting {
                key: (*key).into(),
                value: if *key == SECRET { String::new() } else { config.get(key).into() },
                is_set: !config.get(key).is_empty(),
                set_by: config.env_var(key).map(Into::into),
            })
            .collect(),
    })
}

/// Read where files are kept, and whether it works
///
/// Instance admins only. The secret access key is never returned.
#[utoipa::path(tag = "instance", responses(
    (status = 200, description = "The storage", body = StorageBody),
    (status = 404, description = "Not an instance admin", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/admin/storage")]
pub async fn read_storage(req: HttpRequest, stores: Data<Stores>, files: Data<Storage>) -> Answer<StorageBody> {
    instance_admin(&req, &stores).await?;
    storage_body(&stores, &files).await.map(Json)
}

/// Change where files are kept
///
/// Tests the new storage and copies the files over first. On any failure nothing changes.
#[utoipa::path(tag = "instance", responses(
    (status = 200, description = "Saved", body = StorageSaved),
    (status = 404, description = "Not an instance admin", body = Problem),
    (status = 422, description = "The storage does not work", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/admin/storage")]
pub async fn change_storage(
    req: HttpRequest,
    stores: Data<Stores>,
    files: Data<Storage>,
    body: Json<StorageChange>,
) -> Answer<StorageSaved> {
    instance_admin(&req, &stores).await?;
    let StorageChange {
        backend,
        fs_path,
        s3_endpoint,
        s3_region,
        s3_bucket,
        s3_access_key_id,
        s3_secret_access_key,
        attachment_max_mb,
        s3_direct_downloads,
    } = body.into_inner();
    let change = [
        ("backend", backend),
        ("fs_path", fs_path),
        ("s3_endpoint", s3_endpoint),
        ("s3_region", s3_region),
        ("s3_bucket", s3_bucket),
        ("s3_access_key_id", s3_access_key_id),
        (SECRET, s3_secret_access_key),
        (storage::ATTACHMENT_MAX, attachment_max_mb),
        (storage::DIRECT_DOWNLOADS, s3_direct_downloads),
    ];
    let change = change.into_iter().filter_map(|(key, value)| Some((key.to_string(), value?))).collect();
    let copied = files.change(stores.instance.as_ref(), &change).await.map_err(Refusal::invalid)?;
    Ok(Json(StorageSaved {
        copied: u64::try_from(copied).unwrap_or(u64::MAX),
        storage: storage_body(&stores, &files).await?,
    }))
}

#[cfg(test)]
mod tests;
