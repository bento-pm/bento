use actix_multipart::form::{MultipartForm, bytes::Bytes, text::Text};
use actix_web::http::StatusCode;
use actix_web::{HttpRequest, HttpResponse, get, post, web};
use serde::Deserialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::{User, current_user};
use crate::storage::{self, ImageChange, Storage};
use crate::web::{escape, initials, redirect, settings_page};

const LIST: &str = include_str!("../html/settings/workspaces.html");
const FORM: &str = include_str!("../html/settings/workspace-form.html");

/// Icon colours: names of `--color-*` tokens, so both themes stay in charge of the hex.
pub const COLORS: [&str; 8] = ["indigo", "blue", "teal", "green", "yellow", "orange", "red", "pink"];
pub const ICON_GENERAL: &str = r#"<svg viewBox="0 0 16 16"><rect x="2.5" y="2.5" width="11" height="11" rx="2.5"/><path d="M5.5 6h5M5.5 8.5h5M5.5 11h3"/></svg>"#;
const ICON_CHECK: &str = r#"<svg class="menu-check" viewBox="0 0 16 16"><path d="m3.5 8.5 3 3 6-7"/></svg>"#;
const ICON_CHEVRON: &str = r#"<svg class="settings-chevron" viewBox="0 0 16 16"><path d="m6 4 4 4-4 4"/></svg>"#;
const CRUMB: &str = r#"<a class="crumb" href="/settings/workspaces"><svg viewBox="0 0 16 16"><path d="M10 4 6 8l4 4"/></svg>Workspaces</a>"#;

pub struct Workspace {
    pub id: Uuid,
    pub name: String,
    pub url_key: String,
    pub color: String,
    pub has_icon: bool,
    /// updated_at as epoch seconds: busts the icon cache after an edit.
    pub version: i64,
    pub role: String,
    pub members: i64,
}

impl Workspace {
    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }

    /// Uploaded logo, or initials on the workspace colour. `size` is a `.ws-icon-*` modifier.
    pub fn icon_html(&self, size: &str) -> String {
        if self.has_icon {
            format!(r#"<img class="ws-icon ws-icon-{size}" src="/workspaces/{}/icon?v={}" alt="">"#, self.id, self.version)
        } else {
            format!(
                r#"<span class="ws-icon ws-icon-{size}" style="--ws-color: var(--color-{})" aria-hidden="true">{}</span>"#,
                self.color, escape(&initials(&self.name)),
            )
        }
    }
}

/// Workspaces the user belongs to, with their role and the member count, by name.
pub async fn list_for(pool: &PgPool, user_id: Uuid) -> Vec<Workspace> {
    sqlx::query_as::<_, (Uuid, String, String, String, bool, i64, String, i64)>(
        "SELECT w.id, w.name, w.url_key, w.color, w.icon_key IS NOT NULL,
                extract(epoch FROM w.updated_at)::bigint, m.role,
                (SELECT count(*) FROM workspace_members x WHERE x.workspace_id = w.id)
         FROM workspaces w JOIN workspace_members m ON m.workspace_id = w.id AND m.user_id = $1
         ORDER BY lower(w.name)",
    )
    .bind(user_id)
    .fetch_all(pool).await
    .unwrap_or_default()
    .into_iter()
    .map(|(id, name, url_key, color, has_icon, version, role, members)| Workspace {
        id, name, url_key, color, has_icon, version, role, members,
    })
    .collect()
}

/// The workspace picked last, or the first one if that one is gone.
pub fn current<'a>(list: &'a [Workspace], user: &User) -> Option<&'a Workspace> {
    list.iter().find(|w| Some(w.id) == user.current_workspace_id).or(list.first())
}

/// "Switch workspace" submenu entries: 18px icon, name, check on the current one.
pub fn switch_menu_html(list: &[Workspace], current: &Workspace) -> String {
    list.iter().map(|ws| {
        let label = format!(r#"{}<span class="menu-label">{}</span>"#, ws.icon_html("menu"), escape(&ws.name));
        if ws.id == current.id {
            format!(r#"<div class="menu-item" role="menuitemradio" aria-checked="true">{label}{ICON_CHECK}</div>"#)
        } else {
            format!(
                r#"<form method="post" action="/api/v1/workspaces/{}/switch"><button class="menu-item" role="menuitemradio" aria-checked="false" type="submit">{label}</button></form>"#,
                ws.id,
            )
        }
    }).collect()
}

fn public_host() -> String {
    let url = crate::config::PUBLIC_URL.get().cloned().unwrap_or_else(|| "http://localhost:8080".into());
    let host = url.split("://").nth(1).unwrap_or(&url).trim_end_matches('/').to_string();
    format!("{host}/")
}

// ───────────────────────── List ─────────────────────────

#[get("/settings/workspaces")]
async fn list_page(req: HttpRequest, pool: web::Data<PgPool>) -> HttpResponse {
    let Some(user) = current_user(&req, &pool).await else {
        return redirect("/login");
    };
    let list = list_for(&pool, user.id).await;
    let current = current(&list, &user);
    let host = public_host();
    // Admins open the workspace settings from the row; members see it read-only.
    // Switching lives in the account menu, as in Linear.
    let rows: String = list.iter().map(|ws| {
        let members = if ws.members == 1 { "1 member".to_string() } else { format!("{} members", ws.members) };
        let is_current = current.is_some_and(|c| c.id == ws.id);
        let inner = format!(
            r#"{icon}
        <span class="settings-text"><span class="settings-label">{dot}{name}</span><span class="settings-desc">{host}{key}</span></span>
        <span class="settings-meta">{members}</span>
        <span class="role-pill">{role}</span>"#,
            icon = ws.icon_html("md"), name = escape(&ws.name), host = escape(&host), key = escape(&ws.url_key),
            dot = if is_current { r#"<span class="current-dot" title="Current workspace"></span>"# } else { "" },
            role = if ws.is_admin() { "Admin" } else { "Member" },
        );
        if ws.is_admin() {
            format!(r#"<a class="settings-row" href="/settings/workspaces/{}">{inner}{ICON_CHEVRON}</a>"#, ws.id)
        } else {
            format!(r#"<div class="settings-row">{inner}</div>"#)
        }
    }).collect();
    let flash = match req.query_string() {
        q if q.contains("created=1") => "Workspace created. You are now in it.",
        q if q.contains("deleted=1") => "Workspace deleted.",
        _ => "",
    };
    settings_page(&req, &user, current, StatusCode::OK, "workspaces", "Workspaces", LIST, &[
        ("header_actions_html", r#"<a class="btn btn-primary" href="/settings/workspaces/new"><svg viewBox="0 0 16 16" width="16" height="16"><path d="M8 3.5v9M3.5 8h9"/></svg>Create workspace</a>"#),
        ("rows_html", &rows),
        ("list_hidden", if list.is_empty() { "hidden" } else { "" }),
        ("empty_hidden", if list.is_empty() { "" } else { "hidden" }),
        ("flash", flash),
        ("flash_hidden", if flash.is_empty() { "hidden" } else { "" }),
    ])
}

// ───────────────────────── Create / edit form ─────────────────────────

/// What the form shows: the stored workspace, or what the user just typed when it was refused.
struct Values {
    name: String,
    url_key: String,
    color: String,
}

fn form_page(
    req: &HttpRequest, user: &User, list: &[Workspace], editing: Option<&Workspace>,
    values: &Values, error: &str, status: StatusCode,
) -> HttpResponse {
    let colors: String = COLORS.iter().map(|c| format!(
        r#"<label class="swatch" title="{c}"><input type="radio" name="color" value="{c}" {checked} data-color><span style="--ws-color: var(--color-{c})"></span></label>"#,
        checked = if *c == values.color { "checked" } else { "" },
    )).collect();
    // Live preview; the uploaded logo wins over initials when there is one.
    let preview = match editing {
        Some(ws) if ws.has_icon => ws.icon_html("md"),
        _ => format!(
            r#"<span class="ws-icon ws-icon-md" style="--ws-color: var(--color-{})" aria-hidden="true">{}</span>"#,
            values.color, escape(&initials(&values.name)),
        ),
    };
    let saved = req.query_string().contains("saved=1");
    let delete_error = req.query_string().contains("delete_error=1");
    let error = if error.is_empty() && req.query_string().contains("image_error=1") {
        "The logo could not be stored, check Settings → Storage. Everything else was saved."
    } else {
        error
    };
    // Deletion is a plain card with a danger button (spec §7); the name check happens in a dialog.
    let danger = match editing {
        Some(ws) => format!(
            r#"<h2 class="settings-section">Danger zone</h2>
    <div class="settings-card">
      <div class="settings-row">
        <span class="settings-text"><span class="settings-label">Delete workspace</span><span class="settings-desc">Removes the workspace and every membership in it. This cannot be undone.</span>{err}</span>
        <button class="btn btn-danger" type="button" popovertarget="delete-dialog">Delete workspace…</button>
      </div>
    </div>
    <div class="dialog" id="delete-dialog" popover role="dialog" aria-labelledby="delete-title">
      <form method="post" action="/api/v1/workspaces/{id}/delete">
        <h2 id="delete-title">Delete {name}?</h2>
        <p>Type <strong>{name}</strong> to confirm. Everyone loses access to it.</p>
        <input class="input" name="confirm" aria-label="Workspace name" required autocomplete="off" autofocus>
        <div class="settings-actions">
          <button class="btn btn-ghost" type="button" popovertarget="delete-dialog" popovertargetaction="hide">Cancel</button>
          <button class="btn btn-danger" type="submit">Delete workspace</button>
        </div>
      </form>
    </div>"#,
            id = ws.id, name = escape(&ws.name),
            err = if delete_error { r#"<span class="settings-error">The name did not match, nothing was deleted.</span>"# } else { "" },
        ),
        None => String::new(),
    };
    let (title, active, action, submit) = match editing {
        Some(ws) => ("Workspace", "workspace", format!("/api/v1/workspaces/{}", ws.id), "Save changes"),
        None => ("Create workspace", "workspaces", "/api/v1/workspaces".to_string(), "Create workspace"),
    };
    let flash = if saved { "Workspace saved." } else { "" };
    settings_page(req, user, current(list, user), status, active, title, FORM, &[
        ("form_action", &action),
        ("ws_name", &values.name),
        ("url_key", &values.url_key),
        ("host", &public_host()),
        ("colors_html", &colors),
        ("preview_html", &preview),
        ("remove_hidden", if editing.is_some_and(|w| w.has_icon) { "" } else { "hidden" }),
        ("submit", submit),
        ("error", error),
        ("error_hidden", if error.is_empty() { "hidden" } else { "" }),
        ("flash", flash),
        ("flash_hidden", if flash.is_empty() { "hidden" } else { "" }),
        ("danger_html", &danger),
        ("crumb_html", CRUMB),
    ])
}

#[get("/settings/workspaces/new")]
async fn new_page(req: HttpRequest, pool: web::Data<PgPool>) -> HttpResponse {
    let Some(user) = current_user(&req, &pool).await else {
        return redirect("/login");
    };
    let list = list_for(&pool, user.id).await;
    let values = Values { name: String::new(), url_key: String::new(), color: "indigo".into() };
    form_page(&req, &user, &list, None, &values, "", StatusCode::OK)
}

#[get("/settings/workspaces/{id}")]
async fn edit_page(req: HttpRequest, pool: web::Data<PgPool>, id: web::Path<Uuid>) -> HttpResponse {
    let Some(user) = current_user(&req, &pool).await else {
        return redirect("/login");
    };
    let list = list_for(&pool, user.id).await;
    let Some(ws) = list.iter().find(|w| w.id == *id && w.is_admin()) else {
        return redirect("/settings/workspaces");
    };
    let values = Values { name: ws.name.clone(), url_key: ws.url_key.clone(), color: ws.color.clone() };
    form_page(&req, &user, &list, Some(ws), &values, "", StatusCode::OK)
}

#[derive(MultipartForm)]
struct WorkspaceForm {
    name: Text<String>,
    url_key: Option<Text<String>>,
    color: Option<Text<String>>,
    #[multipart(limit = "512KB")]
    icon: Option<Bytes>,
    remove_icon: Option<Text<String>>,
}

/// "My Team!" → "my-team". Falls back to "workspace" when nothing usable is left.
fn slugify(name: &str) -> String {
    let mut slug = String::new();
    for c in name.to_lowercase().chars() {
        // Latin accents → base letter, as the browser does with normalize("NFD").
        let c = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_end_matches('-').chars().take(32).collect();
    let slug = slug.trim_end_matches('-').to_string();
    if slug.len() < 2 { "workspace".into() } else { slug }
}

fn valid_url_key(key: &str) -> bool {
    let b = key.as_bytes();
    (2..=32).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Checks the form; on refusal returns the message and what to show back in the form.
fn validate(form: WorkspaceForm) -> Result<(Values, ImageChange), (String, Values)> {
    let name = form.name.trim().to_string();
    let typed_key = form.url_key.map(|k| k.trim().to_lowercase()).unwrap_or_default();
    let url_key = if typed_key.is_empty() { slugify(&name) } else { typed_key };
    let color = form.color.map(|c| c.into_inner()).filter(|c| COLORS.contains(&c.as_str()))
        .unwrap_or_else(|| "indigo".into());
    let values = Values { name, url_key, color };

    if values.name.is_empty() || values.name.chars().count() > 64 {
        return Err(("Name must be between 1 and 64 characters.".into(), values));
    }
    if !valid_url_key(&values.url_key) {
        return Err(("URL can use 2 to 32 lowercase letters, digits and dashes, and must start with a letter or digit.".into(), values));
    }
    match storage::image_change(form.icon, form.remove_icon.is_some()) {
        Ok(icon) => Ok((values, icon)),
        Err(msg) => Err((msg.into(), values)),
    }
}

fn is_unique_violation(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(d) if d.code().as_deref() == Some("23505"))
}

const URL_TAKEN: &str = "This URL is already used by another workspace.";
const SAVE_FAILED: &str = "Something went wrong, nothing was saved. Try again.";

/// Sets a workspace's logo from $1 key / $2 type; returns the key it replaces (see storage::apply_image).
const SET_ICON: &str = "WITH old AS (SELECT icon_key FROM workspaces WHERE id = $3)
     UPDATE workspaces SET icon_key = $1, icon_type = $2, updated_at = now() FROM old
     WHERE workspaces.id = $3 RETURNING old.icon_key";

#[post("/api/v1/workspaces")]
async fn create(
    req: HttpRequest, pool: web::Data<PgPool>, files: web::Data<Storage>, MultipartForm(form): MultipartForm<WorkspaceForm>,
) -> HttpResponse {
    let Some(user) = current_user(&req, &pool).await else {
        return redirect("/login");
    };
    let list = list_for(&pool, user.id).await;
    let (values, icon) = match validate(form) {
        Ok(v) => v,
        Err((msg, values)) => return form_page(&req, &user, &list, None, &values, &msg, StatusCode::UNPROCESSABLE_ENTITY),
    };
    // One statement: the workspace, the creator as admin, and it becomes their current one.
    let id = Uuid::new_v4();
    let created = sqlx::query(
        "WITH w AS (INSERT INTO workspaces (id, name, url_key, color) VALUES ($1, $2, $3, $4) RETURNING id),
              m AS (INSERT INTO workspace_members (workspace_id, user_id, role) SELECT id, $5, 'admin' FROM w)
         UPDATE users SET current_workspace_id = (SELECT id FROM w) WHERE id = $5",
    )
    .bind(id).bind(&values.name).bind(&values.url_key).bind(&values.color).bind(user.id)
    .execute(pool.get_ref()).await;
    if let Err(e) = created {
        let msg = if is_unique_violation(&e) { URL_TAKEN } else { SAVE_FAILED };
        return form_page(&req, &user, &list, None, &values, msg, StatusCode::UNPROCESSABLE_ENTITY);
    }
    // The workspace exists now; a logo that fails to store is reported on its settings page.
    match storage::apply_image(&files, &pool, icon, &format!("workspaces/{id}"), SET_ICON, id).await {
        Ok(()) => redirect("/settings/workspaces?created=1"),
        Err(_) => redirect(&format!("/settings/workspaces/{id}?image_error=1")),
    }
}

#[post("/api/v1/workspaces/{id}")]
async fn update(
    req: HttpRequest, pool: web::Data<PgPool>, files: web::Data<Storage>, id: web::Path<Uuid>,
    MultipartForm(form): MultipartForm<WorkspaceForm>,
) -> HttpResponse {
    let Some(user) = current_user(&req, &pool).await else {
        return redirect("/login");
    };
    let list = list_for(&pool, user.id).await;
    let Some(ws) = list.iter().find(|w| w.id == *id && w.is_admin()) else {
        return HttpResponse::Forbidden().finish();
    };
    let (values, icon) = match validate(form) {
        Ok(v) => v,
        Err((msg, values)) => return form_page(&req, &user, &list, Some(ws), &values, &msg, StatusCode::UNPROCESSABLE_ENTITY),
    };
    let saved = sqlx::query("UPDATE workspaces SET name = $1, url_key = $2, color = $3, updated_at = now() WHERE id = $4")
        .bind(&values.name).bind(&values.url_key).bind(&values.color).bind(ws.id)
        .execute(pool.get_ref()).await;
    if let Err(e) = saved {
        let msg = if is_unique_violation(&e) { URL_TAKEN } else { SAVE_FAILED };
        return form_page(&req, &user, &list, Some(ws), &values, msg, StatusCode::UNPROCESSABLE_ENTITY);
    }
    match storage::apply_image(&files, &pool, icon, &format!("workspaces/{}", ws.id), SET_ICON, ws.id).await {
        Ok(()) => redirect(&format!("/settings/workspaces/{}?saved=1", ws.id)),
        Err(e) => {
            tracing::warn!("workspace {} logo: {e}", ws.id);
            redirect(&format!("/settings/workspaces/{}?image_error=1", ws.id))
        }
    }
}

#[derive(Deserialize)]
struct DeleteForm {
    confirm: String,
}

#[post("/api/v1/workspaces/{id}/delete")]
async fn delete(
    req: HttpRequest, pool: web::Data<PgPool>, files: web::Data<Storage>, id: web::Path<Uuid>, form: web::Form<DeleteForm>,
) -> HttpResponse {
    let Some(user) = current_user(&req, &pool).await else {
        return redirect("/login");
    };
    let list = list_for(&pool, user.id).await;
    let Some(ws) = list.iter().find(|w| w.id == *id && w.is_admin()) else {
        return HttpResponse::Forbidden().finish();
    };
    if form.confirm.trim() != ws.name {
        return redirect(&format!("/settings/workspaces/{}?delete_error=1", ws.id));
    }
    let deleted: Result<Option<String>, _> = sqlx::query_scalar("DELETE FROM workspaces WHERE id = $1 RETURNING icon_key")
        .bind(ws.id).fetch_one(pool.get_ref()).await;
    match deleted {
        Ok(icon_key) => {
            if let Some(key) = icon_key { files.delete(&key).await }
            redirect("/settings/workspaces?deleted=1")
        }
        Err(_) => redirect(&format!("/settings/workspaces/{}", ws.id)),
    }
}

#[post("/api/v1/workspaces/{id}/switch")]
async fn switch(req: HttpRequest, pool: web::Data<PgPool>, id: web::Path<Uuid>) -> HttpResponse {
    let Some(user) = current_user(&req, &pool).await else {
        return redirect("/login");
    };
    // The membership check is in the WHERE: switching to someone else's workspace changes nothing.
    let _ = sqlx::query(
        "UPDATE users SET current_workspace_id = $1
         WHERE id = $2 AND EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND user_id = $2)",
    )
    .bind(*id).bind(user.id)
    .execute(pool.get_ref()).await;
    redirect("/")
}

#[get("/workspaces/{id}/icon")]
async fn icon_file(req: HttpRequest, pool: web::Data<PgPool>, files: web::Data<Storage>, id: web::Path<Uuid>) -> HttpResponse {
    let Some(user) = current_user(&req, &pool).await else {
        return HttpResponse::NotFound().finish();
    };
    // Members only: someone else's workspace is a plain 404.
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT w.icon_key, w.icon_type FROM workspaces w
         JOIN workspace_members m ON m.workspace_id = w.id AND m.user_id = $2
         WHERE w.id = $1 AND w.icon_key IS NOT NULL",
    )
    .bind(*id).bind(user.id)
    .fetch_optional(pool.get_ref()).await.ok().flatten();
    let Some((key, kind)) = row else {
        return HttpResponse::NotFound().finish();
    };
    crate::web::image_response(files.get(&key).await, &kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_and_keys() {
        assert_eq!(slugify("My Team!"), "my-team");
        assert_eq!(slugify("  Équipe  Core  "), "equipe-core");
        assert_eq!(slugify("!"), "workspace");
        assert_eq!(slugify(&"a".repeat(40)).len(), 32);
        assert!(valid_url_key("bento"));
        assert!(valid_url_key("a1-b2"));
        assert!(!valid_url_key("-bento"));
        assert!(!valid_url_key("Bento"));
        assert!(!valid_url_key("b"));
        assert!(!valid_url_key("a/b"));
    }
}
