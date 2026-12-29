//! How a team handles its flow of issues (#166): its triage queue, its deadlines, and the AI that helps sort them (ADR-0017).

use chrono::{DateTime, Utc};

use crate::{AgentSessionId, IssueId, LabelId, MemberId, Priority};

/// The longest deadline a team may set: a year.
pub const SLA_MINUTES_MAX: u32 = 525_600;

/// What a team chose for its flow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TeamFlow {
    /// What people outside the team create waits in its triage queue.
    pub triage: bool,
    /// Minutes to finish an issue, by priority: a priority left out has no deadline. One per priority, `None` never.
    pub slas: Vec<(Priority, u32)>,
    /// `None`: as the workspace says.
    pub ai: Option<AiMode>,
    /// The agent that suggests, when it runs as `Agent`. `None`: the workspace's.
    pub ai_agent: Option<MemberId>,
}

/// How AI suggestions are made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AiMode {
    #[default]
    Off,
    /// A session of an agent, which a runner takes (ADR-0034).
    Agent,
    /// The server calls the model the workspace configured.
    Llm,
}

impl AiMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Agent => "agent",
            Self::Llm => "llm",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Off, Self::Agent, Self::Llm].into_iter().find(|mode| mode.as_str() == s)
    }
}

/// How a workspace makes AI suggestions, unless a team chose otherwise.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceAi {
    pub mode: AiMode,
    pub agent: Option<MemberId>,
    /// An OpenAI-compatible chat completions URL, or Anthropic's.
    pub llm_url: Option<String>,
    pub llm_model: Option<String>,
    /// Sealed with the instance key; never shown again.
    pub llm_key: Option<Vec<u8>>,
}

/// Where a suggestion is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionStatus {
    Pending,
    Ready,
    /// It could not be made: `error` says why, or its session ended without it.
    Failed,
}

impl SuggestionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }
}

/// What an agent or a model suggests about an issue. A person applies or dismisses it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SuggestionAnswer {
    pub summary: Option<String>,
    /// Issues it may be a duplicate of, the likeliest first.
    pub duplicates: Vec<IssueId>,
    pub priority: Option<Priority>,
    pub labels: Vec<LabelId>,
    pub assignee: Option<MemberId>,
    /// What must be true for it to be done.
    pub criteria: Vec<String>,
}

/// The last suggestion asked about an issue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub issue: IssueId,
    pub status: SuggestionStatus,
    /// `Agent` or `Llm`.
    pub via: AiMode,
    pub session: Option<AgentSessionId>,
    /// None: the server asked, when the issue came in triage.
    pub asked_by: Option<MemberId>,
    pub asked_at: DateTime<Utc>,
    pub answer: SuggestionAnswer,
    pub error: Option<String>,
}

/// A suggestion the server makes with a model, as it takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DueSuggestion {
    pub workspace: crate::WorkspaceId,
    pub issue: IssueId,
    pub url: String,
    pub model: String,
    pub sealed_key: Option<Vec<u8>>,
    /// Tries before this one.
    pub tries: i16,
}
