// The accounts, workspace and storage pages keep the style they were written in.
#[rustfmt::skip]
#[expect(clippy::result_large_err, reason = "written before the house lints, to clear when the file next changes")]
mod admin;
#[rustfmt::skip]
#[expect(clippy::cast_possible_truncation, clippy::expect_used, clippy::let_underscore_must_use, let_underscore_drop, reason = "written before the house lints, to clear when the file next changes")]
mod auth;
mod config;
mod jobs;
mod openapi;
#[rustfmt::skip]
#[expect(clippy::expect_used, clippy::panic, clippy::unwrap_used, reason = "written before the house lints, to clear when the file next changes")]
#[cfg_attr(test, expect(clippy::let_underscore_must_use, let_underscore_drop, unsafe_code, reason = "test code"))]
mod storage;
#[rustfmt::skip]
#[expect(clippy::allow_attributes, clippy::allow_attributes_without_reason, clippy::arithmetic_side_effects, reason = "written before the house lints, to clear when the file next changes")]
mod web;
#[rustfmt::skip]
#[expect(clippy::indexing_slicing, clippy::let_underscore_must_use, let_underscore_drop, reason = "written before the house lints, to clear when the file next changes")]
mod workspace;

use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use actix_files::Files;
use actix_web::middleware::{Compress, DefaultHeaders};
use actix_web::web::{Data, redirect, scope};
use actix_web::{App, HttpServer};
use bento_postgres::Postgres;
use utoipa_actix_web::AppExt;

use crate::config::{Config, PUBLIC_URL};

const PAGES_CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
     object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// Rune compiles WebAssembly, and draws diagrams and math in workers it makes from blobs.
const APP_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval' blob:; worker-src 'self' blob:; \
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
    let pool = Data::new(postgres.pool().clone());
    auth::ensure_admin(&pool).await;
    let files = Data::new(storage::Storage::start(&pool).await);
    tokio::spawn(jobs::purge(postgres.clone(), postgres, config.retention));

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
            .app_data(pool.clone())
            .app_data(files.clone())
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
            .service(auth::login)
            .service(auth::logout)
            .service(web::login_page)
            .service(auth::update_profile)
            .service(auth::avatar_file)
            .service(admin::save_storage)
            .service(web::dashboard)
            .service(web::settings_home)
            // Before web::settings, whose /settings/{page} would shadow them; "new" before "{id}".
            .service(workspace::list_page)
            .service(workspace::new_page)
            .service(workspace::edit_page)
            .service(workspace::create)
            .service(workspace::switch)
            .service(workspace::delete)
            .service(workspace::update)
            .service(workspace::icon_file)
            .service(admin::storage_page)
            .service(web::settings)
    })
    .bind(("0.0.0.0", config.server.port))?
    .run()
    .await?;
    Ok(())
}
