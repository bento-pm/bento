//! What a list of issues is filtered by (ADR-0052): groups of conditions, joined by *and* or *or*. Two levels and no
//! more, whatever is sent: every mix of conditions can be written so, and each chip of the app has its place.
//! `keep` is what the app filters with; the server says the same in SQL, and a test holds them together.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::{CiStatus, Issue, Priority};

/// The form of the filters of the saved views, which an app says it reads (`?format=`). It goes up with each change that
/// an app made before would not understand: the server then tells that app to update.
pub const FILTER_FORMAT: u8 = 2;

/// How the conditions of a group are joined, or the groups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Join {
    #[default]
    And,
    Or,
}

impl Join {
    /// Nothing to join keeps everything.
    fn of(self, kept: impl Iterator<Item = bool>) -> bool {
        let mut kept = kept.peekable();
        match self {
            Self::Or if kept.peek().is_some() => kept.any(|kept| kept),
            _ => kept.all(|kept| kept),
        }
    }
}

/// Groups of conditions, 10 at most and 50 conditions in all. Without any, every issue is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Conditions {
    /// Between the groups.
    pub join: Join,
    pub groups: Vec<ConditionGroup>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ConditionGroup {
    /// Between its conditions.
    #[serde(default)]
    pub join: Join,
    /// One at least.
    pub conditions: Vec<Condition>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub property: Property,
    pub op: Operator,
    /// One for `is`, `is_not`, `before` and `after`, 1 to 100 for `any_of` and `none_of`, none for `empty` and
    /// `not_empty`. An id, a priority, a CI status, a number for an estimate, a day such as `2026-12-31` for a date.
    /// `null`: the issues that have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<Option<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Property {
    /// A workflow state, by its id: renaming it changes nothing to the filter.
    State,
    Priority,
    /// A membership of the workspace, as `creator`.
    Assignee,
    Creator,
    /// An issue has any of several labels when it holds one of them, and none of them when it holds no one.
    Label,
    Project,
    Milestone,
    Cycle,
    Estimate,
    /// The worst CI status of its open merge requests; `none` without any.
    Ci,
    /// The recurring task that created it.
    RecurringTask,
    DueDate,
    /// The day it was created, in UTC, as `updated` and `completed`.
    Created,
    Updated,
    Completed,
}

impl Property {
    pub fn is_date(self) -> bool {
        matches!(self, Self::DueDate | Self::Created | Self::Updated | Self::Completed)
    }

    /// Whether an issue may have none.
    pub fn may_be_empty(self) -> bool {
        !matches!(self, Self::State | Self::Priority | Self::Ci | Self::Created | Self::Updated)
    }

    /// What an issue has of it: one value, `None` for nothing, or one for each label.
    pub fn held(self, issue: &Issue) -> Vec<Option<Cow<'_, str>>> {
        fn day(date: &str) -> Cow<'_, str> {
            Cow::Borrowed(date.get(..10).unwrap_or(date))
        }
        fn text(value: &Option<String>) -> Option<Cow<'_, str>> {
            value.as_deref().map(Cow::Borrowed)
        }
        vec![match self {
            Self::State => Some(Cow::Borrowed(issue.state.as_str())),
            Self::Priority => Some(Cow::Borrowed(issue.priority.id())),
            Self::Assignee => text(&issue.assignee),
            Self::Creator => text(&issue.creator),
            Self::Label if issue.labels.is_empty() => None,
            Self::Label => return issue.labels.iter().map(|id| Some(Cow::Borrowed(id.as_str()))).collect(),
            Self::Project => text(&issue.project),
            Self::Milestone => text(&issue.milestone),
            Self::Cycle => text(&issue.cycle),
            Self::Estimate => issue.estimate.map(|points| Cow::Owned(points.to_string())),
            Self::Ci => Some(Cow::Borrowed(issue.ci_status.id())),
            Self::RecurringTask => text(&issue.recurring_task),
            Self::DueDate => text(&issue.due_date),
            Self::Created => Some(day(&issue.created_at)),
            Self::Updated => Some(day(&issue.updated_at)),
            Self::Completed => issue.completed_at.as_deref().map(day),
        }]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Operator {
    Is,
    /// Also those that have none: an issue nobody has is not assigned to Ann.
    IsNot,
    AnyOf,
    NoneOf,
    /// A date, the day itself left out; never those without a date.
    Before,
    After,
    Empty,
    NotEmpty,
}

impl Operator {
    pub fn is_negative(self) -> bool {
        matches!(self, Self::IsNot | Self::NoneOf | Self::NotEmpty)
    }

    /// The same one, the other way round. A date before or after has none.
    #[must_use]
    pub fn flipped(self) -> Self {
        match self {
            Self::Is => Self::IsNot,
            Self::IsNot => Self::Is,
            Self::AnyOf => Self::NoneOf,
            Self::NoneOf => Self::AnyOf,
            Self::Empty => Self::NotEmpty,
            Self::NotEmpty => Self::Empty,
            Self::Before | Self::After => self,
        }
    }
}

impl Condition {
    pub fn keeps(&self, issue: &Issue) -> bool {
        let held = self.property.held(issue);
        let day = self.values.first().and_then(Option::as_deref);
        let compared = |keeps: fn(&str, &str) -> bool| {
            held.iter().flatten().any(|held| day.is_some_and(|day| keeps(held.as_ref(), day)))
        };
        let named = || held.iter().any(|held| self.values.iter().any(|value| value.as_deref() == held.as_deref()));
        match self.op {
            Operator::Is | Operator::AnyOf => named(),
            Operator::IsNot | Operator::NoneOf => !named(),
            // Days are all written the same way: their text sorts as they do.
            Operator::Before => compared(|held, day| held < day),
            Operator::After => compared(|held, day| held > day),
            Operator::Empty => held.iter().all(Option::is_none),
            Operator::NotEmpty => held.iter().any(Option::is_some),
        }
    }
}

impl Conditions {
    pub fn all(&self) -> impl Iterator<Item = &Condition> {
        self.groups.iter().flat_map(|group| &group.conditions)
    }

    pub fn is_empty(&self) -> bool {
        self.all().next().is_none()
    }

    pub fn keep(&self, issue: &Issue) -> bool {
        let groups = self.groups.iter().filter(|group| !group.conditions.is_empty());
        self.join.of(groups.map(|group| group.join.of(group.conditions.iter().map(|one| one.keeps(issue)))))
    }

    /// Without the groups that hold nothing, nor a join that joins nothing.
    #[must_use]
    pub fn tidy(mut self) -> Self {
        self.groups.retain(|group| !group.conditions.is_empty());
        for group in &mut self.groups {
            if group.conditions.len() < 2 {
                group.join = Join::And;
            }
        }
        if self.groups.len() < 2 {
            self.join = Join::And;
        }
        self
    }
}

impl Priority {
    pub const ALL: [Self; 5] = [Self::Urgent, Self::High, Self::Medium, Self::Low, Self::None];

    /// As the API writes it.
    pub fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Urgent => "urgent",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|priority| priority.id() == id)
    }
}

impl CiStatus {
    pub const ALL: [Self; 6] = [Self::None, Self::Pending, Self::Running, Self::Success, Self::Failure, Self::Canceled];

    /// As the API writes it.
    pub fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Canceled => "canceled",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.id() == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(conditions: &str, issue: &str) -> bool {
        let conditions: Conditions = serde_json::from_str(conditions).unwrap();
        let mut whole = serde_json::json!({
            "id": "1", "identifier": "ENG-1", "team": "t", "title": "x", "state": "todo", "priority": "high",
            "created_at": "2026-12-10T23:59:59Z", "updated_at": "2026-12-11T00:00:00Z",
        });
        let changed: serde_json::Map<_, _> = serde_json::from_str(issue).unwrap();
        whole.as_object_mut().unwrap().extend(changed);
        conditions.keep(&serde_json::from_value(whole).unwrap())
    }

    fn one(condition: &str, issue: &str) -> bool {
        kept(&format!(r#"{{"groups":[{{"conditions":[{condition}]}}]}}"#), issue)
    }

    #[test]
    fn a_condition_says_what_an_issue_has() {
        let is = |op: &str| format!(r#"{{"property":"assignee","op":"{op}","values":["ann"]}}"#);
        assert!(one(&is("is"), r#"{"assignee":"ann"}"#) && !one(&is("is"), "{}"));
        assert!(one(&is("is_not"), "{}"), "nobody is not Ann");
        let none = r#"{"property":"assignee","op":"any_of","values":[null,"bob"]}"#;
        assert!(one(none, "{}") && one(none, r#"{"assignee":"bob"}"#) && !one(none, r#"{"assignee":"ann"}"#));

        let label = |op: &str| format!(r#"{{"property":"label","op":"{op}","values":["bug","ui"]}}"#);
        assert!(one(&label("any_of"), r#"{"labels":["ui","api"]}"#));
        assert!(!one(&label("none_of"), r#"{"labels":["ui","api"]}"#) && one(&label("none_of"), "{}"));
        assert!(one(r#"{"property":"label","op":"empty"}"#, "{}"));
        assert!(one(r#"{"property":"estimate","op":"is","values":["3"]}"#, r#"{"estimate":3}"#));
        assert!(one(r#"{"property":"priority","op":"is","values":["high"]}"#, "{}"));
    }

    #[test]
    fn a_date_leaves_its_own_day_out() {
        let due = |op: &str| format!(r#"{{"property":"due_date","op":"{op}","values":["2026-12-31"]}}"#);
        for (day, before, is, after) in
            [("2026-12-30", true, false, false), ("2026-12-31", false, true, false), ("2027-01-01", false, false, true)]
        {
            let issue = format!(r#"{{"due_date":"{day}"}}"#);
            let found = (one(&due("before"), &issue), one(&due("is"), &issue), one(&due("after"), &issue));
            assert_eq!(found, (before, is, after), "{day}");
        }
        assert!(!one(&due("before"), "{}") && !one(&due("after"), "{}"), "without a date, neither");
        assert!(one(r#"{"property":"due_date","op":"empty"}"#, "{}"));
        // A moment counts for its day.
        assert!(one(r#"{"property":"created","op":"is","values":["2026-12-10"]}"#, "{}"));
        assert!(!one(r#"{"property":"updated","op":"after","values":["2026-12-11"]}"#, "{}"));
    }

    #[test]
    fn groups_are_joined() {
        let conditions = |root: &str, group: &str| {
            format!(
                r#"{{"join":"{root}","groups":[
                    {{"join":"{group}","conditions":[{{"property":"priority","op":"is","values":["high"]}},
                                                     {{"property":"assignee","op":"is","values":["ann"]}}]}},
                    {{"conditions":[{{"property":"project","op":"is","values":["web"]}}]}},
                    {{"conditions":[]}}]}}"#
            )
        };
        assert!(!kept(&conditions("and", "or"), "{}") && kept(&conditions("and", "or"), r#"{"project":"web"}"#));
        assert!(!kept(&conditions("or", "and"), "{}") && kept(&conditions("or", "and"), r#"{"assignee":"ann"}"#));
        assert!(kept("{}", "{}") && kept(r#"{"join":"or","groups":[]}"#, "{}"), "no condition keeps everything");
    }

    #[test]
    fn what_joins_nothing_is_tidied() {
        let sent = r#"{"join":"or","groups":[{"conditions":[]},{"join":"or","conditions":[{"property":"cycle","op":"empty"}]}]}"#;
        let tidy = serde_json::from_str::<Conditions>(sent).unwrap().tidy();
        let text = r#"{"join":"and","groups":[{"join":"and","conditions":[{"property":"cycle","op":"empty"}]}]}"#;
        assert_eq!(serde_json::to_string(&tidy).unwrap(), text);
    }
}
