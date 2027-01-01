use async_trait::async_trait;
use bento_domain::ports::{RecurringTaskStore, Result, StoreError};
use bento_domain::{
    Fired, IssueChange, IssueId, IssueTemplate, Kind, LabelId, MemberId, NewIssue, NewNotification, ProjectId,
    RecurringTask, RecurringTaskDetails, RecurringTaskId, Schedule, SessionEnd, SessionStatus, Skipped, TeamId,
    Trigger, WorkflowStateId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::issues::{check_assignee, check_labels, priority, priority_of, sorted};
use crate::{Postgres, agents, comments, error, inbox, issues, log, mentions};

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    workspace_id: Uuid,
    team_id: Uuid,
    name: String,
    title: String,
    description: String,
    priority: i16,
    assignee_id: Option<Uuid>,
    cron: String,
    time_zone: String,
    paused: bool,
    next_run_at: Option<DateTime<Utc>>,
    created_by: Uuid,
    created_at: DateTime<Utc>,
    projects: Vec<Uuid>,
    labels: Vec<Uuid>,
    subscribers: Vec<Uuid>,
    criteria: Vec<String>,
}

/// A query that returns `Row`s.
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT r.id, r.workspace_id, r.team_id, r.name, r.title, r.description, r.priority, r.assignee_id, r.cron,
                    r.time_zone, r.paused, r.next_run_at, r.created_by, r.created_at, r.criteria,
                    ARRAY(SELECT x.project_id FROM recurring_task_projects x WHERE x.task_id = r.id
                          ORDER BY x.project_id) AS projects,
                    ARRAY(SELECT x.label_id FROM recurring_task_labels x WHERE x.task_id = r.id
                          ORDER BY x.label_id) AS labels,
                    ARRAY(SELECT x.member_id FROM recurring_task_subscribers x WHERE x.task_id = r.id
                          ORDER BY x.member_id) AS subscribers
             FROM recurring_tasks r ",
            $rest
        )
    };
}

impl TryFrom<Row> for RecurringTask {
    type Error = StoreError;

    fn try_from(row: Row) -> Result<Self> {
        Ok(Self {
            id: RecurringTaskId(row.id),
            workspace: WorkspaceId(row.workspace_id),
            team: TeamId(row.team_id),
            details: RecurringTaskDetails {
                name: row.name,
                projects: row.projects.into_iter().map(ProjectId).collect(),
                template: IssueTemplate {
                    title: row.title,
                    description: row.description,
                    labels: row.labels.into_iter().map(LabelId).collect(),
                    priority: priority_of(row.priority)?,
                    assignee: row.assignee_id.map(MemberId),
                    criteria: row.criteria,
                },
                schedule: Schedule { cron: row.cron, time_zone: row.time_zone },
                paused: row.paused,
                subscribers: row.subscribers.into_iter().map(MemberId).collect(),
            },
            next_run_at: row.next_run_at,
            created_by: MemberId(row.created_by),
            created_at: row.created_at,
        })
    }
}

fn ids<T>(list: &[T], id: impl Fn(&T) -> Uuid) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = list.iter().map(id).collect();
    ids.sort();
    ids.dedup();
    ids
}

/// The first run after `now`, none when paused. `Invalid("schedule")`.
fn next_run(details: &RecurringTaskDetails, now: DateTime<Utc>) -> Result<Option<DateTime<Utc>>> {
    if details.paused {
        return Ok(None);
    }
    details.schedule.next_after(now).map(Some).map_err(|_| StoreError::Invalid("schedule".into()))
}

/// What holds whoever asks: its projects, assignee, labels and subscribers are of its team and workspace.
async fn check(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    team: TeamId,
    details: &RecurringTaskDetails,
) -> Result<()> {
    let projects = ids(&details.projects, |project| project.0);
    let ours: bool = sqlx::query_scalar(
        "SELECT count(*) = cardinality($3::uuid[]) FROM projects p JOIN project_teams x ON x.project_id = p.id
         WHERE p.workspace_id = $1 AND x.team_id = $2 AND p.id = ANY($3) AND p.deleted_at IS NULL",
    )
    .bind(workspace.0)
    .bind(team.0)
    .bind(&projects)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    if !ours {
        return Err(StoreError::Invalid("projects".into()));
    }
    check_assignee(tx, team, details.template.assignee).await?;
    check_labels(tx, workspace, team, &sorted(&details.template.labels)).await?;
    let subscribers = ids(&details.subscribers, |member| member.0);
    let members: bool = sqlx::query_scalar(
        "SELECT count(*) = cardinality($2::uuid[]) FROM workspace_members
         WHERE workspace_id = $1 AND id = ANY($2) AND deactivated_at IS NULL",
    )
    .bind(workspace.0)
    .bind(&subscribers)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    if members { Ok(()) } else { Err(StoreError::Invalid("subscribers".into())) }
}

/// Replaces its projects, labels and subscribers. Those kept keep what they chose (a subscriber's `occurrences`).
async fn set_lists(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    id: RecurringTaskId,
    details: &RecurringTaskDetails,
) -> Result<()> {
    let lists = [
        ("recurring_task_projects", "project_id", ids(&details.projects, |project| project.0)),
        ("recurring_task_labels", "label_id", ids(&details.template.labels, |label| label.0)),
        ("recurring_task_subscribers", "member_id", ids(&details.subscribers, |member| member.0)),
    ];
    for (table, column, ids) in lists {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table} WHERE task_id = $1 AND {column} <> ALL($2)")))
            .bind(id.0)
            .bind(&ids)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO {table} (workspace_id, task_id, {column}) SELECT $1, $2, unnest($3::uuid[]) ON CONFLICT DO NOTHING"
        )))
        .bind(workspace.0)
        .bind(id.0)
        .bind(&ids)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    }
    Ok(())
}

/// What the activity and the webhooks say of a task.
fn payload(team: TeamId, details: &RecurringTaskDetails, next_run_at: Option<DateTime<Utc>>) -> serde_json::Value {
    json!({
        "team": team,
        "name": details.name,
        "projects": details.projects,
        "cron": details.schedule.cron,
        "time_zone": details.schedule.time_zone,
        "paused": details.paused,
        "next_run_at": next_run_at,
    })
}

/// Reads a task and keeps others from changing or firing it until the end of the transaction.
async fn lock(tx: &mut PgConnection, workspace: WorkspaceId, id: RecurringTaskId) -> Result<RecurringTask> {
    sqlx::query_as::<_, Row>(select!("WHERE r.workspace_id = $1 AND r.id = $2 FOR UPDATE OF r"))
        .bind(workspace.0)
        .bind(id.0)
        .fetch_one(tx)
        .await
        .map_err(error)?
        .try_into()
}

/// The session of an occurrence succeeded without a pull request: its run had nothing to do, so the agent closes the
/// issue with the run's summary, and the task's subscribers are told, in the caller's transaction (ADR-0007). Any
/// other end, or an issue no task made or that is closed already, is left to people.
pub(crate) async fn finished(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    agent: MemberId,
    issue: IssueId,
    end: &SessionEnd,
) -> Result<()> {
    if end.status != SessionStatus::Succeeded || end.pull_request.is_some() {
        return Ok(());
    }
    let found: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT i.recurring_task_id, (SELECT d.id FROM workflow_states d WHERE d.team_id = i.team_id
                                      AND d.category = 'completed'
                                      ORDER BY (d.role = 'done') IS TRUE DESC, d.position, d.id LIMIT 1)
         FROM issues i JOIN workflow_states s ON s.id = i.state_id
         WHERE i.id = $1 AND i.recurring_task_id IS NOT NULL AND i.deleted_at IS NULL
           AND s.category NOT IN ('completed', 'canceled')",
    )
    .bind(issue.0)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    let Some((task, Some(done))) = found else { return Ok(()) };
    let subscribers: Vec<Uuid> =
        sqlx::query_scalar("SELECT member_id FROM recurring_task_subscribers WHERE task_id = $1 ORDER BY 1")
            .bind(task)
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?;
    let subscribers: Vec<MemberId> = subscribers.into_iter().map(MemberId).collect();
    // The task's subscribers hear of the close only, the comment in it; the issue's others, as of any change.
    let close = IssueChange { state: Some(WorkflowStateId(done)), ..IssueChange::default() };
    issues::change(tx, workspace, agent, (issue, &close), &subscribers).await?;
    let body = end.summary.as_deref().unwrap_or("Nothing to do: the run succeeded without a pull request.");
    let comment = comments::insert(tx, workspace, agent, issue, None, body).await?;
    let commented = NewNotification::about_comment(Kind::Commented, issue, comment);
    inbox::notify_subscribers(tx, workspace, Some(agent), &commented, &subscribers).await?;
    let closed = NewNotification::about_comment(Kind::AutoClosed, issue, comment);
    inbox::notify(tx, workspace, Some(agent), &subscribers, &closed).await
}

/// A member left the workspace: they no longer follow any task nor are the assignee of one, in the caller's
/// transaction. A task naming them could not be saved again.
pub(crate) async fn member_left(tx: &mut PgConnection, workspace: WorkspaceId, member: MemberId) -> Result<()> {
    for forget in [
        "DELETE FROM recurring_task_subscribers WHERE workspace_id = $1 AND member_id = $2",
        "UPDATE recurring_tasks SET assignee_id = NULL WHERE workspace_id = $1 AND assignee_id = $2",
    ] {
        sqlx::query(forget).bind(workspace.0).bind(member.0).execute(&mut *tx).await.map_err(error)?;
    }
    Ok(())
}

/// A member left a team: they are no longer the assignee of its tasks, nor follow them when it is private, as they
/// no longer see it. In the caller's transaction.
pub(crate) async fn left_team(tx: &mut PgConnection, team: TeamId, member: MemberId) -> Result<()> {
    sqlx::query("UPDATE recurring_tasks SET assignee_id = NULL WHERE team_id = $1 AND assignee_id = $2")
        .bind(team.0)
        .bind(member.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    sqlx::query(
        "DELETE FROM recurring_task_subscribers s USING recurring_tasks r
         WHERE s.task_id = r.id AND r.team_id = $1 AND s.member_id = $2 AND (SELECT private FROM teams WHERE id = $1)",
    )
    .bind(team.0)
    .bind(member.0)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    Ok(())
}

#[async_trait]
impl RecurringTaskStore for Postgres {
    async fn recurring_tasks(&self, workspace: WorkspaceId, team: TeamId) -> Result<Vec<RecurringTask>> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_as::<_, Row>(select!("WHERE r.workspace_id = $1 AND r.team_id = $2 ORDER BY r.name, r.id"))
            .bind(workspace.0)
            .bind(team.0)
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?
            .into_iter()
            .map(RecurringTask::try_from)
            .collect()
    }

    async fn recurring_task(&self, workspace: WorkspaceId, id: RecurringTaskId) -> Result<RecurringTask> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_as::<_, Row>(select!("WHERE r.workspace_id = $1 AND r.id = $2"))
            .bind(workspace.0)
            .bind(id.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?
            .try_into()
    }

    async fn task_subscription(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        id: RecurringTaskId,
    ) -> Result<Option<bool>> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_scalar(
            "SELECT occurrences FROM recurring_task_subscribers WHERE workspace_id = $1 AND task_id = $2 AND member_id = $3",
        )
        .bind(workspace.0)
        .bind(id.0)
        .bind(member.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)
    }

    async fn subscribe_task(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        id: RecurringTaskId,
        occurrences: Option<bool>,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let query = match occurrences {
            Some(occurrences) => sqlx::query(
                "INSERT INTO recurring_task_subscribers (workspace_id, task_id, member_id, occurrences)
                 VALUES ($1, $2, $3, $4) ON CONFLICT (task_id, member_id) DO UPDATE SET occurrences = excluded.occurrences",
            )
            .bind(workspace.0)
            .bind(id.0)
            .bind(member.0)
            .bind(occurrences),
            None => sqlx::query(
                "DELETE FROM recurring_task_subscribers WHERE workspace_id = $1 AND task_id = $2 AND member_id = $3",
            )
            .bind(workspace.0)
            .bind(id.0)
            .bind(member.0),
        };
        query.execute(&mut *tx).await.map_err(error)?;
        tx.commit().await.map_err(error)
    }

    async fn create_recurring_task(
        &self,
        workspace: WorkspaceId,
        (by, by_hand): (MemberId, bool),
        team: TeamId,
        details: &RecurringTaskDetails,
        now: DateTime<Utc>,
    ) -> Result<RecurringTaskId> {
        let next_run_at = next_run(details, now)?;
        let mut tx = self.tenant(workspace).await?;
        check(&mut tx, workspace, team, details).await?;
        let id = RecurringTaskId::new();
        let template = &details.template;
        sqlx::query(
            "INSERT INTO recurring_tasks (id, workspace_id, team_id, name, title, description, priority, assignee_id,
                                          cron, time_zone, paused, next_run_at, created_by, criteria, by_person)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14,
                     $15 AND EXISTS (SELECT 1 FROM workspace_members WHERE id = $13 AND kind = 'user'))",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(team.0)
        .bind(&details.name)
        .bind(&template.title)
        .bind(&template.description)
        .bind(priority(template.priority))
        .bind(template.assignee.map(|member| member.0))
        .bind(&details.schedule.cron)
        .bind(&details.schedule.time_zone)
        .bind(details.paused)
        .bind(next_run_at)
        .bind(by.0)
        .bind(&template.criteria)
        .bind(by_hand)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        set_lists(&mut tx, workspace, id, details).await?;
        let payload = payload(team, details, next_run_at);
        log::event(&mut tx, workspace, by, "recurring_task.created", ("recurring_task", id.0), &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn change_recurring_task(
        &self,
        workspace: WorkspaceId,
        (by, by_hand): (Option<MemberId>, bool),
        id: RecurringTaskId,
        details: &RecurringTaskDetails,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let old = lock(&mut tx, workspace, id).await?;
        check(&mut tx, workspace, old.team, details).await?;
        let moved = details.paused != old.details.paused || details.schedule != old.details.schedule;
        let next_run_at = if moved { next_run(details, now)? } else { old.next_run_at };
        let template = &details.template;
        sqlx::query(
            "UPDATE recurring_tasks SET name = $2, title = $3, description = $4, priority = $5, assignee_id = $6,
                    cron = $7, time_zone = $8, paused = $9, next_run_at = $10, criteria = $11,
                    by_person = by_person AND ($12::uuid IS NULL OR $13)
             WHERE id = $1",
        )
        .bind(id.0)
        .bind(&details.name)
        .bind(&template.title)
        .bind(&template.description)
        .bind(priority(template.priority))
        .bind(template.assignee.map(|member| member.0))
        .bind(&details.schedule.cron)
        .bind(&details.schedule.time_zone)
        .bind(details.paused)
        .bind(next_run_at)
        .bind(&template.criteria)
        .bind(by.map(|member| member.0))
        .bind(by_hand)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        set_lists(&mut tx, workspace, id, details).await?;
        let payload = payload(old.team, details, next_run_at);
        log::event(&mut tx, workspace, by, "recurring_task.changed", ("recurring_task", id.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_recurring_task(&self, workspace: WorkspaceId, by: MemberId, id: RecurringTaskId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let (team, name): (Uuid, String) =
            sqlx::query_as("DELETE FROM recurring_tasks WHERE workspace_id = $1 AND id = $2 RETURNING team_id, name")
                .bind(workspace.0)
                .bind(id.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        let payload = json!({ "team": team, "name": name });
        log::event(&mut tx, workspace, by, "recurring_task.deleted", ("recurring_task", id.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn take_due(&self, limit: u16, lease: u16) -> Result<Vec<RecurringTask>> {
        sqlx::query_as::<_, Row>(concat!(
            "WITH taken AS (
                 UPDATE recurring_tasks SET lease_until = now() + make_interval(secs => $2)
                 WHERE id IN (
                     SELECT id FROM recurring_tasks
                     WHERE NOT paused AND next_run_at <= now() AND (lease_until IS NULL OR lease_until <= now())
                     ORDER BY next_run_at LIMIT $1 FOR UPDATE SKIP LOCKED)
                 RETURNING id) ",
            select!("WHERE r.id IN (SELECT id FROM taken) ORDER BY r.next_run_at")
        ))
        .bind(i64::from(limit))
        .bind(f64::from(lease))
        .fetch_all(self.everywhere())
        .await
        .map_err(error)?
        .into_iter()
        .map(RecurringTask::try_from)
        .collect()
    }

    async fn fire(
        &self,
        workspace: WorkspaceId,
        by: Option<MemberId>,
        id: RecurringTaskId,
        trigger: Trigger,
    ) -> Result<Fired> {
        let mut tx = self.tenant(workspace).await?;
        let task = lock(&mut tx, workspace, id).await?;
        if let Trigger::Schedule(_) = trigger {
            let due: bool =
                sqlx::query_scalar("SELECT NOT paused AND next_run_at <= now() FROM recurring_tasks WHERE id = $1")
                    .bind(id.0)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(error)?;
            if !due {
                return Err(StoreError::Conflict("not_due".into()));
            }
        }
        // Those it picked, or all of the team, out of the trash and still of the team.
        let projects: Vec<Uuid> = sqlx::query_scalar(
            "SELECT p.id FROM projects p JOIN project_teams x ON x.project_id = p.id
             WHERE p.workspace_id = $1 AND x.team_id = $2 AND p.deleted_at IS NULL
               AND (cardinality($3::uuid[]) = 0 OR p.id = ANY($3))
             ORDER BY p.id",
        )
        .bind(workspace.0)
        .bind(task.team.0)
        .bind(ids(&task.details.projects, |project| project.0))
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let open: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT DISTINCT ON (project_id) project_id, id FROM issues
             WHERE recurring_task_id = $1 AND project_id = ANY($2)
               AND deleted_at IS NULL AND completed_at IS NULL AND canceled_at IS NULL
             ORDER BY project_id, id DESC",
        )
        .bind(id.0)
        .bind(&projects)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let template = &task.details.template;
        // An assignee who left the team since would refuse every issue: they are made without one.
        let assignee = match check_assignee(&mut tx, task.team, template.assignee).await {
            Ok(()) => template.assignee,
            Err(StoreError::Invalid(_)) => None,
            Err(e) => return Err(e),
        };
        // A tick acts as its team (ADR-0016): an agent not granted to it, nor to the workspace, refuses every issue.
        // It pauses, saying why, rather than fail at each tick.
        if by.is_none()
            && let Some(agent) = assignee
            && !agents::may_start(&mut tx, None, task.team, agent).await?
        {
            sqlx::query(
                "UPDATE recurring_tasks SET paused = TRUE, next_run_at = NULL, lease_until = NULL WHERE id = $1",
            )
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
            let paused = RecurringTaskDetails { paused: true, ..task.details.clone() };
            let mut payload = payload(task.team, &paused, None);
            if let Some(fields) = payload.as_object_mut() {
                fields.insert("reason".into(), json!("agent_not_granted"));
            }
            log::event(&mut tx, workspace, by, "recurring_task.changed", ("recurring_task", id.0), &payload).await?;
            tx.commit().await.map_err(error)?;
            return Ok(Fired::default());
        }
        let no_project = projects.is_empty();
        // Who chose to follow every issue it creates, not its auto-closes only.
        let following: Vec<MemberId> = sqlx::query_scalar(
            "SELECT member_id FROM recurring_task_subscribers WHERE task_id = $1 AND occurrences ORDER BY member_id",
        )
        .bind(id.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?
        .into_iter()
        .map(MemberId)
        .collect();
        let mut fired = Fired::default();
        let mut created = Vec::new();
        for project in projects {
            if let Some(&(_, issue)) = open.iter().find(|(of, _)| *of == project) {
                fired.skipped.push(Skipped { project: ProjectId(project), open: IssueId(issue) });
                continue;
            }
            let new = NewIssue {
                title: template.title.clone(),
                description: template.description.clone(),
                priority: template.priority,
                assignee,
                labels: template.labels.clone(),
                project: Some(ProjectId(project)),
                recurring_task: Some(id),
                criteria: template.criteria.clone(),
                ..NewIssue::default()
            };
            let issue = crate::issues::insert(&mut tx, workspace, by, task.team, &new).await?;
            inbox::subscribe(&mut tx, workspace, issue, &following).await?;
            mentions::described(&mut tx, workspace, by, issue, "").await?;
            created.push(json!({ "project": project, "issue": issue }));
            fired.created.push(issue);
        }
        if let Trigger::Schedule(next) = trigger {
            sqlx::query("UPDATE recurring_tasks SET next_run_at = $2, lease_until = NULL WHERE id = $1")
                .bind(id.0)
                .bind(next)
                .execute(&mut *tx)
                .await
                .map_err(error)?;
        }
        let skipped: Vec<_> = fired
            .skipped
            .iter()
            .map(|skip| json!({ "project": skip.project, "reason": "open", "issue": skip.open }))
            .collect();
        let next_run_at = match trigger {
            Trigger::Schedule(next) => Some(next),
            Trigger::RunNow => task.next_run_at,
        };
        let mut payload = json!({
            "team": task.team,
            "name": task.details.name,
            "trigger": trigger.as_str(),
            "created": created,
            "skipped": skipped,
            "next_run_at": next_run_at,
        });
        if no_project && let Some(fields) = payload.as_object_mut() {
            // Its projects are all in the trash or off the team: the tick still happens, and says why it did nothing.
            fields.insert("reason".into(), json!("no_project"));
        }
        log::event(&mut tx, workspace, by, "recurring_task.fired", ("recurring_task", id.0), &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(fired)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{AgentSessionStore, AgentStore, EventStore, IssueStore, ProjectStore, TeamStore};
    use bento_domain::{
        AgentDetails, Grantee, IssueChange, IssueFilter, IssueRef, LaunchMode, NewAgent, NewApiKey, Priority,
        ProjectDetails, StateCategory, TeamDetails, TeamKey,
    };
    use chrono::TimeDelta;
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;
    use crate::teams::tests::{admin, new_member};

    struct Fixture {
        pg: Postgres,
        ws: WorkspaceId,
        root: MemberId,
        team: TeamId,
    }

    impl Fixture {
        async fn new(pool: PgPool) -> Self {
            let pg = Postgres(pool);
            let ws = first_workspace(&pg).await;
            let root = admin(&pg, ws).await;
            let team = TeamStore::list(&pg, ws, root).await.unwrap().remove(0).id;
            Self { pg, ws, root, team }
        }

        async fn project(&self, name: &str, team: TeamId) -> ProjectId {
            let details =
                ProjectDetails { name: name.into(), color: "#5e6ad2".into(), teams: vec![team], ..Default::default() };
            self.pg.create_project(self.ws, self.root, &details, "").await.unwrap()
        }

        async fn create(&self, details: &RecurringTaskDetails) -> Result<RecurringTaskId> {
            self.pg.create_recurring_task(self.ws, (self.root, true), self.team, details, Utc::now()).await
        }

        async fn get(&self, id: RecurringTaskId) -> RecurringTask {
            self.pg.recurring_task(self.ws, id).await.unwrap()
        }

        /// As if its time had come.
        async fn due(&self, id: RecurringTaskId) {
            sqlx::query("UPDATE recurring_tasks SET next_run_at = now() - interval '1 minute' WHERE id = $1")
                .bind(id.0)
                .execute(&self.pg.0)
                .await
                .unwrap();
        }

        async fn fired(&self, id: RecurringTaskId) -> serde_json::Value {
            let events = self.pg.about(self.ws, id.0, None, 100).await.unwrap();
            events.into_iter().rev().find(|e| e.name == "recurring_task.fired").unwrap().payload
        }

        async fn issue(&self, id: IssueId) -> bento_domain::Issue {
            self.pg.read(self.ws, &IssueRef::Id(id)).await.unwrap().0
        }
    }

    fn details(projects: &[ProjectId]) -> RecurringTaskDetails {
        RecurringTaskDetails {
            name: "Bump deps".into(),
            projects: projects.to_vec(),
            template: IssueTemplate {
                title: "Bump the dependencies".into(),
                description: "Run `task deps`.".into(),
                priority: Priority::Low,
                ..IssueTemplate::default()
            },
            schedule: Schedule { cron: "0 9 * * 1".into(), time_zone: "Europe/Paris".into() },
            paused: false,
            subscribers: Vec::new(),
        }
    }

    #[sqlx::test]
    async fn a_task_is_created_changed_paused_and_deleted(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let api = f.project("API", f.team).await;
        let bob = new_member(&f.pg, f.ws, "bob@b.c").await;
        let mut sent = details(&[api]);
        sent.subscribers = vec![f.root, bob];
        sent.subscribers.sort_by_key(|member| member.0);
        let id = f.create(&sent).await.unwrap();
        let task = f.get(id).await;
        assert_eq!((task.team, task.created_by, &task.details), (f.team, f.root, &sent));
        let next = task.next_run_at.unwrap();
        assert!(next > Utc::now() && next <= Utc::now().checked_add_signed(TimeDelta::days(7)).unwrap(), "{next}");
        assert_eq!(f.pg.recurring_tasks(f.ws, f.team).await.unwrap(), std::slice::from_ref(&task));

        // Paused: no next run. Resumed: the first after now.
        let paused = RecurringTaskDetails { paused: true, name: "Deps".into(), ..sent.clone() };
        f.pg.change_recurring_task(f.ws, (Some(f.root), true), id, &paused, Utc::now()).await.unwrap();
        assert_eq!((f.get(id).await.next_run_at, f.get(id).await.details.name.as_str()), (None, "Deps"));
        f.pg.change_recurring_task(f.ws, (Some(f.root), true), id, &sent, Utc::now()).await.unwrap();
        assert_eq!(f.get(id).await.next_run_at, Some(next));
        // A new schedule moves it.
        let daily = RecurringTaskDetails {
            schedule: Schedule { cron: "0 3 * * *".into(), time_zone: "UTC".into() },
            ..sent.clone()
        };
        f.pg.change_recurring_task(f.ws, (Some(f.root), true), id, &daily, Utc::now()).await.unwrap();
        assert!(f.get(id).await.next_run_at.unwrap() <= Utc::now().checked_add_signed(TimeDelta::days(1)).unwrap());

        f.pg.delete_recurring_task(f.ws, f.root, id).await.unwrap();
        assert!(matches!(f.pg.recurring_task(f.ws, id).await, Err(StoreError::NotFound)));
        assert!(matches!(f.pg.delete_recurring_task(f.ws, f.root, id).await, Err(StoreError::NotFound)));
        let names: Vec<String> = f.pg.about(f.ws, id.0, None, 10).await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names[0], "recurring_task.created");
        assert_eq!(names.last().map(String::as_str), Some("recurring_task.deleted"));
    }

    #[sqlx::test]
    async fn what_a_task_holds_is_of_its_team(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let ops = TeamDetails { key: TeamKey::try_from("OPS".to_owned()).unwrap(), name: "Ops".into(), private: false };
        let ops = TeamStore::create(&f.pg, f.ws, f.root, &ops).await.unwrap();
        let theirs = f.project("Infra", ops).await;
        let outsider = new_member(&f.pg, f.ws, "out@b.c").await;
        f.pg.leave(f.ws, f.root, f.team, outsider).await.unwrap();
        let invalid = |what: &'static str| move |e: Result<RecurringTaskId>| matches!(e, Err(StoreError::Invalid(w)) if w == what);

        assert!(invalid("projects")(f.create(&details(&[theirs])).await));
        let mut bad = details(&[]);
        bad.template.assignee = Some(outsider);
        assert!(invalid("assignee")(f.create(&bad).await));
        let mut bad = details(&[]);
        bad.template.labels = vec![LabelId::new()];
        assert!(invalid("labels")(f.create(&bad).await));
        let mut bad = details(&[]);
        bad.subscribers = vec![MemberId::new()];
        assert!(invalid("subscribers")(f.create(&bad).await));
        let mut bad = details(&[]);
        bad.schedule.time_zone = "Nowhere".into();
        assert!(invalid("schedule")(f.create(&bad).await));
        assert!(f.pg.recurring_tasks(f.ws, f.team).await.unwrap().is_empty());
    }

    #[sqlx::test]
    async fn a_due_task_is_taken_by_one_server_at_a_time(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let id = f.create(&details(&[])).await.unwrap();
        f.create(&RecurringTaskDetails { paused: true, ..details(&[]) }).await.unwrap();
        assert!(f.pg.take_due(10, 60).await.unwrap().is_empty(), "not due yet");
        f.due(id).await;

        // A server that holds it now: the others pass over it.
        let mut held = f.pg.0.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM recurring_tasks WHERE id = $1 FOR UPDATE")
            .bind(id.0)
            .execute(&mut *held)
            .await
            .unwrap();
        assert!(f.pg.take_due(10, 60).await.unwrap().is_empty(), "skipped, not waited for");
        held.rollback().await.unwrap();

        let taken = f.pg.take_due(10, 60).await.unwrap();
        assert_eq!(taken.iter().map(|task| task.id).collect::<Vec<_>>(), [id], "never the paused one");
        assert!(f.pg.take_due(10, 60).await.unwrap().is_empty(), "leased");
        sqlx::query("UPDATE recurring_tasks SET lease_until = now() - interval '1 second'")
            .execute(&f.pg.0)
            .await
            .unwrap();
        assert_eq!(f.pg.take_due(10, 60).await.unwrap().len(), 1, "the lease ran out: taken again");
    }

    #[sqlx::test]
    async fn firing_creates_an_issue_per_project_but_where_the_last_is_open(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let [api, web] = [f.project("API", f.team).await, f.project("Web", f.team).await];
        let settings = json!({ "pipeline": "deps" }).as_object().cloned().unwrap_or_default();
        let agent_details = AgentDetails {
            name: "Deps".into(),
            mode: LaunchMode::Headless,
            settings,
            on_owner_leave: Default::default(),
        };
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "h".into(), expires_at: None };
        let agent = f.pg.add_agent(f.ws, f.root, &NewAgent { details: agent_details, key }).await.unwrap();
        f.pg.join(f.ws, f.root, f.team, agent).await.unwrap();
        let mut sent = details(&[]);
        sent.template.assignee = Some(agent);
        sent.template.criteria = vec!["The build passes".into()];
        let id = f.create(&sent).await.unwrap();

        assert!(
            matches!(f.pg.fire(f.ws, None, id, Trigger::Schedule(Utc::now())).await, Err(StoreError::Conflict(w)) if w == "not_due")
        );
        f.due(id).await;
        let next = Utc::now().checked_add_signed(TimeDelta::days(7)).unwrap();
        // Not granted to the team, a tick would start it for no one: the task pauses, saying why.
        let refused = f.pg.fire(f.ws, None, id, Trigger::Schedule(next)).await.unwrap();
        assert_eq!((refused.created.len(), refused.skipped.len()), (0, 0));
        let task = f.pg.recurring_task(f.ws, id).await.unwrap();
        assert_eq!((task.details.paused, task.next_run_at), (true, None));
        let events = f.pg.about(f.ws, id.0, None, 100).await.unwrap();
        assert_eq!(events.last().map(|e| e.payload["reason"].clone()), Some(json!("agent_not_granted")));
        f.pg.grant_agent(f.ws, f.root, agent, Grantee::Team(f.team), true).await.unwrap();
        let resumed = RecurringTaskDetails { paused: false, ..task.details };
        f.pg.change_recurring_task(f.ws, (Some(f.root), true), id, &resumed, Utc::now()).await.unwrap();
        f.due(id).await;
        let fired = f.pg.fire(f.ws, None, id, Trigger::Schedule(next)).await.unwrap();
        assert_eq!((fired.created.len(), fired.skipped.len()), (2, 0), "all the projects of the team");
        let mut projects = Vec::new();
        for &issue in &fired.created {
            let made = f.issue(issue).await;
            // A scheduled tick acts as no one.
            assert_eq!((made.recurring_task, made.assignee, made.creator), (Some(id), Some(agent), None));
            assert_eq!((made.title.as_str(), made.priority), ("Bump the dependencies", Priority::Low));
            let criteria = f.pg.criteria(f.ws, issue).await.unwrap();
            assert_eq!(criteria.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["The build passes"]);
            let sessions = f.pg.sessions(f.ws, issue).await.unwrap();
            assert_eq!(sessions.iter().map(|s| s.started_by).collect::<Vec<_>>(), [None], "the agent's session");
            projects.push(made.project.unwrap());
        }
        projects.sort_by_key(|p| p.0);
        let mut both = vec![api, web];
        both.sort_by_key(|p| p.0);
        assert_eq!(projects, both);
        let task = f.get(id).await;
        assert_eq!(task.next_run_at.map(|at| at.timestamp_micros()), Some(next.timestamp_micros()));
        let payload = f.fired(id).await;
        assert_eq!(payload["trigger"], "schedule");
        assert_eq!(payload["created"].as_array().unwrap().len(), 2);
        assert!(
            matches!(f.pg.fire(f.ws, None, id, Trigger::Schedule(next)).await, Err(StoreError::Conflict(_))),
            "once"
        );

        // Still open: skipped, and said so.
        let again = f.pg.fire(f.ws, Some(f.root), id, Trigger::RunNow).await.unwrap();
        assert_eq!((again.created.len(), again.skipped.len()), (0, 2));
        let payload = f.fired(id).await;
        assert_eq!(
            (payload["trigger"].as_str(), payload["skipped"][0]["reason"].as_str()),
            (Some("run_now"), Some("open"))
        );
        assert_eq!(f.get(id).await.next_run_at, task.next_run_at, "run now keeps the schedule");

        // One done, a project added since: both get one.
        let done =
            f.pg.states(f.ws, f.team).await.unwrap().into_iter().find(|s| s.category == StateCategory::Completed);
        let change = IssueChange { state: done.map(|s| s.id), ..IssueChange::default() };
        IssueStore::change(&f.pg, f.ws, f.root, fired.created[0], &change).await.unwrap();
        let docs = f.project("Docs", f.team).await;
        let third = f.pg.fire(f.ws, Some(f.root), id, Trigger::RunNow).await.unwrap();
        assert_eq!((third.created.len(), third.skipped.len()), (2, 1));
        let made = projects_of(&f, &third.created).await;
        assert!(made.contains(&docs));
        // Run now acts as whoever runs it.
        assert_eq!(f.issue(third.created[0]).await.creator, Some(f.root));
        let sessions = f.pg.sessions(f.ws, third.created[0]).await.unwrap();
        assert_eq!(sessions.iter().map(|s| s.started_by).collect::<Vec<_>>(), [Some(f.root)]);

        // Its issues are listed by it, and outlive it.
        let filter = IssueFilter { teams: vec![f.team], recurring_task: Some(id), ..IssueFilter::default() };
        assert_eq!(IssueStore::list(&f.pg, f.ws, &filter, None, 100).await.unwrap().len(), 4);
        let by_hand = NewIssue { title: "By hand".into(), ..NewIssue::default() };
        IssueStore::create(&f.pg, f.ws, f.root, f.team, &by_hand).await.unwrap();
        let any = IssueFilter { teams: vec![f.team], recurring: true, ..IssueFilter::default() };
        assert_eq!(IssueStore::list(&f.pg, f.ws, &any, None, 100).await.unwrap().len(), 4, "not the one made by hand");
        f.pg.delete_recurring_task(f.ws, f.root, id).await.unwrap();
        assert_eq!(f.issue(fired.created[0]).await.recurring_task, None);
    }

    async fn projects_of(f: &Fixture, issues: &[IssueId]) -> Vec<ProjectId> {
        let mut projects = Vec::new();
        for &issue in issues {
            projects.push(f.issue(issue).await.project.unwrap());
        }
        projects
    }

    #[sqlx::test]
    async fn a_task_with_projects_fires_in_those_only(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let api = f.project("API", f.team).await;
        f.project("Web", f.team).await;
        let id = f.create(&details(&[api])).await.unwrap();
        let fired = f.pg.fire(f.ws, Some(f.root), id, Trigger::RunNow).await.unwrap();
        assert_eq!(fired.created.len(), 1);
        assert_eq!(f.issue(fired.created[0]).await.project, Some(api));
    }

    #[sqlx::test]
    async fn an_occurrence_whose_run_had_nothing_to_do_closes_by_itself(pool: PgPool) {
        use bento_domain::ports::{CommentStore, InboxStore, WebhookStore};
        use bento_domain::{NewIssue, RunnerSign, SessionEnd, SessionStatus, Usage};
        let f = Fixture::new(pool).await;
        f.project("API", f.team).await;
        let made = AgentDetails {
            name: "Deps".into(),
            mode: LaunchMode::Headless,
            settings: Default::default(),
            on_owner_leave: Default::default(),
        };
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "h".into(), expires_at: None };
        let agent = f.pg.add_agent(f.ws, f.root, &NewAgent { details: made, key }).await.unwrap();
        f.pg.join(f.ws, f.root, f.team, agent).await.unwrap();
        let bob = new_member(&f.pg, f.ws, "bob@b.c").await;
        let hook = bento_domain::NewWebhook {
            url: "https://x.example".into(),
            event_names: vec!["recurring_task.fired".into()],
            sealed_secret: vec![1],
        };
        f.pg.add_webhook(f.ws, f.root, &hook).await.unwrap();
        let runner = RunnerSign { name: "box".into(), labels: Vec::new(), person: false };
        let end = |summary: Option<&str>, pull_request: Option<&str>, status| SessionEnd {
            status,
            summary: summary.map(Into::into),
            branch: None,
            pull_request: pull_request.map(Into::into),
            usage: Usage::default(),
            decisions: vec![],
        };
        // Runs the session of an issue to its end; the category of the issue's state after it.
        let run = async |issue: IssueId, end: &SessionEnd| {
            let session = f.pg.sessions(f.ws, issue).await.unwrap()[0].id;
            let (_, claim) = f.pg.claim(f.ws, agent, &runner, Some(session), 60).await.unwrap().unwrap();
            f.pg.finish(f.ws, agent, session, claim, end).await.unwrap();
            let state = f.issue(issue).await.state;
            f.pg.states(f.ws, f.team).await.unwrap().into_iter().find(|s| s.id == state).unwrap().category
        };
        let comments = async |issue: IssueId| CommentStore::list(&f.pg, f.ws, issue).await.unwrap();
        let fire = async |n: usize, subscribers: Vec<MemberId>| {
            let mut sent = details(&[]);
            sent.name = format!("Bump deps {n}");
            sent.template.assignee = Some(agent);
            sent.subscribers = subscribers;
            let id = f.create(&sent).await.unwrap();
            f.pg.fire(f.ws, Some(f.root), id, Trigger::RunNow).await.unwrap().created[0]
        };

        // A pull request, to review; a failure: the issue waits for a person.
        let opened = fire(0, vec![bob]).await;
        let pr = end(Some("Bumped"), Some("https://github.com/o/r/pull/1"), SessionStatus::Succeeded);
        assert_eq!(run(opened, &pr).await, StateCategory::Started);
        let failed = fire(1, vec![bob]).await;
        assert_eq!(run(failed, &end(Some("Broke"), None, SessionStatus::Failed)).await, StateCategory::Backlog);
        assert!(comments(opened).await.is_empty() && comments(failed).await.is_empty());
        assert!(f.pg.notifications(f.ws, bob, 50).await.unwrap().is_empty());

        // Nothing to do: closed by the agent, with the summary, and the task's subscribers told why.
        let idle = fire(2, vec![bob]).await;
        inbox::subscribe(&mut f.pg.0.acquire().await.unwrap(), f.ws, idle, &[bob]).await.unwrap();
        let quiet = end(Some("Everything is up to date."), None, SessionStatus::Succeeded);
        assert_eq!(run(idle, &quiet).await, StateCategory::Completed);
        let said = comments(idle).await;
        assert_eq!((said.len(), said[0].author, said[0].body.as_str()), (1, agent, "Everything is up to date."));
        let told = f.pg.notifications(f.ws, bob, 50).await.unwrap();
        assert_eq!(told.len(), 1, "once, of the close: {told:?}");
        assert_eq!((told[0].kind, told[0].issue.as_ref().map(|i| i.id)), (Kind::AutoClosed, Some(idle)));
        assert_eq!(told[0].comment.as_deref(), Some("Everything is up to date."));
        assert_eq!(told[0].actor.as_ref().map(|a| a.member), Some(agent));
        let others = f.pg.notifications(f.ws, f.root, 50).await.unwrap();
        let mut others: Vec<Kind> = others.iter().map(|n| n.kind).collect();
        others.sort_by_key(|kind| kind.as_str());
        // The pull request to review, told once, then the close: who follows the issues only, as usual.
        assert_eq!(others, [Kind::Commented, Kind::ReviewWanted, Kind::StateChanged]);
        let silent = fire(3, Vec::new()).await;
        assert_eq!(run(silent, &end(None, None, SessionStatus::Succeeded)).await, StateCategory::Completed);
        assert!(comments(silent).await[0].body.starts_with("Nothing to do"), "a default text");

        // An issue no task made stays as it was.
        let new = NewIssue { title: "By hand".into(), assignee: Some(agent), ..NewIssue::default() };
        let by_hand = IssueStore::create(&f.pg, f.ws, f.root, f.team, &new).await.unwrap();
        assert_eq!(run(by_hand, &quiet).await, StateCategory::Backlog);
        assert!(comments(by_hand).await.is_empty());

        // Each firing is queued for the webhook that names it.
        let queued = WebhookStore::take_due(&f.pg, 50, 60).await.unwrap();
        let fired: Vec<_> = queued.iter().filter(|d| d.event_name == "recurring_task.fired").collect();
        assert_eq!((fired.len(), queued.len()), (4, 4), "only what it names");
        assert_eq!(fired[0].body["payload"]["created"].as_array().map(Vec::len), Some(1));
    }

    #[sqlx::test]
    async fn a_task_whose_creator_leaves_goes_on_without_them(pool: PgPool) {
        use bento_domain::ports::MemberStore;
        let f = Fixture::new(pool).await;
        f.project("API", f.team).await;
        let (bob, carol) = (new_member(&f.pg, f.ws, "bob@b.c").await, new_member(&f.pg, f.ws, "carol@b.c").await);
        f.pg.join(f.ws, f.root, f.team, bob).await.unwrap();
        let mut sent = details(&[]);
        sent.subscribers = vec![bob, carol];
        sent.template.assignee = Some(bob);
        let id = f.pg.create_recurring_task(f.ws, (bob, true), f.team, &sent, Utc::now()).await.unwrap();
        f.due(id).await;

        MemberStore::remove(&f.pg, f.ws, f.root, bob).await.unwrap();
        let task = f.get(id).await;
        // Not paused; bob follows it no more and is not its assignee, so it can be saved again.
        assert!(!task.details.paused);
        assert_eq!(
            (&task.details.subscribers, task.details.template.assignee, task.created_by),
            (&vec![carol], None, bob)
        );
        f.pg.change_recurring_task(f.ws, (Some(carol), true), id, &task.details, Utc::now()).await.unwrap();
        let next = Utc::now().checked_add_signed(TimeDelta::hours(1)).unwrap();
        let fired = f.pg.fire(f.ws, None, id, Trigger::Schedule(next)).await.unwrap();
        assert_eq!(fired.created.len(), 1);
        assert_eq!(f.issue(fired.created[0]).await.creator, None);
    }

    #[sqlx::test]
    async fn a_member_who_leaves_a_team_leaves_its_tasks(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let bob = new_member(&f.pg, f.ws, "bob@b.c").await;
        let private =
            bento_domain::TeamDetails { key: "OPS".to_owned().try_into().unwrap(), name: "Ops".into(), private: true };
        let ops = TeamStore::create(&f.pg, f.ws, f.root, &private).await.unwrap();
        for team in [f.team, ops] {
            f.pg.join(f.ws, f.root, team, bob).await.unwrap();
        }
        let mut sent = details(&[]);
        sent.subscribers = vec![bob];
        sent.template.assignee = Some(bob);
        let public = f.create(&sent).await.unwrap();
        let hidden = f.pg.create_recurring_task(f.ws, (f.root, true), ops, &sent, Utc::now()).await.unwrap();

        for team in [f.team, ops] {
            f.pg.leave(f.ws, f.root, team, bob).await.unwrap();
        }
        // Still sees the public team: still follows its task. No longer sees the private one.
        let (public, hidden) = (f.get(public).await, f.get(hidden).await);
        assert_eq!((&public.details.subscribers, public.details.template.assignee), (&vec![bob], None));
        assert_eq!((hidden.details.subscribers.as_slice(), hidden.details.template.assignee), (&[][..], None));
    }

    async fn agent(f: &Fixture) -> MemberId {
        let details = AgentDetails {
            name: "Deps".into(),
            mode: LaunchMode::Headless,
            settings: Default::default(),
            on_owner_leave: Default::default(),
        };
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "h".into(), expires_at: None };
        let agent = f.pg.add_agent(f.ws, f.root, &NewAgent { details, key }).await.unwrap();
        f.pg.join(f.ws, f.root, f.team, agent).await.unwrap();
        f.pg.grant_agent(f.ws, f.root, agent, Grantee::Team(f.team), true).await.unwrap();
        agent
    }

    #[sqlx::test]
    async fn the_session_of_a_scheduled_occurrence_is_its_creators_while_they_are_in_the_team(pool: PgPool) {
        let f = Fixture::new(pool).await;
        f.project("API", f.team).await;
        let (bob, carol) = (new_member(&f.pg, f.ws, "bob@b.c").await, new_member(&f.pg, f.ws, "carol@b.c").await);
        f.pg.join(f.ws, f.root, f.team, bob).await.unwrap();
        let mut sent = details(&[]);
        sent.template.assignee = Some(agent(&f).await);
        let id = f.pg.create_recurring_task(f.ws, (bob, true), f.team, &sent, Utc::now()).await.unwrap();
        f.due(id).await;
        let next = Utc::now().checked_add_signed(TimeDelta::hours(1)).unwrap();
        let issue = f.pg.fire(f.ws, None, id, Trigger::Schedule(next)).await.unwrap().created[0];
        let session = async || f.pg.sessions(f.ws, issue).await.unwrap().remove(0);
        let first = session().await;
        assert_eq!((first.started_by, first.owner), (None, Some(bob)));

        f.pg.invite(f.ws, bob, first.id, carol, true).await.unwrap();
        f.pg.invite(f.ws, bob, first.id, carol, true).await.unwrap();
        assert_eq!(session().await.invited, [carol], "once");
        f.pg.leave(f.ws, f.root, f.team, bob).await.unwrap();
        assert_eq!(session().await.owner, None, "out of the team: only the admins, and who they invite");
        f.pg.invite(f.ws, f.root, first.id, carol, false).await.unwrap();
        assert!(session().await.invited.is_empty());
    }

    #[sqlx::test]
    async fn a_follower_follows_every_occurrence_only_if_they_chose_to(pool: PgPool) {
        use bento_domain::ports::InboxStore;
        let f = Fixture::new(pool).await;
        f.project("API", f.team).await;
        let bob = new_member(&f.pg, f.ws, "bob@b.c").await;
        let mut sent = details(&[]);
        sent.subscribers = vec![f.root, bob];
        let id = f.create(&sent).await.unwrap();
        assert_eq!(f.pg.task_subscription(f.ws, bob, id).await.unwrap(), Some(false), "closes only, by default");
        f.pg.subscribe_task(f.ws, bob, id, Some(true)).await.unwrap();
        // Saving the task again keeps what each kept follower chose.
        let task = f.get(id).await;
        f.pg.change_recurring_task(f.ws, (Some(f.root), true), id, &task.details, Utc::now()).await.unwrap();
        assert_eq!(f.pg.task_subscription(f.ws, bob, id).await.unwrap(), Some(true));

        let issue = f.pg.fire(f.ws, Some(f.root), id, Trigger::RunNow).await.unwrap().created[0];
        assert!(f.pg.subscribed(f.ws, bob, issue).await.unwrap(), "opted in");
        let carol = new_member(&f.pg, f.ws, "carol@b.c").await;
        f.pg.subscribe_task(f.ws, carol, id, Some(false)).await.unwrap();
        f.pg.subscribe_task(f.ws, bob, id, None).await.unwrap();
        let mut left = f.get(id).await.details.subscribers;
        left.sort_by_key(|member| member.0);
        let mut want = vec![f.root, carol];
        want.sort_by_key(|member| member.0);
        assert_eq!(left, want);
        let without_root = RecurringTaskDetails { subscribers: vec![carol], ..f.get(id).await.details };
        f.pg.change_recurring_task(f.ws, (Some(f.root), true), id, &without_root, Utc::now()).await.unwrap();
        assert_eq!(f.pg.task_subscription(f.ws, f.root, id).await.unwrap(), None);
        let made = f.issue(issue).await;
        assert_eq!(made.creator, Some(f.root));
    }

    #[sqlx::test]
    async fn a_task_with_no_project_left_says_why_it_made_nothing(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let api = f.project("API", f.team).await;
        let id = f.create(&details(&[api])).await.unwrap();
        f.pg.delete_project(f.ws, f.root, api).await.unwrap();
        f.due(id).await;

        let fired =
            f.pg.fire(f.ws, None, id, Trigger::Schedule(Utc::now().checked_add_signed(TimeDelta::days(7)).unwrap()))
                .await
                .unwrap();
        assert!(fired.created.is_empty() && fired.skipped.is_empty());
        assert_eq!(f.fired(id).await["reason"], "no_project");
        assert!(f.get(id).await.next_run_at.is_some_and(|next| next > Utc::now()));
    }

    #[sqlx::test]
    async fn two_servers_at_once_never_fire_the_same_tick(pool: PgPool) {
        let f = Fixture::new(pool).await;
        f.project("API", f.team).await;
        let id = f.create(&details(&[])).await.unwrap();
        f.due(id).await;
        let next = Utc::now().checked_add_signed(TimeDelta::days(7)).unwrap();
        // A pass of the scheduler: what it takes, it fires.
        let pass = || async {
            let mut created = Vec::new();
            for task in f.pg.take_due(10, 60).await.unwrap() {
                created
                    .extend(f.pg.fire(task.workspace, None, task.id, Trigger::Schedule(next)).await.unwrap().created);
            }
            created
        };
        let (one, other) = tokio::join!(pass(), pass());
        assert_eq!([one, other].concat().len(), 1, "taken by one of them");

        // One that took it as its lease ran out, while the other fires it: the row lock decides, once.
        f.due(id).await;
        let fire = || f.pg.fire(f.ws, None, id, Trigger::Schedule(next));
        let (one, other) = tokio::join!(fire(), fire());
        let not_due = |r: &Result<Fired>| matches!(r, Err(StoreError::Conflict(w)) if w == "not_due");
        assert!(one.is_ok() != other.is_ok() && (not_due(&one) || not_due(&other)), "{one:?} {other:?}");
    }
}
