use chrono::{DateTime, NaiveDate, Utc};
use uuid::Uuid;

use crate::{
    Conditions, CriterionId, CycleId, IssueId, LabelId, MemberId, MilestoneId, MovedBy, ProjectId, RecurringTaskId,
    TeamId, TeamKey, WorkflowStateId,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Priority {
    #[default]
    None,
    Urgent,
    High,
    Medium,
    Low,
}

/// An issue without its description, which is a document of its own (ADR-0005).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub id: IssueId,
    pub team: TeamId,
    /// The `ENG` of `ENG-123`.
    pub key: TeamKey,
    /// The `123` of `ENG-123`.
    pub number: i64,
    pub title: String,
    pub state: WorkflowStateId,
    pub priority: Priority,
    pub estimate: Option<u8>,
    pub due_date: Option<NaiveDate>,
    /// None: a scheduled tick of its recurring task made it (ADR-0015).
    pub creator: Option<MemberId>,
    pub assignee: Option<MemberId>,
    /// Sorted.
    pub labels: Vec<LabelId>,
    /// The issue it is a part of.
    pub parent: Option<IssueId>,
    pub project: Option<ProjectId>,
    /// Of its project.
    pub milestone: Option<MilestoneId>,
    /// Of its team.
    pub cycle: Option<CycleId>,
    /// The recurring task that created it.
    pub recurring_task: Option<RecurringTaskId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub canceled_at: Option<DateTime<Utc>>,
    pub trashed_at: Option<DateTime<Utc>>,
    /// Waits in its team's triage queue: someone outside the team made it, and no member took it in yet.
    pub triage: bool,
    /// When its team's deadline for its priority runs out, while it is open.
    pub sla_due_at: Option<DateTime<Utc>>,
    /// The worst CI status of its open merge requests (#186). `None` without any, as when no forge is connected.
    pub ci_status: crate::CiStatus,
}

impl Issue {
    pub fn identifier(&self) -> String {
        format!("{}-{}", self.key, self.number)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewIssue {
    pub title: String,
    /// Markdown.
    pub description: String,
    /// `None`: the first state of the team.
    pub state: Option<WorkflowStateId>,
    pub priority: Priority,
    pub estimate: Option<u8>,
    pub due_date: Option<NaiveDate>,
    pub assignee: Option<MemberId>,
    /// Shared ones, or of the team; one of each group at most.
    pub labels: Vec<LabelId>,
    pub parent: Option<IssueId>,
    /// Its team joins the project.
    pub project: Option<ProjectId>,
    /// Of `project`.
    pub milestone: Option<MilestoneId>,
    /// Of its team, not over yet.
    pub cycle: Option<CycleId>,
    /// Set by the task that fires it, never by a client.
    pub recurring_task: Option<RecurringTaskId>,
    /// What must be true for it to be done, in order.
    pub criteria: Vec<String>,
    /// A person signed in wrote it, not a key nor an application in their name (ADR-0040).
    pub by_hand: bool,
}

/// One thing that must be true for an issue to be done: a line of Markdown. Its id stays when it is reworded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Criterion {
    pub id: CriterionId,
    pub text: String,
    /// Who worded it last. None: the recurring task that made the issue.
    pub author: Option<MemberId>,
}

/// The description of an issue, and which version of it this is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Description {
    pub text: String,
    pub version: i64,
}

/// What to change in an issue. `None` leaves the field as it is, `Some(None)` empties it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueChange {
    pub title: Option<String>,
    pub team: Option<TeamId>,
    pub state: Option<WorkflowStateId>,
    pub priority: Option<Priority>,
    pub estimate: Option<Option<u8>>,
    pub due_date: Option<Option<NaiveDate>>,
    pub assignee: Option<Option<MemberId>>,
    /// All of them: those left out are taken off.
    pub labels: Option<Vec<LabelId>>,
    /// Not in the trash, and never one of its own sub-issues.
    pub parent: Option<Option<IssueId>>,
    /// Its team joins the project. Another project takes the issue out of its milestone, unless one is given.
    pub project: Option<Option<ProjectId>>,
    /// Of the project it has then.
    pub milestone: Option<Option<MilestoneId>>,
    /// Of the team it has then, not over yet. Another team takes the issue out of its cycle, unless one is given.
    pub cycle: Option<Option<CycleId>>,
    /// The new text, with the version it was written from: what others changed since is kept.
    pub description: Option<Description>,
    /// `Some(false)` takes it in from triage: its deadline starts then.
    pub triage: Option<bool>,
    /// As for `NewIssue`.
    pub by_hand: bool,
    /// The merge request that moves it, kept in its activity.
    pub moved_by: Option<MovedBy>,
}

/// Which issues to list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueFilter {
    /// Only those of these teams: the caller checks that the person sees them.
    pub teams: Vec<TeamId>,
    pub assignee: Option<MemberId>,
    pub creator: Option<MemberId>,
    pub label: Option<LabelId>,
    /// Only its sub-issues.
    pub parent: Option<IssueId>,
    pub project: Option<ProjectId>,
    pub cycle: Option<CycleId>,
    pub state: Option<WorkflowStateId>,
    /// Only those this recurring task created.
    pub recurring_task: Option<RecurringTaskId>,
    /// Only those a recurring task created, any of them.
    pub recurring: bool,
    /// Only those whose identifier, title, description or a comment holds this text, whatever the case.
    pub text: Option<String>,
    /// Only these, such as what a search found.
    pub among: Option<Vec<IssueId>>,
    /// The trash instead of the issues.
    pub trashed: bool,
    /// Only those in triage (`true`), or only those out of it (`false`).
    pub triage: Option<bool>,
    pub conditions: Conditions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RelationKind {
    Blocks,
    /// Both ways.
    Relates,
    Duplicates,
}

impl RelationKind {
    pub const ALL: [Self; 3] = [Self::Blocks, Self::Relates, Self::Duplicates];

    pub fn name(self) -> &'static str {
        match self {
            Self::Blocks => "blocks",
            Self::Relates => "relates",
            Self::Duplicates => "duplicates",
        }
    }

    /// What the other issue says: `blocked_by` for `blocks`.
    pub fn reverse_name(self) -> &'static str {
        match self {
            Self::Blocks => "blocked_by",
            Self::Relates => "relates",
            Self::Duplicates => "duplicated_by",
        }
    }
}

/// `issue` blocks, relates to or duplicates `related`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Relation {
    pub issue: IssueId,
    pub related: IssueId,
    pub kind: RelationKind,
}

/// How people and links name an issue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IssueRef {
    Id(IssueId),
    /// `ENG-123`, or one it had before.
    Identifier(TeamKey, i64),
}

impl IssueRef {
    pub fn parse(s: &str) -> Option<Self> {
        if let Ok(id) = Uuid::try_parse(s) {
            return Some(Self::Id(IssueId(id)));
        }
        let (key, number) = s.split_once('-')?;
        Some(Self::Identifier(TeamKey::try_from(key.to_uppercase()).ok()?, number.parse().ok()?))
    }
}

/// What one purge of the trash removed for good.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PurgedIssues {
    pub issues: usize,
    /// The keys of their files, still in the file storage.
    pub files: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issues_are_named_by_id_or_identifier() {
        let key = TeamKey::try_from("ENG".to_string()).unwrap();
        assert_eq!(IssueRef::parse("eng-12"), Some(IssueRef::Identifier(key, 12)));
        let id = IssueId::new();
        assert_eq!(IssueRef::parse(&id.to_string()), Some(IssueRef::Id(id)));
        for bad in ["", "ENG", "ENG-", "-1", "ENG-x", "1A-2", "ENG-99999999999999999999"] {
            assert_eq!(IssueRef::parse(bad), None, "{bad}");
        }
    }
}
