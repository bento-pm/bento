//! Above projects (#167, ADR-0018): initiatives, the goals that group them, and docs, the pages of the workspace.

use chrono::{DateTime, NaiveDate, Utc};

use crate::{Description, InitiativeId, MemberId, ProjectId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InitiativeStatus {
    #[default]
    Planned,
    Active,
    Completed,
    Canceled,
}

impl InitiativeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Active => "active",
            Self::Completed => "completed",
            Self::Canceled => "canceled",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Planned, Self::Active, Self::Completed, Self::Canceled].into_iter().find(|s| s.as_str() == text)
    }
}

/// What people edit in an initiative, but its description, a document of its own (ADR-0005).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InitiativeDetails {
    pub name: String,
    pub status: InitiativeStatus,
    pub owner: Option<MemberId>,
    pub target_date: Option<NaiveDate>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Initiative {
    pub id: InitiativeId,
    pub details: InitiativeDetails,
    pub creator: Option<MemberId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// `None` leaves a field as it is, `Some(None)` empties it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InitiativeChange {
    pub name: Option<String>,
    pub status: Option<InitiativeStatus>,
    pub owner: Option<Option<MemberId>>,
    pub target_date: Option<Option<NaiveDate>>,
    /// The new text, with the version it was written from.
    pub description: Option<Description>,
}

impl InitiativeDetails {
    pub fn changed(&self, change: &InitiativeChange) -> Self {
        Self {
            name: change.name.clone().unwrap_or_else(|| self.name.clone()),
            status: change.status.unwrap_or(self.status),
            owner: change.owner.unwrap_or(self.owner),
            target_date: change.target_date.unwrap_or(self.target_date),
        }
    }
}

/// What a doc belongs to, if anything: then whoever sees that sees the doc.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DocParent {
    #[default]
    Workspace,
    Project(ProjectId),
    Initiative(InitiativeId),
}

/// A page of the workspace. Its text is a document of its own (ADR-0005).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doc {
    pub id: crate::DocId,
    pub title: String,
    pub parent: DocParent,
    pub creator: Option<MemberId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocChange {
    pub title: Option<String>,
    pub parent: Option<DocParent>,
    pub content: Option<Description>,
}
