use chrono::{DateTime, Utc};

use crate::{AgentSessionId, IssueId, MemberId};

/// Where a session is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStatus {
    /// No runner took it yet.
    Pending,
    Running,
    /// It needs a person.
    Waiting,
    Succeeded,
    Failed,
    Canceled,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Pending, Self::Running, Self::Waiting, Self::Succeeded, Self::Failed, Self::Canceled]
            .into_iter()
            .find(|status| status.as_str() == s)
    }

    /// Not ended yet.
    pub fn is_open(self) -> bool {
        matches!(self, Self::Pending | Self::Running | Self::Waiting)
    }
}

/// One run of an agent on an issue. Its steps are rows of `events`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSession {
    pub id: AgentSessionId,
    pub issue: IssueId,
    pub agent: MemberId,
    pub started_by: MemberId,
    pub status: SessionStatus,
    /// The labels, or the name of the runner, that may take it. Empty: any runner of the agent.
    pub runs_on: Vec<String>,
    /// The name the runner that took it gave itself.
    pub runner: Option<String>,
    /// The session in the runner.
    pub external_url: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    /// Millionths of a US dollar.
    pub cost_micros: i64,
    pub summary: Option<String>,
    pub branch: Option<String>,
    pub pull_request: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
}
