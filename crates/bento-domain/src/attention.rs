use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{Actor, AgentSessionId, CiStatus, IssueSummary};

/// Why something waits for a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttentionKind {
    /// A session waits for an answer they may give.
    Answer,
    /// A merge request, of a session or an issue of theirs, that no one reviewed at its commit.
    Review,
    /// A session of theirs failed, and none came after it on the issue.
    Failed,
}

/// A merge request to review, and what tells how it went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToReview {
    pub url: String,
    pub title: Option<String>,
    pub head: String,
    pub ci_status: CiStatus,
    pub ci_url: Option<String>,
    /// The size of its diff, in bytes, when Bento has it.
    pub diff_bytes: Option<i64>,
}

/// Something that waits for one person, with enough to decide. Worked out from what is there, never stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttentionItem {
    /// Of the session, or of the link to review.
    pub id: Uuid,
    pub kind: AttentionKind,
    pub since: DateTime<Utc>,
    pub issue: IssueSummary,
    pub session: Option<AgentSessionId>,
    /// None: a person made the merge request.
    pub agent: Option<Actor>,
    /// For an answer: what is asked, and the choices, if any.
    pub question: Option<String>,
    pub choices: Vec<String>,
    /// How the session ended, in its words.
    pub summary: Option<String>,
    pub review: Option<ToReview>,
    pub criteria: i64,
    /// Those the agent says are met, as they are worded now and at this commit.
    pub proved: i64,
    pub cost_micros: i64,
}

impl AttentionItem {
    /// Its place: answers first, as an agent and its machine wait for them, then the reviews whose CI is green, then
    /// the rest. The oldest first in each.
    pub fn rank(&self) -> (u8, i64, Uuid) {
        let green = self.review.as_ref().is_some_and(|review| review.ci_status == CiStatus::Success);
        let class = match self.kind {
            AttentionKind::Answer => 0,
            AttentionKind::Review if green => 1,
            AttentionKind::Review | AttentionKind::Failed => 2,
        };
        (class, self.since.timestamp_micros(), self.id)
    }
}
