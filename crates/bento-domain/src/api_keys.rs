use chrono::{DateTime, Utc};

use crate::{ApiKeyId, MemberId, Scopes, User, WorkspaceId};

/// Lets a program act as a member, in one workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiKey {
    pub id: ApiKeyId,
    pub name: String,
    /// Who it acts as, and their name.
    pub member: MemberId,
    pub owner: String,
    /// Otherwise it only reads.
    pub writes: bool,
    pub created_at: DateTime<Utc>,
    /// `None`: until it is revoked.
    pub expires_at: Option<DateTime<Utc>>,
    /// To the minute.
    pub last_used_at: Option<DateTime<Utc>>,
}

/// What is sent to create a key. Only the hash of its token is kept.
pub struct NewApiKey {
    pub name: String,
    pub writes: bool,
    pub token_hash: String,
    pub expires_at: Option<DateTime<Utc>>,
}

/// What a request with a key may do: what its member may, in `workspace` only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBearer {
    pub member: MemberId,
    pub name: String,
    /// `None` for an agent.
    pub user: Option<User>,
    pub workspace: WorkspaceId,
    pub scopes: Scopes,
    /// The name of the application, for an OAuth grant.
    pub client: Option<String>,
}
