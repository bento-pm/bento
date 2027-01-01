//! What Bento asks GitHub as the app of a workspace (ADR-0049), and what it says of the connection.

use std::collections::BTreeMap;

use aws_lc_rs::hmac;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use bento_api::{GitHubAccount, GitHubCheck, GitHubProblem, GitHubRepository, GitHubStatus, GitHubStep};
use bento_domain::GitHubApp;
use chrono::{DateTime, Utc};
use reqwest::{Client, Method, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::webhooks::{Seal, outside};

pub const WEB: &str = "https://github.com";
const API: &str = "https://api.github.com";
/// What the app asks for, to read. GitHub adds `metadata` to every app.
const PERMISSIONS: [&str; 2] = ["issues", "metadata"];
/// GitHub takes 34 characters at most.
const APP_NAME_MAX: usize = 34;

/// Calls the API of GitHub.
pub struct GitHub {
    client: Client,
    api: String,
    /// Something is to be read there now.
    pub due: Notify,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    /// 401, 404 or 410: GitHub does not know who asks, or what for.
    Unknown,
    /// Another answer than a success.
    Refused(u16),
    /// No answer, or one that cannot be read.
    Silent,
}

/// What GitHub gives of an app just made, its keys included.
#[derive(Deserialize)]
pub struct Made {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub pem: String,
    pub webhook_secret: Option<String>,
}

#[derive(Deserialize)]
struct Installation {
    id: i64,
    account: Account,
    html_url: String,
    #[serde(default)]
    permissions: serde_json::Map<String, Value>,
    suspended_at: Option<String>,
}

#[derive(Deserialize)]
struct Account {
    // An enterprise has a slug instead.
    #[serde(alias = "slug")]
    login: String,
}

#[derive(Deserialize)]
struct Token {
    token: String,
}

#[derive(Deserialize)]
struct Named {
    full_name: String,
}

#[derive(Deserialize)]
struct Repositories {
    total_count: u64,
    repositories: Vec<Repository>,
}

#[derive(Deserialize)]
struct Repository {
    full_name: String,
    private: bool,
}

#[derive(Deserialize)]
struct Delivery {
    delivered_at: DateTime<Utc>,
    event: String,
    status_code: u16,
}

impl GitHub {
    pub fn new() -> reqwest::Result<Self> {
        Ok(Self { client: outside(true, "Bento")?, api: API.into(), due: Notify::new() })
    }

    /// One that stands in for GitHub, on this computer.
    #[cfg(test)]
    pub fn at(api: String) -> Self {
        Self { client: outside(false, "Bento").unwrap(), api, due: Notify::new() }
    }

    #[cfg(test)]
    pub fn address(&self) -> &str {
        &self.api
    }

    async fn ask<T: DeserializeOwned>(&self, method: Method, path: &str, bearer: Option<&str>) -> Result<T, Problem> {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.api))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(bearer) = bearer {
            request = request.bearer_auth(bearer);
        }
        // The cause names the address only: neither the key nor the code of a new app is logged.
        let silent = |e: reqwest::Error| {
            tracing::warn!(error = ?e.without_url(), "GitHub did not answer");
            Problem::Silent
        };
        let answer = request.send().await.map_err(silent)?;
        match answer.status() {
            StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND | StatusCode::GONE => return Err(Problem::Unknown),
            status if !status.is_success() => return Err(Problem::Refused(status.as_u16())),
            _ => {}
        }
        serde_json::from_slice(&answer.bytes().await.map_err(silent)?).map_err(|e| {
            // Not the error: it may quote the answer, and the keys in it.
            tracing::warn!(line = e.line(), column = e.column(), "cannot read an answer of GitHub");
            Problem::Silent
        })
    }

    /// Trades the code GitHub gives after a manifest for the app and its keys: once, within an hour. `code` is checked.
    pub async fn convert(&self, code: &str) -> Result<Made, Problem> {
        self.ask(Method::POST, &format!("/app-manifests/{code}/conversions"), None).await
    }

    /// A token that reads the repositories of the account of `repository`, for an hour. `Unknown`: the app does not see it.
    pub async fn token(&self, seal: &Seal, app: &GitHubApp, repository: &str) -> Result<String, Problem> {
        #[derive(Deserialize)]
        struct Installed {
            id: i64,
        }
        let pem = seal.open(&app.sealed_key).ok_or(Problem::Unknown)?;
        let jwt = jwt(&pem, app.app_id, Utc::now()).ok_or(Problem::Unknown)?;
        let Installed { id } = self.ask(Method::GET, &format!("/repos/{repository}/installation"), Some(&jwt)).await?;
        let at = format!("/app/installations/{id}/access_tokens");
        Ok(self.ask::<Token>(Method::POST, &at, Some(&jwt)).await?.token)
    }

    pub async fn read<T: DeserializeOwned>(&self, path: &str, token: &str) -> Result<T, Problem> {
        self.ask(Method::GET, path, Some(token)).await
    }

    /// `owner/name` as GitHub writes it, if the app may read its issues.
    pub async fn repository(&self, seal: &Seal, app: &GitHubApp, repository: &str) -> Result<String, Problem> {
        let token = self.token(seal, app, repository).await?;
        let Named { full_name } = self.read(&format!("/repos/{repository}"), &token).await?;
        // The app may see the repository without its issues, or they may be turned off.
        self.read::<Value>(&format!("/repos/{full_name}/issues?per_page=1"), &token).await?;
        Ok(full_name)
    }

    /// Asks GitHub about each step, up to the first that is not done.
    pub async fn check(&self, seal: &Seal, app: &GitHubApp) -> (Vec<GitHubCheck>, Vec<GitHubAccount>) {
        let mut checks = Vec::new();
        let mut accounts = Vec::new();
        if let Err(stopped) = self.walk(seal, app, &mut checks, &mut accounts).await {
            checks.push(stopped);
        }
        for step in STEPS.into_iter().skip(checks.len()) {
            checks.push(GitHubCheck { step, status: GitHubStatus::Waiting, problem: None, detail: None });
        }
        (checks, accounts)
    }

    async fn walk(
        &self,
        seal: &Seal,
        app: &GitHubApp,
        checks: &mut Vec<GitHubCheck>,
        accounts: &mut Vec<GitHubAccount>,
    ) -> Result<(), GitHubCheck> {
        use GitHubProblem::{
            AppGone, DeliveryFailed, KeyUnreadable, NoRepository, NoWebhook, PermissionMissing, Suspended,
        };
        use GitHubStep::{App, Installed, Permissions, Repositories as Repos, Webhooks};

        let pem = seal.open(&app.sealed_key).ok_or_else(|| failed(App, KeyUnreadable, None))?;
        let jwt = jwt(&pem, app.app_id, Utc::now()).ok_or_else(|| failed(App, KeyUnreadable, None))?;
        self.ask::<Value>(Method::GET, "/app", Some(&jwt)).await.map_err(|e| match e {
            Problem::Unknown => failed(App, AppGone, None),
            e => stopped(App, &e),
        })?;
        checks.push(done(App));

        let installations: Vec<Installation> = self
            .ask(Method::GET, "/app/installations?per_page=100", Some(&jwt))
            .await
            .map_err(|e| stopped(Installed, &e))?;
        if installations.is_empty() {
            return Err(waiting(Installed));
        }
        if let Some(one) = installations.iter().find(|one| one.suspended_at.is_some()) {
            return Err(failed(Installed, Suspended, Some(one.account.login.clone())));
        }
        checks.push(done(Installed));

        let missing = PERMISSIONS.into_iter().find(|name| {
            installations
                .iter()
                .any(|one| !matches!(one.permissions.get(*name).and_then(Value::as_str), Some("read" | "write")))
        });
        if let Some(name) = missing {
            return Err(failed(Permissions, PermissionMissing, Some(name.into())));
        }
        checks.push(done(Permissions));

        for one in installations {
            let at = format!("/app/installations/{}/access_tokens", one.id);
            let Token { token } = self.ask(Method::POST, &at, Some(&jwt)).await.map_err(|e| stopped(Repos, &e))?;
            // ponytail: the first page, for people to recognize. Reading one repository asks for it by name.
            let seen: Repositories = self
                .ask(Method::GET, "/installation/repositories?per_page=100", Some(&token))
                .await
                .map_err(|e| stopped(Repos, &e))?;
            let repositories = seen.repositories.into_iter();
            accounts.push(GitHubAccount {
                login: one.account.login,
                url: one.html_url,
                total: seen.total_count,
                repositories: repositories
                    .map(|r| GitHubRepository { name: r.full_name, private: r.private })
                    .collect(),
            });
        }
        if accounts.iter().all(|account| account.total == 0) {
            return Err(failed(Repos, NoRepository, None));
        }
        checks.push(done(Repos));

        if app.sealed_secret.is_none() {
            return Err(GitHubCheck { status: GitHubStatus::Skipped, ..failed(Webhooks, NoWebhook, None) });
        }
        let sent: Vec<Delivery> = self
            .ask(Method::GET, "/app/hook/deliveries?per_page=30", Some(&jwt))
            .await
            .map_err(|e| stopped(Webhooks, &e))?;
        // The ping leaves before Bento knows the app: it is always refused.
        let last = sent.into_iter().filter(|d| d.event != "ping").max_by_key(|d| d.delivered_at);
        match last.map(|d| d.status_code) {
            None => Err(waiting(Webhooks)),
            // What `github::hear` answers once the signature is right: a page of a proxy says 200.
            Some(204) => {
                checks.push(done(Webhooks));
                Ok(())
            }
            Some(code) => Err(failed(Webhooks, DeliveryFailed, Some(code.to_string()))),
        }
    }
}

const STEPS: [GitHubStep; 5] =
    [GitHubStep::App, GitHubStep::Installed, GitHubStep::Permissions, GitHubStep::Repositories, GitHubStep::Webhooks];

fn done(step: GitHubStep) -> GitHubCheck {
    GitHubCheck { step, status: GitHubStatus::Done, problem: None, detail: None }
}

fn waiting(step: GitHubStep) -> GitHubCheck {
    GitHubCheck { status: GitHubStatus::Waiting, ..done(step) }
}

fn failed(step: GitHubStep, problem: GitHubProblem, detail: Option<String>) -> GitHubCheck {
    GitHubCheck { step, status: GitHubStatus::Failed, problem: Some(problem), detail }
}

fn stopped(step: GitHubStep, problem: &Problem) -> GitHubCheck {
    let detail = match problem {
        Problem::Unknown => Some("404".into()),
        Problem::Refused(status) => Some(status.to_string()),
        Problem::Silent => None,
    };
    failed(step, GitHubProblem::Unreachable, detail)
}

/// Signs in as the app itself, for nine minutes: GitHub takes ten at most, and its clock may be ahead.
fn jwt(pem: &[u8], app: i64, now: DateTime<Utc>) -> Option<String> {
    let pem = std::str::from_utf8(pem).ok()?;
    let der: String = pem.lines().filter(|line| !line.starts_with("-----")).map(str::trim).collect();
    let der = STANDARD.decode(der).ok()?;
    // GitHub gives a "RSA PRIVATE KEY".
    let key = RsaKeyPair::from_der(&der).or_else(|_| RsaKeyPair::from_pkcs8(&der)).ok()?;
    let now = now.timestamp();
    let claims = json!({ "iat": now.saturating_sub(60), "exp": now.saturating_add(540), "iss": app.to_string() });
    let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let signed = format!("{}.{}", part(&json!({ "alg": "RS256", "typ": "JWT" })), part(&claims));
    let mut signature = vec![0; key.public_modulus_len()];
    key.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), signed.as_bytes(), &mut signature).ok()?;
    Some(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

/// Whether GitHub signed `body`: `header` is its `X-Hub-Signature-256`.
pub fn signed_by(secret: &[u8], header: &str, body: &[u8]) -> bool {
    let Some(tag) = header.strip_prefix("sha256=").and_then(|tag| hex::decode(tag).ok()) else { return false };
    hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, secret), body, &tag).is_ok()
}

/// What GitHub is asked to make. `base`: the address of this server. `hook`: where it sends what happens, if it can.
pub fn manifest(workspace: &str, base: &str, hook: Option<&str>) -> Value {
    let name: String = format!("Bento {workspace}").chars().take(APP_NAME_MAX).collect();
    let read: BTreeMap<_, _> = PERMISSIONS.into_iter().map(|name| (name, "read")).collect();
    let mut manifest = json!({
        "name": name.trim_end(),
        "url": base,
        "redirect_url": format!("{base}/api/v1/github/callback"),
        "setup_url": format!("{base}/settings/github"),
        "public": false,
        "default_permissions": read,
    });
    if let (Some(url), Some(fields)) = (hook, manifest.as_object_mut()) {
        fields.insert("hook_attributes".into(), json!({ "url": url }));
        fields.insert("default_events".into(), json!(["issues", "issue_comment"]));
    }
    manifest
}

#[cfg(test)]
pub mod tests {
    use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
    use aws_lc_rs::rsa::KeySize;
    use aws_lc_rs::signature::{KeyPair, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};

    use super::*;

    /// A new key as GitHub gives one, in PKCS#1, and its public half.
    pub fn new_key() -> (String, Vec<u8>) {
        let key = RsaKeyPair::generate(KeySize::Rsa2048).unwrap();
        let der: Pkcs8V1Der = key.as_der().unwrap();
        // What PKCS#8 puts before the PKCS#1 of a key of 2048 bits is 26 bytes long.
        let body = STANDARD.encode(&der.as_ref()[26..]);
        let label = "RSA PRIVATE KEY";
        let pem = format!("-----BEGIN {label}-----\n{body}\n-----END {label}-----\n");
        (pem, key.public_key().as_ref().to_vec())
    }

    /// The claims of a token this key signed.
    pub fn claims(public: &[u8], jwt: &str) -> Option<Value> {
        let (signed, signature) = jwt.rsplit_once('.')?;
        let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, public).verify(signed.as_bytes(), &signature).ok()?;
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(signed.split_once('.')?.1).ok()?).ok()
    }

    #[test]
    fn a_token_is_signed_by_the_key_of_the_app_and_short() {
        let (pem, public) = new_key();
        let now = DateTime::from_timestamp(1_000_000, 0).unwrap();
        let token = jwt(pem.as_bytes(), 42, now).unwrap();
        assert_eq!(claims(&public, &token).unwrap(), json!({ "iat": 999_940, "exp": 1_000_540, "iss": "42" }));
        assert!(claims(&new_key().1, &token).is_none());
        assert!(jwt(b"not a key", 42, now).is_none());
    }

    /// The example of GitHub's documentation.
    #[test]
    fn a_webhook_is_believed_only_with_the_signature_of_its_secret() {
        let good = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        let secret = b"It's a Secret to Everybody";
        assert!(signed_by(secret, good, b"Hello, World!"));
        assert!(!signed_by(secret, good, b"Hello, World?"));
        assert!(!signed_by(b"other", good, b"Hello, World!"));
        assert!(!signed_by(secret, &good[7..], b"Hello, World!"));
        assert!(!signed_by(secret, "sha256=", b"Hello, World!"));
    }

    #[test]
    fn the_app_only_reads_and_its_name_fits() {
        let made = manifest("A workspace with quite a long name", "https://b.c", Some("https://b.c/hook"));
        assert_eq!(made["default_permissions"], json!({ "issues": "read", "metadata": "read" }));
        assert_eq!((made["public"].as_bool(), made["name"].as_str().unwrap().len()), (Some(false), 34));
        assert_eq!(made["hook_attributes"]["url"], "https://b.c/hook");
        let quiet = manifest("é", "http://localhost", None);
        assert!(quiet.get("hook_attributes").is_none() && quiet.get("default_events").is_none());
    }
}
