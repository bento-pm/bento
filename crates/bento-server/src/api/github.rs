//! The GitHub App of a workspace (ADR-0049): an admin makes it on GitHub, and Bento checks it with GitHub.

use actix_web::http::StatusCode;
use actix_web::http::header::{CACHE_CONTROL, CONTENT_TYPE, LOCATION};
use actix_web::web::{Bytes, Data, Json, Path, Query};
use actix_web::{HttpRequest, HttpResponse, delete, get, post};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bento_api::{
    GitHub, GitHubApp, GitHubSetup, GitHubSync, GitHubSyncProblem, GitHubSyncStatus, NewGitHubApp, NewGitHubSync,
    Problem, ProjectGitHub, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{MemberId, ProjectId, TeamId, Workspace, WorkspaceId};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::issues::date;
use super::members::admin;
use super::projects::visible;
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal};
use crate::github::{self, WEB};
use crate::github_sync;
use crate::webhooks::{Seal, url_problem};
use crate::workspace::public_url;
use crate::{Stores, words};

/// GitHub gives as long to make an app.
const SETUP_SECONDS: i64 = 3600;
const NOT_READY: &str = "GitHub needs an instance key: ask the admin of this server to set server.instance_key.";
const TAKEN: &str = "This workspace is already connected to GitHub.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, TAKEN),
        e => Refusal::failed(e),
    }
}

fn base() -> String {
    public_url().trim_end_matches('/').to_owned()
}

/// Which admin of which workspace is making an app. Sealed in the address, as the browser that goes to GitHub may not be
/// signed in: the desktop app opens another one.
#[derive(Serialize, Deserialize)]
struct Setup {
    github_workspace: Uuid,
    member: Uuid,
    organization: Option<String>,
    language: Option<String>,
    until: i64,
}

impl Setup {
    fn seal(&self, seal: &Seal) -> Option<String> {
        Some(URL_SAFE_NO_PAD.encode(seal.seal(&serde_json::to_vec(self).ok()?)?))
    }

    /// `None`: Bento did not make it, or too long ago.
    fn open(seal: &Seal, state: &str) -> Option<Self> {
        let clear = seal.open(&URL_SAFE_NO_PAD.decode(state).ok()?)?;
        serde_json::from_slice(&clear).ok().filter(|setup: &Self| setup.until > Utc::now().timestamp())
    }

    /// The workspace, if who started is still one of its admins.
    async fn workspace(&self, stores: &Stores) -> Option<Workspace> {
        let found = stores.workspaces.of_member(MemberId(self.member)).await.ok()??;
        (found.id.0 == self.github_workspace && found.is_admin()).then_some(found)
    }
}

/// Read the connection to GitHub
///
/// Admins only. Each step is checked with GitHub now, up to the first that is not done.
#[utoipa::path(tag = "github", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "The app and how each step goes", body = GitHub),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/github")]
pub async fn read_github(
    req: HttpRequest,
    stores: Data<Stores>,
    seal: Data<Option<Seal>>,
    api: Data<github::GitHub>,
    id: Path<WorkspaceId>,
) -> Answer<GitHub> {
    admin(&req, &stores, *id).await?;
    let app = stores.github.github_app(*id).await.map_err(|e| refusal(&e))?;
    let (Some(seal), Some(app)) = (seal.as_ref(), &app) else {
        return Ok(Json(GitHub {
            ready: seal.is_some(),
            app: app.as_ref().map(body),
            checks: Vec::new(),
            accounts: Vec::new(),
        }));
    };
    let (checks, accounts) = api.check(seal, app).await;
    Ok(Json(GitHub { ready: true, app: Some(body(app)), checks, accounts }))
}

fn body(app: &bento_domain::GitHubApp) -> GitHubApp {
    let url = format!("{WEB}/apps/{}", app.slug);
    GitHubApp {
        name: app.name.clone(),
        install_url: format!("{url}/installations/new"),
        url,
        created_at: date(app.created_at),
    }
}

/// Start to connect GitHub
///
/// Admins only. Gives a page to open in a browser, which leads to GitHub with the app filled in: once made there, GitHub
/// gives its keys to Bento, then asks which repositories it may read.
#[utoipa::path(tag = "github", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Where to start", body = GitHubSetup),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 409, description = "Already connected, or the instance has no `server.instance_key`", body = Problem),
    (status = 422, description = "Not the name of an organization", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/github/setup")]
pub async fn set_up_github(
    req: HttpRequest,
    stores: Data<Stores>,
    seal: Data<Option<Seal>>,
    id: Path<WorkspaceId>,
    sent: Json<NewGitHubApp>,
) -> Answer<GitHubSetup> {
    let workspace = admin(&req, &stores, *id).await?;
    let language = super::signed_in(&req, &stores).await?.language;
    let organization =
        sent.into_inner().organization.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty());
    if organization.as_deref().is_some_and(|name| !rules::valid_github_login(name)) {
        return Err(Refusal::invalid(rules::GITHUB_LOGIN_INVALID));
    }
    let Some(seal) = seal.as_ref() else { return Err(Refusal::new(StatusCode::CONFLICT, NOT_READY)) };
    if stores.github.github_app(*id).await.map_err(|e| refusal(&e))?.is_some() {
        return Err(Refusal::new(StatusCode::CONFLICT, TAKEN));
    }
    let setup = Setup {
        github_workspace: id.0,
        member: workspace.member.0,
        organization,
        language,
        until: Utc::now().timestamp().saturating_add(SETUP_SECONDS),
    };
    let state = setup.seal(seal).ok_or_else(|| Refusal::failed(&StoreError::backend("seal")))?;
    Ok(Json(GitHubSetup { url: format!("{}/api/v1/github/new?state={state}", base()) }))
}

/// Disconnect GitHub
///
/// Admins only. Bento forgets the keys of the app, and reads nothing more. The app stays on GitHub, where its owner can
/// delete it, and the issues stay in Bento.
#[utoipa::path(tag = "github", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 204, description = "Disconnected"),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace, or not connected", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/github")]
pub async fn disconnect_github(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
) -> Result<HttpResponse, Refusal> {
    let workspace = admin(&req, &stores, *id).await?;
    stores.github.disconnect_github(*id, workspace.member).await.map_err(|e| refusal(&e))?;
    Ok(HttpResponse::NoContent().finish())
}

/// What the browser comes with, from Bento and then from GitHub.
#[derive(Deserialize)]
pub struct Coming {
    #[serde(default)]
    state: String,
    #[serde(default)]
    code: String,
}

/// Open the page that leads to GitHub
///
/// For a browser, at the address that starting gives. It names the workspace, and its button sends the app to make to
/// GitHub.
#[utoipa::path(tag = "github", params(("state" = String, Query, description = "What starting gave")), responses(
    (status = 200, description = "The page", content_type = "text/html"),
    (status = 400, description = "Too old, or not from Bento: a page that says so", content_type = "text/html"),
), security(()))]
#[get("/api/v1/github/new")]
pub async fn new_github_app(stores: Data<Stores>, seal: Data<Option<Seal>>, query: Query<Coming>) -> HttpResponse {
    let setup = seal.as_ref().as_ref().and_then(|seal| Setup::open(seal, &query.state));
    let Some(setup) = setup else { return problem(None, "github.expired") };
    let Some(workspace) = setup.workspace(&stores).await else {
        return problem(setup.language.as_deref(), "github.expired");
    };
    let base = base();
    let hook = format!("{base}/api/v1/github/webhooks/{}", workspace.id);
    let hook = url_problem(&base).is_none().then_some(hook);
    let manifest = github::manifest(&workspace.name, &base, hook.as_deref()).to_string();
    // Checked when it was given: letters, digits and hyphens.
    let at = setup.organization.map_or_else(String::new, |name| format!("/organizations/{name}"));
    let language = setup.language.as_deref();
    let say = |key: &str| escape(&words::text(language, key, &[("workspace", &workspace.name)]));
    let form = format!(
        r#"<p>{}</p><form method="post" action="{WEB}{at}/settings/apps/new?state={}">
<input type="hidden" name="manifest" value="{}"><button>{}</button></form>"#,
        say("github.what"),
        // It opened: only the letters of base64.
        query.state,
        escape(&manifest),
        say("github.continue"),
    );
    page(StatusCode::OK, language, &say("github.title"), &form)
}

/// Come back from GitHub
///
/// Where GitHub sends the browser once the app is made. Bento trades the code for the keys of the app, then sends the
/// browser to choose its repositories.
#[utoipa::path(tag = "github", params(
    ("code" = String, Query, description = "What GitHub trades for the app, once"),
    ("state" = String, Query, description = "What starting gave"),
), responses(
    (status = 303, description = "To GitHub, to choose the repositories"),
    (status = 400, description = "It did not work: a page that says why", content_type = "text/html"),
), security(()))]
#[get("/api/v1/github/callback")]
pub async fn github_app_made(
    stores: Data<Stores>,
    seal: Data<Option<Seal>>,
    api: Data<github::GitHub>,
    query: Query<Coming>,
) -> HttpResponse {
    let Some(seal) = seal.as_ref() else { return problem(None, "github.expired") };
    let Some(setup) = Setup::open(seal, &query.state) else { return problem(None, "github.expired") };
    let language = setup.language.as_deref();
    let Some(workspace) = setup.workspace(&stores).await else { return problem(language, "github.expired") };
    // It goes in a path of GitHub's.
    if !(1..=100).contains(&query.code.len()) || !query.code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return problem(language, "github.refused");
    }
    // Before the code is spent: a second app would stay on GitHub for nothing.
    if !matches!(stores.github.github_app(workspace.id).await, Ok(None)) {
        return problem(language, "github.taken");
    }
    let Ok(made) = api.convert(&query.code).await else { return problem(language, "github.refused") };
    let sealed_secret = match made.webhook_secret.filter(|_| url_problem(&base()).is_none()) {
        None => None,
        Some(secret) => match seal.seal(secret.as_bytes()) {
            None => return problem(language, "github.refused"),
            sealed => sealed,
        },
    };
    let Some(sealed_key) = seal.seal(made.pem.as_bytes()) else { return problem(language, "github.refused") };
    let app = bento_domain::GitHubApp {
        app_id: made.id,
        slug: made.slug,
        name: made.name,
        sealed_key,
        sealed_secret,
        created_at: Utc::now(),
    };
    match stores.github.connect_github(workspace.id, workspace.member, &app).await {
        Ok(()) => HttpResponse::SeeOther()
            .insert_header((LOCATION, body(&app).install_url))
            .insert_header((CACHE_CONTROL, "no-store"))
            .finish(),
        Err(StoreError::Conflict(_)) => problem(language, "github.taken"),
        Err(e) => {
            tracing::error!(error = ?e, "cannot keep a GitHub App");
            problem(language, "github.refused")
        }
    }
}

/// Hear from GitHub
///
/// Where GitHub sends what happens to the app of a workspace, signed with the secret of the app.
#[utoipa::path(tag = "github", params(("id" = String, Path, description = "Id of the workspace")), request_body(
    description = "What happened, as GitHub writes it", content_type = "application/json", content = serde_json::Value
), responses(
    (status = 204, description = "Heard"),
    (status = 401, description = "Not signed with the secret of the app", body = Problem),
    (status = 404, description = "This workspace hears nothing from GitHub", body = Problem),
), security(()))]
#[post("/api/v1/github/webhooks/{id}")]
pub async fn hear_github(
    req: HttpRequest,
    stores: Data<Stores>,
    seal: Data<Option<Seal>>,
    api: Data<github::GitHub>,
    id: Path<WorkspaceId>,
    sent: Bytes,
) -> Result<HttpResponse, Refusal> {
    let app = stores.github.github_app(*id).await.map_err(|e| refusal(&e))?;
    let sealed = app.and_then(|app| app.sealed_secret).ok_or_else(not_found)?;
    let secret = seal.as_ref().as_ref().and_then(|seal| seal.open(&sealed)).ok_or_else(not_found)?;
    let header = req.headers().get("X-Hub-Signature-256").and_then(|value| value.to_str().ok()).unwrap_or_default();
    if !github::signed_by(&secret, header, &sent) {
        return Err(Refusal::new(StatusCode::UNAUTHORIZED, "This is not signed with the secret of the app."));
    }
    // What it says is not read, but what it is about: the repository is read again from where it was.
    let about = serde_json::from_slice::<serde_json::Value>(&sent).unwrap_or_default();
    if let Some(name) = about.pointer("/repository/full_name").and_then(serde_json::Value::as_str)
        && stores.github.hurry_github_sync(*id, name).await.map_err(|e| refusal(&e))?
    {
        api.due.notify_one();
    }
    Ok(HttpResponse::NoContent().finish())
}

/// Read what comes from GitHub into a project
#[utoipa::path(tag = "github", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("project" = String, Path, description = "Id of the project"),
), responses(
    (status = 200, description = "Its repositories that were asked for, and how each goes", body = ProjectGitHub),
    (status = 404, description = "No such project", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/projects/{project}/github")]
pub async fn read_project_github(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectId)>,
) -> Answer<ProjectGitHub> {
    let (id, project) = path.into_inner();
    super::signed_in(&req, &stores).await?;
    syncs(&stores, &own_workspace(&req, &stores, id).await?, project).await
}

async fn syncs(stores: &Stores, workspace: &Workspace, id: ProjectId) -> Answer<ProjectGitHub> {
    let (project, ..) = visible(stores, workspace, id).await?;
    let connected = stores.github.github_app(workspace.id).await.map_err(|e| refusal(&e))?.is_some();
    let all = stores.github.github_syncs(workspace.id, id).await.map_err(|e| refusal(&e))?;
    let syncs = all.into_iter().filter_map(|sync| {
        let of = |address: &&String| {
            github_sync::name(address).is_some_and(|name| name.eq_ignore_ascii_case(&sync.repository))
        };
        // Taken off the project: it stops at the next reading.
        let address = project.details.repositories.iter().find(of)?.clone();
        Some(sync_body(address, sync))
    });
    Ok(Json(ProjectGitHub { connected, syncs: syncs.collect() }))
}

fn sync_body(address: String, sync: bento_domain::GitHubSync) -> GitHubSync {
    use bento_domain::{GitHubSyncProblem as Why, GitHubSyncStatus as Status};
    GitHubSync {
        address,
        repository: sync.repository,
        team: sync.team.to_string(),
        follow: sync.follow,
        status: match sync.status {
            Status::Waiting => GitHubSyncStatus::Waiting,
            Status::Running => GitHubSyncStatus::Running,
            Status::Done => GitHubSyncStatus::Done,
            Status::Failed => GitHubSyncStatus::Failed,
        },
        problem: sync.problem.map(|why| match why {
            Why::NoAccess => GitHubSyncProblem::NoAccess,
            Why::Unreachable => GitHubSyncProblem::Unreachable,
            Why::Team => GitHubSyncProblem::Team,
            Why::Failed => GitHubSyncProblem::Failed,
        }),
        total: sync.total,
        issues: sync.issues,
        skipped: sync.skipped,
        read_at: sync.read_at.map(date),
    }
}

/// Bring the issues of a repository into a project
///
/// Admins only. Reads its issues and their comments, open or closed, in the background: once, or for good with
/// `follow`. Asked again, it changes what changed on GitHub since, and brings nothing twice. Nothing is written on GitHub.
#[utoipa::path(tag = "github", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("project" = String, Path, description = "Id of the project"),
), responses(
    (status = 200, description = "Started", body = ProjectGitHub),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such project", body = Problem),
    (status = 409, description = "The workspace is not connected to GitHub, its app does not see the repository, or another project has it", body = Problem),
    (status = 422, description = "Not a repository of the project on github.com, or not one of its teams", body = Problem),
    (status = 502, description = "GitHub did not answer", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/projects/{project}/github")]
pub async fn start_github_sync(
    req: HttpRequest,
    stores: Data<Stores>,
    seal: Data<Option<Seal>>,
    api: Data<github::GitHub>,
    path: Path<(WorkspaceId, ProjectId)>,
    sent: Json<NewGitHubSync>,
) -> Answer<ProjectGitHub> {
    let (id, project) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    let (found, ..) = visible(&stores, &workspace, project).await?;
    let name = github_sync::name(&sent.address).filter(|_| found.details.repositories.contains(&sent.address));
    let name = name.ok_or_else(|| Refusal::invalid("This is not a repository of the project on github.com."))?;
    let team = match &sent.team {
        Some(team) => found.details.teams.iter().find(|known| known.to_string() == *team),
        None => found.details.teams.first(),
    };
    let team: TeamId = *team.ok_or_else(|| Refusal::invalid("This is not a team of the project."))?;
    let conflict = |words: &str| Refusal::new(StatusCode::CONFLICT, words);
    let app = stores.github.github_app(id).await.map_err(|e| refusal(&e))?;
    let (Some(app), Some(seal)) = (app, seal.as_ref()) else {
        return Err(conflict("This workspace is not connected to GitHub yet."));
    };
    let repository = api.repository(seal, &app, &name).await.map_err(|problem| match problem {
        github::Problem::Unknown => {
            conflict("The GitHub App of this workspace cannot read the issues of this repository.")
        }
        github::Problem::Refused(_) | github::Problem::Silent => {
            Refusal::new(StatusCode::BAD_GATEWAY, "GitHub did not answer. Try again in a moment.")
        }
    })?;
    let new = bento_domain::NewGitHubSync { project, team, repository, follow: sent.follow };
    stores.github.start_github_sync(id, workspace.member, &new).await.map_err(|e| match e {
        StoreError::Conflict(_) => conflict("The issues of this repository already go to another project."),
        e => refusal(&e),
    })?;
    api.due.notify_one();
    syncs(&stores, &workspace, project).await
}

#[derive(Deserialize)]
pub struct Stopped {
    /// Left out, it is no repository: who asks is looked at first.
    #[serde(default)]
    address: String,
}

/// Stop bringing the issues of a repository
///
/// Admins only. The issues that came stay.
#[utoipa::path(tag = "github", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("project" = String, Path, description = "Id of the project"),
    ("address" = String, Query, description = "The one of the project"),
), responses(
    (status = 200, description = "Stopped", body = ProjectGitHub),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such project, or it was not asked for", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/projects/{project}/github")]
pub async fn stop_github_sync(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectId)>,
    query: Query<Stopped>,
) -> Answer<ProjectGitHub> {
    let (id, project) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    let name = github_sync::name(&query.address).ok_or_else(not_found)?;
    stores.github.stop_github_sync(id, workspace.member, project, &name).await.map_err(|e| refusal(&e))?;
    syncs(&stores, &workspace, project).await
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn problem(language: Option<&str>, key: &str) -> HttpResponse {
    let say = |key: &str| escape(&words::text(language, key, &[]));
    let back = format!(r#"<p>{}</p><p><a href="/settings/github">{}</a></p>"#, say(key), say("github.back"));
    page(StatusCode::BAD_REQUEST, language, &say("github.failed"), &back)
}

/// A page of its own, for a browser that is not in the app. `title` and `inside` are HTML.
fn page(status: StatusCode, language: Option<&str>, title: &str, inside: &str) -> HttpResponse {
    let language = words::known(language).unwrap_or("en");
    let html = format!(
        r#"<!DOCTYPE html><html lang="{language}"><head><meta charset="utf-8"><title>{title} · Bento</title>
<meta name="viewport" content="width=device-width,initial-scale=1"><style>
:root{{color-scheme:light dark}}
body{{font:15px/1.5 system-ui,sans-serif;max-width:28rem;margin:18vh auto 0;padding:0 1.5rem}}
h1{{font-size:1.25rem;font-weight:600}}
button{{font:inherit;font-weight:500;padding:.5rem 1rem;border-radius:.5rem;border:1px solid;cursor:pointer}}
</style></head><body><main><h1>{title}</h1>{inside}</main></body></html>"#
    );
    HttpResponse::build(status)
        .insert_header((CONTENT_TYPE, "text/html; charset=utf-8"))
        .insert_header((CACHE_CONTROL, "no-store"))
        .insert_header((
            "Content-Security-Policy",
            format!(
                "default-src 'none'; style-src 'unsafe-inline'; form-action {WEB}; base-uri 'none'; frame-ancestors 'none'"
            ),
        ))
        .body(html)
}
