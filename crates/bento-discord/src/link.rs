//! A Discord account linked to a Bento member (#267, ADR-0031): `bento-discord` is an OAuth client of Bento
//! (ADR-0013), and each member who links gives it a grant of their own, which it acts with in their name.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};

use crate::subscriptions::write_whole;

/// A member's tokens: the access one lasts an hour, the refresh one is replaced at each use.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tokens {
    pub access: String,
    pub refresh: String,
    /// Unix seconds.
    pub expires_at: i64,
}

/// Who a Discord user is in Bento, and the grant they gave.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Linked {
    pub name: String,
    pub tokens: Tokens,
}

/// The OAuth client it registered, so that it registers once.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Registered {
    pub client_id: String,
    pub redirect_uri: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    client: Registered,
    /// By Discord user id.
    #[serde(default)]
    members: HashMap<String, Linked>,
}

/// Kept in a file, as the subscriptions, readable by its user only.
pub struct Links {
    file: PathBuf,
    kept: Mutex<Kept>,
}

impl Links {
    pub fn load(file: PathBuf) -> std::io::Result<Self> {
        let kept = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Kept::default(),
            Err(e) => return Err(e),
        };
        Ok(Self { file, kept: Mutex::new(kept) })
    }

    fn change<T>(&self, change: impl FnOnce(&mut Kept) -> T) -> std::io::Result<T> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = Kept { client: kept.client.clone(), members: kept.members.clone() };
        let out = change(&mut changed);
        write_whole(&self.file, &changed)?;
        *kept = changed;
        Ok(out)
    }

    pub fn client(&self) -> Registered {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner).client.clone()
    }

    pub fn set_client(&self, client: Registered) -> std::io::Result<()> {
        self.change(|kept| kept.client = client)
    }

    pub fn member(&self, user: &str) -> Option<Linked> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner).members.get(user).cloned()
    }

    pub fn set(&self, user: &str, linked: Linked) -> std::io::Result<()> {
        self.change(|kept| {
            kept.members.insert(user.to_owned(), linked);
        })
    }

    /// Whether they were linked.
    pub fn remove(&self, user: &str) -> std::io::Result<bool> {
        self.change(|kept| kept.members.remove(user).is_some())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    /// The grant is gone: revoked, its member removed, or its refresh token too old.
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Http(#[from] reqwest::Error),
}

/// What it asks of Bento's OAuth server.
#[async_trait]
pub trait Accounts: Send + Sync {
    /// Where the member's browser goes to allow it.
    fn authorize_url(&self, state: &str, challenge: &str) -> String;
    async fn exchange(&self, code: &str, verifier: &str) -> Result<Tokens, OAuthError>;
    async fn refresh(&self, refresh: &str) -> Result<Tokens, OAuthError>;
    /// The Bento of a member, through their access token.
    fn as_member(&self, access: &str) -> Result<Box<dyn crate::Bento>, bento_sdk::Error>;
    /// Who an access token is, and the workspace it is for.
    async fn who(&self, access: &str) -> Result<(String, Option<String>), bento_sdk::Error>;
}

pub struct OAuth {
    pub http: reqwest::Client,
    /// Such as `https://bento.example.com`.
    pub bento: String,
    pub workspace: String,
    pub client: Registered,
}

#[derive(Deserialize)]
struct Issued {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
}

impl OAuth {
    /// What the tokens are for (RFC 8707): Bento's tokens are all for its `/mcp`, and work on its API as a key.
    fn resource(&self) -> String {
        format!("{}/mcp", self.bento)
    }

    async fn token(&self, form: &[(&str, &str)]) -> Result<Tokens, OAuthError> {
        let response = self.http.post(format!("{}/oauth/token", self.bento)).form(form).send().await?;
        if !response.status().is_success() {
            let said: serde_json::Value = response.json().await.unwrap_or_default();
            let why = said.get("error_description").and_then(serde_json::Value::as_str).unwrap_or("refused");
            return Err(OAuthError::Refused(why.to_owned()));
        }
        let issued: Issued = response.json().await?;
        Ok(Tokens {
            access: issued.access_token,
            refresh: issued.refresh_token,
            expires_at: chrono::Utc::now().timestamp().saturating_add(issued.expires_in),
        })
    }

    /// Registers it with Bento (RFC 7591), for `redirect_uri`.
    pub async fn register(http: &reqwest::Client, bento: &str, redirect_uri: &str) -> Result<Registered, OAuthError> {
        let body = serde_json::json!({ "redirect_uris": [redirect_uri], "client_name": "Bento's Discord bot" });
        let response = http.post(format!("{bento}/oauth/register")).json(&body).send().await?.error_for_status()?;
        let registered: serde_json::Value = response.json().await?;
        let id = registered.get("client_id").and_then(serde_json::Value::as_str);
        let id = id.ok_or_else(|| OAuthError::Refused("no client_id".into()))?;
        Ok(Registered { client_id: id.to_owned(), redirect_uri: redirect_uri.to_owned() })
    }
}

#[async_trait]
impl Accounts for OAuth {
    fn authorize_url(&self, state: &str, challenge: &str) -> String {
        let query = [
            ("response_type", "code"),
            ("client_id", &self.client.client_id),
            ("redirect_uri", &self.client.redirect_uri),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
            ("state", state),
            ("resource", &self.resource()),
        ];
        let query = query.iter().map(|(k, v)| format!("{k}={}", encode(v))).collect::<Vec<_>>().join("&");
        format!("{}/oauth/authorize?{query}", self.bento)
    }

    async fn exchange(&self, code: &str, verifier: &str) -> Result<Tokens, OAuthError> {
        let resource = self.resource();
        self.token(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &self.client.redirect_uri),
            ("client_id", &self.client.client_id),
            ("code_verifier", verifier),
            ("resource", &resource),
        ])
        .await
    }

    async fn refresh(&self, refresh: &str) -> Result<Tokens, OAuthError> {
        let resource = self.resource();
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", &self.client.client_id),
            ("resource", &resource),
        ];
        self.token(&form).await
    }

    fn as_member(&self, access: &str) -> Result<Box<dyn crate::Bento>, bento_sdk::Error> {
        let client = bento_sdk::Client::new(&self.bento, access)?;
        Ok(Box::new(crate::Sdk { client, workspace: self.workspace.clone() }))
    }

    async fn who(&self, access: &str) -> Result<(String, Option<String>), bento_sdk::Error> {
        let account = bento_sdk::Client::new(&self.bento, access)?.read_account().await?;
        Ok((account.name, account.current_workspace))
    }
}

/// Percent-encoding of a query value: what is not unreserved (RFC 3986).
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// 32 random bytes, as base64url: a state, or a PKCE verifier.
pub fn random() -> String {
    let mut bytes = [0_u8; 32];
    // aws-lc's generator only fails if the system's does, and then nothing is safe to send.
    if aws_lc_rs::rand::fill(&mut bytes).is_err() {
        tracing::error!("no randomness from the system");
    }
    URL_SAFE_NO_PAD.encode(bytes)
}

/// The PKCE S256 challenge of a verifier.
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, verifier.as_bytes()))
}

/// How long a `/bento link` link works.
pub const LINK_FOR: Duration = Duration::from_secs(10 * 60);

/// The links sent and not followed yet: state → (Discord user, PKCE verifier, when).
#[derive(Default)]
pub struct Pending(Mutex<HashMap<String, (String, String, Instant)>>);

impl Pending {
    /// A new link for `user`: its state and its challenge.
    pub fn start(&self, user: &str) -> (String, String) {
        let (state, verifier) = (random(), random());
        let challenge = challenge(&verifier);
        let mut pending = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        pending.retain(|_, (_, _, at)| at.elapsed() < LINK_FOR);
        pending.insert(state.clone(), (user.to_owned(), verifier, Instant::now()));
        (state, challenge)
    }

    /// The user and verifier of a state, once: a link works one time.
    pub fn take(&self, state: &str) -> Option<(String, String)> {
        let mut pending = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (user, verifier, at) = pending.remove(state)?;
        (at.elapsed() < LINK_FOR).then_some((user, verifier))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_as_bento_checks_it() {
        // base64url of the SHA-256, as `verified` in bento-server's oauth.rs; computed apart with Python's hashlib.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mJ92K9vVbtMKW96EjF8I9vQqi9Vr8k"),
            "CSWx3iIqCxn9NRscX94D_R2GsfKO2jB_gV2lKvtlipA"
        );
        assert_eq!(random().len(), 43, "a verifier is 43 to 128 characters");
        assert_ne!(random(), random());
    }

    #[test]
    fn a_link_works_once() {
        let pending = Pending::default();
        let (state, _) = pending.start("53908232506183680");
        assert_eq!(pending.take("another").map(|(user, _)| user), None);
        assert_eq!(pending.take(&state).map(|(user, _)| user).as_deref(), Some("53908232506183680"));
        assert_eq!(pending.take(&state), None);
    }

    #[test]
    fn the_authorize_url_asks_for_a_code_with_pkce() {
        let oauth = OAuth {
            http: reqwest::Client::new(),
            bento: "https://bento.example.com".into(),
            workspace: "w".into(),
            client: Registered {
                client_id: "0199-client".into(),
                redirect_uri: "https://discord-bot.example.com/discord/oauth/callback".into(),
            },
        };
        assert_eq!(
            oauth.authorize_url("s t", "c"),
            "https://bento.example.com/oauth/authorize?response_type=code&client_id=0199-client\
             &redirect_uri=https%3A%2F%2Fdiscord-bot.example.com%2Fdiscord%2Foauth%2Fcallback&code_challenge=c\
             &code_challenge_method=S256&state=s%20t&resource=https%3A%2F%2Fbento.example.com%2Fmcp"
        );
    }

    #[test]
    fn links_are_kept_and_unreadable_by_others() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("links.json");
        let links = Links::load(file.clone()).unwrap();
        let tokens = Tokens { access: "bento_at_1".into(), refresh: "bento_rt_1".into(), expires_at: 1 };
        links.set("u", Linked { name: "Ada".into(), tokens: tokens.clone() }).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(Links::load(file.clone()).unwrap().member("u").map(|l| l.tokens), Some(tokens));
        assert!(links.remove("u").unwrap());
        assert!(!links.remove("u").unwrap());
        assert!(Links::load(file).unwrap().member("u").is_none());
    }
}
