//! Charts of a team and of its cycles, replayed from the events of their issues (ADR-0025): what each issue was
//! after each of its events, then counted at the moments a chart asks for.

use std::collections::HashMap;

use chrono::{DateTime, Datelike, Days, NaiveDate, TimeDelta, Utc};
use serde_json::Value;
use uuid::Uuid;

use crate::{CycleId, Event, StateCategory, TeamId, WorkflowState};

/// Which issues a chart reads: those that were ever in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Within {
    Team(TeamId),
    Cycle(CycleId),
}

impl Within {
    /// The field of the issue events that names it, and its id.
    pub fn field(self) -> (&'static str, Uuid) {
        match self {
            Self::Team(team) => ("team", team.0),
            Self::Cycle(cycle) => ("cycle", cycle.0),
        }
    }
}

/// What some issues hold at a moment, by count and by estimate. Canceled ones are not counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub issues: u32,
    pub points: u32,
    pub done: u32,
    pub done_points: u32,
}

/// One week of a team, from Monday.
#[derive(Clone, Debug, PartialEq)]
pub struct Week {
    pub starts_at: DateTime<Utc>,
    pub created: u32,
    /// Moved to a completed state, each time it was.
    pub closed: u32,
    /// The medians of those closed, in days: from started, and from created.
    pub cycle_days: Option<f32>,
    pub lead_days: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Step {
    team: Option<Uuid>,
    cycle: Option<Uuid>,
    state: Option<Uuid>,
    estimate: u32,
    alive: bool,
}

#[derive(Default)]
struct Issue {
    created_at: Option<DateTime<Utc>>,
    /// Oldest first.
    steps: Vec<(DateTime<Utc>, Step)>,
}

/// The issues of some events.
pub struct History {
    issues: Vec<Issue>,
    categories: HashMap<Uuid, StateCategory>,
}

fn id(value: &Value) -> Option<Uuid> {
    value.as_str().and_then(|text| text.parse().ok())
}

/// Takes what `fields` names; the others stay.
fn apply(step: &mut Step, fields: &Value) {
    let Some(fields) = fields.as_object() else { return };
    for (name, value) in fields {
        match name.as_str() {
            "team" => step.team = id(value),
            "cycle" => step.cycle = id(value),
            "state" => step.state = id(value),
            "estimate" => step.estimate = value.as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0),
            _ => {}
        }
    }
}

impl History {
    /// `events` oldest first; `states` say what their states mean, and the events of those deleted since what they
    /// meant. The others count as not started.
    pub fn new(events: &[Event], states: &[WorkflowState]) -> Self {
        let mut issues: HashMap<Uuid, Issue> = HashMap::new();
        let mut categories: HashMap<_, _> = states.iter().map(|state| (state.id.0, state.category)).collect();
        for event in events {
            if event.name == "workflow_state.deleted" {
                let meant = event.payload.get("category").and_then(Value::as_str).and_then(StateCategory::parse);
                categories.extend(meant.map(|category| (event.subject.id, category)));
                continue;
            }
            let issue = issues.entry(event.subject.id).or_default();
            // An issue older than the events kept starts unknown.
            let unknown = Step { team: None, cycle: None, state: None, estimate: 0, alive: true };
            let mut step = issue.steps.last().map_or(unknown, |(_, step)| *step);
            match event.name.as_str() {
                "issue.created" => {
                    issue.created_at = Some(event.occurred_at);
                    apply(&mut step, &event.payload);
                }
                "issue.updated" => apply(&mut step, event.payload.get("after").unwrap_or(&Value::Null)),
                "issue.trashed" | "issue.deleted" => step.alive = false,
                "issue.restored" => step.alive = true,
                _ => continue,
            }
            issue.steps.push((event.occurred_at, step));
        }
        Self { issues: issues.into_values().collect(), categories }
    }

    fn category(&self, step: &Step) -> Option<StateCategory> {
        step.state.and_then(|state| self.categories.get(&state).copied())
    }

    /// The issues of `cycle` just before `before`.
    pub fn cycle(&self, cycle: CycleId, before: DateTime<Utc>) -> Tally {
        let mut tally = Tally::default();
        for issue in &self.issues {
            let last = issue.steps.partition_point(|(at, _)| *at < before).checked_sub(1);
            let Some((_, step)) = last.and_then(|n| issue.steps.get(n)) else { continue };
            let category = self.category(step);
            if !step.alive || step.cycle != Some(cycle.0) || category == Some(StateCategory::Canceled) {
                continue;
            }
            tally.issues = tally.issues.saturating_add(1);
            tally.points = tally.points.saturating_add(step.estimate);
            if category == Some(StateCategory::Completed) {
                tally.done = tally.done.saturating_add(1);
                tally.done_points = tally.done_points.saturating_add(step.estimate);
            }
        }
        tally
    }

    /// What `team` created and closed in the weeks that start at `starts`, and how long the closed ones took.
    pub fn weeks(&self, team: TeamId, starts: &[DateTime<Utc>]) -> Vec<Week> {
        let week_of = |at: DateTime<Utc>| {
            starts.iter().position(|start| *start <= at && at < start.checked_add_days(Days::new(7)).unwrap_or(*start))
        };
        let mut created = vec![0u32; starts.len()];
        let mut closed = vec![0u32; starts.len()];
        let mut cycle_days: Vec<Vec<f32>> = vec![Vec::new(); starts.len()];
        let mut lead_days: Vec<Vec<f32>> = vec![Vec::new(); starts.len()];
        for issue in &self.issues {
            let first = issue.steps.first().map(|(_, step)| step.team);
            if let (Some(at), Some(Some(of))) = (issue.created_at, first)
                && of == team.0
                && let Some(n) = week_of(at).and_then(|n| created.get_mut(n))
            {
                *n = n.saturating_add(1);
            }
            let mut started = None;
            let mut was_done = false;
            for (at, step) in &issue.steps {
                let category = self.category(step);
                if category == Some(StateCategory::Started) && started.is_none() {
                    started = Some(*at);
                }
                let done = step.alive && category == Some(StateCategory::Completed);
                if done
                    && !was_done
                    && step.team == Some(team.0)
                    && let Some(n) = week_of(*at)
                {
                    if let Some(count) = closed.get_mut(n) {
                        *count = count.saturating_add(1);
                    }
                    if let (Some(from), Some(list)) = (started, cycle_days.get_mut(n)) {
                        list.push(days(*at, from));
                    }
                    if let (Some(from), Some(list)) = (issue.created_at, lead_days.get_mut(n)) {
                        list.push(days(*at, from));
                    }
                }
                was_done = done;
            }
        }
        let mut cycle_days = cycle_days.into_iter();
        let mut lead_days = lead_days.into_iter();
        starts
            .iter()
            .zip(created)
            .zip(closed)
            .map(|((starts_at, created), closed)| Week {
                starts_at: *starts_at,
                created,
                closed,
                cycle_days: cycle_days.next().and_then(median),
                lead_days: lead_days.next().and_then(median),
            })
            .collect()
    }
}

fn days(to: DateTime<Utc>, from: DateTime<Utc>) -> f32 {
    to.signed_duration_since(from).num_minutes() as f32 / 1440.0
}

pub(crate) fn median(mut values: Vec<f32>) -> Option<f32> {
    values.sort_by(f32::total_cmp);
    let middle = values.len() / 2;
    let high = *values.get(middle)?;
    if values.len() % 2 == 1 {
        return Some(high);
    }
    values.get(middle.checked_sub(1)?).map(|low| (low + high) / 2.0)
}

/// The `n` weeks up to the one of `now`, oldest first: their Mondays, at midnight UTC.
pub fn last_weeks(now: DateTime<Utc>, n: u8) -> Vec<DateTime<Utc>> {
    let today = now.date_naive();
    let monday = today.checked_sub_days(Days::new(today.weekday().num_days_from_monday().into())).unwrap_or(today);
    (0..n)
        .rev()
        .filter_map(|back| monday.checked_sub_days(Days::new(u64::from(back).saturating_mul(7))))
        .filter_map(|day| day.and_hms_opt(0, 0, 0))
        .map(|midnight| midnight.and_utc())
        .collect()
}

/// The days of a cycle up to today, each with the moment it is counted at: its end, or `now` for today.
pub fn cycle_days(
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Vec<(NaiveDate, DateTime<Utc>)> {
    let mut days = Vec::new();
    let mut day = starts_at;
    while day < ends_at && day <= now {
        let next = day.checked_add_signed(TimeDelta::days(1)).unwrap_or(ends_at);
        days.push((day.date_naive(), next.min(ends_at).min(now)));
        day = next;
    }
    days
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{EventId, EventSubject, WorkflowStateId};

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn event(issue: Uuid, when: &str, name: &str, payload: Value) -> Event {
        Event {
            id: EventId::new(),
            occurred_at: at(when),
            name: name.into(),
            actor: None,
            subject: EventSubject { kind: "issue".into(), id: issue },
            payload,
        }
    }

    fn state(id: Uuid, category: StateCategory) -> WorkflowState {
        WorkflowState {
            id: WorkflowStateId(id),
            name: category.as_str().into(),
            category,
            color: "#000000".into(),
            role: None,
        }
    }

    #[test]
    fn issues_are_counted_as_they_were_then() {
        let (team, cycle) = (TeamId::new(), CycleId::new());
        let [todo, doing, done, canceled] = [0; 4].map(|_| Uuid::now_v7());
        let states = [
            state(todo, StateCategory::Unstarted),
            state(doing, StateCategory::Started),
            state(done, StateCategory::Completed),
            state(canceled, StateCategory::Canceled),
        ];
        let [a, b, c, d] = [0; 4].map(|_| Uuid::now_v7());
        let new = |state: Uuid, estimate: Value| json!({ "team": team, "cycle": cycle, "state": state, "estimate": estimate });
        let to = |after: Value| json!({ "before": {}, "after": after });
        let events = [
            event(a, "2026-12-21T09:00:00Z", "issue.created", new(todo, json!(3))),
            event(b, "2026-12-21T10:00:00Z", "issue.created", new(todo, json!(null))),
            event(c, "2026-12-21T11:00:00Z", "issue.created", new(todo, json!(5))),
            event(d, "2026-12-01T11:00:00Z", "issue.created", new(todo, json!(1))),
            event(a, "2026-12-22T09:00:00Z", "issue.updated", to(json!({ "state": doing }))),
            event(a, "2026-12-23T09:00:00Z", "issue.updated", to(json!({ "state": done }))),
            event(b, "2026-12-22T12:00:00Z", "issue.updated", to(json!({ "cycle": null }))),
            event(c, "2026-12-23T12:00:00Z", "issue.trashed", json!({})),
            event(d, "2026-12-22T12:00:00Z", "issue.updated", to(json!({ "state": canceled }))),
            event(a, "2026-12-23T10:00:00Z", "issue.subscribed", json!({})),
        ];
        let history = History::new(&events, &states);
        let tally = |when| history.cycle(cycle, at(when));
        assert_eq!(tally("2026-12-21T00:00:00Z"), Tally { issues: 1, points: 1, done: 0, done_points: 0 }, "d");
        assert_eq!(tally("2026-12-22T00:00:00Z"), Tally { issues: 4, points: 9, done: 0, done_points: 0 });
        assert_eq!(tally("2026-12-23T00:00:00Z"), Tally { issues: 2, points: 8, done: 0, done_points: 0 }, "b out");
        assert_eq!(tally("2026-12-24T00:00:00Z"), Tally { issues: 1, points: 3, done: 1, done_points: 3 }, "c gone");

        let weeks = history.weeks(team, &last_weeks(at("2026-12-24T00:00:00Z"), 2));
        assert_eq!(weeks.len(), 2);
        assert_eq!((weeks[0].starts_at, weeks[0].created), (at("2026-12-14T00:00:00Z"), 0));
        assert_eq!((weeks[1].created, weeks[1].closed), (3, 1));
        assert_eq!((weeks[1].cycle_days, weeks[1].lead_days), (Some(1.0), Some(2.0)));
        assert_eq!(history.weeks(TeamId::new(), &last_weeks(at("2026-12-24T00:00:00Z"), 1))[0].closed, 0);
    }

    #[test]
    fn what_was_done_in_a_deleted_state_still_counts() {
        let (team, cycle) = (TeamId::new(), CycleId::new());
        let [shipped, todo, issue] = [0; 3].map(|_| Uuid::now_v7());
        let events = [
            event(
                issue,
                "2026-12-21T09:00:00Z",
                "issue.created",
                json!({ "team": team, "cycle": cycle, "state": shipped }),
            ),
            event(issue, "2026-12-23T09:00:00Z", "issue.updated", json!({ "before": {}, "after": { "state": todo } })),
            event(shipped, "2026-12-23T09:00:00Z", "workflow_state.deleted", json!({ "category": "completed" })),
        ];
        let history = History::new(&events, &[state(todo, StateCategory::Unstarted)]);
        let done = |when| (history.cycle(cycle, at(when)).issues, history.cycle(cycle, at(when)).done);
        assert_eq!(done("2026-12-22T00:00:00Z"), (1, 1));
        assert_eq!(done("2026-12-24T00:00:00Z"), (1, 0));
    }

    #[test]
    fn a_cycle_is_counted_each_day_up_to_now() {
        let days = cycle_days(at("2026-12-21T00:00:00Z"), at("2027-01-04T00:00:00Z"), at("2026-12-23T15:00:00Z"));
        assert_eq!(days.len(), 3);
        assert_eq!(days[0], ("2026-12-21".parse().unwrap(), at("2026-12-22T00:00:00Z")));
        assert_eq!(days[2].1, at("2026-12-23T15:00:00Z"), "today, until now");
        assert!(
            cycle_days(at("2027-01-04T00:00:00Z"), at("2027-01-18T00:00:00Z"), at("2026-12-23T00:00:00Z")).is_empty()
        );
        assert_eq!(median(vec![3.0, 1.0, 2.0, 10.0]), Some(2.5));
        assert_eq!(median(Vec::new()), None);
    }
}
