use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use crate::{MemberId, NewApiKey};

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
    pub created_at: DateTime<Utc>,
}

/// What an agent is told to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentDetails {
    pub name: String,
    pub mode: LaunchMode,
    pub settings: Map<String, Value>,
}

/// A new agent, and its first key.
pub struct NewAgent {
    pub details: AgentDetails,
    pub key: NewApiKey,
}
