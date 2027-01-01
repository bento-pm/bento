//! The conditions of a list of issues, in SQL. What people send is only ever bound: the text is all written here.

use bento_domain::{Condition, Conditions, IssueDate, Reference, Test};
use sqlx::{Postgres, QueryBuilder};

use crate::issues::priority;

/// Adds ` AND (…)` to a query over `issues i`, whose CI status is `ci`.
pub(crate) fn push(query: &mut QueryBuilder<Postgres>, conditions: &Conditions, ci: &'static str) {
    if conditions.groups.is_empty() {
        return;
    }
    let join = |any: bool| if any { " OR " } else { " AND " };
    query.push(" AND (");
    for (at, group) in conditions.groups.iter().enumerate() {
        query.push(if at == 0 { "" } else { join(conditions.any) }).push("(");
        for (at, condition) in group.conditions.iter().enumerate() {
            query.push(if at == 0 { "" } else { join(group.any) });
            push_one(query, condition, ci);
        }
        query.push(")");
    }
    query.push(")");
}

fn push_one(query: &mut QueryBuilder<Postgres>, Condition { not, test }: &Condition, ci: &'static str) {
    // Compared with nothing, SQL answers NULL, whose NOT is NULL too.
    query.push(if *not { "NOT COALESCE(" } else { "COALESCE(" });
    match test {
        Test::Reference { to: Reference::Label, ids, or_none } => {
            query
                .push("EXISTS (SELECT 1 FROM issue_labels x WHERE x.issue_id = i.id AND x.label_id = ANY(")
                .push_bind(ids.clone())
                .push("))");
            if *or_none {
                query.push(" OR NOT EXISTS (SELECT 1 FROM issue_labels x WHERE x.issue_id = i.id)");
            }
        }
        Test::Reference { to, ids, or_none } => {
            let column = match to {
                Reference::State => "i.state_id",
                Reference::Assignee => "i.assignee_id",
                Reference::Creator => "i.creator_id",
                Reference::Project => "i.project_id",
                Reference::Milestone => "i.milestone_id",
                Reference::Cycle => "i.cycle_id",
                Reference::RecurringTask | Reference::Label => "i.recurring_task_id",
            };
            query.push(column).push(" = ANY(").push_bind(ids.clone()).push(")");
            or_empty(query, column, *or_none);
        }
        Test::Priority(priorities) => {
            let priorities: Vec<i16> = priorities.iter().map(|one| priority(*one)).collect();
            query.push("i.priority = ANY(").push_bind(priorities).push(")");
        }
        Test::Ci(statuses) => {
            let statuses: Vec<&'static str> = statuses.iter().map(|status| status.as_str()).collect();
            query.push("COALESCE(").push(ci).push(", 'none') = ANY(").push_bind(statuses).push(")");
        }
        Test::Estimate { points, or_none } => {
            let points: Vec<i16> = points.iter().map(|points| i16::from(*points)).collect();
            query.push("i.estimate = ANY(").push_bind(points).push(")");
            or_empty(query, "i.estimate", *or_none);
        }
        Test::On { date, days, or_none } => {
            query.push(day(*date)).push(" = ANY(").push_bind(days.clone()).push(")");
            or_empty(query, day(*date), *or_none);
        }
        Test::Before(date, than) => {
            query.push(day(*date)).push(" < ").push_bind(*than);
        }
        Test::After(date, than) => {
            query.push(day(*date)).push(" > ").push_bind(*than);
        }
    }
    query.push(", FALSE)");
}

fn or_empty(query: &mut QueryBuilder<Postgres>, column: &'static str, or_none: bool) {
    if or_none {
        query.push(" OR ").push(column).push(" IS NULL");
    }
}

fn day(date: IssueDate) -> &'static str {
    match date {
        IssueDate::Due => "i.due_date",
        IssueDate::Created => "(i.created_at AT TIME ZONE 'UTC')::date",
        IssueDate::Updated => "(i.updated_at AT TIME ZONE 'UTC')::date",
        IssueDate::Completed => "(i.completed_at AT TIME ZONE 'UTC')::date",
    }
}
