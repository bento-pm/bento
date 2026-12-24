//! What people are told about, in their inbox (ADR-0007).

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::{CommentId, IssueId, MemberId, NotificationId, StateCategory, UserId};

/// Why someone is told. A new kind is a new variant here, with its words in the clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// The issue was assigned to them.
    Assigned,
    /// Someone commented on an issue they follow. The comment says what.
    Commented,
    /// An issue they follow moved to another state. `payload`: `{ "from": name, "to": name }`.
    StateChanged,
    /// An issue of a recurring task they follow was closed by itself: its run had nothing to do. The comment says
    /// what the run found.
    AutoClosed,
    /// A recurring task they follow was paused, with no issue. `payload`: `{ "task": id, "team": id, "name": name,
    /// "reason": "creator_left" }`: who created it left the workspace, and it would have gone on firing as them.
    TaskPaused,
}

impl Kind {
    pub const ALL: [Self; 5] =
        [Self::Assigned, Self::Commented, Self::StateChanged, Self::AutoClosed, Self::TaskPaused];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assigned => "assigned",
            Self::Commented => "commented",
            Self::StateChanged => "state_changed",
            Self::AutoClosed => "auto_closed",
            Self::TaskPaused => "task_paused",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }
}

/// What to tell. Build it with the constructor of what it is about, then hand it to `inbox::notify`.
#[derive(Clone, Debug, PartialEq)]
pub struct NewNotification {
    pub kind: Kind,
    pub issue: Option<IssueId>,
    pub comment: Option<CommentId>,
    pub payload: Value,
}

impl NewNotification {
    pub fn about_issue(kind: Kind, issue: IssueId) -> Self {
        Self { kind, issue: Some(issue), comment: None, payload: Value::Object(serde_json::Map::new()) }
    }

    pub fn about_comment(kind: Kind, issue: IssueId, comment: CommentId) -> Self {
        Self { comment: Some(comment), ..Self::about_issue(kind, issue) }
    }

    #[must_use]
    pub fn with(mut self, payload: Value) -> Self {
        self.payload = payload;
        self
    }
}

/// A notification as its recipient reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Notification {
    pub id: NotificationId,
    pub kind: Kind,
    pub actor: Option<Actor>,
    pub issue: Option<IssueSummary>,
    /// The text of the comment, while it is not deleted.
    pub comment: Option<String>,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    pub member: MemberId,
    pub user: Option<UserId>,
    pub name: String,
    pub avatar_key: Option<String>,
}

/// Enough of an issue to show it in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueSummary {
    pub id: IssueId,
    /// `ENG-123`.
    pub identifier: String,
    pub title: String,
    pub state: String,
    pub category: StateCategory,
    pub color: String,
}
