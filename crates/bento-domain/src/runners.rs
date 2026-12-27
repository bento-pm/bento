use chrono::{DateTime, Utc};

use crate::{MemberId, RunnerId, WorkspaceId};

/// A machine an admin registered (ADR-0034): its key only takes the sessions these agents have for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredRunner {
    pub id: RunnerId,
    pub workspace: WorkspaceId,
    pub details: RunnerDetails,
    pub created_at: DateTime<Utc>,
    /// `None`: it never called.
    pub last_seen_at: Option<DateTime<Utc>>,
    /// Heard from in the last 90 seconds.
    pub online: bool,
}

/// What an admin says of a runner; the runner itself has no say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunnerDetails {
    /// Unique in the workspace.
    pub name: String,
    pub labels: Vec<String>,
    /// Those in use, by id.
    pub agents: Vec<MemberId>,
}
