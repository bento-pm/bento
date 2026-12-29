//! `bento-shell`: agent sessions in the browser (#283), beside the server like `bento-discord`. It serves the page that
//! boots Linux in a tab, the disk images it boots, its network, and the manifest that makes it an extension (ADR-0041).

mod config;
mod wisp;

use std::path::{Path, PathBuf};

use actix_files::Files;
use actix_web::body::MessageBody;
use actix_web::dev::{HttpServiceFactory, ServiceRequest, ServiceResponse};
use actix_web::http::header::{AUTHORIZATION, CACHE_CONTROL, HeaderValue};
use actix_web::middleware::{DefaultHeaders, Next, from_fn};
use actix_web::web::{Data, redirect, scope};
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, get};
use aws_lc_rs::constant_time::verify_slices_are_equal;
use url::Url;

use crate::config::Config;
use crate::wisp::Relay;

/// The page shares Bento's origin, so nothing but its own files runs in it. unkernel compiles WebAssembly and starts its
/// worker from a blob; xterm.js writes its styles in the page. Bento's dock frames it (#297).
const CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; \
     connect-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
     object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'";

/// For what has a URL of its own in each version.
const FOREVER: HeaderValue = HeaderValue::from_static("public, max-age=31536000, immutable");
const EACH_TIME: HeaderValue = HeaderValue::from_static("no-cache");

struct Manifest(serde_json::Value);

impl Manifest {
    fn at(public_url: &Url) -> Self {
        let at = format!("{}/shell", public_url.as_str().trim_end_matches('/'));
        // A manifest's version is three numbers: no `-beta.1`.
        let version = concat!(
            env!("CARGO_PKG_VERSION_MAJOR"),
            ".",
            env!("CARGO_PKG_VERSION_MINOR"),
            ".",
            env!("CARGO_PKG_VERSION_PATCH")
        );
        Self(serde_json::json!({
            "client_id": format!("{at}/.well-known/bento-extension.json"),
            "client_name": "Bento in the browser",
            "redirect_uris": [format!("{at}/")],
            "scope": "sessions",
            "bento": {
                "version": version,
                "api": "1",
                "actions": [{
                    "on": "agent_session",
                    "when": { "mode": "interactive", "runs_on": "browser", "started_by": "me" },
                    "label": { "en": "Open in browser", "fr": "Ouvrir dans le navigateur" },
                    "url": format!("{at}/?workspace={{workspace.id}}&session={{session.id}}"),
                    "open": "panel",
                }],
            },
        }))
    }
}

#[get("/.well-known/bento-extension.json")]
async fn manifest(manifest: Data<Manifest>) -> HttpResponse {
    HttpResponse::Ok().json(&manifest.0)
}

#[get("/health")]
async fn health() -> HttpResponse {
    HttpResponse::Ok().body("ok")
}

struct MetricsToken(Option<String>);

/// At the root, like `/health`: the proxy sends neither here.
#[get("/metrics")]
async fn metrics(req: HttpRequest, token: Data<MetricsToken>, relay: Data<Relay>) -> HttpResponse {
    let Some(expected) = token.0.as_deref().filter(|token| !token.is_empty()) else {
        return HttpResponse::NotFound().finish();
    };
    let sent = req.headers().get(AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    if !sent.is_some_and(|sent| verify_slices_are_equal(sent.as_bytes(), expected.as_bytes()).is_ok()) {
        return HttpResponse::Unauthorized().finish();
    }
    HttpResponse::Ok().content_type("text/plain; version=0.0.4; charset=utf-8").body(relay.metrics())
}

/// Browsers keep the images and what Vite names by its content, and ask for the page each time.
async fn cached(
    req: ServiceRequest,
    next: Next<impl MessageBody>,
) -> Result<ServiceResponse<impl MessageBody>, actix_web::Error> {
    let forever = ["/shell/images/", "/shell/assets/"].iter().any(|at| req.path().starts_with(at));
    let mut answer = next.call(req).await?;
    // Not a 404: the file may be there after an update.
    let value = if forever && answer.status().is_success() { FOREVER } else { EACH_TIME };
    answer.headers_mut().insert(CACHE_CONTROL, value);
    Ok(answer)
}

fn shell(web: &Path, images: &Path) -> impl HttpServiceFactory + use<> {
    let headers = DefaultHeaders::new()
        .add(("Content-Security-Policy", CSP))
        // Isolated, for the shared memory that several CPUs take.
        .add(("Cross-Origin-Opener-Policy", "same-origin"))
        .add(("Cross-Origin-Embedder-Policy", "require-corp"))
        .add(("X-Content-Type-Options", "nosniff"))
        .add(("Referrer-Policy", "no-referrer"));
    scope("/shell")
        .wrap(from_fn(cached))
        .wrap(headers)
        .service(manifest)
        .service(wisp::give_token)
        .service(wisp::enter)
        // No ETag: it holds the inode, which differs from one replica to the next, and unkernel stops reading an image
        // whose validator changes. The date is that of the build.
        .service(Files::new("/images", images).use_etag(false))
        .service(redirect("", "/shell/"))
        .service(Files::new("", web).index_file("index.html").try_compressed())
}

#[derive(Debug, thiserror::Error)]
enum StartError {
    #[error(transparent)]
    Config(#[from] ::config::ConfigError),
    #[error("{0} has no index.html")]
    NoPage(PathBuf),
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[actix_web::main]
async fn main() -> Result<(), StartError> {
    tracing_subscriber::fmt().with_target(false).init();
    let file = std::env::var_os("BENTO_SHELL_CONFIG").map_or_else(|| PathBuf::from("bento-shell.toml"), PathBuf::from);
    let config = Config::load(&file, std::env::vars().collect())?;
    if !config.web_dir.join("index.html").is_file() {
        return Err(StartError::NoPage(config.web_dir));
    }
    let manifest_of = Data::new(Manifest::at(&config.public_url));
    let relay = Data::new(Relay::new(config.public_url, config.private_networks)?);
    let token = Data::new(MetricsToken(config.metrics_token));
    tracing::info!("bento-shell listening on {}", config.listen);
    HttpServer::new(move || {
        let shell = shell(&config.web_dir, &config.images_dir);
        let app = App::new().app_data(manifest_of.clone()).app_data(relay.clone()).app_data(token.clone());
        app.service(health).service(metrics).service(shell)
    })
    .bind(&config.listen)?
    .run()
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use actix_web::http::StatusCode;
    use actix_web::http::header::{ETAG, LAST_MODIFIED, LOCATION, RANGE};
    use actix_web::test::{TestRequest, call_service, init_service, read_body};

    use super::*;

    #[actix_web::test]
    async fn the_page_its_images_and_its_manifest_are_under_shell() {
        let dir = tempfile::tempdir().unwrap();
        let (web, images) = (dir.path().join("web"), dir.path().join("images"));
        std::fs::create_dir_all(web.join("assets")).unwrap();
        std::fs::create_dir_all(images.join("debian-1")).unwrap();
        std::fs::write(web.join("index.html"), "page").unwrap();
        std::fs::write(web.join("assets/a.js"), "script").unwrap();
        std::fs::write(images.join("debian-1/disk"), "0123456789").unwrap();
        std::fs::write(dir.path().join("secret"), "secret").unwrap();
        let app = App::new().app_data(Data::new(Manifest::at(&"https://b.example/".parse().unwrap())));
        let app = init_service(app.service(health).service(shell(&web, &images))).await;
        let get = async |path: &str| call_service(&app, TestRequest::get().uri(path).to_request()).await;
        let cache = |answer: &ServiceResponse<_>| answer.headers().get(CACHE_CONTROL).unwrap().clone();

        let page = get("/shell/?session=1").await;
        assert_eq!(cache(&page), EACH_TIME);
        assert_eq!(page.headers().get("Content-Security-Policy").unwrap(), CSP);
        assert_eq!(page.headers().get("Cross-Origin-Opener-Policy").unwrap(), "same-origin");
        assert_eq!(page.headers().get("Cross-Origin-Embedder-Policy").unwrap(), "require-corp");
        assert_eq!(read_body(page).await, "page");
        assert_eq!(get("/shell").await.headers().get(LOCATION).unwrap(), "/shell/");
        assert_eq!(cache(&get("/shell/assets/a.js").await), FOREVER);
        assert_eq!(get("/health").await.status(), StatusCode::OK);

        // As unkernel reads a disk: a range, at a URL of its own for each block.
        let range = TestRequest::get().uri("/shell/images/debian-1/disk?kwb=1").insert_header((RANGE, "bytes=4-6"));
        let part = call_service(&app, range.to_request()).await;
        assert_eq!((part.status(), cache(&part)), (StatusCode::PARTIAL_CONTENT, FOREVER));
        assert!(part.headers().contains_key(LAST_MODIFIED) && !part.headers().contains_key(ETAG));
        assert_eq!(read_body(part).await, "456");

        let missing = get("/shell/images/debian-2/disk").await;
        assert_eq!((missing.status(), cache(&missing)), (StatusCode::NOT_FOUND, EACH_TIME));
        for outside in ["/shell/images/../../secret", "/shell/images/%2e%2e/secret", "/shell/..%2fsecret"] {
            assert!(!get(outside).await.status().is_success(), "{outside}");
        }

        let said: serde_json::Value =
            serde_json::from_slice(&read_body(get("/shell/.well-known/bento-extension.json").await).await).unwrap();
        assert_eq!(said["client_id"], "https://b.example/shell/.well-known/bento-extension.json");
        assert_eq!(
            said["bento"]["actions"][0]["url"],
            "https://b.example/shell/?workspace={workspace.id}&session={session.id}"
        );
    }
}
