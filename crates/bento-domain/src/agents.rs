use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use crate::{MemberId, NewApiKey, TeamId};

/// How an agent's sessions run, and so what Bento shows of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchMode {
    /// A runner takes the session and goes on alone to the end.
    Headless,
    /// A person drives the session in an ADE.
    Interactive,
}

impl LaunchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Headless => "headless",
            Self::Interactive => "interactive",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "headless" => Some(Self::Headless),
            "interactive" => Some(Self::Interactive),
            _ => None,
        }
    }
}

/// A member of a workspace that is a program: assigned issues, it writes under its own name with its own key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub id: MemberId,
    pub name: String,
    pub mode: LaunchMode,
    /// Handed to its runners as is. Bento only reads `runs_on`.
    pub settings: Map<String, Value>,
    /// Who made it and manages it as an admin does. None: the workspace's, managed by its admins (ADR-0016).
    pub owner: Option<MemberId>,
    pub on_owner_leave: OnOwnerLeave,
    /// Who else may start it, besides its owner and the admins.
    pub grants: Vec<Grantee>,
    /// Whether the member who asked may start it.
    pub may_start: bool,
    pub created_at: DateTime<Utc>,
}

/// What becomes of an agent when its owner leaves the workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnOwnerLeave {
    /// It passes to the workspace, its grants unchanged.
    #[default]
    Transfer,
    /// It is deactivated, and its keys revoked.
    Deactivate,
}

impl OnOwnerLeave {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Transfer => "transfer",
            Self::Deactivate => "deactivate",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "transfer" => Some(Self::Transfer),
            "deactivate" => Some(Self::Deactivate),
            _ => None,
        }
    }
}

/// Whom an agent is granted to: who may start its sessions. It widens who starts it, never what its key reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grantee {
    Workspace,
    Team(TeamId),
    Member(MemberId),
}

/// What an agent is told to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentDetails {
    pub name: String,
    pub mode: LaunchMode,
    pub settings: Map<String, Value>,
    pub on_owner_leave: OnOwnerLeave,
}

/// A new agent, and its first key.
pub struct NewAgent {
    pub details: AgentDetails,
    pub key: NewApiKey,
}
