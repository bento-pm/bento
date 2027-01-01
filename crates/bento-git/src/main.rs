//! `bento-git`: the service between forges and Bento (#188, ADR-0021). It listens to the webhooks of the repositories it
//! is given, and every few minutes reads their open merge requests again; it writes to Bento through the public API,
//! as one key, like any integration. Bento runs the same without it. It can also keep a repository's issues and a
//! project's in sync (#190): Bento then sends it its changes, at `/bento`.

mod config;
mod forge;
mod forgejo;
mod github;
mod gitlab;
mod marks;
mod sync;
mod track;

use std::path::PathBuf;
use std::time::Duration;

use actix_web::web::{Bytes, Data, ServiceConfig, scope};
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, get, post};

use crate::config::{Config, ForgeKind};
use crate::forge::{Forge, Issues, Told};
use crate::track::{Bento, Sdk, track};

/// How people call a forge.
pub fn name(provider: bento_sdk::types::LinkProvider) -> &'static str {
    use bento_sdk::types::LinkProvider;
    match provider {
        LinkProvider::Github => "GitHub",
        LinkProvider::Gitlab => "GitLab",
        LinkProvider::Forgejo => "Forgejo",
        _ => "the forge",
    }
}

/// A repository, its forge, and the project its issues are synced with.
pub struct Repo {
    pub name: String,
    pub forge: Box<dyn Forge>,
    /// What the address of its merge requests starts with.
    pub address: String,
    /// How to merge there, when it may.
    pub merge: Option<config::Method>,
    pub sync: Option<sync::Mirror>,
}

pub struct Service {
    pub bento: Box<dyn Bento>,
    pub repos: Vec<Repo>,
    /// What Bento's webhook is signed with.
    pub bento_secret: Option<String>,
    /// The membership `bento-git` writes as: its own changes are not synced back.
    pub me: String,
    /// One merge request at a time: a webhook and the pass must not both merge it.
    pub one: tokio::sync::Mutex<()>,
}

impl Service {
    async fn track(&self, repo: &Repo, mr: &forge::MergeRequest) -> Result<(), track::TrackError> {
        let _one = self.one.lock().await;
        track(self.bento.as_ref(), repo.forge.as_ref(), mr, repo.merge).await.map(drop)
    }

    /// Merges what someone just asked for.
    async fn merge_asked(&self, url: &str) {
        let of = |repo: &&Repo| url.to_lowercase().starts_with(&repo.address);
        let number = url.trim_end_matches('/').rsplit('/').next().and_then(|n| n.parse().ok());
        let Some((repo, number)) = self.repos.iter().find(of).zip(number) else { return };
        let done = match repo.forge.merge_request(number).await {
            Ok(mr) => self.track(repo, &mr).await,
            Err(e) => Err(e.into()),
        };
        if let Err(e) = done {
            tracing::warn!(url, error = %e, "could not merge; the next pass tries again");
        }
    }

    /// Acts on what a verified webhook told.
    async fn told(&self, repo: &Repo, told: Told) {
        let result = match told {
            Told::MergeRequest(mr) => self.track(repo, &mr).await,
            Told::Ci { sha } => self.ci_moved(repo, &sha).await,
            Told::Issue { number, by, fields } => match &repo.sync {
                Some(sync) if by != sync.me_forge => sync.forge_changed(number, &fields).await,
                _ => Ok(()),
            },
            Told::Comment { number, by } => match &repo.sync {
                Some(sync) if by != sync.me_forge => sync.forge_changed(number, &[]).await,
                _ => Ok(()),
            },
            Told::Other => Ok(()),
        };
        if let Err(e) = result {
            tracing::warn!(repository = %repo.name, error = %e, "a webhook could not be followed; the next pass catches up");
        }
    }

    /// The merge requests whose head is this commit show its new CI.
    async fn ci_moved(&self, repo: &Repo, sha: &str) -> Result<(), track::TrackError> {
        for mr in repo.forge.open_merge_requests().await?.iter().filter(|mr| mr.sha == sha) {
            self.track(repo, mr).await?;
        }
        Ok(())
    }

    /// Reads every open merge request again.
    // shortcut: one that was merged or closed while a webhook was lost stays open in Bento until the next event on
    // it; read the recently closed ones too if that shows.
    async fn reconcile(&self) {
        tracing::info!("pass started");
        for repo in &self.repos {
            let open = match repo.forge.open_merge_requests().await {
                Ok(open) => open,
                Err(e) => {
                    tracing::warn!(repository = %repo.name, error = %e, "cannot list the merge requests");
                    continue;
                }
            };
            for mr in &open {
                if let Err(e) = self.track(repo, mr).await {
                    tracing::warn!(repository = %repo.name, number = mr.number, error = %e, "cannot link a merge request");
                }
            }
        }
        tracing::info!("merge requests read again");
        for sync in self.repos.iter().filter_map(|repo| repo.sync.as_ref()) {
            sync.reconcile().await;
        }
        tracing::info!("pass done");
    }

    /// Links the merge requests merged before, of these repositories: each with its commits, none completes an issue.
    /// `pause` after each one linked keeps it under the limits of the forges.
    async fn backfill(&self, names: &[String], pause: Duration) -> Result<(), track::TrackError> {
        for repo in self.repos.iter().filter(|repo| names.iter().any(|name| name.eq_ignore_ascii_case(&repo.name))) {
            let mut linked = 0usize;
            for page in 1.. {
                let Some(merged) = patient(|| async { Ok(repo.forge.merged(page).await?) }).await? else { break };
                for mr in &merged {
                    match patient(|| track::link(self.bento.as_ref(), repo.forge.as_ref(), mr, (false, false))).await {
                        Ok(issues) if issues.is_empty() => {}
                        Ok(_) => {
                            linked = linked.saturating_add(1);
                            tokio::time::sleep(pause).await;
                        }
                        Err(e) => tracing::warn!(repository = %repo.name, number = mr.number, error = %e, "left out"),
                    }
                }
                tracing::info!(repository = %repo.name, page, linked, "merged ones read");
            }
        }
        Ok(())
    }

    /// Acts on a verified Bento event made by someone else.
    async fn bento_told(&self, event: &BentoEvent) {
        if event.subject.kind != "issue" || event.actor.as_deref() == Some(self.me.as_str()) {
            return;
        }
        let fields = sync::bento_fields(&event.name, &event.payload);
        if fields.is_empty() && !event.name.starts_with("comment.") {
            return;
        }
        for sync in self.repos.iter().filter_map(|repo| repo.sync.as_ref()) {
            if let Err(e) = sync.bento_changed(&event.subject.id, &fields).await {
                tracing::warn!(repository = %sync.repository, error = %e, "a Bento event could not be followed; the next pass catches up");
            }
        }
    }
}

/// Tries again, for an hour at most, when the forge says it was asked too much.
async fn patient<T, F: Future<Output = Result<T, track::TrackError>>>(
    ask: impl Fn() -> F,
) -> Result<T, track::TrackError> {
    for _ in 0..6 {
        match ask().await {
            Err(track::TrackError::Forge(forge::ForgeError::Status(429))) => {
                tracing::info!("the forge asks to slow down: waiting ten minutes");
                tokio::time::sleep(Duration::from_secs(600)).await;
            }
            answer => return answer,
        }
    }
    ask().await
}

#[derive(serde::Deserialize)]
struct BentoEvent {
    name: String,
    #[serde(default)]
    actor: Option<String>,
    subject: Subject,
    #[serde(default)]
    payload: serde_json::Value,
}

#[derive(serde::Deserialize)]
struct Subject {
    kind: String,
    id: String,
}

/// `Bento-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256 of "<t>.<body>">`, sent less than five minutes ago.
fn bento_signed(secret: &str, signature: &str, body: &[u8], now: i64) -> bool {
    let part = |name: &str| signature.split(',').find_map(|part| part.trim().strip_prefix(name));
    let (Some(t), Some(v1)) = (part("t="), part("v1=")) else { return false };
    let recent = t.parse::<i64>().is_ok_and(|t| now.abs_diff(t) < 300);
    recent && forge::signed(secret, &[t.as_bytes(), b".", body].concat(), v1)
}

/// Where Bento sends what changes in it, for two-way sync.
#[post("/bento")]
async fn bento_webhook(service: Data<Service>, req: HttpRequest, body: Bytes) -> HttpResponse {
    let Some(secret) = &service.bento_secret else {
        return HttpResponse::NotFound().body("No Bento webhook secret is set.");
    };
    let signature = req.headers().get("Bento-Signature").and_then(|value| value.to_str().ok()).unwrap_or_default();
    if !bento_signed(secret, signature, &body, chrono::Utc::now().timestamp()) {
        return HttpResponse::Unauthorized().body("The signature does not match, or is too old.");
    }
    let Ok(event) = serde_json::from_slice::<BentoEvent>(&body) else {
        return HttpResponse::BadRequest().body("This event cannot be read.");
    };
    if event.name == "merge.asked" {
        // Forges take their time, and Bento must not wait for it.
        let url = event.payload.get("url").and_then(|url| url.as_str()).unwrap_or_default().to_owned();
        actix_web::rt::spawn(async move { service.merge_asked(&url).await });
        return HttpResponse::Accepted().finish();
    }
    service.bento_told(&event).await;
    HttpResponse::Accepted().finish()
}

/// One URL for every forge: the headers say which sent it, the body which repository, its secret whether to trust it.
#[post("/webhooks")]
async fn webhook(service: Data<Service>, req: HttpRequest, body: Bytes) -> HttpResponse {
    let headers = req.headers();
    for repo in service.repos.iter().filter(|repo| repo.forge.sent_by(headers)) {
        let Some((name, told)) = repo.forge.read(headers, &body) else {
            return HttpResponse::BadRequest().body("This webhook cannot be read.");
        };
        if !name.eq_ignore_ascii_case(&repo.name) {
            continue;
        }
        if !repo.forge.verify(headers, &body) {
            return HttpResponse::Unauthorized().body("The signature does not match the repository's secret.");
        }
        service.told(repo, told).await;
        return HttpResponse::Accepted().finish();
    }
    HttpResponse::NotFound().body("No such repository is connected.")
}

/// Its own address, if it was given one.
struct PublicUrl(Option<String>);

/// What Bento reads to list it in Settings → Extensions (#287). It asks for nothing: it acts with its agent's key.
#[get("/git/.well-known/bento-extension.json")]
async fn manifest(public_url: Data<PublicUrl>) -> HttpResponse {
    let Some(public_url) = &public_url.0 else { return HttpResponse::NotFound().finish() };
    // A manifest's version is three numbers: no `-beta.1`.
    let version = concat!(
        env!("CARGO_PKG_VERSION_MAJOR"),
        ".",
        env!("CARGO_PKG_VERSION_MINOR"),
        ".",
        env!("CARGO_PKG_VERSION_PATCH")
    );
    HttpResponse::Ok().json(serde_json::json!({
        "client_id": format!("{}/git/.well-known/bento-extension.json", public_url.trim_end_matches('/')),
        "client_name": "Forges (bento-git)",
        "bento": { "version": version, "api": "1" },
    }))
}

#[get("/health")]
async fn health() -> HttpResponse {
    HttpResponse::Ok().body("ok")
}

#[derive(Debug, thiserror::Error)]
enum StartError {
    #[error(transparent)]
    Config(#[from] config::ConfigError),
    #[error("Bento: {0}")]
    Bento(#[from] bento_sdk::Error),
    #[error("usage: bento-git [backfill <owner/name>…], with repositories of its configuration")]
    Usage,
    #[error(transparent)]
    Backfill(#[from] track::TrackError),
    #[error("the API key has no workspace")]
    NoWorkspace,
    #[error("forge: {0}")]
    Forge(#[from] forge::ForgeError),
    #[error("{0}")]
    Sync(String),
    #[error(transparent)]
    Marks(#[from] marks::MarksError),
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Each one linked takes about eight requests: GitHub allows 5000 an hour.
const BACKFILL_PAUSE: Duration = Duration::from_secs(6);

#[actix_web::main]
async fn main() -> Result<(), StartError> {
    tracing_subscriber::fmt().with_target(false).init();
    let file = std::env::var_os("BENTO_GIT_CONFIG").map_or_else(|| PathBuf::from("bento-git.toml"), PathBuf::from);
    let config = Config::load(&file)?;
    let client = bento_sdk::Client::new(&config.bento.url, config.bento.api_key.expose())?;
    let workspace = client.read_account().await?.current_workspace.ok_or(StartError::NoWorkspace)?;
    // A forge that stops answering must not hold the pass forever.
    let http = reqwest::Client::builder()
        .user_agent(concat!("bento-git/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build()?;
    let me = me(&client, &workspace).await?;
    let sdk = Sdk { client, workspace, me: me.clone() };
    let marks = match &config.database {
        Some(database) => {
            let options = database.url.expose().parse().map_err(marks::MarksError::Database)?;
            Some(std::sync::Arc::new(marks::Marks::connect(options, &database.schema).await?))
        }
        None => None,
    };
    let mut repos = Vec::new();
    let mut projects = Vec::new();
    for repo in &config.repositories {
        let (forge, tracker) = adapter(repo, &http);
        let sync = match &repo.issues {
            Some(issues) => {
                let synced = synced(&sdk, &me, issues, tracker, forge.provider(), &repo.name).await?;
                if projects.contains(&synced.project) {
                    return Err(StartError::Sync(format!("two repositories sync with the project {}", issues.project)));
                }
                projects.push(synced.project.clone());
                Some(match &marks {
                    Some(marks) => synced.keeping(marks.clone()),
                    None => synced,
                })
            }
            None => None,
        };
        let merge = match repo.merge {
            true if forge.may_merge().await? => Some(repo.merge_method),
            true => {
                tracing::warn!(repository = %repo.name, "`merge` is on, but the token may not merge there: Bento does not offer it. See wiki/Forges.md for the rights it needs");
                None
            }
            false => None,
        };
        let address = format!("{}/{}/", repo.url.trim_end_matches('/'), repo.name).to_lowercase();
        repos.push(Repo { name: repo.name.clone(), forge, address, merge, sync });
    }
    let bento_secret = config.bento.webhook_secret.as_ref().map(|secret| secret.expose().to_owned());
    let service = Data::new(Service { bento: Box::new(sdk), repos, bento_secret, me, one: Default::default() });
    let mut args = std::env::args().skip(1);
    if let Some(command) = args.next() {
        let names: Vec<String> = args.collect();
        let known = |name: &String| config.repositories.iter().any(|repo| repo.name.eq_ignore_ascii_case(name));
        if command != "backfill" || names.is_empty() || !names.iter().all(known) {
            return Err(StartError::Usage);
        }
        return Ok(service.backfill(&names, BACKFILL_PAUSE).await?);
    }
    tokio::spawn({
        let (service, every) = (service.clone().into_inner(), config.reconcile_seconds.max(5));
        async move {
            let mut tick = tokio::time::interval(Duration::from_secs(every));
            loop {
                tick.tick().await;
                service.reconcile().await;
            }
        }
    });
    tracing::info!(repositories = config.repositories.len(), "bento-git listening on {}", config.listen);
    let public_url = Data::new(PublicUrl(config.public_url));
    HttpServer::new(move || App::new().app_data(service.clone()).app_data(public_url.clone()).configure(routes))
        .bind(&config.listen)?
        .run()
        .await?;
    Ok(())
}

/// The repository's forge, twice: for its merge requests, and for its issues.
fn adapter(repo: &config::Repository, http: &reqwest::Client) -> (Box<dyn Forge>, Box<dyn Issues>) {
    let (url, name, token, secret) = (&repo.url, &repo.name, repo.token.expose(), repo.webhook_secret.expose());
    match repo.forge {
        ForgeKind::Forgejo => {
            let new = || forgejo::Forgejo::new(http.clone(), url, name, token, secret);
            (Box::new(new()), Box::new(new()))
        }
        ForgeKind::Github => {
            let new = || github::Github::new(http.clone(), url, name, token, secret);
            (Box::new(new()), Box::new(new()))
        }
        ForgeKind::Gitlab => {
            let new = || gitlab::Gitlab::new(http.clone(), url, name, token, secret);
            (Box::new(new()), Box::new(new()))
        }
    }
}

/// The membership of the key: an agent's account is its membership, a person's key acts as their membership.
async fn me(client: &bento_sdk::Client, workspace: &str) -> Result<String, StartError> {
    let account = client.read_account().await?;
    let members = client.read_members(workspace).await?;
    let me = members.into_iter().find(|member| member.user == account.id || member.id == account.id);
    Ok(me.map_or(account.id, |member| member.id))
}

/// Finds the team, the project and the members the configuration names.
async fn synced(
    sdk: &Sdk,
    me: &str,
    issues: &config::IssueSync,
    forge: Box<dyn Issues>,
    provider: bento_sdk::types::LinkProvider,
    repository: &str,
) -> Result<sync::Mirror, StartError> {
    let unknown = |what: &str| StartError::Sync(format!("{repository}: no {what} in Bento"));
    let teams = sdk.client.read_teams(&sdk.workspace).await?;
    let team = teams.iter().find(|t| t.key.eq_ignore_ascii_case(&issues.team) || t.id == issues.team);
    let team = team.ok_or_else(|| unknown(&format!("team {}", issues.team)))?.id.clone();
    let projects = sdk.client.read_projects(&sdk.workspace).await?;
    let project = projects.iter().find(|p| p.name.eq_ignore_ascii_case(&issues.project) || p.id == issues.project);
    let project = project.ok_or_else(|| unknown(&format!("project {}", issues.project)))?.id.clone();
    let people = sdk.client.read_members(&sdk.workspace).await?;
    let mut members = Vec::new();
    for (login, email) in &issues.members {
        let member = people.iter().find(|m| m.email.eq_ignore_ascii_case(email) || &m.id == email);
        members.push((login.clone(), member.ok_or_else(|| unknown(&format!("member {email}")))?.id.clone()));
    }
    let me_forge = forge.me().await?;
    Ok(sync::Mirror::new(
        forge,
        Box::new(sdk.clone()),
        provider,
        repository,
        (&team, &project),
        issues.import_closed,
        members,
        (me_forge, me.to_owned()),
    ))
}

/// Under `/git`, so that it can share Bento's address (ADR-0032). The paths without it stay for the webhooks that
/// forges and Bento were given before.
fn routes(cfg: &mut ServiceConfig) {
    // Before the scope, which would take its path.
    cfg.service(manifest)
        .service(scope("/git").service(webhook).service(bento_webhook))
        .service(webhook)
        .service(bento_webhook)
        .service(health);
}

#[cfg(test)]
mod tests {
    use actix_web::test::{TestRequest, call_service, init_service, read_body};
    use bento_sdk::types::LinkState;

    use super::*;
    use crate::track::tests::{FakeBento, FakeForge};

    #[actix_web::test]
    async fn webhooks_are_checked_then_followed() {
        let forge = forgejo::Forgejo::new(reqwest::Client::new(), "http://127.0.0.1:9", "acme/billing", "t", "secret");
        let service = Data::new(Service {
            bento: Box::new(FakeBento::default()),
            repos: vec![Repo {
                name: "acme/billing".into(),
                forge: Box::new(forge),
                address: String::new(),
                merge: None,
                sync: None,
            }],
            bento_secret: None,
            me: "agent".into(),
            one: Default::default(),
        });
        let app = init_service(App::new().app_data(service).configure(routes)).await;
        let body = r#"{"action":"opened","repository":{"full_name":"acme/other"},"pull_request":null}"#;
        let request = |body: &str, signature: &str| {
            TestRequest::post()
                .uri("/git/webhooks")
                .insert_header(("X-Forgejo-Event", "issues"))
                .insert_header(("X-Forgejo-Signature", signature.to_owned()))
                .set_payload(body.to_owned())
                .to_request()
        };
        assert_eq!(call_service(&app, request(body, "00")).await.status(), 404, "not connected");
        let ours = body.replace("acme/other", "acme/billing");
        assert_eq!(call_service(&app, request(&ours, "00")).await.status(), 401, "not signed with its secret");
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, b"secret");
        let signature = hex::encode(aws_lc_rs::hmac::sign(&key, ours.as_bytes()).as_ref());
        assert_eq!(call_service(&app, request(&ours, &signature)).await.status(), 202);
        assert_eq!(call_service(&app, request("not json", &signature)).await.status(), 400);
        let before = TestRequest::post().uri("/webhooks").insert_header(("X-Forgejo-Event", "issues"));
        let before = before.insert_header(("X-Forgejo-Signature", signature)).set_payload(ours).to_request();
        assert_eq!(call_service(&app, before).await.status(), 202, "the path without /git still works");
    }

    #[actix_web::test]
    async fn the_pass_links_what_is_open_and_a_ci_event_its_merge_requests() {
        struct Open;
        #[async_trait::async_trait]
        impl Forge for Open {
            fn provider(&self) -> bento_sdk::types::LinkProvider {
                FakeForge.provider()
            }
            fn sent_by(&self, _: &actix_web::http::header::HeaderMap) -> bool {
                true
            }
            fn verify(&self, _: &actix_web::http::header::HeaderMap, _: &[u8]) -> bool {
                true
            }
            fn read(&self, _: &actix_web::http::header::HeaderMap, _: &[u8]) -> Option<(String, Told)> {
                None
            }
            async fn merge_request(&self, _: i64) -> Result<forge::MergeRequest, forge::ForgeError> {
                Ok(track::tests::mr(LinkState::Open, ""))
            }
            async fn open_merge_requests(&self) -> Result<Vec<forge::MergeRequest>, forge::ForgeError> {
                Ok(vec![track::tests::mr(LinkState::Open, "")])
            }
            async fn merged(&self, page: usize) -> Result<Option<Vec<forge::MergeRequest>>, forge::ForgeError> {
                FakeForge.merged(page).await
            }
            async fn merged_commits(&self, number: i64) -> Result<forge::Commits, forge::ForgeError> {
                FakeForge.merged_commits(number).await
            }
            async fn ci(&self, sha: &str) -> Result<forge::Ci, forge::ForgeError> {
                FakeForge.ci(sha).await
            }
            async fn diff(&self, mr: &forge::MergeRequest) -> Result<String, forge::ForgeError> {
                FakeForge.diff(mr).await
            }
            async fn lands(&self, mr: &forge::MergeRequest) -> Result<Option<String>, forge::ForgeError> {
                FakeForge.lands(mr).await
            }
            async fn may_merge(&self) -> Result<bool, forge::ForgeError> {
                Ok(false)
            }
            async fn merge(&self, _: i64, _: &str, _: config::Method, _: &str) -> Result<(), forge::ForgeError> {
                Ok(())
            }
        }
        let bento = FakeBento::default();
        let service = Service {
            bento: Box::new(bento.clone()),
            repos: vec![Repo {
                name: "acme/r".into(),
                forge: Box::new(Open),
                address: "https://git.example.org/acme/r/".into(),
                merge: None,
                sync: None,
            }],
            bento_secret: None,
            me: "agent".into(),
            one: Default::default(),
        };
        service.backfill(&["other/r".into()], Duration::ZERO).await.unwrap();
        assert!(bento.links.lock().unwrap().is_empty(), "only the repositories asked for");
        service.backfill(&["Acme/r".into()], Duration::ZERO).await.unwrap();
        let (_, old) = bento.links.lock().unwrap().pop().unwrap();
        assert_eq!(old.commits, ["abc", "merge"]);
        assert_eq!(old.closes, None, "an issue opened again since stays open");
        service.reconcile().await;
        assert_eq!(bento.links.lock().unwrap().len(), 1);
        service.told(&service.repos[0], Told::Ci { sha: "other".into() }).await;
        assert_eq!(bento.links.lock().unwrap().len(), 1, "no open merge request is at that commit");
        service.told(&service.repos[0], Told::Ci { sha: "abc".into() }).await;
        assert_eq!(bento.links.lock().unwrap().len(), 2);
        service.merge_asked("https://git.example.org/acme/other/pulls/3").await;
        assert_eq!(bento.links.lock().unwrap().len(), 2, "of another repository");
        service.merge_asked("https://git.example.org/Acme/r/pulls/3").await;
        assert_eq!(bento.links.lock().unwrap().len(), 3);
    }

    #[actix_web::test]
    async fn each_forge_is_asked_for_one_commit_and_its_refusal_is_read() {
        use std::sync::{Arc, Mutex};
        type Seen = Arc<Mutex<Vec<(String, serde_json::Value)>>>;
        let seen = Seen::default();
        let kept = seen.clone();
        let server = HttpServer::new(move || {
            let kept = kept.clone();
            App::new().default_service(actix_web::web::to(move |req: HttpRequest, body: Bytes| {
                let body = serde_json::from_slice(&body).unwrap_or_default();
                kept.lock().unwrap().push((format!("{} {}", req.method(), req.path()), body));
                let n = req.path().contains("/9/");
                async move {
                    match n {
                        true => HttpResponse::MethodNotAllowed().body(r#"{"message":"Not up to date"}"#),
                        false => HttpResponse::Ok().body("{}"),
                    }
                }
            }))
        });
        let server = server.workers(1).bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.addrs()[0]);
        actix_web::rt::spawn(server.run());
        let http = reqwest::Client::new;
        let forges: [(Box<dyn Forge>, &str, serde_json::Value); 3] = [
            (
                Box::new(forgejo::Forgejo::new(http(), &url, "a/r", "t", "s")),
                "POST /api/v1/repos/a/r/pulls/3/merge",
                serde_json::json!({ "Do": "squash", "head_commit_id": "abc", "MergeMessageField": "By Ann" }),
            ),
            (
                Box::new(github::Github::new(http(), &url, "a/r", "t", "s")),
                "PUT /api/v3/repos/a/r/pulls/3/merge",
                serde_json::json!({ "sha": "abc", "merge_method": "squash", "commit_message": "By Ann" }),
            ),
            (
                Box::new(gitlab::Gitlab::new(http(), &url, "a/r", "t", "s")),
                "PUT /api/v4/projects/a%2Fr/merge_requests/3/merge",
                serde_json::json!({ "sha": "abc", "squash": true, "merge_commit_message": "By Ann",
                    "squash_commit_message": "By Ann" }),
            ),
        ];
        for (forge, path, body) in forges {
            forge.merge(3, "abc", config::Method::Squash, "By Ann").await.unwrap();
            assert_eq!(seen.lock().unwrap().pop(), Some((path.to_owned(), body)));
            let refused = forge.merge(9, "abc", config::Method::Merge, "By Ann").await;
            assert!(matches!(refused, Err(forge::ForgeError::Refused(why)) if why == "Not up to date"));
        }
    }

    #[test]
    fn bento_events_are_signed_with_the_time() {
        let sign = |t: i64, body: &str| {
            let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, b"whsec");
            let tag = aws_lc_rs::hmac::sign(&key, format!("{t}.{body}").as_bytes());
            format!("t={t},v1={}", hex::encode(tag.as_ref()))
        };
        let now = 1_800_000_000;
        assert!(bento_signed("whsec", &sign(now, "{}"), b"{}", now + 10));
        assert!(!bento_signed("whsec", &sign(now, "{}"), b"{ }", now), "another body");
        assert!(!bento_signed("whsec", &sign(now - 600, "{}"), b"{}", now), "sent again later");
        assert!(!bento_signed("other", &sign(now, "{}"), b"{}", now));
        assert!(!bento_signed("whsec", "v1=00", b"{}", now));
    }

    #[actix_web::test]
    async fn its_manifest_is_served_at_its_own_address() {
        let read = async |public_url: Option<&str>| {
            let public_url = Data::new(PublicUrl(public_url.map(Into::into)));
            let app = init_service(App::new().app_data(public_url).configure(routes)).await;
            let request = TestRequest::get().uri("/git/.well-known/bento-extension.json").to_request();
            let response = call_service(&app, request).await;
            (response.status().as_u16(), String::from_utf8(read_body(response).await.to_vec()).unwrap())
        };
        assert_eq!(read(None).await.0, 404);
        let (status, said) = read(Some("https://bento.example.com/")).await;
        let client = r#""client_id":"https://bento.example.com/git/.well-known/bento-extension.json""#;
        assert!(status == 200 && said.contains(client), "{said}");
    }
}
