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
    pub email_notifications: EmailNotifications,
    /// By id, as the app and the emails know them. None follows the system.
    pub language: Option<String>,
}

/// How often someone is sent by email what lands in their inbox (#244).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EmailNotifications {
    /// One email for each.
    All,
    /// One email an hour at most, of what came since.
    #[default]
    Hourly,
    /// One email a day at most.
    Daily,
    None,
}

impl EmailNotifications {
    pub const ALL: [Self; 4] = [Self::All, Self::Hourly, Self::Daily, Self::None];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Hourly => "hourly",
            Self::Daily => "daily",
            Self::None => "none",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|choice| choice.as_str() == text)
    }
}

pub struct Credentials {
    pub user: UserId,
    pub password_hash: String,
}

/// From the least to the most a person may do, so roles compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    /// Only sees the teams they were added to.
    Guest,
    Member,
    /// The settings of the workspace, its invitations, and the roles of all but the owners.
    Admin,
    /// Also deletes the workspace and names other owners. A workspace always has one.
    Owner,
}

impl Role {
    pub const ALL: [Self; 4] = [Self::Owner, Self::Admin, Self::Member, Self::Guest];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Member => "member",
            Self::Guest => "guest",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.as_str() == text)
    }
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
    /// The viewer may make agents of their own, as admins always may.
    pub create_agents: bool,
    pub members: i64,
    /// The number of its last change.
    pub last_change: i64,
    /// Who signs up with an email at one of these domains joins it.
    pub join_domains: Vec<String>,
}

impl Workspace {
    /// Admins and owners, and the members they let.
    pub fn makes_agents(&self) -> bool {
        self.is_admin() || self.create_agents
    }

    /// Admins and owners.
    pub fn is_admin(&self) -> bool {
        self.role >= Role::Admin
    }

    pub fn is_owner(&self) -> bool {
        self.role == Role::Owner
    }

    pub fn is_guest(&self) -> bool {
        self.role == Role::Guest
    }
}

/// What an admin edits in a workspace.
pub struct WorkspaceDetails {
    pub name: String,
    pub url_key: String,
    pub color: String,
    /// Lowercase, without `@`.
    pub join_domains: Vec<String>,
}

/// A profile photo or a logo in the blob store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredImage {
    pub key: String,
    pub content_type: String,
}
