use crate::auth::{Accounts, current_user};
use actix_web::{HttpRequest, HttpResponse, get};

// Templates are baked into the binary; `{{key}}` placeholders, mlab-style.
const LOGIN: &str = include_str!("../../../html/login.html");
const DASHBOARD: &str = include_str!("../../../html/dashboard.html");

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn render(tpl: &str, vars: &[(&str, &str)]) -> HttpResponse {
    let mut out = tpl.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{{{k}}}}}"), &escape(v));
    }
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
async fn login_page(req: HttpRequest, accounts: Accounts) -> HttpResponse {
    if current_user(&req, &accounts).await.is_some() {
        return redirect("/");
    }
    let error = match req.query_string() {
        q if q.contains("error=1") => "Incorrect email or password.",
        q if q.contains("error=2") => "Something went wrong, try again.",
        _ => "",
    };
    render(
        LOGIN,
        &[("theme", theme(&req)), ("error", error), ("error_hidden", if error.is_empty() { "hidden" } else { "" })],
    )
}

#[get("/")]
async fn dashboard(req: HttpRequest, accounts: Accounts) -> HttpResponse {
    let Some(user) = current_user(&req, &accounts).await else {
        return redirect("/login");
    };
    let initial = user.name.chars().next().unwrap_or('?').to_uppercase().to_string();
    let theme = theme(&req);
    let theme_label = match theme {
        "light" => "Light",
        "dark" => "Dark",
        _ => "System",
    };
    render(
        DASHBOARD,
        &[
            ("theme", theme),
            ("theme_label", theme_label),
            ("name", &user.name),
            ("email", &user.email),
            ("initial", &initial),
        ],
    )
}
