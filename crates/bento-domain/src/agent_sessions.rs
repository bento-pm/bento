use chrono::{DateTime, Utc};

use crate::links::named;
use crate::{AgentSessionId, AttachmentId, CriterionId, IssueId, MemberId};

/// The most sessions of one agent listed at once.
pub const AGENT_SESSIONS_MAX: u16 = 100;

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
    /// None: opened by a scheduled tick of a recurring task (ADR-0015).
    pub started_by: Option<MemberId>,
    /// Who answers it, with the admins and those `invited`: `started_by`, or for one a scheduled tick opened, who
    /// created the task while they are still in the issue's team. None: only the admins (ADR-0015).
    pub owner: Option<MemberId>,
    /// Those the owner or an admin let answer it too, by id.
    pub invited: Vec<MemberId>,
    /// Suggests about the issue instead of working on it (#67): it answers with `PUT …/suggestion`.
    pub suggest: bool,
    pub status: SessionStatus,
    /// The labels, or the name of the runner, that may take it. Empty: any runner of the agent.
    pub runs_on: Vec<String>,
    /// What to do this time, on top of the issue. Markdown.
    pub instructions: Option<String>,
    /// The branch it starts from. `branch` is the one it made.
    pub from_branch: Option<String>,
    /// The earlier session of the issue it goes on from.
    pub follows: Option<AgentSessionId>,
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
    /// What it waits for, while `Waiting`.
    pub waiting_for: Option<String>,
    /// What a person may answer, while `Waiting`. Empty: any text.
    pub choices: Vec<String>,
    /// A person's answer, until the runner takes it up by saying where the session is.
    pub answer: Option<String>,
    /// Until when its runner holds it, while it runs.
    pub lease_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    /// What it says of the criteria of the issue, in their order. Empty in the answer to a claim.
    pub evidence: Vec<Evidence>,
    /// What was decided on the way, the oldest first. Empty in the answer to a claim.
    pub decisions: Vec<Decision>,
}

/// What an agent chose, and why, as it says when it finishes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDecision {
    pub what: String,
    pub why: String,
    pub instead_of: Option<String>,
}

/// A decision as kept for good: the agent's, or the answer a person gave it (ADR-0037).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    /// For an answer: the answer.
    pub what: String,
    /// None for an answer.
    pub why: Option<String>,
    pub instead_of: Option<String>,
    /// What the agent asked, for an answer.
    pub question: Option<String>,
    /// None: the agent decided.
    pub answered_by: Option<MemberId>,
    pub created_at: DateTime<Utc>,
}

/// Whether a criterion holds, as the agent says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceResult {
    Met,
    NotMet,
    NotChecked,
}
named!(EvidenceResult { Met => "met", NotMet => "not_met", NotChecked => "not_checked" });

/// What shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceKind {
    Test,
    Capture,
    Page,
    Output,
    Note,
}
named!(EvidenceKind { Test => "test", Capture => "capture", Page => "page", Output => "output", Note => "note" });

/// What a run says of one criterion of its issue: a claim by the agent, never a check by Bento.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proof {
    pub criterion: CriterionId,
    pub result: EvidenceResult,
    pub kind: EvidenceKind,
    /// What was done and seen.
    pub text: String,
    /// One of the issue's attachments.
    pub attachment: Option<AttachmentId>,
    pub url: Option<String>,
    /// The commit it was taken on.
    pub head: Option<String>,
}

/// A proof as kept, against what the issue and the merge request are now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub proof: Proof,
    /// The criterion as it was worded.
    pub wording: String,
    /// The criterion was reworded since, or taken off.
    pub reworded: bool,
    /// The run's merge request is at another commit than its `head`.
    pub outdated: bool,
    pub updated_at: DateTime<Utc>,
}

/// How to run it, as asked by who opens a session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionOrder {
    /// Empty: the agent's own.
    pub runs_on: Vec<String>,
    pub instructions: Option<String>,
    /// None: the branch of the one it `follows`, if any.
    pub branch: Option<String>,
    /// An ended session of the same issue.
    pub follows: Option<AgentSessionId>,
}

/// Which sessions to list, among those a member sees. Empty: all of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionFilter {
    pub id: Option<AgentSessionId>,
    pub issue: Option<IssueId>,
    pub agent: Option<MemberId>,
    pub owner: Option<MemberId>,
    /// Pending, running or waiting.
    pub open: bool,
}

/// Who claims: a runner of an agent, by the name it gives itself and its labels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunnerSign {
    pub name: String,
    pub labels: Vec<String>,
    /// A person's application, not the agent's key: closing a tab is not a runner that died (#290).
    pub person: bool,
}

/// A runner Bento heard from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runner {
    pub agent: MemberId,
    pub name: String,
    pub labels: Vec<String>,
    pub last_seen_at: DateTime<Utc>,
    /// Its sessions running or waiting.
    pub running: i64,
    /// Heard from in the last 90 seconds: a runner claims at least every 30, or holds what it runs every 20.
    pub online: bool,
}

/// One thing the agent did, written to `events`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// Such as `message`, `tool`, `error`.
    pub kind: String,
    pub text: Option<String>,
    pub tool: Option<String>,
    /// When the runner saw it. `None`: when Bento got it.
    pub at: Option<DateTime<Utc>>,
}

/// Tokens and cost to add to a session's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_micros: i64,
    /// What runs behind the agent. None: as before.
    pub model: Option<String>,
}

/// What a runner says of a session while it runs. `None`: unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionReport {
    /// `Running` or `Waiting` only.
    pub status: Option<SessionStatus>,
    /// What it waits for, while `Waiting`.
    pub waiting_for: Option<String>,
    /// What a person may answer, while `Waiting`. `None` with a status: any text.
    pub choices: Option<Vec<String>>,
    pub external_url: Option<String>,
}

/// Where a session is, as a heartbeat tells its runner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub status: SessionStatus,
    /// A person's answer to what it waits for.
    pub answer: Option<String>,
}

/// How a session ended, as its runner says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionEnd {
    /// `Succeeded` or `Failed` only.
    pub status: SessionStatus,
    pub summary: Option<String>,
    pub branch: Option<String>,
    pub pull_request: Option<String>,
    pub usage: Usage,
    pub decisions: Vec<NewDecision>,
}
