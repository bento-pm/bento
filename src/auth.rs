use actix_web::cookie::{Cookie, SameSite, time::Duration};
use actix_web::{HttpRequest, HttpResponse, post, web};
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use argon2::Argon2;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

const COOKIE: &str = "bento_session";
const SESSION_DAYS: i64 = 30;

pub struct User {
    pub id: Uuid,
    pub email: String,
    pub name: String,
    pub current_workspace_id: Option<Uuid>,
}

/// 244 bits of OS randomness, hex. Two v4 UUIDs avoid pulling `rand` in.
fn random_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn sha256(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

fn hash_password(pw: &str) -> String {
    Argon2::default().hash_password(pw.as_bytes()).expect("argon2 hash").to_string()
}

fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

/// No sign-up yet: the first boot on an empty `users` table creates the admin.
pub async fn ensure_admin(pool: &PgPool) {
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(pool).await.expect("count users");
    if count > 0 {
        return;
    }
    let email = std::env::var("ADMIN_EMAIL").unwrap_or_else(|_| "admin@bento.local".into());
    let password = match std::env::var("ADMIN_PASSWORD") {
        Ok(p) if !p.is_empty() => p,
        _ => {
            let p = random_token()[..20].to_string();
            tracing::warn!("admin created: {email} / {p} (shown once, change it)");
            p
        }
    };
    // Admin plus a first workspace, so a fresh install lands on a usable app.
    sqlx::query(
        "WITH w AS (INSERT INTO workspaces (name, url_key) VALUES ('Bento', 'bento') RETURNING id),
              u AS (INSERT INTO users (email, name, password_hash, is_admin, current_workspace_id)
                    SELECT $1, 'Admin', $2, TRUE, w.id FROM w RETURNING id)
         INSERT INTO workspace_members (workspace_id, user_id, role) SELECT w.id, u.id, 'admin' FROM w, u",
    )
    .bind(email.to_lowercase())
    .bind(hash_password(&password))
    .execute(pool).await.expect("create admin");
    tracing::info!("admin account {email} created");
}

pub async fn current_user(req: &HttpRequest, pool: &PgPool) -> Option<User> {
    let token = req.cookie(COOKIE)?;
    let row: (Uuid, String, String, Option<Uuid>) = sqlx::query_as(
        "SELECT u.id, u.email, u.name, u.current_workspace_id FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = $1 AND s.expires_at > now()",
    )
    .bind(sha256(token.value()))
    .fetch_optional(pool).await.ok()??;
    Some(User { id: row.0, email: row.1, name: row.2, current_workspace_id: row.3 })
}

fn redirect(to: &str) -> HttpResponse {
    HttpResponse::SeeOther().insert_header(("Location", to)).finish()
}

fn session_cookie(value: String, max_age: Duration) -> Cookie<'static> {
    let secure = std::env::var("PUBLIC_URL").is_ok_and(|u| u.starts_with("https://"));
    Cookie::build(COOKIE, value)
        .path("/")
        .http_only(true)
        .secure(secure)
        .same_site(SameSite::Lax)
        .max_age(max_age)
        .finish()
}

#[derive(Deserialize)]
struct LoginForm {
    email: String,
    password: String,
}

// Same cost for unknown emails as for wrong passwords: no account enumeration by timing.
static DUMMY_HASH: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| hash_password("bento-dummy"));

#[post("/api/v1/auth/login")]
async fn login(pool: web::Data<PgPool>, form: web::Form<LoginForm>) -> HttpResponse {
    let row: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, password_hash FROM users WHERE email = $1")
            .bind(form.email.trim().to_lowercase())
            .fetch_optional(pool.get_ref()).await.unwrap_or(None);

    let ok = verify_password(&form.password, row.as_ref().map_or(DUMMY_HASH.as_str(), |r| &r.1));
    let Some((user_id, _)) = row.filter(|_| ok) else {
        return redirect("/login?error=1");
    };

    let token = random_token();
    let saved = sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at) VALUES ($1, $2, now() + make_interval(days => $3))"
    )
    .bind(sha256(&token))
    .bind(user_id)
    .bind(SESSION_DAYS as i32)
    .execute(pool.get_ref()).await;
    if saved.is_err() {
        return redirect("/login?error=2");
    }
    let mut res = redirect("/");
    let _ = res.add_cookie(&session_cookie(token, Duration::days(SESSION_DAYS)));
    res
}

#[post("/api/v1/auth/logout")]
async fn logout(req: HttpRequest, pool: web::Data<PgPool>) -> HttpResponse {
    if let Some(c) = req.cookie(COOKIE) {
        let _ = sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(sha256(c.value()))
            .execute(pool.get_ref()).await;
    }
    let mut res = redirect("/login");
    let _ = res.add_cookie(&session_cookie(String::new(), Duration::ZERO));
    res
}

#[derive(Deserialize)]
struct ProfileForm {
    name: String,
}

#[post("/api/v1/me/profile")]
async fn update_profile(req: HttpRequest, pool: web::Data<PgPool>, form: web::Form<ProfileForm>) -> HttpResponse {
    let Some(user) = current_user(&req, &pool).await else {
        return redirect("/login");
    };
    let name = form.name.trim();
    if name.is_empty() || name.chars().count() > 64 {
        return redirect("/settings/profile");
    }
    let saved = sqlx::query("UPDATE users SET name = $1 WHERE id = $2")
        .bind(name)
        .bind(user.id)
        .execute(pool.get_ref()).await;
    redirect(if saved.is_ok() { "/settings/profile?saved=1" } else { "/settings/profile" })
}
