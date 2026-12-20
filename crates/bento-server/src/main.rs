mod auth;
mod config;
mod jobs;
mod openapi;
mod web;

use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use actix_files::Files;
use actix_web::middleware::{Compress, DefaultHeaders};
use actix_web::web::{Data, redirect, scope};
use actix_web::{App, HttpServer};
use bento_blob::{Blobs, S3};
use bento_domain::ports::{AccountStore, BlobStore};
use bento_postgres::Postgres;
use utoipa_actix_web::AppExt;

use crate::config::{Config, Storage};

const PAGES_CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
     object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// Rune compiles WebAssembly, and draws diagrams and math in workers it makes from blobs.
const APP_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval' blob:; worker-src 'self' blob:; \
     style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
     object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

fn open_blobs(storage: Storage) -> bento_domain::ports::Result<Blobs> {
    match storage {
        Storage::Disk { path } => Blobs::on_disk(&path),
        Storage::S3 { bucket, region, endpoint, access_key_id, secret_access_key } => {
            Blobs::on_s3(S3 { bucket, region, endpoint, access_key_id, secret_access_key })
        }
    }
}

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
    let sessions = Data::new(auth::SessionSettings::new(&config));

    let postgres = Arc::new(Postgres::connect(&config.database.url).await?);
    let accounts: Arc<dyn AccountStore> = postgres.clone();
    let blobs: Arc<dyn BlobStore> = Arc::new(open_blobs(config.storage)?);
    auth::first_boot(&accounts, config.bootstrap).await?;
    tokio::spawn(jobs::purge(postgres.clone(), postgres, config.retention));

    let (accounts, blobs) = (Data::from(accounts), Data::from(blobs));
    let (assets_dir, web_dir) = (config.server.assets_dir, config.server.web_dir);
    tracing::info!("bento listening on 0.0.0.0:{}", config.server.port);
    HttpServer::new(move || {
        let headers = DefaultHeaders::new()
            .add(("X-Frame-Options", "DENY"))
            .add(("X-Content-Type-Options", "nosniff"))
            .add(("Referrer-Policy", "strict-origin-when-cross-origin"))
            .add(("Content-Security-Policy", PAGES_CSP));
        App::new()
            .into_utoipa_app()
            .configure(openapi::routes)
            .into_app()
            .app_data(accounts.clone())
            .app_data(blobs.clone())
            .app_data(sessions.clone())
            .wrap(headers)
            .wrap(Compress::default())
            .service(Files::new("/assets", &assets_dir))
            // Until the Rune client can sign in, the HTML pages keep `/`.
            .service(redirect("/app", "/app/"))
            .service(
                scope("/app")
                    .wrap(DefaultHeaders::new().add(("Content-Security-Policy", APP_CSP)))
                    .service(Files::new("/", &web_dir).index_file("index.html")),
            )
            .service(web::login_page)
            .service(web::dashboard)
    })
    .bind(("0.0.0.0", config.server.port))?
    .run()
    .await?;
    Ok(())
}
