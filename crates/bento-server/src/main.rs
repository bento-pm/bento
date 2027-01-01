mod api;
// The accounts, workspaces and storage keep the style they were written in.
#[rustfmt::skip]
mod auth;
mod config;
mod device;
mod export;
mod github;
mod github_sync;
mod images;
mod jobs;
mod limits;
#[rustfmt::skip]
mod mail;
mod metrics;
mod notify_mail;
mod openapi;
mod reference;
#[rustfmt::skip]
mod storage;
mod suggest;
mod two_factor;
mod webhooks;
mod words;
#[rustfmt::skip]
mod workspace;

use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use actix_files::{Files, NamedFile};
use actix_web::dev::{HttpServiceFactory, Service};
use actix_web::http::header::{CACHE_CONTROL, HeaderValue};
use actix_web::middleware::{Compress, DefaultHeaders};
use actix_web::web::{Data, get, scope};
use actix_web::{App, HttpServer, Responder};
use bento_domain::GroupRules;
use bento_domain::ports::{
    AccountStore, AgentSessionStore, AgentStore, ApiKeyStore, AttachmentStore, ChangeLog, CommentStore, CycleStore,
    DocStore, DocumentStore, EventStore, ExportStore, ExtensionStore, GitHubStore, IdentityStore, InboxStore,
    InitiativeStore, InstanceStore, IssueStore, IssueTemplateStore, LabelStore, LinkStore, MemberStore, MergeRuleStore,
    OAuthStore, OpenIdClient, ProjectStore, ProjectUpdateStore, RecurringTaskStore, ReviewStore, RunnerStore,
    SavedViewStore, SearchStore, SuggestionStore, TeamStore, WebhookStore, WorkspaceStore,
};
use bento_oidc::OpenId;
use bento_postgres::Postgres;
use utoipa_actix_web::AppExt;

use crate::api::live::Live;
use crate::config::{Config, PUBLIC_URL};

/// What the handlers need from the database, and from the identity providers.
pub struct Stores {
    pub accounts: Arc<dyn AccountStore>,
    pub workspaces: Arc<dyn WorkspaceStore>,
    pub members: Arc<dyn MemberStore>,
    pub inbox: Arc<dyn InboxStore>,
    pub teams: Arc<dyn TeamStore>,
    pub issues: Arc<dyn IssueStore>,
    pub comments: Arc<dyn CommentStore>,
    pub attachments: Arc<dyn AttachmentStore>,
    pub links: Arc<dyn LinkStore>,
    pub reviews: Arc<dyn ReviewStore>,
    pub merge_rules: Arc<dyn MergeRuleStore>,
    pub labels: Arc<dyn LabelStore>,
    pub views: Arc<dyn SavedViewStore>,
    pub projects: Arc<dyn ProjectStore>,
    pub project_updates: Arc<dyn ProjectUpdateStore>,
    pub initiatives: Arc<dyn InitiativeStore>,
    pub docs: Arc<dyn DocStore>,
    pub search: Arc<dyn SearchStore>,
    pub cycles: Arc<dyn CycleStore>,
    pub recurring: Arc<dyn RecurringTaskStore>,
    pub templates: Arc<dyn IssueTemplateStore>,
    pub events: Arc<dyn EventStore>,
    pub changes: Arc<dyn ChangeLog>,
    pub documents: Arc<dyn DocumentStore>,
    pub instance: Arc<dyn InstanceStore>,
    pub identities: Arc<dyn IdentityStore>,
    pub keys: Arc<dyn ApiKeyStore>,
    pub oauth: Arc<dyn OAuthStore>,
    pub webhooks: Arc<dyn WebhookStore>,
    pub github: Arc<dyn GitHubStore>,
    pub exports: Arc<dyn ExportStore>,
    pub agents: Arc<dyn AgentStore>,
    pub sessions: Arc<dyn AgentSessionStore>,
    pub runners: Arc<dyn RunnerStore>,
    pub extensions: Arc<dyn ExtensionStore>,
    pub suggestions: Arc<dyn SuggestionStore>,
    pub openid: Arc<dyn OpenIdClient>,
}

impl Stores {
    /// All of them on one database.
    fn on(postgres: &Arc<Postgres>, openid: Arc<dyn OpenIdClient>) -> Self {
        Self {
            accounts: postgres.clone(),
            workspaces: postgres.clone(),
            members: postgres.clone(),
            inbox: postgres.clone(),
            teams: postgres.clone(),
            issues: postgres.clone(),
            comments: postgres.clone(),
            attachments: postgres.clone(),
            links: postgres.clone(),
            reviews: postgres.clone(),
            merge_rules: postgres.clone(),
            labels: postgres.clone(),
            views: postgres.clone(),
            projects: postgres.clone(),
            project_updates: postgres.clone(),
            initiatives: postgres.clone(),
            docs: postgres.clone(),
            search: postgres.clone(),
            cycles: postgres.clone(),
            recurring: postgres.clone(),
            templates: postgres.clone(),
            events: postgres.clone(),
            changes: postgres.clone(),
            documents: postgres.clone(),
            instance: postgres.clone(),
            identities: postgres.clone(),
            keys: postgres.clone(),
            oauth: postgres.clone(),
            webhooks: postgres.clone(),
            github: postgres.clone(),
            exports: postgres.clone(),
            agents: postgres.clone(),
            sessions: postgres.clone(),
            runners: postgres.clone(),
            extensions: postgres.clone(),
            suggestions: postgres.clone(),
            openid,
        }
    }
}

/// Where the client compiled for the browser is.
struct WebDir(PathBuf);

/// The page that starts the client, which then opens the screen its URL names.
/// It names the current build, so browsers ask for it each time.
async fn client_page(dir: Data<WebDir>) -> std::io::Result<impl Responder> {
    let page = NamedFile::open(dir.0.join("index.html"))?;
    Ok(page.customize().insert_header((CACHE_CONTROL, "no-cache")))
}

/// Each build of the client has its own folder, so browsers keep it for good.
const FOREVER: &str = "public, max-age=31536000, immutable";
/// The fonts and icons keep their URLs from one release to the next.
const A_WEEK: &str = "public, max-age=604800";

/// The files of a folder, as compressed as `scripts/app-web --split` made them, kept by browsers for `cache`.
fn static_files(at: &str, dir: PathBuf, cache: &'static str) -> impl HttpServiceFactory + use<> {
    scope(at)
        .wrap_fn(move |req, files| {
            let answer = files.call(req);
            async move {
                let mut answer = answer.await?;
                // Not on a 404: the file may be there after an update.
                if answer.status().is_success() {
                    answer.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static(cache));
                }
                Ok(answer)
            }
        })
        .service(Files::new("", dir).try_compressed())
}

/// Rune compiles WebAssembly, and draws diagrams and math in workers it makes from blobs.
const CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval' blob:; worker-src 'self' blob:; \
     style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
     object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

#[actix_web::main]
async fn main() -> Result<(), Box<dyn Error>> {
    if std::env::args().nth(1).as_deref() == Some("dump-spec") {
        println!("{}", openapi::document().to_pretty_json()?);
        return Ok(());
    }
    if let Err(e) = dotenvy::dotenv()
        && !e.not_found()
    {
        return Err(e.into());
    }
    tracing_subscriber::fmt().with_target(false).init();

    let file = std::env::var_os("BENTO_CONFIG").map_or_else(|| PathBuf::from("bento.toml"), PathBuf::from);
    let config = Config::load(&file, std::env::vars().collect())?;
    if std::env::args().nth(1).as_deref() == Some("health") {
        return health(config.server.port).await;
    }
    PUBLIC_URL.get_or_init(|| config.server.public_url);

    let postgres = Arc::new(Postgres::connect(&config.database.url).await?);
    let stores = Data::new(Stores::on(&postgres, Arc::new(OpenId::new()?)));
    auth::ensure_admin(&stores).await?;
    if std::env::args().nth(1).as_deref() == Some("reset-password") {
        return reset_password(&stores, std::env::args().nth(2)).await;
    }
    if std::env::args().nth(1).as_deref() == Some("remove-two-factor") {
        return remove_two_factor(&stores, std::env::args().nth(2)).await;
    }
    workspace::ensure(&stores, &config.workspace).await?;
    let files = Data::new(storage::Storage::start(stores.instance.as_ref()).await?);
    tokio::spawn(jobs::purge(stores.clone(), files.clone(), config.retention));
    let exports = Data::new(export::ExportQueue::default());
    tokio::spawn(export::run(stores.clone(), files.clone(), exports.clone()));
    let seal = config.server.instance_key.as_deref().map(webhooks::Seal::new).transpose()?;
    let allowed = webhooks::Allowed::new(&config.server.webhook_private_networks);
    let groups: Data<Vec<GroupRules>> = Data::new(config.provider.into_iter().map(Into::into).collect());
    let live = Data::new(Live::new());
    match &seal {
        Some(seal) => {
            let sender = webhooks::Sender::new(allowed.clone())?;
            tokio::spawn(webhooks::deliver(postgres, sender, seal.clone(), live.hear()));
        }
        None => tracing::warn!("server.instance_key is not set: webhooks cannot be made, and none are sent"),
    }
    tokio::spawn(suggest::run(stores.clone(), seal.clone()));
    let seal = Data::new(seal);
    let allowed = Data::new(allowed);
    let github = Data::new(github::GitHub::new()?);
    tokio::spawn(github_sync::run(stores.clone(), seal.clone(), github.clone()));
    tokio::spawn(jobs::empty_trash(stores.clone(), files.clone()));
    tokio::spawn(jobs::roll_cycles(stores.clone()));
    tokio::spawn(jobs::alert_slas(stores.clone()));
    tokio::spawn(jobs::wake_snoozed(stores.clone()));
    tokio::spawn(jobs::release_sessions(stores.clone()));
    tokio::spawn(jobs::read_extensions(stores.clone()));
    tokio::spawn(jobs::fire_recurring(stores.recurring.clone()));
    let mail = Data::new(mail::Mail::start(stores.instance.as_ref()).await?);
    tokio::spawn(jobs::mail_notifications(stores.clone(), mail.clone()));
    let limiter = Data::new(limits::Limiter::default());
    tokio::spawn({
        let (live, changes) = (live.clone(), stores.changes.clone());
        async move { live.follow(changes).await }
    });

    let reference = Data::new(reference::Reference::new(&openapi::document()));
    let metrics_token = Data::new(metrics::Token(config.server.metrics_token.filter(|t| !t.is_empty())));
    let (assets_dir, web_dir) = (config.server.assets_dir, config.server.web_dir);
    tracing::info!("bento listening on 0.0.0.0:{}", config.server.port);
    HttpServer::new(move || {
        let headers = DefaultHeaders::new()
            .add(("X-Frame-Options", "DENY"))
            .add(("X-Content-Type-Options", "nosniff"))
            .add(("Referrer-Policy", "strict-origin-when-cross-origin"))
            .add(("Content-Security-Policy", CSP));
        App::new()
            .into_utoipa_app()
            .configure(openapi::routes)
            .into_app()
            .app_data(stores.clone())
            .app_data(files.clone())
            .app_data(mail.clone())
            .app_data(limiter.clone())
            .app_data(live.clone())
            .app_data(reference.clone())
            .app_data(seal.clone())
            .app_data(allowed.clone())
            .app_data(github.clone())
            .app_data(groups.clone())
            .app_data(exports.clone())
            .configure(reference::routes)
            .app_data(metrics_token.clone())
            .service(metrics::scrape)
            .configure(api::mcp::routes)
            .configure(api::oauth::routes)
            .app_data(Data::new(WebDir(web_dir.clone())))
            .wrap(headers)
            .wrap(Compress::default())
            .wrap_fn(metrics::track)
            .service(static_files("/assets", assets_dir.clone(), A_WEEK))
            .service(static_files("/app", web_dir.join("app"), FOREVER))
            .service(auth::avatar_file)
            .service(workspace::icon_file)
            // The screens of the client have their own URLs, and no file there.
            .route("/", get().to(client_page))
            .route("/login", get().to(client_page))
            .route("/oauth/consent", get().to(client_page))
            .route("/invite/{token}", get().to(client_page))
            .route("/forgot-password", get().to(client_page))
            .route("/reset-password/{token}", get().to(client_page))
            .route("/confirm-email/{token}", get().to(client_page))
            .route("/sign-up", get().to(client_page))
            .route("/link-account", get().to(client_page))
            .route("/sign-up/{token}", get().to(client_page))
            .route("/my-issues/created", get().to(client_page))
            .route("/{workspace}/team/{key}", get().to(client_page))
            .route("/{workspace}/view/{id}", get().to(client_page))
            .route("/inbox", get().to(client_page))
            .route("/needs-you", get().to(client_page))
            .route("/projects", get().to(client_page))
            .route("/initiatives", get().to(client_page))
            .route("/docs", get().to(client_page))
            .route("/search", get().to(client_page))
            .route("/{workspace}/initiative/{id}", get().to(client_page))
            .route("/{workspace}/doc/{id}", get().to(client_page))
            .route("/{workspace}/team/{key}/cycles", get().to(client_page))
            .route("/{workspace}/team/{key}/insights", get().to(client_page))
            .route("/{workspace}/team/{key}/cycle/{number}", get().to(client_page))
            .route("/{workspace}/project/{id}", get().to(client_page))
            .route("/{workspace}/project/{id}/issues", get().to(client_page))
            .route("/{workspace}/issue/{identifier}", get().to(client_page))
            .route("/{workspace}/issue/{identifier}/review", get().to(client_page))
            .route("/{workspace}/people/{member}", get().to(client_page))
            .route("/{workspace}/people/{member}/{tab}", get().to(client_page))
            .route("/settings{path:(/.*)?}", get().to(client_page))
    })
    // WebSockets never end by themselves, and Docker kills after 10 seconds.
    .shutdown_timeout(5)
    .bind(("0.0.0.0", config.server.port))?
    .run()
    .await?;
    Ok(())
}

/// `bento health`: asks this server's `/health`, for the image's HEALTHCHECK, which has no curl to do it.
async fn health(port: u16) -> Result<(), Box<dyn Error>> {
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(3)).build()?;
    client.get(format!("http://127.0.0.1:{port}/health")).send().await?.error_for_status()?;
    Ok(())
}

/// `bento reset-password <email>`: prints a link to choose a new password, for a server that sends no email.
async fn reset_password(stores: &Stores, email: Option<String>) -> Result<(), Box<dyn Error>> {
    let email = email.ok_or("usage: bento reset-password <email>")?.trim().to_lowercase();
    let token = auth::random_token();
    if stores.accounts.ask_reset(&email, &auth::sha256(&token)).await?.is_none() {
        return Err(format!("no account signs in with a password as {email}").into());
    }
    println!("{}\nOpen it within 30 minutes to choose a new password. It works once.", api::mail::reset_link(&token));
    Ok(())
}

/// `bento remove-two-factor <email>`: for someone who lost both their phone and their recovery codes.
async fn remove_two_factor(stores: &Stores, email: Option<String>) -> Result<(), Box<dyn Error>> {
    let email = email.ok_or("usage: bento remove-two-factor <email>")?.trim().to_lowercase();
    let Some(account) = stores.accounts.credentials(&email).await? else {
        return Err(format!("no account signs in with a password as {email}").into());
    };
    stores.accounts.remove_two_factor(account.user).await?;
    println!("{email} signs in with their password alone.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use actix_web::http::header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE};
    use actix_web::test::{TestRequest, call_service, init_service, read_body};

    use super::*;

    #[actix_web::test]
    async fn the_client_is_sent_as_it_was_compressed_and_kept_for_good() {
        let dir = tempfile::tempdir().unwrap();
        let build = dir.path().join("app/0123");
        std::fs::create_dir_all(&build).unwrap();
        std::fs::write(build.join("app_bg.wasm"), "plain").unwrap();
        std::fs::write(build.join("app_bg.wasm.br"), "compressed").unwrap();
        std::fs::write(dir.path().join("index.html"), "page").unwrap();
        std::fs::create_dir_all(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("assets/font.woff2"), "font").unwrap();
        let app = init_service(
            App::new()
                .app_data(Data::new(WebDir(dir.path().into())))
                .wrap(Compress::default())
                .service(static_files("/assets", dir.path().join("assets"), A_WEEK))
                .service(static_files("/app", dir.path().join("app"), FOREVER))
                .route("/", get().to(client_page)),
        )
        .await;
        let ask = |path: &str, encoding: &str| {
            TestRequest::with_uri(path).insert_header((ACCEPT_ENCODING, encoding)).to_request()
        };

        let wasm = call_service(&app, ask("/app/0123/app_bg.wasm", "gzip, deflate, br, zstd")).await;
        assert_eq!(wasm.headers().get(CONTENT_ENCODING).unwrap(), "br");
        assert_eq!(wasm.headers().get(CONTENT_TYPE).unwrap(), "application/wasm");
        assert_eq!(wasm.headers().get(CACHE_CONTROL).unwrap(), "public, max-age=31536000, immutable");
        assert_eq!(read_body(wasm).await, "compressed");

        let wasm = call_service(&app, ask("/app/0123/app_bg.wasm", "identity")).await;
        assert_eq!(read_body(wasm).await, "plain");

        let gone = call_service(&app, ask("/app/4567/app_bg.wasm", "br")).await;
        assert_eq!((gone.status().as_u16(), gone.headers().get(CACHE_CONTROL)), (404, None));

        let font = call_service(&app, ask("/assets/font.woff2", "br")).await;
        assert_eq!(font.headers().get(CACHE_CONTROL).unwrap(), "public, max-age=604800");

        let page = call_service(&app, ask("/", "identity")).await;
        assert_eq!(page.headers().get(CACHE_CONTROL).unwrap(), "no-cache");
    }
}
