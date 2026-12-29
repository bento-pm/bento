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

/// What a request with a key may do: what its member may, in their workspace only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBearer {
    /// The workspaces it works in, each with who it acts as there: one for a key, one or several for an OAuth grant, all
    /// of the same person (ADR-0042).
    pub members: Vec<(WorkspaceId, MemberId)>,
    pub name: String,
    /// `None` for an agent.
    pub user: Option<User>,
    pub scopes: Scopes,
    /// The name of the application, for an OAuth grant.
    pub client: Option<String>,
}

impl KeyBearer {
    /// Who it acts as in this workspace. `None`: it does not work there.
    pub fn member(&self, workspace: WorkspaceId) -> Option<MemberId> {
        self.members.iter().find(|(id, _)| *id == workspace).map(|(_, member)| *member)
    }
}
