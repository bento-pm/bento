//! `bento-git`: the service between forges and Bento (#188, ADR-0021). It listens to the webhooks of the repositories it
//! is given, and every few minutes reads their open merge requests again; it writes to Bento through the public API,
//! as one key, like any integration. Bento runs the same without it.

mod config;
mod forge;
mod forgejo;
mod track;

use std::path::PathBuf;
use std::time::Duration;

use actix_web::web::{Bytes, Data};
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, get, post};

use crate::config::{Config, ForgeKind};
use crate::forge::{Forge, Told};
use crate::track::{Bento, Sdk, track};

/// A repository, and its forge.
pub struct Repo {
    pub name: String,
    pub forge: Box<dyn Forge>,
}

pub struct Service {
    pub bento: Box<dyn Bento>,
    pub repos: Vec<Repo>,
}

impl Service {
    /// Acts on what a verified webhook told.
    async fn told(&self, repo: &Repo, told: Told) {
        let result = match told {
            Told::MergeRequest(mr) => track(self.bento.as_ref(), repo.forge.as_ref(), &mr).await.map(drop),
            Told::Ci { sha } => self.ci_moved(repo, &sha).await,
            Told::Other => Ok(()),
        };
        if let Err(e) = result {
            tracing::warn!(repository = %repo.name, error = %e, "a webhook could not be followed; the next pass catches up");
        }
    }

    /// The merge requests whose head is this commit show its new CI.
    async fn ci_moved(&self, repo: &Repo, sha: &str) -> Result<(), track::TrackError> {
        for mr in repo.forge.open_merge_requests().await?.iter().filter(|mr| mr.sha == sha) {
            track(self.bento.as_ref(), repo.forge.as_ref(), mr).await?;
        }
        Ok(())
    }

    /// Reads every open merge request again.
    // shortcut: one that was merged or closed while a webhook was lost stays open in Bento until the next event on
    // it; read the recently closed ones too if that shows.
    async fn reconcile(&self) {
        for repo in &self.repos {
            let open = match repo.forge.open_merge_requests().await {
                Ok(open) => open,
                Err(e) => {
                    tracing::warn!(repository = %repo.name, error = %e, "cannot list the merge requests");
                    continue;
                }
            };
            for mr in &open {
                if let Err(e) = track(self.bento.as_ref(), repo.forge.as_ref(), mr).await {
                    tracing::warn!(repository = %repo.name, number = mr.number, error = %e, "cannot link a merge request");
                }
            }
        }
    }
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
    #[error("the API key has no workspace")]
    NoWorkspace,
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[actix_web::main]
async fn main() -> Result<(), StartError> {
    tracing_subscriber::fmt().with_target(false).init();
    let file = std::env::var_os("BENTO_GIT_CONFIG").map_or_else(|| PathBuf::from("bento-git.toml"), PathBuf::from);
    let config = Config::load(&file)?;
    let client = bento_sdk::Client::new(&config.bento.url, config.bento.api_key.expose())?;
    let workspace = client.read_account().await?.current_workspace.ok_or(StartError::NoWorkspace)?;
    let http = reqwest::Client::builder().user_agent(concat!("bento-git/", env!("CARGO_PKG_VERSION"))).build()?;
    let repos = config
        .repositories
        .iter()
        .map(|repo| Repo {
            name: repo.name.clone(),
            forge: match repo.forge {
                ForgeKind::Forgejo => Box::new(forgejo::Forgejo::new(
                    http.clone(),
                    &repo.url,
                    &repo.name,
                    repo.token.expose(),
                    repo.webhook_secret.expose(),
                )),
            },
        })
        .collect();
    let service = Data::new(Service { bento: Box::new(Sdk { client, workspace }), repos });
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
    HttpServer::new(move || App::new().app_data(service.clone()).service(webhook).service(health))
        .bind(&config.listen)?
        .run()
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use actix_web::test::{TestRequest, call_service, init_service};
    use bento_sdk::types::LinkState;

    use super::*;
    use crate::track::tests::{FakeBento, FakeForge};

    #[actix_web::test]
    async fn webhooks_are_checked_then_followed() {
        let forge = forgejo::Forgejo::new(reqwest::Client::new(), "http://127.0.0.1:9", "acme/billing", "t", "secret");
        let service = Data::new(Service {
            bento: Box::new(FakeBento::default()),
            repos: vec![Repo { name: "acme/billing".into(), forge: Box::new(forge) }],
        });
        let app = init_service(App::new().app_data(service).service(webhook)).await;
        let body = r#"{"action":"opened","repository":{"full_name":"acme/other"},"pull_request":null}"#;
        let request = |body: &str, signature: &str| {
            TestRequest::post()
                .uri("/webhooks")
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
            async fn ci(&self, sha: &str) -> Result<forge::Ci, forge::ForgeError> {
                FakeForge.ci(sha).await
            }
        }
        let bento = FakeBento::default();
        let service = Service {
            bento: Box::new(bento.clone()),
            repos: vec![Repo { name: "acme/r".into(), forge: Box::new(Open) }],
        };
        service.reconcile().await;
        assert_eq!(bento.links.lock().unwrap().len(), 1);
        service.told(&service.repos[0], Told::Ci { sha: "other".into() }).await;
        assert_eq!(bento.links.lock().unwrap().len(), 1, "no open merge request is at that commit");
        service.told(&service.repos[0], Told::Ci { sha: "abc".into() }).await;
        assert_eq!(bento.links.lock().unwrap().len(), 2);
    }
}
