use actix_web::http::StatusCode;
use actix_web::{HttpRequest, HttpResponse, get, web};

use bento_domain::{User, UserId, Workspace};

use crate::Stores;
use crate::auth::current_user;
use crate::workspace;

// Templates are baked into the binary; `{{key}}` placeholders, mlab-style.
const LOGIN: &str = include_str!("../html/login.html");
const DASHBOARD: &str = include_str!("../html/dashboard.html");
const SETTINGS_LAYOUT: &str = include_str!("../html/settings/layout.html");
const SETTINGS_PROFILE: &str = include_str!("../html/settings/profile.html");
const SETTINGS_PREFERENCES: &str = include_str!("../html/settings/preferences.html");

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('"', "&quot;").replace('\'', "&#39;")
}

/// Single pass over the template, so a value containing `{{key}}` is never expanded.
/// Values are HTML-escaped, except keys ending in `_html`: those are markup built
/// by our own code, which escapes every user value it puts in.
fn fill(tpl: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(tpl.len());
    let mut rest = tpl;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start.saturating_add(2)..];
        match after.find("}}").map(|end| (&after[..end], end)) {
            Some((key, end)) if let Some((_, v)) = vars.iter().find(|(k, _)| *k == key) => {
                if key.ends_with("_html") { out.push_str(v) } else { out.push_str(&escape(v)) }
                rest = &after[end.saturating_add(2)..];
            }
            _ => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn render(tpl: &str, vars: &[(&str, &str)]) -> HttpResponse {
    render_status(StatusCode::OK, tpl, vars)
}

pub fn render_status(status: StatusCode, tpl: &str, vars: &[(&str, &str)]) -> HttpResponse {
    HttpResponse::build(status).content_type("text/html; charset=utf-8").body(fill(tpl, vars))
}

/// Theme picked in Settings → Preferences (assets/js/theme.js); "system" follows the OS.
pub fn theme(req: &HttpRequest) -> &'static str {
    match req.cookie("bento_theme").as_ref().map(|c| c.value()) {
        Some("light") => "light",
        Some("dark") => "dark",
        _ => "system",
    }
}

pub fn redirect(to: &str) -> HttpResponse {
    HttpResponse::SeeOther().insert_header(("Location", to)).finish()
}

pub fn initials(name: &str) -> String {
    name.split_whitespace().take(2).filter_map(|w| w.chars().next())
        .flat_map(char::to_uppercase).collect()
}

/// A stored image (logo, photo). Its URL changes with each upload, so it can be cached for good.
pub fn image_response(data: Option<web::Bytes>, kind: &str) -> HttpResponse {
    match data {
        Some(data) => HttpResponse::Ok()
            .content_type(kind.to_string())
            .insert_header(("Cache-Control", "private, max-age=31536000, immutable"))
            .body(data),
        None => HttpResponse::NotFound().finish(),
    }
}

/// Profile photo, or initials. `size` is an `.avatar-*` modifier ("" for the default).
pub fn avatar_html(id: UserId, name: &str, avatar_key: Option<&str>, size: &str) -> String {
    let class = if size.is_empty() { "avatar".to_string() } else { format!("avatar avatar-{size}") };
    match avatar_key {
        // The key is a fresh UUID per upload: a perfect cache-buster.
        Some(key) => format!(r#"<img class="{class}" src="/users/{id}/avatar?v={}" alt="">"#, escape(key.rsplit('/').next().unwrap_or(key))),
        None => format!(r#"<span class="{class}" aria-hidden="true">{}</span>"#, escape(&initials(name))),
    }
}

/// Settings pages share one layout: the sidebar marks `active` and shows the
/// Workspace section only when the user administers their current workspace.
#[expect(clippy::too_many_arguments, reason = "each page fills the same layout")]
pub fn settings_page(
    req: &HttpRequest, user: &User, current: Option<&Workspace>, status: StatusCode,
    active: &str, title: &str, body: &str, extra: &[(&str, &str)],
) -> HttpResponse {
    let nav = |key: &str| if key == active { "active" } else { "" };
    let workspace_nav = match current {
        Some(ws) if ws.is_admin() => format!(
            r#"<div class="sb-section">Administration</div>
  <nav class="sb-nav">
    <a class="sb-item {}" href="/settings/workspaces/{}">{}Workspace</a>
  </nav>"#,
            nav("workspace"), ws.id, workspace::ICON_GENERAL,
        ),
        _ => String::new(),
    };
    let instance_nav = if user.is_admin {
        format!(r#"<div class="sb-section">Instance</div>
  <nav class="sb-nav">
    <a class="sb-item {}" href="/settings/storage"><svg viewBox="0 0 16 16"><ellipse cx="8" cy="4" rx="5.5" ry="2"/><path d="M2.5 4v8c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2V4M2.5 8c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2"/></svg>Storage</a>
  </nav>"#, nav("storage"))
    } else {
        String::new()
    };
    let workspace_nav = workspace_nav + &instance_nav;
    let user_initials = initials(&user.name);
    let mut vars: Vec<(&str, &str)> = extra.to_vec();
    vars.extend([
        ("theme", theme(req)),
        ("title", title),
        ("header_actions_html", ""),
        ("crumb_html", ""),
        ("workspace_nav_html", workspace_nav.as_str()),
        ("nav_preferences", nav("preferences")),
        ("nav_profile", nav("profile")),
        ("nav_workspaces", nav("workspaces")),
        ("name", &user.name),
        ("email", &user.email),
        ("initial", &user_initials),
    ]);
    // Page body goes into the layout first, so its own {{keys}} are filled by the same pass.
    render_status(status, &SETTINGS_LAYOUT.replace("{{content}}", body), &vars)
}

#[get("/login")]
async fn login_page(req: HttpRequest, stores: web::Data<Stores>) -> HttpResponse {
    if current_user(&req, &stores).await.is_some() {
        return redirect("/");
    }
    let error = match req.query_string() {
        q if q.contains("error=1") => "Incorrect email or password.",
        q if q.contains("error=2") => "Something went wrong, try again.",
        _ => "",
    };
    render(LOGIN, &[("theme", theme(&req)), ("error", error), ("error_hidden", if error.is_empty() { "hidden" } else { "" })])
}

#[get("/")]
async fn dashboard(req: HttpRequest, stores: web::Data<Stores>) -> HttpResponse {
    let Some(user) = current_user(&req, &stores).await else {
        return redirect("/login");
    };
    let list = workspace::list_for(&stores, user.id).await;
    let Some(current) = workspace::current(&list, &user) else {
        return redirect("/settings/workspaces");
    };
    render(DASHBOARD, &[
        ("theme", theme(&req)),
        ("name", &user.name),
        ("email", &user.email),
        ("initial", &initials(&user.name)),
        ("ws_name", &current.name),
        ("ws_role", if current.is_admin() { "Admin" } else { "Member" }),
        ("avatar_html", &avatar_html(user.id, &user.name, user.avatar_key.as_deref(), "md")),
        ("ws_icon_html", &workspace::icon_html(current, "sm")),
        ("ws_switch_html", &workspace::switch_menu_html(&list, current)),
        ("ws_admin_html", &if current.is_admin() {
            format!(r#"<a class="menu-item" role="menuitem" href="/settings/workspaces/{}"><span class="menu-label">Workspace settings</span></a>
    <div class="menu-sep" role="separator"></div>"#, current.id)
        } else {
            String::new()
        }),
    ])
}

#[get("/settings")]
async fn settings_home() -> HttpResponse {
    redirect("/settings/preferences")
}

#[get("/settings/{page}")]
async fn settings(req: HttpRequest, stores: web::Data<Stores>, page: web::Path<String>) -> HttpResponse {
    let Some(user) = current_user(&req, &stores).await else {
        return redirect("/login");
    };
    let (title, body) = match page.as_str() {
        "profile" => ("Profile", SETTINGS_PROFILE),
        "preferences" => ("Preferences", SETTINGS_PREFERENCES),
        _ => return HttpResponse::NotFound().finish(),
    };
    let list = workspace::list_for(&stores, user.id).await;
    let theme = theme(&req);
    let selected = |t: &str| if theme == t { "selected" } else { "" };
    let error = match req.query_string() {
        q if q.contains("error=name") => "Name must be between 1 and 64 characters.",
        q if q.contains("error=image") => "The photo must be a PNG, JPEG, WebP or GIF file of 512 KB or less.",
        q if q.contains("error=storage") => "Your name was saved, but the photo could not be stored. An admin can check Settings → Storage.",
        q if q.contains("error=save") => "Something went wrong, nothing was saved. Try again.",
        _ => "",
    };
    settings_page(&req, &user, workspace::current(&list, &user), StatusCode::OK, &page, title, body, &[
        ("saved_hidden", if req.query_string().contains("saved=1") { "" } else { "hidden" }),
        ("error", error),
        ("error_hidden", if error.is_empty() { "hidden" } else { "" }),
        ("avatar_html", &avatar_html(user.id, &user.name, user.avatar_key.as_deref(), "md")),
        ("remove_hidden", if user.avatar_key.is_some() { "" } else { "hidden" }),
        ("theme_system", selected("system")),
        ("theme_light", selected("light")),
        ("theme_dark", selected("dark")),
    ])
}
