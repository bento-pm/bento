//! Projects: work across teams, with a lead, dates and a status, cut into ordered milestones.

use chrono::{DateTime, NaiveDate, Utc};

use crate::{Description, InitiativeId, MemberId, MilestoneId, ProjectId, ProjectUpdateId, TeamId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProjectStatus {
    #[default]
    Backlog,
    Planned,
    Started,
    Paused,
    Completed,
    Canceled,
}

impl ProjectStatus {
    /// In the order of the lists.
    pub const ALL: [Self; 6] =
        [Self::Backlog, Self::Planned, Self::Started, Self::Paused, Self::Completed, Self::Canceled];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Planned => "planned",
            Self::Started => "started",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Canceled => "canceled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.as_str() == s)
    }
}

/// How far some issues went. Canceled ones are not counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub issues: u32,
    pub started: u32,
    pub completed: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: ProjectId,
    pub details: ProjectDetails,
    pub creator: Option<MemberId>,
    pub progress: Progress,
    /// That of its latest update; `None` without any.
    pub health: Option<Health>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub canceled_at: Option<DateTime<Utc>>,
}

/// What people edit in a project, but its description, which is a document of its own (ADR-0005).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectDetails {
    pub name: String,
    /// One line, under the name.
    pub summary: String,
    /// `#rrggbb`, in lower case.
    pub color: String,
    pub status: ProjectStatus,
    pub lead: Option<MemberId>,
    pub start_date: Option<NaiveDate>,
    pub target_date: Option<NaiveDate>,
    /// One at least. Sorted.
    pub teams: Vec<TeamId>,
    /// The goal it serves, if any.
    pub initiative: Option<InitiativeId>,
    /// Addresses of its git repositories, as they were given, in order. Only links: nothing reads them.
    pub repositories: Vec<String>,
}

/// What to change in a project. `None` leaves the field as it is, `Some(None)` empties it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectChange {
    pub name: Option<String>,
    pub summary: Option<String>,
    pub color: Option<String>,
    pub status: Option<ProjectStatus>,
    pub lead: Option<Option<MemberId>>,
    pub start_date: Option<Option<NaiveDate>>,
    pub target_date: Option<Option<NaiveDate>>,
    pub teams: Option<Vec<TeamId>>,
    pub initiative: Option<Option<InitiativeId>>,
    /// All of them.
    pub repositories: Option<Vec<String>>,
    /// The new text, with the version it was written from: what others changed since is kept.
    pub description: Option<Description>,
}

impl ProjectDetails {
    pub fn changed(&self, change: &ProjectChange) -> Self {
        let mut teams = change.teams.clone().unwrap_or_else(|| self.teams.clone());
        teams.sort_by_key(|team| team.0);
        teams.dedup();
        Self {
            name: change.name.clone().unwrap_or_else(|| self.name.clone()),
            summary: change.summary.clone().unwrap_or_else(|| self.summary.clone()),
            color: change.color.clone().unwrap_or_else(|| self.color.clone()),
            status: change.status.unwrap_or(self.status),
            lead: change.lead.unwrap_or(self.lead),
            start_date: change.start_date.unwrap_or(self.start_date),
            target_date: change.target_date.unwrap_or(self.target_date),
            teams,
            initiative: change.initiative.unwrap_or(self.initiative),
            repositories: change.repositories.clone().unwrap_or_else(|| self.repositories.clone()),
        }
    }
}

/// A step of a project. Its issues are those that name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Milestone {
    pub id: MilestoneId,
    pub project: ProjectId,
    pub name: String,
    pub target_date: Option<NaiveDate>,
    /// From 0, in order.
    pub position: u32,
    pub progress: Progress,
}

/// What to change in a milestone. `position` moves it there, the others make room.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MilestoneChange {
    pub name: Option<String>,
    pub target_date: Option<Option<NaiveDate>>,
    pub position: Option<u32>,
}

/// How a project goes, as its people see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    OnTrack,
    AtRisk,
    OffTrack,
}

impl Health {
    pub const ALL: [Self; 3] = [Self::OnTrack, Self::AtRisk, Self::OffTrack];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OnTrack => "on_track",
            Self::AtRisk => "at_risk",
            Self::OffTrack => "off_track",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|health| health.as_str() == s)
    }
}

/// What someone said of how a project goes, on a day (ADR-0056).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectUpdate {
    pub id: ProjectUpdateId,
    pub project: ProjectId,
    pub author: MemberId,
    pub health: Health,
    /// Markdown.
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub edited_at: Option<DateTime<Utc>>,
}
