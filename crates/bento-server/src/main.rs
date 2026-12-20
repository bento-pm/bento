mod api;
// The accounts, workspaces and storage keep the style they were written in.
#[rustfmt::skip]
mod auth;
mod config;
mod jobs;
mod openapi;
#[rustfmt::skip]
mod storage;
#[rustfmt::skip]
mod workspace;

use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use actix_files::{Files, NamedFile};
use actix_web::middleware::{Compress, DefaultHeaders};
use actix_web::web::{Data, get};
use actix_web::{App, HttpServer};
use bento_domain::ports::{AccountStore, InstanceStore, WorkspaceStore};
use bento_postgres::Postgres;
use utoipa_actix_web::AppExt;

use crate::config::{Config, PUBLIC_URL};

/// What the handlers need from the database.
pub struct Stores {
    pub accounts: Arc<dyn AccountStore>,
    pub workspaces: Arc<dyn WorkspaceStore>,
    pub instance: Arc<dyn InstanceStore>,
}

/// Where the client compiled for the browser is.
struct WebDir(PathBuf);

/// The page that starts the client, which then opens the screen its URL names.
async fn client_page(dir: Data<WebDir>) -> std::io::Result<NamedFile> {
    NamedFile::open(dir.0.join("index.html"))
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
    PUBLIC_URL.get_or_init(|| config.server.public_url);

    let postgres = Arc::new(Postgres::connect(&config.database.url).await?);
    let stores =
        Data::new(Stores { accounts: postgres.clone(), workspaces: postgres.clone(), instance: postgres.clone() });
    auth::ensure_admin(&stores).await?;
    let files = Data::new(storage::Storage::start(stores.instance.as_ref()).await?);
    tokio::spawn(jobs::purge(postgres.clone(), postgres, config.retention));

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
            .app_data(Data::new(WebDir(web_dir.clone())))
            .wrap(headers)
            .wrap(Compress::default())
            .service(Files::new("/assets", &assets_dir))
            .service(Files::new("/app", &web_dir))
            .service(auth::avatar_file)
            .service(workspace::icon_file)
            // The screens of the client have their own URLs, and no file there.
            .route("/", get().to(client_page))
            .route("/login", get().to(client_page))
            .route("/settings{path:(/.*)?}", get().to(client_page))
    })
    .bind(("0.0.0.0", config.server.port))?
    .run()
    .await?;
    Ok(())
}
