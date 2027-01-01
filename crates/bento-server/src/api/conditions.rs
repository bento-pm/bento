//! The conditions a list of issues or a saved view is filtered by (ADR-0052): read from what people send, and, for a
//! view, checked against its team.

use bento_api::{Condition, Conditions, Join, Operator, Priority, Property, rules};
use bento_domain::ports::StoreError;
use bento_domain::{
    CiStatus, ConditionGroup, IssueDate, MilestoneId, RecurringTaskId, Reference, TeamId, Test, Workspace,
};
use chrono::NaiveDate;
use uuid::Uuid;

use super::Refusal;
use super::issues::priority;
use super::teams::not_found;
use crate::Stores;

const GROUPS_MAX: usize = 10;
const CONDITIONS_MAX: usize = 50;
const VALUES_MAX: usize = 100;
/// Of the JSON in a query: past that, a proxy would refuse the address.
const LENGTH_MAX: usize = 16 * 1024;

const TOO_BIG: &str = "A filter holds 10 groups, 50 conditions, and 100 values in each, at most.";
const GROUP_EMPTY: &str = "A group of the filter holds no condition.";
const STATE_INVALID: &str = "A state of the filter is not one of the team's.";
const ASSIGNEE_INVALID: &str = "An assignee of the filter is not a member of this workspace.";
const CREATOR_INVALID: &str = "A creator of the filter is not a member of this workspace.";
const LABEL_INVALID: &str = "A label of the filter is not shared nor one of the team's.";
const PROJECT_INVALID: &str = "A project of the filter is not one you see.";
const MILESTONE_INVALID: &str = "A milestone of the filter is not of a project you see.";
const CYCLE_INVALID: &str = "A cycle of the filter is not one of the team's.";
const TASK_INVALID: &str = "A recurring task of the filter is not one of the team's.";

/// The `filter` of a list: `Conditions`, in JSON.
pub(super) fn from_query(filter: Option<&str>) -> Result<bento_domain::Conditions, Refusal> {
    let Some(filter) = filter else { return Ok(bento_domain::Conditions::default()) };
    if filter.len() > LENGTH_MAX {
        return Err(Refusal::invalid(TOO_BIG));
    }
    let conditions: Conditions =
        serde_json::from_str(filter).map_err(|e| Refusal::invalid(format!("The filter cannot be read: {e}")))?;
    read(&conditions)
}

pub(super) fn read(conditions: &Conditions) -> Result<bento_domain::Conditions, Refusal> {
    let Conditions { join, groups } = conditions;
    if groups.len() > GROUPS_MAX
        || conditions.all().count() > CONDITIONS_MAX
        || conditions.all().any(|one| one.values.len() > VALUES_MAX)
    {
        return Err(Refusal::invalid(TOO_BIG));
    }
    let groups = groups.iter().map(|group| {
        if group.conditions.is_empty() {
            return Err(Refusal::invalid(GROUP_EMPTY));
        }
        let conditions = group.conditions.iter().map(condition).collect::<Result<_, _>>()?;
        Ok(ConditionGroup { any: group.join == Join::Or, conditions })
    });
    Ok(bento_domain::Conditions { any: *join == Join::Or, groups: groups.collect::<Result<_, _>>()? })
}

fn condition(one: &Condition) -> Result<bento_domain::Condition, Refusal> {
    let Condition { property, op, values } = one;
    let name = serde_json::to_value(property).unwrap_or_default();
    let wrong = |why: &str| Refusal::invalid(format!("The condition on {}: {why}.", name.as_str().unwrap_or_default()));
    let fits = match op {
        Operator::Is | Operator::IsNot | Operator::Before | Operator::After => values.len() == 1,
        Operator::AnyOf | Operator::NoneOf => !values.is_empty(),
        Operator::Empty | Operator::NotEmpty => values.is_empty(),
    };
    if !fits {
        return Err(wrong("its operator takes another number of values"));
    }
    let or_none = *op == Operator::Empty || *op == Operator::NotEmpty || values.iter().any(Option::is_none);
    if or_none && !property.may_be_empty() {
        return Err(wrong("every issue has one"));
    }
    let given = || values.iter().flatten().map(String::as_str);
    let test = if matches!(op, Operator::Before | Operator::After) {
        let (Some(date), Some(day)) = (date(*property), given().next()) else {
            return Err(wrong("only a day is before or after another"));
        };
        let day = self::day(day).ok_or_else(|| wrong(DAY_INVALID))?;
        if *op == Operator::Before { Test::Before(date, day) } else { Test::After(date, day) }
    } else if let Some(date) = date(*property) {
        let days = given().map(day).collect::<Option<_>>().ok_or_else(|| wrong(DAY_INVALID))?;
        Test::On { date, days, or_none }
    } else if let Some(to) = reference(*property) {
        let ids = given().map(|id| Uuid::try_parse(id).ok()).collect::<Option<_>>();
        Test::Reference { to, ids: ids.ok_or_else(|| wrong("a value is not an id"))?, or_none }
    } else {
        let unknown = || wrong("no issue can have such a value");
        match property {
            Property::Priority => {
                let all = given().map(|id| Priority::parse(id).map(priority)).collect::<Option<_>>();
                Test::Priority(all.ok_or_else(unknown)?)
            }
            Property::Ci => Test::Ci(given().map(CiStatus::parse).collect::<Option<_>>().ok_or_else(unknown)?),
            _ => {
                let points = given().map(|points| points.parse().ok()).collect::<Option<_>>();
                Test::Estimate { points: points.ok_or_else(unknown)?, or_none }
            }
        }
    };
    Ok(bento_domain::Condition { not: op.is_negative(), test })
}

const DAY_INVALID: &str = "a day is written as 2026-12-31";

fn day(text: &str) -> Option<NaiveDate> {
    // chrono also takes `+12026-1-1`, which the database may not.
    text.parse().ok().filter(|_| rules::valid_day(text))
}

fn date(property: Property) -> Option<IssueDate> {
    match property {
        Property::DueDate => Some(IssueDate::Due),
        Property::Created => Some(IssueDate::Created),
        Property::Updated => Some(IssueDate::Updated),
        Property::Completed => Some(IssueDate::Completed),
        _ => None,
    }
}

fn reference(property: Property) -> Option<Reference> {
    match property {
        Property::State => Some(Reference::State),
        Property::Assignee => Some(Reference::Assignee),
        Property::Creator => Some(Reference::Creator),
        Property::Label => Some(Reference::Label),
        Property::Project => Some(Reference::Project),
        Property::Milestone => Some(Reference::Milestone),
        Property::Cycle => Some(Reference::Cycle),
        Property::RecurringTask => Some(Reference::RecurringTask),
        _ => None,
    }
}

fn failed(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(e),
    }
}

/// Every value names something of the team, so that nothing in a view is left out unseen when the list applies it.
pub(super) async fn check(
    stores: &Stores,
    workspace: &Workspace,
    team: TeamId,
    conditions: &Conditions,
) -> Result<(), Refusal> {
    read(conditions)?;
    let named = |property: Property| -> Vec<&str> {
        let of = conditions.all().filter(|one| one.property == property);
        let mut ids: Vec<&str> = of.flat_map(|one| one.values.iter().flatten()).map(String::as_str).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    // As they are written here: the app compares their text.
    let known = |named: &[&str], ids: Vec<String>, message: &str| {
        let fits = named.iter().all(|id| ids.iter().any(|known| known == id));
        if fits { Ok(()) } else { Err(Refusal::invalid(message)) }
    };
    let states = named(Property::State);
    if !states.is_empty() {
        let all = stores.teams.states(workspace.id, team).await.map_err(|e| failed(&e))?;
        known(&states, all.iter().map(|state| state.id.to_string()).collect(), STATE_INVALID)?;
    }
    let (assignees, creators) = (named(Property::Assignee), named(Property::Creator));
    if !assignees.is_empty() || !creators.is_empty() {
        let all = stores.teams.people(workspace.id, team).await.map_err(|e| failed(&e))?;
        let all: Vec<String> = all.iter().map(|person| person.id.to_string()).collect();
        known(&assignees, all.clone(), ASSIGNEE_INVALID)?;
        known(&creators, all, CREATOR_INVALID)?;
    }
    let labels = named(Property::Label);
    if !labels.is_empty() {
        let (_, all) = stores.labels.labels(workspace.id, &[team]).await.map_err(|e| failed(&e))?;
        known(&labels, all.iter().map(|label| label.id.to_string()).collect(), LABEL_INVALID)?;
    }
    let (projects, milestones) = (named(Property::Project), named(Property::Milestone));
    if !projects.is_empty() || !milestones.is_empty() {
        let teams = super::projects::seen_teams(stores, workspace).await?;
        let all = stores.projects.projects(workspace.id, &teams).await.map_err(|e| failed(&e))?;
        known(&projects, all.iter().map(|project| project.id.to_string()).collect(), PROJECT_INVALID)?;
        for milestone in milestones {
            let id = Uuid::try_parse(milestone).map_err(|_| Refusal::invalid(MILESTONE_INVALID))?;
            let of = match stores.projects.project_of(workspace.id, MilestoneId(id)).await {
                Ok(of) => Some(of),
                Err(StoreError::NotFound) => None,
                Err(e) => return Err(failed(&e)),
            };
            let seen = of.is_some_and(|of| all.iter().any(|project| project.id == of));
            known(&[milestone], seen.then(|| id.to_string()).into_iter().collect(), MILESTONE_INVALID)?;
        }
    }
    let cycles = named(Property::Cycle);
    if !cycles.is_empty() {
        let (_, all) = stores.cycles.cycles(workspace.id, team).await.map_err(|e| failed(&e))?;
        known(&cycles, all.iter().map(|cycle| cycle.id.to_string()).collect(), CYCLE_INVALID)?;
    }
    for task in named(Property::RecurringTask) {
        let id = Uuid::try_parse(task).map_err(|_| Refusal::invalid(TASK_INVALID))?;
        let ours = match stores.recurring.recurring_task(workspace.id, RecurringTaskId(id)).await {
            Ok(of) => of.team == team,
            Err(StoreError::NotFound) => false,
            Err(e) => return Err(failed(&e)),
        };
        known(&[task], ours.then(|| id.to_string()).into_iter().collect(), TASK_INVALID)?;
    }
    Ok(())
}
