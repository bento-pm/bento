use chrono::{DateTime, Utc};

use crate::{MemberId, SessionId, TeamId, UserId, WorkspaceId};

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

/// The second factor of an account, on or being set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TwoFactor {
    /// Sealed.
    pub secret: Vec<u8>,
    /// False until a first code was typed.
    pub enabled: bool,
    pub recovery_left: usize,
}

/// The browser or app a session was opened with, and its system, by name: nothing else of the request is kept (ADR-0059).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Device {
    pub app: Option<String>,
    pub system: Option<String>,
}

/// Where a person is signed in, as they may see it: never its token, nor the hash of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenSession {
    pub id: SessionId,
    pub device: Device,
    /// None: opened before this was recorded.
    pub opened_at: Option<DateTime<Utc>>,
    /// To within five minutes. None: not since this is recorded.
    pub last_used_at: Option<DateTime<Utc>>,
    /// The one that asks.
    pub current: bool,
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
    /// It still shows its admins the steps to a first agent (#320).
    pub first_steps: bool,
}

/// What happened, on the way to the first agent at work (#320).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FirstSteps {
    pub agent: Option<FirstAgent>,
    /// The name of a machine, and whether it ever called.
    pub runner: Option<(String, bool)>,
    /// The identifier of the first issue given to an agent.
    pub issue: Option<String>,
    /// A person approved what an agent made, or closed its issue once the agent was done.
    pub approved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirstAgent {
    pub id: MemberId,
    pub name: String,
    /// `None`: it is in no team yet, and no issue can be given to it.
    pub team: Option<TeamId>,
}

impl FirstSteps {
    pub fn done(&self) -> bool {
        self.agent.as_ref().is_some_and(|agent| agent.team.is_some())
            && self.runner.as_ref().is_some_and(|(_, seen)| *seen)
            && self.issue.is_some()
            && self.approved
    }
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
