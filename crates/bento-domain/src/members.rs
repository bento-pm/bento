use chrono::{DateTime, Utc};

use crate::{InvitationId, MemberId, Role, TeamId, UserId, WorkspaceId};

/// A person in a workspace, as its members see them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub id: MemberId,
    pub user: UserId,
    pub name: String,
    pub email: String,
    pub avatar_key: Option<String>,
    pub role: Role,
    /// They may make agents of their own. Admins and owners always may.
    pub create_agents: bool,
    pub joined_at: DateTime<Utc>,
}

/// Someone asked to join, until they do or it expires.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invitation {
    pub id: InvitationId,
    pub email: String,
    /// Never `Owner`: an owner is named among the members.
    pub role: Role,
    pub teams: Vec<TeamId>,
    /// Their name, while they are still a member.
    pub invited_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// What is sent to create an invitation. Only the hash of its token is kept.
pub struct NewInvitation {
    pub email: String,
    pub role: Role,
    pub teams: Vec<TeamId>,
    pub token_hash: String,
    pub expires_at: DateTime<Utc>,
}

/// What the link of an invitation shows, before it is accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvitationPreview {
    pub workspace: WorkspaceId,
    pub workspace_name: String,
    pub email: String,
    pub role: Role,
    pub invited_by: Option<String>,
    /// An account with this email exists: they sign in rather than sign up.
    pub has_account: bool,
}
