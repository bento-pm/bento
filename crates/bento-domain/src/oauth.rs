use chrono::{DateTime, Utc};

use crate::{MemberId, OAuthGrantId};

/// What a key or a grant may do (ADR-0013). None implies another: `write` always comes with `read`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scopes {
    pub read: bool,
    pub write: bool,
    /// Runs the interactive sessions its member started, as their agent (#285). It reads nothing else.
    pub sessions: bool,
    /// Approves and merges code in its member's name (#311). Never part of `write`.
    pub review: bool,
}

impl Scopes {
    /// Of an API key.
    pub fn key(writes: bool) -> Self {
        Self { read: true, write: writes, ..Self::default() }
    }

    /// What both hold.
    pub fn both(self, other: Self) -> Self {
        Self {
            read: self.read && other.read,
            write: self.write && other.write,
            sessions: self.sessions && other.sessions,
            review: self.review && other.review,
        }
    }

    pub fn names(self) -> Vec<&'static str> {
        let all = [(self.read, "read"), (self.write, "write"), (self.sessions, "sessions"), (self.review, "review")];
        all.into_iter().filter(|(on, _)| *on).map(|(_, name)| name).collect()
    }

    /// Those it does not know are left out.
    pub fn of<S: AsRef<str>>(names: &[S]) -> Self {
        let has = |name| names.iter().any(|n| n.as_ref() == name);
        Self {
            read: has("read") || has("write"),
            write: has("write"),
            sessions: has("sessions"),
            review: has("review"),
        }
    }
}

/// An application that asks to act as a member (ADR-0013).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthClient {
    /// A URL of its metadata document, or the id it was given when it registered.
    pub id: String,
    pub name: String,
    /// Its home page, shown on the consent page.
    pub site: Option<String>,
    pub redirect_uris: Vec<String>,
}

/// What a client asks for, until the person answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthRequest {
    pub client_id: String,
    pub client_name: String,
    pub client_site: Option<String>,
    /// As sent: the token request must send it again.
    pub redirect_uri: String,
    /// The S256 PKCE challenge.
    pub challenge: String,
    pub state: Option<String>,
    /// What it asks for. `read` or `write`: the person picks one of the two.
    pub scopes: Scopes,
}

/// What a person allowed: what the code opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed {
    pub request: AuthRequest,
    /// Who the person is in each workspace they chose.
    pub members: Vec<MemberId>,
    pub scopes: Scopes,
}

/// The tokens to issue. Only their hashes are kept.
pub struct NewTokens {
    pub access_hash: String,
    pub access_expires_at: DateTime<Utc>,
    pub refresh_hash: String,
    pub refresh_expires_at: DateTime<Utc>,
}

/// An application a member let in, until they revoke it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthGrant {
    pub id: OAuthGrantId,
    pub client_name: String,
    pub client_site: Option<String>,
    /// Names of the other workspaces it works in.
    pub others: Vec<String>,
    pub scopes: Scopes,
    pub created_at: DateTime<Utc>,
    /// To the minute.
    pub last_used_at: Option<DateTime<Utc>>,
}
