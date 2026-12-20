//! Instance settings, for instance admins (users.is_admin): file storage for now.

use std::collections::HashMap;

use actix_web::http::StatusCode;
use actix_web::{HttpRequest, HttpResponse, get, post, web};

use bento_domain::User;

use crate::Stores;
use crate::auth::current_user;
use crate::storage::{self, Config, FIELDS, Storage, explain};
use crate::web::{escape, redirect, settings_page};
use crate::workspace;

const STORAGE_PAGE: &str = include_str!("../html/settings/storage.html");

/// (key, label, help, input type) of the fields under each backend.
const FS_FIELDS: [(&str, &str, &str, &str); 1] = [
    ("fs_path", "Folder", "Relative to where Bento runs. In Docker, keep it on a volume.", "text"),
];
const S3_FIELDS: [(&str, &str, &str, &str); 5] = [
    ("s3_endpoint", "Endpoint", "Leave empty for AWS. Silo, MinIO, Garage, R2: their URL.", "url"),
    ("s3_region", "Region", "us-east-1 suits most S3-compatible services.", "text"),
    ("s3_bucket", "Bucket", "Must exist already.", "text"),
    ("s3_access_key_id", "Access key ID", "", "text"),
    ("s3_secret_access_key", "Secret access key", "Stored in the database. Leave empty to keep the current one.", "password"),
];

fn env_note(var: &str) -> String {
    format!(r#"<span class="settings-desc">Set by <span class="env-pill">{var}</span>: change it in the environment.</span>"#)
}

fn rows(config: &Config, fields: &[(&str, &str, &str, &str)]) -> String {
    fields.iter().map(|&(key, label, help, kind)| {
        let env = config.env_var(key);
        // The secret never goes back to the browser; a dot pattern says one is set.
        let (value, placeholder) = if kind == "password" {
            ("", if config.get(key).is_empty() { "" } else { "••••••••••••" })
        } else {
            (config.get(key), "")
        };
        format!(
            r#"<label class="settings-row" for="{key}">
          <span class="settings-text"><span class="settings-label">{label}</span>{help}{env}</span>
          <input class="input settings-input" id="{key}" name="{key}" type="{kind}" value="{value}" placeholder="{placeholder}" autocomplete="off" spellcheck="false" {disabled}>
        </label>"#,
            help = if help.is_empty() || env.is_some() { String::new() } else { format!(r#"<span class="settings-desc">{help}</span>"#) },
            env = env.map(env_note).unwrap_or_default(),
            value = escape(value),
            disabled = if env.is_some() { "disabled" } else { "" },
        )
    }).collect()
}

async fn page(req: &HttpRequest, user: &User, stores: &Stores, files: &Storage, error: &str, status: StatusCode) -> HttpResponse {
    let config = files.config();
    let check = storage::probe(files.store().as_ref()).await;
    let count = stores.instance.files().await.map_or(0, |files| files.len());
    let list = workspace::list_for(stores, user.id).await;
    let flash = match req.query_string() {
        q if q.contains("saved=") => "Storage saved and tested.",
        _ => "",
    };
    let copied = req.query_string().split('&').find_map(|p| p.strip_prefix("copied=")).unwrap_or("");
    let flash = if copied.is_empty() || copied == "0" { flash.to_string() } else { format!("{flash} {copied} file(s) copied to the new storage.") };
    let selected = |b: &str| if config.get("backend") == b { "selected" } else { "" };
    settings_page(req, user, workspace::current(&list, user), status, "storage", "Storage", STORAGE_PAGE, &[
        ("status", if check.is_ok() { "Connected" } else { "Not reachable" }),
        ("status_class", if check.is_ok() { "" } else { "is-down" }),
        ("active", &match &check {
            Ok(()) => config.describe(),
            Err(e) => format!("{} · {e}", config.describe()),
        }),
        ("files", &if count == 1 { "1 file".to_string() } else { format!("{count} files") }),
        ("backend_fs", selected("fs")),
        ("backend_s3", selected("s3")),
        ("backend_disabled", if config.env_var("backend").is_some() { "disabled" } else { "" }),
        ("backend_env_html", &config.env_var("backend").map(env_note).unwrap_or_default()),
        ("fs_rows_html", &rows(&config, &FS_FIELDS)),
        ("s3_rows_html", &rows(&config, &S3_FIELDS)),
        ("flash", &flash),
        ("flash_hidden", if flash.is_empty() { "hidden" } else { "" }),
        ("error", error),
        ("error_hidden", if error.is_empty() { "hidden" } else { "" }),
    ])
}

#[expect(clippy::result_large_err, reason = "the error is the response to send")]
/// Instance admins only; anyone else gets the same 404 as an unknown page.
async fn admin(req: &HttpRequest, stores: &Stores) -> Result<User, HttpResponse> {
    match current_user(req, stores).await {
        Some(u) if u.is_admin => Ok(u),
        Some(_) => Err(HttpResponse::NotFound().finish()),
        None => Err(redirect("/login")),
    }
}

#[get("/settings/storage")]
async fn storage_page(req: HttpRequest, stores: web::Data<Stores>, files: web::Data<Storage>) -> HttpResponse {
    match admin(&req, &stores).await {
        Ok(user) => page(&req, &user, &stores, &files, "", StatusCode::OK).await,
        Err(res) => res,
    }
}

/// Builds the new storage, proves it works, copies the existing files over,
/// and only then saves the settings and switches to it.
#[post("/api/v1/admin/storage")]
async fn save_storage(
    req: HttpRequest, stores: web::Data<Stores>, files: web::Data<Storage>, form: web::Form<HashMap<String, String>>,
) -> HttpResponse {
    let user = match admin(&req, &stores).await {
        Ok(u) => u,
        Err(res) => return res,
    };
    let current = files.config();
    // Start from what is saved, then apply the form; an empty secret keeps the saved one.
    let mut saved = match stores.instance.settings().await {
        Ok(saved) => saved,
        Err(e) => {
            let msg = format!("Could not read the current settings, nothing was changed: {}", explain(&e));
            return page(&req, &user, &stores, &files, &msg, StatusCode::INTERNAL_SERVER_ERROR).await;
        }
    };
    for (key, _, _) in FIELDS {
        match form.get(key).map(|v| v.trim()) {
            Some("") if key == "s3_secret_access_key" => {}
            Some(v) => { saved.insert(key.into(), v.into()); }
            None => {}
        }
    }
    let next = Config::resolve(&saved);
    let outcome: Result<usize, String> = async {
        let store = next.build()?;
        storage::probe(store.as_ref()).await
            .map_err(|e| format!("Bento could not write to this storage, nothing was changed: {e}"))?;
        let copied = if next == current {
            0
        } else {
            let keys = stores.instance.files().await
                .map_err(|e| format!("Could not list the files, nothing was changed: {}", explain(&e)))?;
            storage::copy_all(&keys, files.store().as_ref(), store.as_ref()).await
                .map_err(|e| format!("{e} Nothing was changed."))?
        };
        // Environment-set fields stay out of the database: they win anyway.
        saved.retain(|key, _| FIELDS.iter().any(|(k, _, _)| k == key) && next.env_var(key).is_none());
        stores.instance.save_settings(&saved).await.map_err(|e| format!("Could not save: {}", explain(&e)))?;
        tracing::info!("file storage switched to {}", next.describe());
        files.replace(next.clone(), store);
        Ok(copied)
    }.await;
    match outcome {
        Ok(copied) => redirect(&format!("/settings/storage?saved=1&copied={copied}")),
        Err(msg) => page(&req, &user, &stores, &files, &msg, StatusCode::UNPROCESSABLE_ENTITY).await,
    }
}
