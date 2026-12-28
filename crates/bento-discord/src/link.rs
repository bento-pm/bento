//! A Discord account linked to a Bento member (#267, ADR-0031): `bento-discord` is an OAuth client of Bento
//! (ADR-0013), and each member who links gives it a grant of their own, which it acts with in their name.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};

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

/// The OAuth client it is to Bento: its manifest, by its URL, which Bento reads there (#287).
#[derive(Clone, Debug)]
pub struct Client {
    pub client_id: String,
    pub redirect_uri: String,
}

impl Client {
    /// At its own address, such as `https://bento.example.com`.
    pub fn at(public_url: &str) -> Self {
        let at = format!("{}/discord", public_url.trim_end_matches('/'));
        Self {
            client_id: format!("{at}/.well-known/bento-extension.json"),
            redirect_uri: format!("{at}/oauth/callback"),
        }
    }

    pub fn manifest(&self) -> serde_json::Value {
        // A manifest's version is three numbers: no `-beta.1`.
        let version = concat!(
            env!("CARGO_PKG_VERSION_MAJOR"),
            ".",
            env!("CARGO_PKG_VERSION_MINOR"),
            ".",
            env!("CARGO_PKG_VERSION_PATCH")
        );
        serde_json::json!({
            "client_id": self.client_id,
            "client_name": "Bento in Discord",
            "redirect_uris": [self.redirect_uri],
            "scope": SCOPE,
            "bento": { "version": version, "api": "1", "actions": [] },
        })
    }
}

/// It files, assigns and moves issues as the member who linked.
const SCOPE: &str = "read write";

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
    pub client: Client,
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
            ("scope", SCOPE),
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
            client: Client::at("https://bento.example.com/"),
        };
        assert_eq!(
            oauth.authorize_url("s t", "c"),
            "https://bento.example.com/oauth/authorize?response_type=code&client_id=\
             https%3A%2F%2Fbento.example.com%2Fdiscord%2F.well-known%2Fbento-extension.json\
             &redirect_uri=https%3A%2F%2Fbento.example.com%2Fdiscord%2Foauth%2Fcallback&code_challenge=c\
             &code_challenge_method=S256&state=s%20t&scope=read%20write&resource=https%3A%2F%2Fbento.example.com%2Fmcp"
        );
    }
}
