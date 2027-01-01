//! What people are told about, in their inbox (ADR-0007).

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::{CommentId, EmailNotifications, IssueId, MemberId, NotificationId, StateCategory, UserId};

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
    /// An agent's session on the issue waits for an answer they may give: they own it, or were invited to.
    AnswerWanted,
    /// A session they own ended with a merge request to review.
    ReviewWanted,
    /// The forge refused a merge they asked for. The link says why.
    MergeRefused,
    /// The deadline of an issue they are assigned to, or of their team when it has no assignee, is near: a quarter of
    /// its time is left. `payload`: `{ "due_at": date }`.
    SlaNear,
    /// That deadline was missed. `payload`: `{ "due_at": date }`.
    SlaMissed,
    /// Most of what agents may spend this month is spent. The issue is the one whose session went past it.
    BudgetNear,
    /// Someone named them, with `@`, in the description of an issue or in a comment, which then says what.
    Mentioned,
    /// They asked to be reminded of the issue (ADR-0058).
    Reminder,
}

impl Kind {
    pub const ALL: [Self; 12] = [
        Self::Assigned,
        Self::Commented,
        Self::StateChanged,
        Self::AutoClosed,
        Self::AnswerWanted,
        Self::ReviewWanted,
        Self::MergeRefused,
        Self::SlaNear,
        Self::SlaMissed,
        Self::BudgetNear,
        Self::Mentioned,
        Self::Reminder,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assigned => "assigned",
            Self::Commented => "commented",
            Self::StateChanged => "state_changed",
            Self::AutoClosed => "auto_closed",
            Self::AnswerWanted => "answer_wanted",
            Self::ReviewWanted => "review_wanted",
            Self::MergeRefused => "merge_refused",
            Self::SlaNear => "sla_near",
            Self::SlaMissed => "sla_missed",
            Self::BudgetNear => "budget_near",
            Self::Mentioned => "mentioned",
            Self::Reminder => "reminder",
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
    /// Only in the inbox from then on.
    pub snoozed_until: Option<DateTime<Utc>>,
}

impl NewNotification {
    pub fn about_issue(kind: Kind, issue: IssueId) -> Self {
        let payload = Value::Object(serde_json::Map::new());
        Self { kind, issue: Some(issue), comment: None, payload, snoozed_until: None }
    }

    pub fn about_comment(kind: Kind, issue: IssueId, comment: CommentId) -> Self {
        Self { comment: Some(comment), ..Self::about_issue(kind, issue) }
    }

    #[must_use]
    pub fn with(mut self, payload: Value) -> Self {
        self.payload = payload;
        self
    }

    #[must_use]
    pub fn until(mut self, at: DateTime<Utc>) -> Self {
        self.snoozed_until = Some(at);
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
    /// Out of the inbox until then.
    pub snoozed_until: Option<DateTime<Utc>>,
    /// When it last came back from being snoozed.
    pub returned_at: Option<DateTime<Utc>>,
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

/// What one person is sent by email at once (#244): an email for each notification, or a digest of them all.
#[derive(Clone, Debug, PartialEq)]
pub struct Mailing {
    pub email: String,
    pub name: String,
    pub choice: EmailNotifications,
    pub language: Option<String>,
    /// Ends the link that stops these emails.
    pub unsubscribe_token: String,
    /// With the URL key of their workspace, the oldest first.
    pub notifications: Vec<(String, Notification)>,
}
