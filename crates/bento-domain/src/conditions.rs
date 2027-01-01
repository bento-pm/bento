use chrono::NaiveDate;
use uuid::Uuid;

use crate::{CiStatus, Priority};

/// What a list of issues is filtered by (ADR-0052): groups of conditions. Without any, every issue is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    /// One group is enough, rather than all of them.
    pub any: bool,
    pub groups: Vec<ConditionGroup>,
}

/// Conditions, one at least.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConditionGroup {
    /// One condition is enough, rather than all of them.
    pub any: bool,
    pub conditions: Vec<Condition>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    /// Keeps the others: those that have none of it included.
    pub not: bool,
    pub test: Test,
}

/// `or_none`: the issues without it pass too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Test {
    Reference { to: Reference, ids: Vec<Uuid>, or_none: bool },
    Priority(Vec<Priority>),
    Ci(Vec<CiStatus>),
    Estimate { points: Vec<u8>, or_none: bool },
    On { date: IssueDate, days: Vec<NaiveDate>, or_none: bool },
    Before(IssueDate, NaiveDate),
    After(IssueDate, NaiveDate),
}

/// What an issue names by its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reference {
    State,
    Assignee,
    Creator,
    Label,
    Project,
    Milestone,
    Cycle,
    RecurringTask,
}

/// A day, in UTC for a moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueDate {
    Due,
    Created,
    Updated,
    Completed,
}
