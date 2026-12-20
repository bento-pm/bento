use actix_web::{HttpRequest, HttpResponse, get, web};
use sqlx::PgPool;

use crate::auth::current_user;

// Templates are baked into the binary; `{{key}}` placeholders, mlab-style.
const LOGIN: &str = include_str!("../html/login.html");
const DASHBOARD: &str = include_str!("../html/dashboard.html");
const SETTINGS_LAYOUT: &str = include_str!("../html/settings/layout.html");
const SETTINGS_PROFILE: &str = include_str!("../html/settings/profile.html");
const SETTINGS_PREFERENCES: &str = include_str!("../html/settings/preferences.html");

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('"', "&quot;").replace('\'', "&#39;")
}

/// Single pass over the template, so a value containing `{{key}}` is never expanded.
fn render(tpl: &str, vars: &[(&str, &str)]) -> HttpResponse {
    let mut out = String::with_capacity(tpl.len());
    let mut rest = tpl;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}").map(|end| (&after[..end], end)) {
            Some((key, end)) if let Some((_, v)) = vars.iter().find(|(k, _)| *k == key) => {
                out.push_str(&escape(v));
                rest = &after[end + 2..];
            }
            _ => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    HttpResponse::Ok().content_type("text/html; charset=utf-8").body(out)
}

/// Theme chosen with the sidebar toggle (assets/js/theme.js); "system" follows the OS.
fn theme(req: &HttpRequest) -> &'static str {
    match req.cookie("bento_theme").as_ref().map(|c| c.value()) {
        Some("light") => "light",
        Some("dark") => "dark",
        _ => "system",
    }
}

fn redirect(to: &str) -> HttpResponse {
    HttpResponse::SeeOther().insert_header(("Location", to)).finish()
}

#[get("/login")]
async fn login_page(req: HttpRequest, pool: web::Data<PgPool>) -> HttpResponse {
    if current_user(&req, &pool).await.is_some() {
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
async fn dashboard(req: HttpRequest, pool: web::Data<PgPool>) -> HttpResponse {
    let Some(user) = current_user(&req, &pool).await else {
        return redirect("/login");
    };
    let initial = user.name.chars().next().unwrap_or('?').to_uppercase().to_string();
    let theme = theme(&req);
    let theme_label = match theme { "light" => "Light", "dark" => "Dark", _ => "System" };
    render(DASHBOARD, &[("theme", theme), ("theme_label", theme_label), ("name", &user.name), ("email", &user.email), ("initial", &initial)])
}

#[get("/settings")]
async fn settings_home() -> HttpResponse {
    redirect("/settings/preferences")
}

#[get("/settings/{page}")]
async fn settings(req: HttpRequest, pool: web::Data<PgPool>, page: web::Path<String>) -> HttpResponse {
    let Some(user) = current_user(&req, &pool).await else {
        return redirect("/login");
    };
    let theme = theme(&req);
    let selected = |t: &str| if theme == t { "selected" } else { "" };
    let initial = user.name.chars().next().unwrap_or('?').to_uppercase().to_string();
    let (title, body) = match page.as_str() {
        "profile" => ("Profile", SETTINGS_PROFILE),
        "preferences" => ("Preferences", SETTINGS_PREFERENCES),
        _ => return HttpResponse::NotFound().finish(),
    };
    // Page body goes into the layout first, so its own {{keys}} are filled by the same render.
    let tpl = SETTINGS_LAYOUT.replace("{{content}}", body);
    render(&tpl, &[
        ("theme", theme),
        ("title", title),
        ("nav_profile", if title == "Profile" { "active" } else { "" }),
        ("nav_preferences", if title == "Preferences" { "active" } else { "" }),
        ("name", &user.name),
        ("email", &user.email),
        ("initial", &initial),
        ("saved_hidden", if req.query_string().contains("saved=1") { "" } else { "hidden" }),
        ("theme_system", selected("system")),
        ("theme_light", selected("light")),
        ("theme_dark", selected("dark")),
    ])
}
