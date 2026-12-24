use chrono::{DateTime, Utc};

use crate::{MemberId, OAuthGrantId, WorkspaceId};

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
}

/// What a person allowed: what the code opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed {
    pub request: AuthRequest,
    pub workspace: WorkspaceId,
    pub member: MemberId,
    pub writes: bool,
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
    pub member: MemberId,
    pub writes: bool,
    pub created_at: DateTime<Utc>,
    /// To the minute.
    pub last_used_at: Option<DateTime<Utc>>,
}
