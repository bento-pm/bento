mod admin;
mod auth;
mod storage;
mod web;
mod workspace;

use actix_web::{App, HttpServer, middleware, web::Data};
use sqlx::postgres::PgPoolOptions;

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt().with_target(false).init();

    let db_url = std::env::var("DATABASE_URL").expect("DATABASE_URL is not set");
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&db_url)
        .await
        .expect("cannot reach Postgres");
    sqlx::migrate!().run(&pool).await.expect("migrations failed");
    auth::ensure_admin(&pool).await;
    let files = Data::new(storage::Storage::start(&pool).await);

    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);
    tracing::info!("bento listening on 0.0.0.0:{port}");

    let pool = Data::new(pool);
    HttpServer::new(move || {
        let headers = middleware::DefaultHeaders::new()
            .add(("X-Frame-Options", "DENY"))
            .add(("X-Content-Type-Options", "nosniff"))
            .add(("Referrer-Policy", "strict-origin-when-cross-origin"))
            .add(("Content-Security-Policy",
                "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
                 object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"));
        App::new()
            .app_data(pool.clone())
            .app_data(files.clone())
            .wrap(headers)
            .wrap(middleware::Compress::default())
            .service(actix_files::Files::new("/assets", "./assets"))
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
    .bind(("0.0.0.0", port))?
    .run()
    .await
}
