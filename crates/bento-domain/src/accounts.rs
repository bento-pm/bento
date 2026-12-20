use crate::{MemberId, UserId, WorkspaceId};

/// A person, on the whole instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: UserId,
    pub email: String,
    pub name: String,
    pub current_workspace_id: Option<WorkspaceId>,
    /// Manages instance-wide settings such as file storage.
    pub is_admin: bool,
    pub avatar_key: Option<String>,
}

pub struct Credentials {
    pub user: UserId,
    pub password_hash: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Admin,
    Member,
}

/// A workspace as one of its members sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub url_key: String,
    pub color: String,
    pub has_icon: bool,
    /// Last update as epoch seconds: busts the icon cache after an edit.
    pub version: i64,
    /// Who the viewer is in it.
    pub member: MemberId,
    pub role: Role,
    pub members: i64,
    /// The number of its last change.
    pub last_change: i64,
}

impl Workspace {
    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }
}

/// What an admin edits in a workspace.
pub struct WorkspaceDetails {
    pub name: String,
    pub url_key: String,
    pub color: String,
}

/// A profile photo or a logo in the blob store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredImage {
    pub key: String,
    pub content_type: String,
}
