use async_trait::async_trait;
use bento_domain::ports::{IssueStore, Result, StoreError};
use bento_domain::{
    ChangeOp, CiStatus, Criterion, CriterionId, CycleId, Description, DocumentId, Issue, IssueChange, IssueFilter,
    IssueId, IssueRef, Kind, LabelId, MemberId, MilestoneId, NewIssue, NewNotification, Priority, ProjectId,
    PurgedIssues, RecurringTaskId, Relation, RelationKind, TeamId, TeamKey, WorkflowStateId, WorkspaceId,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Map, Value, json};
use sqlx::{Execute, PgConnection, QueryBuilder};
use uuid::Uuid;

use crate::{Postgres, agent_sessions, conditions, documents, error, inbox, log, mentions, projects, suggestions};

const PURGE_BATCH: i64 = 100;

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    team_id: Uuid,
    key: String,
    number: i64,
    title: String,
    state_id: Uuid,
    priority: i16,
    estimate: Option<i16>,
    due_date: Option<NaiveDate>,
    creator_id: Option<Uuid>,
    assignee_id: Option<Uuid>,
    labels: Vec<Uuid>,
    parent_id: Option<Uuid>,
    project_id: Option<Uuid>,
    milestone_id: Option<Uuid>,
    cycle_id: Option<Uuid>,
    recurring_task_id: Option<Uuid>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    started_at: Option<DateTime<Utc>>,
    completed_at: Option<DateTime<Utc>>,
    canceled_at: Option<DateTime<Utc>>,
    deleted_at: Option<DateTime<Utc>>,
    triage: bool,
    sla_due_at: Option<DateTime<Utc>>,
    ci_status: Option<String>,
}

/// The worst CI status of the open merge requests of `issues i`, NULL without any.
macro_rules! ci_status {
    () => {
        "(SELECT l.ci_status FROM external_links l
                      WHERE l.issue_id = i.id AND l.kind = 'merge_request' AND l.state IN ('open', 'draft')
                        AND l.ci_status <> 'none'
                      ORDER BY array_position(ARRAY['failure', 'canceled', 'running', 'pending', 'success'], l.ci_status)
                      LIMIT 1)"
    };
}

/// A query that returns `Row`s.
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT i.id, i.team_id, t.key, i.number, i.title, i.state_id, i.priority, i.estimate, i.due_date,
                    i.creator_id, i.assignee_id, i.project_id, i.milestone_id, i.cycle_id, i.created_at, i.updated_at,
                    i.started_at, i.completed_at, i.canceled_at, i.deleted_at, i.parent_id, i.recurring_task_id,
                    i.triage, i.sla_due_at,
                    ",
            ci_status!(),
            " AS ci_status,
                    ARRAY(SELECT x.label_id FROM issue_labels x WHERE x.issue_id = i.id ORDER BY x.label_id) AS labels
             FROM issues i JOIN teams t ON t.id = i.team_id ",
            $rest
        )
    };
}

impl TryFrom<Row> for Issue {
    type Error = StoreError;

    fn try_from(row: Row) -> Result<Self> {
        Ok(Self {
            id: IssueId(row.id),
            team: TeamId(row.team_id),
            key: TeamKey::try_from(row.key).map_err(StoreError::backend)?,
            number: row.number,
            title: row.title,
            state: WorkflowStateId(row.state_id),
            priority: priority_of(row.priority)?,
            estimate: row.estimate.map(u8::try_from).transpose().map_err(StoreError::backend)?,
            due_date: row.due_date,
            creator: row.creator_id.map(MemberId),
            assignee: row.assignee_id.map(MemberId),
            labels: row.labels.into_iter().map(LabelId).collect(),
            parent: row.parent_id.map(IssueId),
            project: row.project_id.map(ProjectId),
            milestone: row.milestone_id.map(MilestoneId),
            cycle: row.cycle_id.map(CycleId),
            recurring_task: row.recurring_task_id.map(RecurringTaskId),
            created_at: row.created_at,
            updated_at: row.updated_at,
            started_at: row.started_at,
            completed_at: row.completed_at,
            canceled_at: row.canceled_at,
            trashed_at: row.deleted_at,
            triage: row.triage,
            sla_due_at: row.sla_due_at,
            ci_status: row.ci_status.as_deref().and_then(CiStatus::parse).unwrap_or_default(),
        })
    }
}

pub(crate) fn priority_of(n: i16) -> Result<Priority> {
    match n {
        0 => Ok(Priority::None),
        1 => Ok(Priority::Urgent),
        2 => Ok(Priority::High),
        3 => Ok(Priority::Medium),
        4 => Ok(Priority::Low),
        other => Err(StoreError::backend(format!("unknown priority {other}"))),
    }
}

pub(crate) fn priority(priority: Priority) -> i16 {
    match priority {
        Priority::None => 0,
        Priority::Urgent => 1,
        Priority::High => 2,
        Priority::Medium => 3,
        Priority::Low => 4,
    }
}

/// What people edit, for the activity of the issue.
fn fields(issue: &Issue) -> Map<String, Value> {
    Map::from_iter([
        ("team".into(), json!(issue.team)),
        ("identifier".into(), json!(issue.identifier())),
        ("title".into(), json!(issue.title)),
        ("state".into(), json!(issue.state)),
        ("priority".into(), json!(priority(issue.priority))),
        ("estimate".into(), json!(issue.estimate)),
        ("due_date".into(), json!(issue.due_date)),
        ("assignee".into(), json!(issue.assignee)),
        ("labels".into(), json!(issue.labels)),
        ("parent".into(), json!(issue.parent)),
        ("project".into(), json!(issue.project)),
        ("milestone".into(), json!(issue.milestone)),
        ("cycle".into(), json!(issue.cycle)),
        ("triage".into(), json!(issue.triage)),
    ])
}

/// Such as `ENG-12`, for the activity: an id would say nothing once the issue is gone.
pub(crate) async fn identifier(tx: &mut PgConnection, id: IssueId) -> Result<String> {
    sqlx::query_scalar("SELECT t.key || '-' || i.number FROM issues i JOIN teams t ON t.id = i.team_id WHERE i.id = $1")
        .bind(id.0)
        .fetch_one(tx)
        .await
        .map_err(error)
}

/// `Invalid("parent")`: in the trash, or `issue` itself or one of its sub-issues. Call it under `parents_lock`.
async fn check_parent(tx: &mut PgConnection, workspace: WorkspaceId, issue: IssueId, parent: IssueId) -> Result<()> {
    let fits: bool = sqlx::query_scalar(
        "WITH RECURSIVE up(id, parent_id) AS (
             SELECT id, parent_id FROM issues WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL
             UNION SELECT i.id, i.parent_id FROM issues i JOIN up ON i.id = up.parent_id)
         SELECT EXISTS (SELECT 1 FROM up) AND NOT EXISTS (SELECT 1 FROM up WHERE id = $3)",
    )
    .bind(workspace.0)
    .bind(parent.0)
    .bind(issue.0)
    .fetch_one(tx)
    .await
    .map_err(error)?;
    if fits { Ok(()) } else { Err(StoreError::Invalid("parent".into())) }
}

/// One change of parent at a time in a workspace: two at once could each make half of a loop.
async fn parents_lock(tx: &mut PgConnection, workspace: WorkspaceId) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('issue parents ' || $1::text, 0))")
        .bind(workspace.0)
        .execute(tx)
        .await
        .map_err(error)?;
    Ok(())
}

/// Tells the activity of `issue` that `kind` was added or taken off, to `other`.
async fn relation_event(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    (issue, kind, other): (IssueId, &str, IssueId),
    added: bool,
) -> Result<()> {
    let other = identifier(tx, other).await?;
    let (before, after) = if added { (Value::Null, json!(other)) } else { (json!(other), Value::Null) };
    let event = json!({ "before": { kind: before }, "after": { kind: after } });
    log::event(tx, workspace, by, "issue.updated", ("issue", issue.0), &event).await
}

/// Writes or deletes a relation, and tells both issues.
async fn set_relation(
    pg: &Postgres,
    workspace: WorkspaceId,
    by: MemberId,
    relation: Relation,
    add: bool,
) -> Result<()> {
    let Relation { mut issue, mut related, kind } = relation;
    if kind == RelationKind::Relates && related.0 < issue.0 {
        (issue, related) = (related, issue);
    }
    let mut tx = pg.0.begin().await.map_err(error)?;
    // Always in the same order: no deadlock.
    let (first, second) = if issue.0 < related.0 { (issue, related) } else { (related, issue) };
    let (first, second) = (lock(&mut tx, workspace, first).await?, lock(&mut tx, workspace, second).await?);
    if add && (first.trashed_at.is_some() || second.trashed_at.is_some()) {
        return Err(StoreError::NotFound);
    }
    let query = if add {
        "INSERT INTO issue_relations (workspace_id, issue_id, related_id, kind) VALUES ($1, $2, $3, $4)
         ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM issue_relations WHERE workspace_id = $1 AND issue_id = $2 AND related_id = $3 AND kind = $4"
    };
    let done = sqlx::query(query)
        .bind(workspace.0)
        .bind(issue.0)
        .bind(related.0)
        .bind(kind.name())
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    if done.rows_affected() == 0 {
        return Ok(());
    }
    relation_event(&mut tx, workspace, by, (issue, kind.name(), related), add).await?;
    relation_event(&mut tx, workspace, by, (related, kind.reverse_name(), issue), add).await?;
    // Both changed: the clients read them again, with their links.
    sqlx::query("UPDATE issues SET updated_at = clock_timestamp() WHERE id = $1 OR id = $2")
        .bind(first.id.0)
        .bind(second.id.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    for one in [first.id, second.id] {
        let one = lock(&mut tx, workspace, one).await?;
        log_change(&mut tx, workspace, &one, None).await?;
    }
    tx.commit().await.map_err(error)
}

/// Tells the clients what the issue has become, and the team it was in if it moved.
async fn log_change(tx: &mut PgConnection, workspace: WorkspaceId, issue: &Issue, from: Option<TeamId>) -> Result<()> {
    let mut payload = fields(issue);
    payload.extend([
        ("from".into(), json!(from)),
        ("creator".into(), json!(issue.creator)),
        ("recurring_task".into(), json!(issue.recurring_task)),
        ("created_at".into(), json!(issue.created_at)),
        ("updated_at".into(), json!(issue.updated_at)),
        ("started_at".into(), json!(issue.started_at)),
        ("completed_at".into(), json!(issue.completed_at)),
        ("canceled_at".into(), json!(issue.canceled_at)),
        ("trashed_at".into(), json!(issue.trashed_at)),
        ("sla_due_at".into(), json!(issue.sla_due_at)),
    ]);
    log::change(tx, workspace, ("issue", issue.id.0), ChangeOp::Upsert, &payload.into()).await
}

/// `lock`, for an issue out of the trash. `NotFound` otherwise.
pub(crate) async fn lock_open(tx: &mut PgConnection, workspace: WorkspaceId, id: IssueId) -> Result<Issue> {
    let issue = lock(tx, workspace, id).await?;
    if issue.trashed_at.is_some() {
        return Err(StoreError::NotFound);
    }
    Ok(issue)
}

/// Reads an issue and keeps others from changing it until the end of the transaction.
pub(crate) async fn lock(tx: &mut PgConnection, workspace: WorkspaceId, id: IssueId) -> Result<Issue> {
    sqlx::query_as::<_, Row>(select!("WHERE i.workspace_id = $1 AND i.id = $2 FOR UPDATE OF i"))
        .bind(workspace.0)
        .bind(id.0)
        .fetch_one(tx)
        .await
        .map_err(error)?
        .try_into()
}

/// Waiting writers get their number one after the other: none is given twice or skipped.
async fn next_number(tx: &mut PgConnection, workspace: WorkspaceId, team: TeamId) -> Result<i64> {
    sqlx::query_scalar(
        "UPDATE teams SET next_issue_number = next_issue_number + 1
         WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL RETURNING next_issue_number - 1",
    )
    .bind(workspace.0)
    .bind(team.0)
    .fetch_one(tx)
    .await
    .map_err(error)
}

/// Sorted, without twice the same.
/// Sets when the issue must be done by: from when its clock started, the deadline of its team for its priority, while
/// it is open. A new deadline is alerted of again.
pub(crate) async fn reckon_sla(tx: &mut PgConnection, ids: &[Uuid]) -> Result<()> {
    sqlx::query(
        "UPDATE issues i SET sla_alerted = CASE WHEN d.due IS DISTINCT FROM i.sla_due_at THEN 0 ELSE i.sla_alerted END,
                             sla_due_at = d.due
         FROM (SELECT x.id, CASE WHEN x.completed_at IS NULL AND x.canceled_at IS NULL THEN x.sla_started_at
                   + (SELECT make_interval(mins => s.minutes) FROM team_slas s
                      WHERE s.team_id = x.team_id AND s.priority = x.priority) END AS due
               FROM issues x WHERE x.id = ANY($1)) d
         WHERE i.id = d.id",
    )
    .bind(ids)
    .execute(tx)
    .await
    .map_err(error)?;
    Ok(())
}

pub(crate) fn sorted(labels: &[LabelId]) -> Vec<LabelId> {
    let mut labels = labels.to_vec();
    labels.sort_by_key(|label| label.0);
    labels.dedup();
    labels
}

/// `Invalid("labels")`: one is not shared nor of the team, or two are of one group.
pub(crate) async fn check_labels(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    team: impl Into<Option<TeamId>>,
    labels: &[LabelId],
) -> Result<()> {
    let ids: Vec<Uuid> = labels.iter().map(|label| label.0).collect();
    let fit: bool = sqlx::query_scalar(
        "SELECT count(*) = cardinality($3::uuid[]) AND count(DISTINCT group_id) = count(group_id)
         FROM labels WHERE workspace_id = $1 AND id = ANY($3) AND (team_id IS NULL OR team_id = $2)",
    )
    .bind(workspace.0)
    .bind(team.into().map(|team| team.0))
    .bind(&ids)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    if fit { Ok(()) } else { Err(StoreError::Invalid("labels".into())) }
}

/// Whether what `by` writes on an issue is a person's word: not an agent's, nor what came through their key or an
/// application, nor what a recurring task that one of these wrote in brings. The rules that merge without a person believe nothing else (ADR-0040).
async fn by_person(
    tx: &mut PgConnection,
    (by, by_hand): (Option<MemberId>, bool),
    task: Option<RecurringTaskId>,
) -> Result<bool> {
    sqlx::query_scalar(
        "SELECT CASE WHEN $1::uuid IS NULL THEN $2::uuid IS NOT NULL
                     ELSE ($3 OR $2 IS NOT NULL)
                          AND EXISTS (SELECT 1 FROM workspace_members WHERE id = $1 AND kind = 'user') END
            AND ($2::uuid IS NULL OR EXISTS (SELECT 1 FROM recurring_tasks WHERE id = $2 AND by_person))",
    )
    .bind(by.map(|member| member.0))
    .bind(task.map(|task| task.0))
    .bind(by_hand)
    .fetch_one(tx)
    .await
    .map_err(error)
}

/// Gives the issue these labels. `Invalid` as for `check_labels`.
async fn set_labels(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    team: TeamId,
    id: IssueId,
    (labels, by_person): (&[LabelId], bool),
) -> Result<()> {
    check_labels(tx, workspace, team, labels).await?;
    let ids: Vec<Uuid> = labels.iter().map(|label| label.0).collect();
    sqlx::query("DELETE FROM issue_labels WHERE issue_id = $1 AND label_id <> ALL($2)")
        .bind(id.0)
        .bind(&ids)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    sqlx::query(
        "INSERT INTO issue_labels (workspace_id, issue_id, label_id, by_person) SELECT $1, $2, unnest($3::uuid[]), $4
         ON CONFLICT DO NOTHING",
    )
    .bind(workspace.0)
    .bind(id.0)
    .bind(&ids)
    .bind(by_person)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    Ok(())
}

/// Tells the clients about an issue changed from elsewhere: a label or its project deleted. The caller holds the
/// lock on it.
pub(crate) async fn retold(tx: &mut PgConnection, workspace: WorkspaceId, id: IssueId) -> Result<()> {
    sqlx::query("UPDATE issues SET updated_at = clock_timestamp() WHERE id = $1")
        .bind(id.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    let issue = lock(tx, workspace, id).await?;
    log_change(tx, workspace, &issue, None).await
}

/// A cycle of the team that is not over. `Invalid("cycle")`.
async fn check_cycle(tx: &mut PgConnection, team: TeamId, cycle: Option<CycleId>) -> Result<()> {
    let Some(cycle) = cycle else { return Ok(()) };
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM cycles WHERE team_id = $1 AND id = $2 AND closed_at IS NULL AND ends_at > now())",
    )
    .bind(team.0)
    .bind(cycle.0)
    .fetch_one(tx)
    .await
    .map_err(error)?;
    if open { Ok(()) } else { Err(StoreError::Invalid("cycle".into())) }
}

pub(crate) async fn check_assignee(tx: &mut PgConnection, team: TeamId, assignee: Option<MemberId>) -> Result<()> {
    let Some(assignee) = assignee else { return Ok(()) };
    let joined: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM team_members x JOIN workspace_members m ON m.id = x.member_id
                        WHERE x.team_id = $1 AND x.member_id = $2 AND m.deactivated_at IS NULL)",
    )
    .bind(team.0)
    .bind(assignee.0)
    .fetch_one(tx)
    .await
    .map_err(error)?;
    if joined { Ok(()) } else { Err(StoreError::Invalid("assignee".into())) }
}

/// Where the description of an issue is.
async fn document(tx: &mut PgConnection, workspace: WorkspaceId, id: IssueId) -> Result<DocumentId> {
    sqlx::query_scalar("SELECT description_id FROM issues WHERE workspace_id = $1 AND id = $2")
        .bind(workspace.0)
        .bind(id.0)
        .fetch_one(tx)
        .await
        .map(DocumentId)
        .map_err(error)
}

/// Dates the issue and logs the change, if its description `d` was written and it is time to tell.
async fn touch(tx: &mut PgConnection, workspace: WorkspaceId, id: IssueId, when: &'static str) -> Result<()> {
    let touched = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE issues i SET updated_at = clock_timestamp() FROM documents d
         WHERE i.workspace_id = $1 AND i.id = $2 AND d.id = i.description_id AND {when}"
    )))
    .bind(workspace.0)
    .bind(id.0)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if touched.rows_affected() > 0 {
        let issue = lock(tx, workspace, id).await?;
        log_change(tx, workspace, &issue, None).await?;
    }
    Ok(())
}

/// Puts an issue in the trash or takes it out. Nothing to do, nothing to tell.
async fn set_trashed(pg: &Postgres, workspace: WorkspaceId, by: MemberId, id: IssueId, trashed: bool) -> Result<()> {
    let mut tx = pg.0.begin().await.map_err(error)?;
    if lock(&mut tx, workspace, id).await?.trashed_at.is_some() == trashed {
        return Ok(());
    }
    sqlx::query(
        "UPDATE issues SET deleted_at = CASE WHEN $2 THEN now() END, updated_at = clock_timestamp() WHERE id = $1",
    )
    .bind(id.0)
    .bind(trashed)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    let name = if trashed { "issue.trashed" } else { "issue.restored" };
    log::event(&mut tx, workspace, by, name, ("issue", id.0), &json!({})).await?;
    let issue = lock(&mut tx, workspace, id).await?;
    log_change(&mut tx, workspace, &issue, None).await?;
    tx.commit().await.map_err(error)
}

/// Who hears about a change: the new assignee, then those who follow the issue but `quiet`, told otherwise.
async fn tell(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    (old, new): (&Issue, &Issue),
    quiet: &[MemberId],
) -> Result<()> {
    let mut told = quiet.to_vec();
    if let Some(assignee) = new.assignee.filter(|_| new.assignee != old.assignee) {
        inbox::subscribe(tx, workspace, new.id, &[assignee]).await?;
        let what = NewNotification::about_issue(Kind::Assigned, new.id);
        inbox::notify(tx, workspace, Some(by), &[assignee], &what).await?;
        told.push(assignee);
    }
    if new.state != old.state {
        let names: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM workflow_states WHERE id IN ($1, $2)")
            .bind(old.state.0)
            .bind(new.state.0)
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?;
        let name = |state: WorkflowStateId| names.iter().find(|(id, _)| *id == state.0).map(|(_, name)| name.clone());
        let what = NewNotification::about_issue(Kind::StateChanged, new.id)
            .with(json!({ "from": name(old.state), "to": name(new.state) }));
        inbox::notify_subscribers(tx, workspace, Some(by), &what, &told).await?;
    }
    Ok(())
}

async fn criteria(tx: &mut PgConnection, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<Criterion>> {
    let rows: Vec<(Uuid, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, text, author_id FROM issue_criteria WHERE workspace_id = $1 AND issue_id = $2 ORDER BY position",
    )
    .bind(workspace.0)
    .bind(issue.0)
    .fetch_all(tx)
    .await
    .map_err(error)?;
    let criterion = |(id, text, author): (Uuid, String, Option<Uuid>)| Criterion {
        id: CriterionId(id),
        text,
        author: author.map(MemberId),
    };
    Ok(rows.into_iter().map(criterion).collect())
}

/// Makes these the criteria of the issue, in the caller's transaction, which holds it.
async fn write_criteria(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    (by, by_person): (Option<MemberId>, bool),
    issue: IssueId,
    (ids, texts): (&[Uuid], &[String]),
) -> Result<()> {
    sqlx::query("DELETE FROM issue_criteria WHERE issue_id = $1 AND id <> ALL($2)")
        .bind(issue.0)
        .bind(ids)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    sqlx::query(
        "INSERT INTO issue_criteria (id, workspace_id, issue_id, position, text, author_id, by_person)
         SELECT c.id, $1, $2, c.position, c.text, $5, $6
         FROM unnest($3::uuid[], $4::text[]) WITH ORDINALITY AS c(id, text, position)
         ON CONFLICT (id) DO UPDATE SET position = excluded.position, text = excluded.text,
             author_id = CASE WHEN issue_criteria.text = excluded.text THEN issue_criteria.author_id
                              ELSE excluded.author_id END,
             by_person = CASE WHEN issue_criteria.text = excluded.text THEN issue_criteria.by_person
                              ELSE excluded.by_person END",
    )
    .bind(workspace.0)
    .bind(issue.0)
    .bind(ids)
    .bind(texts)
    .bind(by.map(|member| member.0))
    .bind(by_person)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    Ok(())
}

/// Creates an issue, with its events, notifications and agent session, in the caller's transaction. `by` None: a
/// scheduled tick of a recurring task, which acts as no one (ADR-0015).
pub(crate) async fn insert(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: Option<MemberId>,
    team: TeamId,
    new: &NewIssue,
) -> Result<IssueId> {
    let number = next_number(tx, workspace, team).await?;
    check_assignee(tx, team, new.assignee).await?;
    if let Some(parent) = new.parent {
        // A new issue has no sub-issue yet: no loop to fear, nor a lock to take.
        check_parent(tx, workspace, IssueId::new(), parent).await?;
    }
    projects::take_in(tx, workspace, new.project, new.milestone, team).await?;
    check_cycle(tx, team, new.cycle).await?;
    let description = documents::insert(tx, workspace, &new.description).await?;
    let id = IssueId::new();
    let added = sqlx::query(
        "INSERT INTO issues (id, workspace_id, team_id, number, title, description_id, state_id, priority,
                                 estimate, due_date, creator_id, assignee_id, parent_id, project_id, milestone_id,
                                 cycle_id, recurring_task_id, started_at, completed_at, canceled_at, triage,
                                 sla_started_at)
             SELECT $1, $2, $3, $4, $5, $6, s.id, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                    CASE WHEN s.category IN ('started', 'completed') THEN now() END,
                    CASE WHEN s.category = 'completed' THEN now() END,
                    CASE WHEN s.category = 'canceled' THEN now() END,
                    o.outside, CASE WHEN NOT o.outside THEN now() END
             FROM workflow_states s,
                  -- Someone outside a team with triage: no one (a recurring task's tick) is the team's own.
                  LATERAL (SELECT t.triage AND $11::uuid IS NOT NULL AND NOT EXISTS (
                               SELECT 1 FROM team_members x WHERE x.team_id = t.id AND x.member_id = $11)
                           AS outside FROM teams t WHERE t.id = $3) o
             WHERE s.team_id = $3 AND ($7 IS NULL OR s.id = $7) ORDER BY s.position, s.id LIMIT 1",
    )
    .bind(id.0)
    .bind(workspace.0)
    .bind(team.0)
    .bind(number)
    .bind(&new.title)
    .bind(description.0)
    .bind(new.state.map(|state| state.0))
    .bind(priority(new.priority))
    .bind(new.estimate.map(i16::from))
    .bind(new.due_date)
    .bind(by.map(|member| member.0))
    .bind(new.assignee.map(|member| member.0))
    .bind(new.parent.map(|parent| parent.0))
    .bind(new.project.map(|project| project.0))
    .bind(new.milestone.map(|milestone| milestone.0))
    .bind(new.cycle.map(|cycle| cycle.0))
    .bind(new.recurring_task.map(|task| task.0))
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if added.rows_affected() == 0 {
        return Err(StoreError::Invalid("state".into()));
    }
    let person = by_person(tx, (by, new.by_hand), new.recurring_task).await?;
    if !new.labels.is_empty() {
        set_labels(tx, workspace, team, id, (&sorted(&new.labels), person)).await?;
    }
    let mut said = Map::new();
    if !new.criteria.is_empty() {
        let ids: Vec<Uuid> = new.criteria.iter().map(|_| CriterionId::new().0).collect();
        write_criteria(tx, workspace, (by, person), id, (&ids, &new.criteria)).await?;
        said.insert("criteria".into(), json!(new.criteria));
    }
    reckon_sla(tx, &[id.0]).await?;
    let issue = lock(tx, workspace, id).await?;
    said.extend(fields(&issue));
    log::event(tx, workspace, by, "issue.created", ("issue", id.0), &said.into()).await?;
    let followers: Vec<MemberId> = by.into_iter().chain(new.assignee).collect();
    inbox::subscribe(tx, workspace, id, &followers).await?;
    if let Some(assignee) = new.assignee {
        let what = NewNotification::about_issue(Kind::Assigned, id);
        inbox::notify(tx, workspace, by, &[assignee], &what).await?;
    }
    agent_sessions::assigned(tx, workspace, by, id, (None, new.assignee)).await?;
    if issue.triage {
        suggestions::arrived(tx, workspace, &issue).await?;
    }
    log_change(tx, workspace, &issue, None).await?;
    Ok(id)
}

/// Changes an issue, with its events, notifications and agent sessions, in the caller's transaction. Those who
/// follow it hear of it, but `quiet`, whom the caller tells otherwise. Returns the description before, if it changed:
/// telling those it newly mentions is up to the caller.
pub(crate) async fn change(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    (id, change): (IssueId, &IssueChange),
    quiet: &[MemberId],
) -> Result<Option<String>> {
    if let Some(team) = change.team {
        // Teams before issues, as everywhere else, and always in the same order: no deadlock.
        sqlx::query(
            "SELECT 1 FROM teams WHERE workspace_id = $1
             AND (id = $2 OR id = (SELECT team_id FROM issues WHERE id = $3)) ORDER BY id FOR UPDATE",
        )
        .bind(workspace.0)
        .bind(team.0)
        .bind(id.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    }
    if matches!(change.parent, Some(Some(_))) {
        parents_lock(tx, workspace).await?;
    }
    let old = lock(tx, workspace, id).await?;
    if old.trashed_at.is_some() {
        return Err(StoreError::NotFound);
    }
    let mut new = Issue {
        title: change.title.clone().unwrap_or_else(|| old.title.clone()),
        team: change.team.unwrap_or(old.team),
        state: change.state.unwrap_or(old.state),
        priority: change.priority.unwrap_or(old.priority),
        estimate: change.estimate.unwrap_or(old.estimate),
        due_date: change.due_date.unwrap_or(old.due_date),
        assignee: change.assignee.unwrap_or(old.assignee),
        labels: change.labels.as_deref().map_or_else(|| old.labels.clone(), sorted),
        parent: change.parent.unwrap_or(old.parent),
        project: change.project.unwrap_or(old.project),
        triage: change.triage.unwrap_or(old.triage),
        ..old.clone()
    };
    new.milestone = match change.milestone {
        Some(milestone) => milestone,
        None if new.project == old.project => old.milestone,
        None => None,
    };
    new.cycle = match change.cycle {
        Some(cycle) => cycle,
        None if new.team == old.team => old.cycle,
        None => None,
    };
    let rewritten = match &change.description {
        Some(description) => {
            let document = document(tx, workspace, id).await?;
            // The issue is held, and every writer holds it first: no one else changes the text meanwhile.
            let before = mentions::text(tx, id).await?;
            documents::rewrite(tx, workspace, document, description).await?.then_some(before)
        }
        None => None,
    };
    if new == old && rewritten.is_none() {
        return Ok(None);
    }
    if new.team != old.team {
        new.number = next_number(tx, workspace, new.team).await?;
        if change.state.is_none() {
            new.state = sqlx::query_scalar(
                "SELECT n.id FROM workflow_states n JOIN workflow_states o ON o.id = $2 WHERE n.team_id = $1
                 ORDER BY n.category = o.category DESC, n.name = o.name DESC, n.position, n.id LIMIT 1",
            )
            .bind(new.team.0)
            .bind(old.state.0)
            .fetch_one(&mut *tx)
            .await
            .map(WorkflowStateId)
            .map_err(error)?;
        }
        sqlx::query(
            "INSERT INTO issue_aliases (workspace_id, team_key, number, issue_id) VALUES ($1, $2, $3, $4)
             ON CONFLICT (workspace_id, team_key, number) DO UPDATE SET issue_id = excluded.issue_id",
        )
        .bind(workspace.0)
        .bind(old.key.as_str())
        .bind(old.number)
        .bind(id.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        sqlx::query(
            "DELETE FROM issue_labels x USING labels l WHERE x.issue_id = $1 AND l.id = x.label_id AND l.team_id = $2",
        )
        .bind(id.0)
        .bind(old.team.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    }
    if let Some(parent) = new.parent.filter(|_| new.parent != old.parent) {
        check_parent(tx, workspace, id, parent).await?;
    }
    if (new.team, new.cycle) != (old.team, old.cycle) {
        check_cycle(tx, new.team, new.cycle).await?;
    }
    if (new.team, new.assignee) != (old.team, old.assignee) {
        check_assignee(tx, new.team, new.assignee).await?;
    }
    if (new.team, new.project, new.milestone) != (old.team, old.project, old.milestone) {
        projects::take_in(tx, workspace, new.project, new.milestone, new.team).await?;
    }
    // Moved without new labels: those of the old team were taken off above.
    if change.labels.is_some() && (new.labels != old.labels || new.team != old.team) {
        let person = by_person(tx, (Some(by), change.by_hand), None).await?;
        set_labels(tx, workspace, new.team, id, (&new.labels, person)).await?;
    }
    // On the right, `i` is the issue as it was. Not now(), the start of the transaction: of two changes at
    // once, the last one must have the last date.
    let saved = sqlx::query(
        "UPDATE issues i SET team_id = $2, number = $3, title = $4, state_id = s.id, priority = $6, estimate = $7,
             due_date = $8, assignee_id = $9, parent_id = $10, project_id = $11, milestone_id = $12,
             updated_at = clock_timestamp(),
             cycle_id = $13, triage = $14,
             sla_started_at = CASE WHEN NOT $14 THEN coalesce(i.sla_started_at, now()) END,
             started_at = CASE WHEN s.category IN ('started', 'completed') THEN coalesce(i.started_at, now())
                               WHEN s.category = 'canceled' THEN i.started_at END,
             completed_at = CASE WHEN s.category = 'completed' THEN coalesce(i.completed_at, now()) END,
             canceled_at = CASE WHEN s.category = 'canceled' THEN coalesce(i.canceled_at, now()) END
         FROM workflow_states s WHERE i.id = $1 AND s.id = $5 AND s.team_id = $2",
    )
    .bind(id.0)
    .bind(new.team.0)
    .bind(new.number)
    .bind(&new.title)
    .bind(new.state.0)
    .bind(priority(new.priority))
    .bind(new.estimate.map(i16::from))
    .bind(new.due_date)
    .bind(new.assignee.map(|member| member.0))
    .bind(new.parent.map(|parent| parent.0))
    .bind(new.project.map(|project| project.0))
    .bind(new.milestone.map(|milestone| milestone.0))
    .bind(new.cycle.map(|cycle| cycle.0))
    .bind(new.triage)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if saved.rows_affected() == 0 {
        return Err(StoreError::Invalid("state".into()));
    }
    reckon_sla(tx, &[id.0]).await?;
    let new = lock(tx, workspace, id).await?;
    let (mut before, mut after) = (fields(&old), fields(&new));
    before.retain(|name, value| after.get(name) != Some(value));
    after.retain(|name, _| before.contains_key(name));
    for (old_parent, values) in [(old.parent, &mut before), (new.parent, &mut after)] {
        if let (Some(parent), Some(value)) = (old_parent, values.get_mut("parent")) {
            *value = json!(identifier(tx, parent).await?);
        }
    }
    if rewritten.is_some() {
        // The texts are too long to keep twice here.
        before.insert("description".into(), Value::Null);
        after.insert("description".into(), Value::Null);
    }
    let mut event = json!({ "before": before, "after": after });
    if let (Some(by), Some(event)) = (&change.moved_by, event.as_object_mut()) {
        let by = json!({ "url": by.url, "title": by.title, "state": by.state.as_str() });
        event.insert("pull_request".into(), by);
    }
    log::event(tx, workspace, by, "issue.updated", ("issue", id.0), &event).await?;
    tell(tx, workspace, by, (&old, &new), quiet).await?;
    agent_sessions::assigned(tx, workspace, by, id, (old.assignee, new.assignee)).await?;
    log_change(tx, workspace, &new, (new.team != old.team).then_some(old.team)).await?;
    Ok(rewritten)
}

#[async_trait]
impl IssueStore for Postgres {
    async fn create(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, new: &NewIssue) -> Result<IssueId> {
        let mut tx = self.tenant(workspace).await?;
        let id = insert(&mut tx, workspace, Some(by), team, new).await?;
        mentions::described(&mut tx, workspace, Some(by), id, "").await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn read(&self, workspace: WorkspaceId, issue: &IssueRef) -> Result<(Issue, Description)> {
        let mut tx = self.tenant(workspace).await?;
        let row = match issue {
            IssueRef::Id(id) => {
                sqlx::query_as::<_, Row>(select!("WHERE i.workspace_id = $1 AND i.id = $2"))
                    .bind(workspace.0)
                    .bind(id.0)
                    .fetch_one(&mut *tx)
                    .await
            }
            // An identifier in use wins over the same one, used before by another issue.
            IssueRef::Identifier(key, number) => {
                sqlx::query_as::<_, Row>(select!(
                    "WHERE i.workspace_id = $1 AND i.id = coalesce(
                        (SELECT x.id FROM issues x JOIN teams y ON y.id = x.team_id
                         WHERE y.workspace_id = $1 AND y.key = $2 AND x.number = $3),
                        (SELECT issue_id FROM issue_aliases WHERE workspace_id = $1 AND team_key = $2 AND number = $3))"
                ))
                .bind(workspace.0)
                .bind(key.as_str())
                .bind(number)
                .fetch_one(&mut *tx)
                .await
            }
        };
        let issue = Issue::try_from(row.map_err(error)?)?;
        let (text, version) = sqlx::query_as(
            "SELECT d.markdown, d.last_seq FROM documents d JOIN issues i ON i.description_id = d.id WHERE i.id = $1",
        )
        .bind(issue.id.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        Ok((issue, Description { text, version }))
    }

    async fn criteria(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<Criterion>> {
        criteria(&mut *self.tenant(workspace).await?, workspace, issue).await
    }

    async fn set_criteria(
        &self,
        workspace: WorkspaceId,
        (by, by_hand): (MemberId, bool),
        issue: IssueId,
        wanted: &[(Option<CriterionId>, String)],
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        lock_open(&mut tx, workspace, issue).await?;
        let agent: bool = sqlx::query_scalar("SELECT kind = 'agent' FROM workspace_members WHERE id = $1")
            .bind(by.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
        if agent {
            return Err(StoreError::Invalid("agent".into()));
        }
        let old = criteria(&mut tx, workspace, issue).await?;
        let mut left: Vec<CriterionId> = old.iter().map(|criterion| criterion.id).collect();
        let (mut ids, mut texts) = (Vec::new(), Vec::new());
        for (id, text) in wanted {
            let id = match id {
                Some(id) => {
                    let at = left.iter().position(|known| known == id);
                    left.remove(at.ok_or_else(|| StoreError::Invalid("criterion".into()))?)
                }
                None => CriterionId::new(),
            };
            ids.push(id.0);
            texts.push(text.clone());
        }
        if old.iter().map(|criterion| (criterion.id.0, &criterion.text)).eq(ids.iter().copied().zip(&texts)) {
            return Ok(());
        }
        write_criteria(&mut tx, workspace, (Some(by), by_hand), issue, (&ids, &texts)).await?;
        let before: Vec<&String> = old.iter().map(|criterion| &criterion.text).collect();
        let event = json!({ "before": { "criteria": before }, "after": { "criteria": texts } });
        log::event(&mut tx, workspace, by, "issue.updated", ("issue", issue.0), &event).await?;
        retold(&mut tx, workspace, issue).await?;
        tx.commit().await.map_err(error)
    }

    async fn list(
        &self,
        workspace: WorkspaceId,
        filter: &IssueFilter,
        before: Option<IssueId>,
        limit: u16,
    ) -> Result<Vec<Issue>> {
        let mut tx = self.tenant(workspace).await?;
        let mut query = sqlx::query(select!(
            "WHERE i.workspace_id = $1 AND i.team_id = ANY($2) AND (i.deleted_at IS NOT NULL) = $3
               AND ($4 IS NULL OR i.assignee_id = $4) AND ($5 IS NULL OR i.creator_id = $5)
               AND ($6 IS NULL OR i.id < $6)
               AND ($8 IS NULL OR EXISTS (SELECT 1 FROM issue_labels x WHERE x.issue_id = i.id AND x.label_id = $8))
               AND ($9 IS NULL OR i.parent_id = $9)
               AND ($10 IS NULL OR i.project_id = $10)
               AND ($11 IS NULL OR i.cycle_id = $11)
               AND ($13 IS NULL OR i.state_id = $13)
               AND ($14 IS NULL OR i.recurring_task_id = $14)
               AND (NOT $15 OR i.recurring_task_id IS NOT NULL)
               AND ($16::bool IS NULL OR i.triage = $16)
               AND ($17::uuid[] IS NULL OR i.id = ANY($17))
               AND ($12::text IS NULL OR i.title ILIKE $12 OR concat(t.key, '-', i.number) ILIKE $12
                    OR EXISTS (SELECT 1 FROM issue_aliases a
                               WHERE a.issue_id = i.id AND concat(a.team_key, '-', a.number) ILIKE $12)
                    OR EXISTS (SELECT 1 FROM documents d WHERE d.id = i.description_id AND d.markdown ILIKE $12)
                    OR EXISTS (SELECT 1 FROM comments c
                               WHERE c.issue_id = i.id AND c.deleted_at IS NULL AND c.body ILIKE $12))"
        ))
        .bind(workspace.0)
        .bind(filter.teams.iter().map(|team| team.0).collect::<Vec<_>>())
        .bind(filter.trashed)
        .bind(filter.assignee.map(|member| member.0))
        .bind(filter.creator.map(|member| member.0))
        .bind(before.map(|issue| issue.0))
        .bind(i64::from(limit))
        .bind(filter.label.map(|label| label.0))
        .bind(filter.parent.map(|parent| parent.0))
        .bind(filter.project.map(|project| project.0))
        .bind(filter.cycle.map(|cycle| cycle.0))
        // shortcut: reads every issue of the teams, with no index; a trigram index once a workspace is large.
        .bind(
            filter
                .text
                .as_deref()
                .map(|text| format!("%{}%", text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))),
        )
        .bind(filter.state.map(|state| state.0))
        .bind(filter.recurring_task.map(|task| task.0))
        .bind(filter.recurring)
        .bind(filter.triage)
        .bind(filter.among.as_ref().map(|ids| ids.iter().map(|issue| issue.0).collect::<Vec<_>>()));
        let bound = query.take_arguments().map_err(StoreError::backend)?.unwrap_or_default();
        let mut query = QueryBuilder::with_arguments(query.sql().as_str(), bound);
        conditions::push(&mut query, &filter.conditions, ci_status!());
        query.push(" ORDER BY i.id DESC LIMIT $7");
        let rows: Vec<Row> = query.build_query_as().fetch_all(&mut *tx).await.map_err(error)?;
        rows.into_iter().map(Issue::try_from).collect()
    }

    async fn change(&self, workspace: WorkspaceId, by: MemberId, id: IssueId, change: &IssueChange) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        if let Some(before) = self::change(&mut tx, workspace, by, (id, change), &[]).await? {
            mentions::described(&mut tx, workspace, Some(by), id, &before).await?;
        }
        tx.commit().await.map_err(error)
    }

    async fn document(&self, workspace: WorkspaceId, issue: IssueId) -> Result<DocumentId> {
        document(&mut *self.tenant(workspace).await?, workspace, issue).await
    }

    async fn edit(&self, workspace: WorkspaceId, by: MemberId, id: IssueId, update: &[u8]) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        if lock(&mut tx, workspace, id).await?.trashed_at.is_some() {
            return Err(StoreError::NotFound);
        }
        let document = document(&mut tx, workspace, id).await?;
        let before = mentions::text(&mut tx, id).await?;
        if !documents::edit(&mut tx, workspace, document, update).await? {
            return Ok(());
        }
        mentions::note(&mut tx, workspace, Some(by), id, &before).await?;
        let told: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM events WHERE workspace_id = $1 AND subject_id = $2 AND actor_id = $3
                            AND name = 'issue.updated' AND payload->'after' ? 'description'
                            AND occurred_at > now() - interval '10 minutes')",
        )
        .bind(workspace.0)
        .bind(id.0)
        .bind(by.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        if !told {
            let event = json!({ "before": { "description": null }, "after": { "description": null } });
            log::event(&mut tx, workspace, by, "issue.updated", ("issue", id.0), &event).await?;
        }
        touch(&mut tx, workspace, id, "i.updated_at < clock_timestamp() - interval '10 seconds'").await?;
        tx.commit().await.map_err(error)
    }

    async fn settle(&self, workspace: WorkspaceId, id: IssueId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        mentions::tell(&mut tx, workspace, id).await?;
        touch(&mut tx, workspace, id, "i.updated_at < d.updated_at").await?;
        tx.commit().await.map_err(error)
    }

    async fn trash(&self, workspace: WorkspaceId, by: MemberId, issue: IssueId) -> Result<()> {
        set_trashed(self, workspace, by, issue, true).await
    }

    async fn restore(&self, workspace: WorkspaceId, by: MemberId, issue: IssueId) -> Result<()> {
        set_trashed(self, workspace, by, issue, false).await
    }

    async fn purge_trash(&self, before: DateTime<Utc>) -> Result<PurgedIssues> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let gone: Vec<(Uuid, Uuid, Uuid, Uuid)> = sqlx::query_as(
            "SELECT id, workspace_id, team_id, description_id FROM issues WHERE deleted_at < $1
             ORDER BY deleted_at LIMIT $2 FOR UPDATE SKIP LOCKED",
        )
        .bind(before)
        .bind(PURGE_BATCH)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let ids: Vec<Uuid> = gone.iter().map(|issue| issue.0).collect();
        let documents: Vec<Uuid> = gone.iter().map(|issue| issue.3).collect();
        let files = sqlx::query_scalar(
            "SELECT format('workspaces/%s/attachments/%s', workspace_id, id) FROM attachments WHERE issue_id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        sqlx::query("DELETE FROM issues WHERE id = ANY($1)").bind(&ids).execute(&mut *tx).await.map_err(error)?;
        sqlx::query("DELETE FROM documents WHERE id = ANY($1)")
            .bind(&documents)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        for (id, workspace, team, _) in &gone {
            let (workspace, subject, payload) = (WorkspaceId(*workspace), ("issue", *id), json!({ "team": team }));
            log::event(&mut tx, workspace, None, "issue.deleted", subject, &payload).await?;
            log::change(&mut tx, workspace, subject, ChangeOp::Delete, &payload).await?;
        }
        tx.commit().await.map_err(error)?;
        Ok(PurgedIssues { issues: gone.len(), files })
    }

    async fn relations(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<Relation>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
            "SELECT issue_id, related_id, kind FROM issue_relations
             WHERE workspace_id = $1 AND (issue_id = $2 OR related_id = $2) ORDER BY created_at, kind",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter()
            .map(|(issue, related, kind)| {
                let kind = RelationKind::ALL
                    .into_iter()
                    .find(|known| known.name() == kind)
                    .ok_or_else(|| StoreError::backend(format!("unknown relation {kind}")))?;
                Ok(Relation { issue: IssueId(issue), related: IssueId(related), kind })
            })
            .collect()
    }

    async fn relate(&self, workspace: WorkspaceId, by: MemberId, relation: Relation) -> Result<()> {
        set_relation(self, workspace, by, relation, true).await
    }

    async fn unrelate(&self, workspace: WorkspaceId, by: MemberId, relation: Relation) -> Result<()> {
        set_relation(self, workspace, by, relation, false).await
    }

    async fn alert_slas(&self, now: DateTime<Utc>) -> Result<u64> {
        let mut told = 0;
        loop {
            let mut tx = self.everywhere().begin().await.map_err(error)?;
            // Near: a quarter of its time left. Another server skips those taken here.
            let due: Vec<(Uuid, Uuid, Uuid, Option<Uuid>, DateTime<Utc>, bool)> = sqlx::query_as(
                "SELECT id, workspace_id, team_id, assignee_id, sla_due_at, sla_due_at <= $1 FROM issues
                 WHERE sla_due_at IS NOT NULL AND sla_alerted < 2 AND completed_at IS NULL AND canceled_at IS NULL
                   AND deleted_at IS NULL
                   AND (sla_due_at <= $1 OR (sla_alerted = 0 AND $1 >= sla_due_at - (sla_due_at - sla_started_at) / 4))
                 ORDER BY sla_due_at LIMIT $2 FOR UPDATE SKIP LOCKED",
            )
            .bind(now)
            .bind(PURGE_BATCH)
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?;
            if due.is_empty() {
                return Ok(told);
            }
            for &(id, workspace, team, assignee, due_at, missed) in &due {
                let to: Vec<MemberId> = match assignee {
                    Some(assignee) => vec![MemberId(assignee)],
                    None => sqlx::query_scalar(
                        "SELECT x.member_id FROM team_members x JOIN workspace_members m ON m.id = x.member_id
                         WHERE x.team_id = $1 AND m.kind = 'user' AND m.deactivated_at IS NULL",
                    )
                    .bind(team)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(error)?
                    .into_iter()
                    .map(MemberId)
                    .collect(),
                };
                let kind = if missed { Kind::SlaMissed } else { Kind::SlaNear };
                let what = NewNotification::about_issue(kind, IssueId(id)).with(json!({ "due_at": due_at }));
                inbox::notify(&mut tx, WorkspaceId(workspace), None, &to, &what).await?;
                sqlx::query("UPDATE issues SET sla_alerted = $2 WHERE id = $1")
                    .bind(id)
                    .bind(if missed { 2i16 } else { 1 })
                    .execute(&mut *tx)
                    .await
                    .map_err(error)?;
            }
            tx.commit().await.map_err(error)?;
            told = told.saturating_add(u64::try_from(due.len()).unwrap_or(u64::MAX));
        }
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{ChangeLog, DocumentStore, EventStore, TeamStore};
    use bento_domain::{Changes, Event, TeamDetails, TeamFlow, WorkflowState};
    use chrono::TimeDelta;
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::{first_workspace, other_tenant};
    use crate::teams::tests::{admin, new_member};

    struct Fixture {
        pg: Postgres,
        ws: WorkspaceId,
        root: MemberId,
        /// `BEN`.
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

        async fn team(&self, key: &str, private: bool) -> TeamId {
            let key = TeamKey::try_from(key.to_string()).unwrap();
            let details = TeamDetails { key, name: "Team".into(), private };
            TeamStore::create(&self.pg, self.ws, self.root, &details).await.unwrap()
        }

        async fn states(&self, team: TeamId) -> Vec<WorkflowState> {
            self.pg.states(self.ws, team).await.unwrap()
        }

        async fn add(&self, title: &str) -> IssueId {
            let new = NewIssue { title: title.into(), description: format!("About {title}"), ..NewIssue::default() };
            IssueStore::create(&self.pg, self.ws, self.root, self.team, &new).await.unwrap()
        }

        async fn change(&self, id: IssueId, change: IssueChange) -> Result<Issue> {
            IssueStore::change(&self.pg, self.ws, self.root, id, &change).await?;
            self.get(&id.to_string()).await
        }

        async fn named(&self, id: IssueId) -> String {
            self.pg.read(self.ws, &IssueRef::Id(id)).await.unwrap().0.identifier()
        }

        async fn get(&self, name: &str) -> Result<Issue> {
            Ok(self.pg.read(self.ws, &IssueRef::parse(name).unwrap()).await?.0)
        }

        async fn events(&self, id: IssueId) -> Vec<Event> {
            self.pg.about(self.ws, id.0, None, 100).await.unwrap()
        }

        async fn last_change(&self) -> bento_domain::Change {
            match self.pg.since(self.ws, 0, 1000).await.unwrap() {
                Changes::Next(mut list) => list.pop().unwrap(),
                Changes::Expired => panic!("expired"),
            }
        }
    }

    #[sqlx::test]
    async fn writing_is_saved_at_once_and_told_now_and_then(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let bob = new_member(&f.pg, f.ws, "bob@b.c").await;
        let id = f.add("Plan").await;
        let document = f.pg.document(f.ws, id).await.unwrap();
        let (updates, _) = f.pg.updates(f.ws, document, -1).await.unwrap();
        let doc = bento_collab::Document::from_updates(updates.iter().map(Vec::as_slice)).unwrap();
        let write = async |by, text: &str| f.pg.edit(f.ws, by, id, &doc.set_markdown(text)).await;
        let told = async || (f.events(id).await.len(), f.last_change().await.seq);

        let (_, start) = told().await;
        let after = |n: i64| start.checked_add(n).unwrap();
        for text in ["a", "ab", "abc"] {
            write(f.root, text).await.unwrap();
        }
        assert_eq!(f.pg.read(f.ws, &IssueRef::Id(id)).await.unwrap().1, Description { text: "abc".into(), version: 3 });
        assert_eq!(told().await, (2, start), "one event, and the issue has just been told");
        f.pg.settle(f.ws, id).await.unwrap();
        f.pg.settle(f.ws, id).await.unwrap();
        assert_eq!(told().await, (2, after(1)), "once");

        sqlx::query("UPDATE issues SET updated_at = now() - interval '11 seconds'").execute(&f.pg.0).await.unwrap();
        write(bob, "abcd").await.unwrap();
        write(bob, "abcde").await.unwrap();
        assert_eq!(told().await, (3, after(2)));
        sqlx::query("UPDATE events SET occurred_at = now() - interval '11 minutes'").execute(&f.pg.0).await.unwrap();
        write(bob, "abcdef").await.unwrap();
        assert_eq!(told().await.0, 4);

        f.pg.edit(f.ws, bob, id, &doc.encode()).await.unwrap();
        assert!(matches!(f.pg.edit(f.ws, bob, id, b"garbage").await, Err(StoreError::Invalid(_))));
        assert!(matches!(write(bob, "a\0").await, Err(StoreError::Invalid(what)) if what == "text"));
        f.pg.trash(f.ws, f.root, id).await.unwrap();
        assert!(matches!(write(bob, "late").await, Err(StoreError::NotFound)));
        assert_eq!(f.pg.read(f.ws, &IssueRef::Id(id)).await.unwrap().1.text, "abcdef");
    }

    #[sqlx::test]
    async fn labels_fit_the_team_and_one_of_each_group(pool: PgPool) {
        use bento_domain::LabelDetails;
        use bento_domain::ports::LabelStore;
        let f = Fixture::new(pool).await;
        let other = f.team("OPS", false).await;
        let kind = f.pg.create_group(f.ws, f.root, None, "Kind").await.unwrap();
        let label = |name: &str, group| LabelDetails { name: name.into(), color: "#eb5757".into(), group };
        let [bug, feature] = [("Bug", Some(kind)), ("Feature", Some(kind))].map(|(name, group)| label(name, group));
        let bug = f.pg.create_label(f.ws, f.root, None, &bug).await.unwrap();
        let feature = f.pg.create_label(f.ws, f.root, None, &feature).await.unwrap();
        let ours = f.pg.create_label(f.ws, f.root, Some(f.team), &label("Backend", None)).await.unwrap();
        let theirs = f.pg.create_label(f.ws, f.root, Some(other), &label("Backend", None)).await.unwrap();
        let taken = f.pg.create_label(f.ws, f.root, Some(f.team), &label("Backend", None)).await;
        assert!(matches!(taken, Err(StoreError::Conflict(_))), "{taken:?}");
        let wrong = f.pg.create_label(f.ws, f.root, Some(f.team), &label("Chore", Some(kind))).await;
        assert!(matches!(&wrong, Err(StoreError::Invalid(w)) if w == "group"), "{wrong:?}");

        let new = NewIssue { title: "Ship".into(), labels: vec![ours, bug, ours], ..NewIssue::default() };
        let id = IssueStore::create(&f.pg, f.ws, f.root, f.team, &new).await.unwrap();
        let mut both = vec![ours, bug];
        both.sort_by_key(|label| label.0);
        assert_eq!(f.get(&id.to_string()).await.unwrap().labels, both);
        for labels in [vec![bug, feature], vec![theirs], vec![LabelId::new()]] {
            let refused = f.change(id, IssueChange { labels: Some(labels), ..IssueChange::default() }).await;
            assert!(matches!(&refused, Err(StoreError::Invalid(w)) if w == "labels"), "{refused:?}");
        }
        let issue = f.change(id, IssueChange { labels: Some(vec![feature, ours]), ..IssueChange::default() }).await;
        assert!(issue.unwrap().labels.contains(&feature));
        let filter = |label| IssueFilter { teams: vec![f.team], label: Some(label), ..IssueFilter::default() };
        assert_eq!(IssueStore::list(&f.pg, f.ws, &filter(feature), None, 10).await.unwrap().len(), 1);
        assert!(IssueStore::list(&f.pg, f.ws, &filter(bug), None, 10).await.unwrap().is_empty());
        let state = |state| IssueFilter { teams: vec![f.team], state: Some(state), ..IssueFilter::default() };
        let at = f.get(&id.to_string()).await.unwrap().state;
        assert_eq!(IssueStore::list(&f.pg, f.ws, &state(at), None, 10).await.unwrap().len(), 1);
        assert!(IssueStore::list(&f.pg, f.ws, &state(WorkflowStateId::new()), None, 10).await.unwrap().is_empty());

        // A group that would hold two of its labels on one issue is refused.
        let chore = f.pg.create_label(f.ws, f.root, None, &label("Chore", None)).await.unwrap();
        f.change(id, IssueChange { labels: Some(vec![feature, chore]), ..IssueChange::default() }).await.unwrap();
        let refused = f.pg.change_label(f.ws, f.root, chore, &label("Chore", Some(kind))).await;
        assert!(matches!(&refused, Err(StoreError::Invalid(w)) if w == "group_taken"), "{refused:?}");
        f.pg.change_label(f.ws, f.root, ours, &label("Server", None)).await.unwrap();

        // Moving keeps the shared labels only; deleting one takes it off and tells the clients.
        let moved = f.change(id, IssueChange { team: Some(other), ..IssueChange::default() }).await.unwrap();
        let mut shared = vec![feature, chore];
        shared.sort_by_key(|label| label.0);
        assert_eq!(moved.labels, shared);
        let before: i64 = sqlx::query_scalar("SELECT count(*) FROM change_log WHERE entity = 'issue'")
            .fetch_one(&f.pg.0)
            .await
            .unwrap();
        f.pg.delete_label(f.ws, f.root, feature).await.unwrap();
        assert_eq!(f.get(&id.to_string()).await.unwrap().labels, [chore]);
        let after: i64 = sqlx::query_scalar("SELECT count(*) FROM change_log WHERE entity = 'issue'")
            .fetch_one(&f.pg.0)
            .await
            .unwrap();
        assert_eq!(after.checked_sub(before), Some(1));
        f.pg.delete_group(f.ws, f.root, kind).await.unwrap();
        let (groups, labels) = f.pg.labels(f.ws, &[f.team]).await.unwrap();
        let names: Vec<_> = labels.iter().map(|label| label.details.name.as_str()).collect();
        assert_eq!((groups.len(), names), (0, vec!["Bug", "Chore", "Server"]), "not those of a team unseen");
        assert!(labels.iter().all(|label| label.details.group.is_none()));
    }

    #[sqlx::test]
    async fn a_parent_is_never_one_of_its_own_sub_issues(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let (top, middle, low) = (f.add("Top").await, f.add("Middle").await, f.add("Low").await);
        let under = |parent: IssueId| IssueChange { parent: Some(Some(parent)), ..IssueChange::default() };
        f.change(middle, under(top)).await.unwrap();
        let low_issue = f.change(low, under(middle)).await.unwrap();
        assert_eq!(low_issue.parent, Some(middle));
        for (issue, parent) in [(top, low), (top, middle), (middle, middle)] {
            let refused = f.change(issue, under(parent)).await;
            assert!(matches!(&refused, Err(StoreError::Invalid(w)) if w == "parent"), "{refused:?}");
        }
        let filter = IssueFilter { teams: vec![f.team], parent: Some(middle), ..IssueFilter::default() };
        let children = IssueStore::list(&f.pg, f.ws, &filter, None, 10).await.unwrap();
        assert_eq!(children.iter().map(|issue| issue.id).collect::<Vec<_>>(), [low]);
        // The activity names the parent; the trash takes none.
        let said = f.events(low).await.pop().unwrap().payload;
        assert_eq!(said["after"]["parent"], json!(f.named(middle).await));
        f.pg.trash(f.ws, f.root, top).await.unwrap();
        let refused = f.change(low, under(top)).await;
        assert!(matches!(&refused, Err(StoreError::Invalid(w)) if w == "parent"), "{refused:?}");
        f.change(low, IssueChange { parent: Some(None), ..IssueChange::default() }).await.unwrap();
    }

    #[sqlx::test]
    async fn a_relation_is_kept_once_and_told_to_both_issues(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let (a, b) = (f.add("A").await, f.add("B").await);
        let blocks = Relation { issue: a, related: b, kind: RelationKind::Blocks };
        f.pg.relate(f.ws, f.root, blocks).await.unwrap();
        f.pg.relate(f.ws, f.root, blocks).await.unwrap();
        let relates = Relation { issue: b, related: a, kind: RelationKind::Relates };
        f.pg.relate(f.ws, f.root, relates).await.unwrap();
        let held = f.pg.relations(f.ws, b).await.unwrap();
        assert_eq!(held.len(), 2, "{held:?}");
        assert!(held.contains(&blocks));
        let said = f.events(b).await;
        assert_eq!(said.len(), 3, "created, blocked by, relates");
        assert_eq!(said[1].payload["after"]["blocked_by"], json!(f.named(a).await));
        // Taken off from the other side, as it was put.
        f.pg.unrelate(f.ws, f.root, Relation { issue: a, related: b, kind: RelationKind::Relates }).await.unwrap();
        assert_eq!(f.pg.relations(f.ws, a).await.unwrap(), [blocks]);
        f.pg.trash(f.ws, f.root, b).await.unwrap();
        let refused = f.pg.relate(f.ws, f.root, Relation { kind: RelationKind::Duplicates, ..blocks }).await;
        assert!(matches!(refused, Err(StoreError::NotFound)), "{refused:?}");
    }

    #[sqlx::test]
    async fn an_issue_is_created_and_read_by_its_identifier(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let states = f.states(f.team).await;
        let new = NewIssue {
            title: "Ship".into(),
            description: "# Plan".into(),
            state: Some(states[2].id),
            priority: Priority::High,
            estimate: Some(3),
            due_date: NaiveDate::from_ymd_opt(2027, 1, 31),
            assignee: Some(f.root),
            labels: Vec::new(),
            parent: None,
            project: None,
            milestone: None,
            cycle: None,
            recurring_task: None,
            criteria: Vec::new(),
            by_hand: true,
        };
        let id = IssueStore::create(&f.pg, f.ws, f.root, f.team, &new).await.unwrap();
        let (issue, description) = f.pg.read(f.ws, &IssueRef::parse("BEN-1").unwrap()).await.unwrap();
        assert_eq!((issue.id, issue.identifier().as_str(), description.text.as_str()), (id, "BEN-1", "# Plan"));
        assert_eq!((issue.state, issue.priority, issue.estimate), (states[2].id, Priority::High, Some(3)));
        assert_eq!((issue.due_date, issue.assignee, issue.creator), (new.due_date, Some(f.root), Some(f.root)));
        assert!(issue.started_at.is_some() && issue.completed_at.is_none());

        let two = f.add("Two").await;
        assert_eq!(f.get("BEN-2").await.unwrap().state, states[0].id, "the first state");
        let events = f.events(two).await;
        assert_eq!((events.len(), events[0].name.as_str(), events[0].actor), (1, "issue.created", Some(f.root)));
        let change = f.last_change().await;
        assert_eq!((change.entity_id, &change.payload["identifier"]), (two.0, &json!("BEN-2")));
        assert!(matches!(f.get("BEN-3").await, Err(StoreError::NotFound)));
    }

    #[sqlx::test]
    async fn numbers_are_given_once_and_a_failure_takes_none(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let ten = async || {
            for _ in 0..10 {
                f.add("T").await;
            }
        };
        tokio::join!(ten(), ten(), ten());
        let bad = NewIssue { title: "T".into(), state: Some(WorkflowStateId::new()), ..NewIssue::default() };
        let refused = IssueStore::create(&f.pg, f.ws, f.root, f.team, &bad).await;
        assert!(matches!(refused, Err(StoreError::Invalid(what)) if what == "state"));
        f.add("T").await;
        let list = async |before, limit| -> Vec<i64> {
            let filter = IssueFilter { teams: vec![f.team], ..IssueFilter::default() };
            let list = IssueStore::list(&f.pg, f.ws, &filter, before, limit).await.unwrap();
            list.iter().map(|i| i.number).collect()
        };
        assert_eq!(list(None, 100).await, (1..=31).rev().collect::<Vec<_>>());
        assert_eq!(list(Some(f.get("BEN-30").await.unwrap().id), 2).await, [29, 28]);
    }

    #[sqlx::test]
    async fn issues_are_listed_by_team_and_by_person(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let ops = f.team("OPS", false).await;
        let bob = new_member(&f.pg, f.ws, "bob@b.c").await;
        f.pg.join(f.ws, f.root, ops, bob).await.unwrap();
        f.add("Mine").await;
        let new = NewIssue { title: "Bob's".into(), assignee: Some(bob), ..NewIssue::default() };
        IssueStore::create(&f.pg, f.ws, f.root, ops, &new).await.unwrap();
        let new = NewIssue { title: "By Bob".into(), assignee: Some(f.root), ..NewIssue::default() };
        IssueStore::create(&f.pg, f.ws, bob, ops, &new).await.unwrap();

        let titles = async |teams: &[TeamId], assignee, creator| -> Vec<String> {
            let filter = IssueFilter { teams: teams.to_vec(), assignee, creator, ..IssueFilter::default() };
            let list = IssueStore::list(&f.pg, f.ws, &filter, None, 10).await.unwrap();
            list.into_iter().map(|i| i.title).collect()
        };
        let both = [f.team, ops];
        assert_eq!(titles(&both, None, None).await, ["By Bob", "Bob's", "Mine"]);
        assert_eq!(titles(&both, Some(bob), None).await, ["Bob's"]);
        assert_eq!(titles(&both, None, Some(f.root)).await, ["Bob's", "Mine"]);
        assert_eq!(titles(&[f.team], Some(f.root), None).await, [""; 0], "of a team left out");
        assert_eq!(titles(&[], None, None).await, [""; 0]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn attachments_are_told_in_the_activity_and_go_with_the_workspace(pool: PgPool) {
        use bento_domain::ports::{AttachmentStore, InstanceStore, WorkspaceStore};
        use bento_domain::{Attachment, AttachmentId, attachment_key};
        let f = Fixture::new(pool).await;
        let issue = f.add("Export").await;
        let file = |name: &str| Attachment {
            id: AttachmentId::new(),
            issue,
            comment: None,
            file_name: name.into(),
            content_type: "text/csv".into(),
            size: 12,
            uploaded_by: f.root,
            created_at: Utc::now(),
        };
        let (one, two) = (file("one.csv"), file("two.csv"));
        AttachmentStore::create(&f.pg, f.ws, f.root, &one).await.unwrap();
        AttachmentStore::create(&f.pg, f.ws, f.root, &two).await.unwrap();
        let names = async || -> Vec<String> {
            AttachmentStore::list(&f.pg, f.ws, issue).await.unwrap().into_iter().map(|a| a.file_name).collect()
        };
        assert_eq!(names().await, ["one.csv", "two.csv"]);
        assert_eq!(AttachmentStore::read(&f.pg, f.ws, one.id).await.unwrap().size, 12);
        let last = f.events(issue).await.last().cloned().unwrap();
        assert_eq!(last.payload["after"]["attachments"], "two.csv");
        let change = f.last_change().await;
        assert_eq!((change.entity.as_str(), change.entity_id), ("issue", issue.0), "the clients read it again");

        let gone = AttachmentStore::delete(&f.pg, f.ws, f.root, one.id).await.unwrap();
        assert_eq!((gone.file_name.as_str(), names().await), ("one.csv", vec!["two.csv".to_owned()]));
        assert_eq!(f.events(issue).await.last().unwrap().payload["before"]["attachments"], "one.csv");
        assert!(matches!(AttachmentStore::delete(&f.pg, f.ws, f.root, one.id).await, Err(StoreError::NotFound)));

        let said = bento_domain::ports::CommentStore::create(&f.pg, f.ws, f.root, issue, None, "See").await.unwrap();
        let shot = Attachment { comment: Some(said), ..file("shot.png") };
        AttachmentStore::create(&f.pg, f.ws, f.root, &shot).await.unwrap();
        assert_eq!(AttachmentStore::read(&f.pg, f.ws, shot.id).await.unwrap().comment, Some(said));
        let freed = bento_domain::ports::CommentStore::delete(&f.pg, f.ws, f.root, said).await.unwrap();
        assert_eq!((freed, names().await), (vec![shot.id], vec!["two.csv".to_owned()]), "they go with their comment");

        f.pg.trash(f.ws, f.root, issue).await.unwrap();
        let three = file("three.csv");
        assert!(matches!(AttachmentStore::create(&f.pg, f.ws, f.root, &three).await, Err(StoreError::NotFound)));
        assert!(matches!(AttachmentStore::delete(&f.pg, f.ws, f.root, two.id).await, Err(StoreError::NotFound)));

        let key = attachment_key(f.ws, two.id);
        assert!(f.pg.files().await.unwrap().contains(&key), "copied when the storage changes");
        assert_eq!(WorkspaceStore::delete(&f.pg, f.ws).await.unwrap(), [key]);
    }

    #[sqlx::test]
    async fn criteria_keep_their_id_and_only_people_change_them(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let new = NewIssue {
            title: "Save".into(),
            criteria: vec!["It saves".into(), "It says so".into()],
            ..NewIssue::default()
        };
        let issue = IssueStore::create(&f.pg, f.ws, f.root, f.team, &new).await.unwrap();
        assert_eq!(f.events(issue).await[0].payload["criteria"], json!(["It saves", "It says so"]));
        let bob = new_member(&f.pg, f.ws, "bob@b.c").await;
        let set = async |by, wanted: &[(Option<CriterionId>, &str)]| {
            let wanted: Vec<_> = wanted.iter().map(|(id, text)| (*id, (*text).to_owned())).collect();
            f.pg.set_criteria(f.ws, (by, true), issue, &wanted).await
        };
        let list = async || f.pg.criteria(f.ws, issue).await.unwrap();
        let first = list().await;
        let (saves, says) = (first[0].id, first[1].id);

        // Reordered, one reworded, one new.
        set(bob, &[(Some(says), "It says so"), (None, "It is quick"), (Some(saves), "It saves twice")]).await.unwrap();
        let now = list().await;
        let shown: Vec<_> = now.iter().map(|c| (c.text.as_str(), c.author)).collect();
        assert_eq!(shown, [("It says so", Some(f.root)), ("It is quick", Some(bob)), ("It saves twice", Some(bob))]);
        assert_eq!((now[0].id, now[2].id), (says, saves), "reworded, it is the same one");
        let told = f.events(issue).await.last().cloned().unwrap();
        assert_eq!(told.payload["before"]["criteria"], json!(["It saves", "It says so"]));
        assert_eq!(told.payload["after"]["criteria"], json!(["It says so", "It is quick", "It saves twice"]));
        let change = f.last_change().await;
        assert_eq!((change.entity.as_str(), change.entity_id), ("issue", issue.0), "the clients read it again");

        let same: Vec<_> = now.iter().map(|c| (Some(c.id), c.text.as_str())).collect();
        set(f.root, &same).await.unwrap();
        assert_eq!(f.events(issue).await.last().unwrap().id, told.id, "nothing changed, nothing told");
        for bad in [vec![(Some(says), "A"), (Some(says), "B")], vec![(Some(CriterionId::new()), "A")]] {
            assert!(matches!(set(f.root, &bad).await, Err(StoreError::Invalid(what)) if what == "criterion"));
        }
        let agent = MemberId::new();
        sqlx::query("INSERT INTO workspace_members (id, workspace_id, kind, name, role) VALUES ($1, $2, 'agent', 'R', 'member')")
            .bind(agent.0)
            .bind(f.ws.0)
            .execute(&f.pg.0)
            .await
            .unwrap();
        assert!(matches!(set(agent, &[]).await, Err(StoreError::Invalid(what)) if what == "agent"));
        assert_eq!(list().await, now);
        let dumped = bento_domain::ports::ExportStore::dump(&f.pg, f.ws, "issues").await.unwrap();
        assert_eq!(dumped[0]["criteria"][1]["text"], "It is quick");

        set(f.root, &[]).await.unwrap();
        assert!(list().await.is_empty());
        f.pg.trash(f.ws, f.root, issue).await.unwrap();
        assert!(matches!(set(f.root, &[(None, "A")]).await, Err(StoreError::NotFound)));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_link_is_kept_once_per_url_with_its_attachment(pool: PgPool) {
        use bento_domain::ports::{AttachmentStore, LinkStore};
        use bento_domain::{
            Attachment, AttachmentId, CiStatus, ExternalLink, LinkCommits, LinkKind, LinkProvider, LinkState,
        };
        let f = Fixture::new(pool).await;
        let (issue, other) = (f.add("Ship").await, f.add("Other").await);
        let file = |issue| Attachment {
            id: AttachmentId::new(),
            issue,
            comment: None,
            file_name: "page.png".into(),
            content_type: "image/png".into(),
            size: 3,
            uploaded_by: f.root,
            created_at: Utc::now(),
        };
        let (shot, newer, elsewhere) = (file(issue), file(issue), file(other));
        for a in [&shot, &newer, &elsewhere] {
            AttachmentStore::create(&f.pg, f.ws, f.root, a).await.unwrap();
        }
        let page = ExternalLink {
            issue,
            session: None,
            kind: LinkKind::Page,
            provider: LinkProvider::Vitrine,
            url: "https://pages.example/p/1".into(),
            title: Some("Dashboard".into()),
            state: None,
            head: None,
            ci_status: CiStatus::None,
            ci_url: None,
            attachment: Some(shot.id),
            attachment_at: None,
            mergeable: None,
            undone: None,
            merge: None,
            updated_at: Utc::now(),
        };
        let (written, replaced) = LinkStore::upsert(&f.pg, f.ws, f.root, &page, (None, None)).await.unwrap();
        assert_eq!((written.attachment, replaced), (Some(shot.id), vec![]));
        assert!(written.attachment_at.is_some(), "with its date");
        let said = f.events(issue).await.pop().unwrap();
        assert_eq!((said.name.as_str(), &said.payload["after"]["title"]), ("issue.link_changed", &json!("Dashboard")));
        let change = f.last_change().await;
        assert_eq!((change.entity.as_str(), &change.payload["team"]), ("links", &json!(f.team)));

        // Same URL: changed, not added; without an attachment it keeps it.
        let renamed = ExternalLink { title: Some("Board".into()), attachment: None, ..page.clone() };
        LinkStore::upsert(&f.pg, f.ws, f.root, &renamed, (None, None)).await.unwrap();
        let list = LinkStore::list(&f.pg, f.ws, issue).await.unwrap();
        assert_eq!((list.len(), list[0].title.as_deref(), list[0].attachment), (1, Some("Board"), Some(shot.id)));
        // A new one replaces it, and the old is deleted.
        let (_, replaced) = LinkStore::upsert(
            &f.pg,
            f.ws,
            f.root,
            &ExternalLink { attachment: Some(newer.id), ..page.clone() },
            (None, None),
        )
        .await
        .unwrap();
        assert_eq!(replaced, [shot.id]);
        assert!(matches!(AttachmentStore::read(&f.pg, f.ws, shot.id).await, Err(StoreError::NotFound)));
        // Another issue's is refused, and a page has no state.
        let foreign = ExternalLink { attachment: Some(elsewhere.id), ..page.clone() };
        let refused = LinkStore::upsert(&f.pg, f.ws, f.root, &foreign, (None, None)).await;
        assert!(matches!(&refused, Err(StoreError::Invalid(w)) if w == "attachment"), "{refused:?}");
        let stated = ExternalLink { state: Some(LinkState::Open), ..page.clone() };
        assert!(matches!(
            LinkStore::upsert(&f.pg, f.ws, f.root, &stated, (None, None)).await,
            Err(StoreError::Invalid(_))
        ));

        // Deleting the attachment leaves the link; deleting the link deletes its attachment.
        let mr = ExternalLink {
            kind: LinkKind::MergeRequest,
            provider: LinkProvider::Github,
            url: "https://github.com/o/r/pull/9".into(),
            state: Some(LinkState::Merged),
            head: Some("abc".into()),
            ci_status: CiStatus::Success,
            attachment: None,
            ..page.clone()
        };
        let brought = LinkCommits { shas: vec!["abc".into(), "def".into()], partial: false };
        LinkStore::upsert(&f.pg, f.ws, f.root, &mr, (Some(&brought), None)).await.unwrap();
        let found = async |sha| f.pg.links_of_commit(f.ws, sha).await.unwrap();
        assert_eq!(
            found("def").await.iter().map(|(l, p)| (l.url.as_str(), *p)).collect::<Vec<_>>(),
            [(mr.url.as_str(), false)]
        );
        // Written again without its commits, it keeps them; with others, those replace them.
        LinkStore::upsert(&f.pg, f.ws, f.root, &mr, (None, None)).await.unwrap();
        assert_eq!((found("abc").await.len(), found("de").await.len()), (1, 0));
        let squashed = LinkCommits { shas: vec!["abc".into(), "fed".into()], partial: true };
        LinkStore::upsert(&f.pg, f.ws, f.root, &mr, (Some(&squashed), None)).await.unwrap();
        assert_eq!((found("def").await.len(), found("fed").await[0].1), (0, true));
        AttachmentStore::delete(&f.pg, f.ws, f.root, newer.id).await.unwrap();
        let said = f.events(issue).await.pop().unwrap();
        assert_eq!(said.name, "issue.link_changed", "its link is told it lost it");
        assert_eq!(
            (&said.payload["before"]["attachment"], &said.payload["after"]["attachment"]),
            (&json!(newer.id), &Value::Null)
        );
        let list = LinkStore::list(&f.pg, f.ws, issue).await.unwrap();
        assert_eq!(
            list.iter().map(|l| (l.url.as_str(), l.attachment)).collect::<Vec<_>>(),
            [(page.url.as_str(), None), (mr.url.as_str(), None)]
        );
        let with = ExternalLink { attachment: Some(elsewhere.id), issue: other, ..mr.clone() };
        LinkStore::upsert(&f.pg, f.ws, f.root, &with, (None, None)).await.unwrap();
        assert_eq!(LinkStore::delete(&f.pg, f.ws, f.root, other, &mr.url).await.unwrap(), [elsewhere.id]);
        assert!(matches!(AttachmentStore::read(&f.pg, f.ws, elsewhere.id).await, Err(StoreError::NotFound)));

        // An issue's CI is the worst of its open merge requests: a merged one says nothing.
        let ci = async || IssueStore::read(&f.pg, f.ws, &IssueRef::Id(issue)).await.unwrap().0.ci_status;
        assert_eq!(ci().await, CiStatus::None);
        for (n, status) in [CiStatus::Success, CiStatus::Failure, CiStatus::None].into_iter().enumerate() {
            let url = format!("https://github.com/o/r/pull/{}", n.saturating_add(10));
            let open = ExternalLink { url, state: Some(LinkState::Open), ci_status: status, ..mr.clone() };
            LinkStore::upsert(&f.pg, f.ws, f.root, &open, (None, None)).await.unwrap();
        }
        assert_eq!(ci().await, CiStatus::Failure);
        assert!(matches!(LinkStore::delete(&f.pg, f.ws, f.root, other, &mr.url).await, Err(StoreError::NotFound)));
        let gone = f.events(other).await.pop().unwrap().payload;
        assert_eq!((gone["before"]["url"].as_str(), &gone["after"]), (Some(mr.url.as_str()), &Value::Null));

        f.pg.trash(f.ws, f.root, issue).await.unwrap();
        assert!(matches!(LinkStore::upsert(&f.pg, f.ws, f.root, &mr, (None, None)).await, Err(StoreError::NotFound)));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_external_ref_is_unique_in_the_workspace_and_finds_its_issue(pool: PgPool) {
        use bento_domain::ports::LinkStore;
        use bento_domain::{ExternalRef, Forge, LinkProvider};
        let f = Fixture::new(pool).await;
        let (one, two) = (f.add("One").await, f.add("Two").await);
        let at = ExternalRef { provider: LinkProvider::Forgejo, repository: "o/r".into(), number: 12 };
        assert_eq!(f.pg.external_ref(f.ws, one).await.unwrap(), None);
        f.pg.set_external_ref(f.ws, f.root, one, Some(&at)).await.unwrap();
        assert_eq!(f.pg.external_ref(f.ws, one).await.unwrap(), Some(at.clone()));
        assert_eq!(f.pg.find_external_ref(f.ws, &at).await.unwrap(), one);
        let said = f.events(one).await.pop().unwrap().payload;
        assert_eq!(said["after"]["external_ref"]["repository"], "o/r");
        let taken = f.pg.set_external_ref(f.ws, f.root, two, Some(&at)).await;
        assert!(matches!(taken, Err(StoreError::Conflict(_))), "{taken:?}");
        f.pg.set_external_ref(f.ws, f.root, one, None).await.unwrap();
        assert!(matches!(f.pg.find_external_ref(f.ws, &at).await, Err(StoreError::NotFound)));
        f.pg.set_external_ref(f.ws, f.root, two, Some(&at)).await.unwrap();
        assert_eq!(f.pg.find_external_ref(f.ws, &at).await.unwrap(), two, "free again");

        let forges = [Forge { host: "git.example".into(), provider: LinkProvider::Forgejo }];
        f.pg.set_forges(f.ws, f.root, &forges).await.unwrap();
        assert_eq!(f.pg.forges(f.ws).await.unwrap(), forges);
        f.pg.set_forges(f.ws, f.root, &[]).await.unwrap();
        assert_eq!(f.pg.forges(f.ws).await.unwrap(), []);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn issues_are_found_by_identifier_title_description_and_comment(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let ops = f.team("OPS", false).await;
        f.add("Export as CSV").await;
        let new = NewIssue {
            title: "Encoder".into(),
            description: "Quote cells with 100% commas".into(),
            ..NewIssue::default()
        };
        IssueStore::create(&f.pg, f.ws, f.root, f.team, &new).await.unwrap();
        let talked = f.add("Importer").await;
        bento_domain::ports::CommentStore::create(&f.pg, f.ws, f.root, talked, None, "Ask about the SEMICOLON first")
            .await
            .unwrap();
        let new = NewIssue { title: "Ops' CSV".into(), ..NewIssue::default() };
        IssueStore::create(&f.pg, f.ws, f.root, ops, &new).await.unwrap();
        f.add("snake_case").await;

        let found = async |teams: &[TeamId], text: &str| -> Vec<String> {
            let filter = IssueFilter { teams: teams.to_vec(), text: Some(text.into()), ..IssueFilter::default() };
            let list = IssueStore::list(&f.pg, f.ws, &filter, None, 10).await.unwrap();
            list.into_iter().map(|i| i.title).collect()
        };
        assert_eq!(found(&[f.team], "csv").await, ["Export as CSV"], "not in a team left out");
        assert_eq!(found(&[f.team, ops], "csv").await, ["Ops' CSV", "Export as CSV"]);
        assert_eq!(found(&[f.team], "100% COMMAS").await, ["Encoder"], "in the description");
        assert_eq!(found(&[f.team], "semicolon").await, ["Importer"], "in a comment");
        let identifier = IssueStore::read(&f.pg, f.ws, &IssueRef::Id(talked)).await.unwrap().0.identifier();
        assert_eq!(found(&[f.team], &identifier.to_lowercase()).await, ["Importer"]);
        assert_eq!(found(&[f.team], "%").await, ["Encoder"], "% is a letter like the others");
        assert_eq!(found(&[f.team], "e_c").await, ["snake_case"], "and _ too");
    }

    #[sqlx::test]
    async fn only_the_fields_given_change(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let states = f.states(f.team).await;
        let id = f.add("One").await;
        let change = IssueChange {
            estimate: Some(Some(5)),
            assignee: Some(Some(f.root)),
            state: Some(states[4].id),
            ..IssueChange::default()
        };
        let done = f.change(id, change).await.unwrap();
        assert_eq!((done.title.as_str(), done.estimate, done.assignee), ("One", Some(5), Some(f.root)));
        assert!(done.started_at.is_some() && done.completed_at.is_some());

        let change = IssueChange { estimate: Some(None), state: Some(states[3].id), ..IssueChange::default() };
        let again = f.change(id, change.clone()).await.unwrap();
        assert_eq!((again.estimate, again.assignee, again.completed_at), (None, Some(f.root), None));
        assert_eq!(again.started_at, done.started_at);

        let last = f.events(id).await.pop().unwrap();
        let state = |id: WorkflowStateId, estimate: Value| json!({ "state": id, "estimate": estimate });
        let expected = json!({ "before": state(states[4].id, json!(5)), "after": state(states[3].id, Value::Null) });
        assert_eq!((last.name.as_str(), last.payload), ("issue.updated", expected));

        let read = async || f.pg.read(f.ws, &IssueRef::Id(id)).await.unwrap().1;
        let description = Some(Description { text: "About two".into(), version: read().await.version });
        let change = IssueChange { description, ..change };
        f.change(id, change.clone()).await.unwrap();
        assert_eq!(read().await, Description { text: "About two".into(), version: 1 });
        let nothing = json!({ "description": null });
        assert_eq!(f.events(id).await.pop().unwrap().payload, json!({ "before": nothing, "after": nothing }));

        let count = f.events(id).await.len();
        f.change(id, change).await.unwrap();
        assert_eq!(f.events(id).await.len(), count, "nothing changed, nothing to tell");
    }

    #[sqlx::test]
    async fn moving_to_another_team_keeps_the_old_identifier(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let ops = f.team("OPS", false).await;
        let id = f.add("One").await;
        let started = f.states(f.team).await[3].id;
        f.change(id, IssueChange { state: Some(started), ..IssueChange::default() }).await.unwrap();
        for (team, name) in [(Some(f.team), "Own"), (None, "Shared")] {
            sqlx::query(
                "WITH l AS (INSERT INTO labels (id, workspace_id, team_id, name, color)
                            VALUES (gen_random_uuid(), $1, $2, $3, '#000000') RETURNING id)
                 INSERT INTO issue_labels (workspace_id, issue_id, label_id) SELECT $1, $4, id FROM l",
            )
            .bind(f.ws.0)
            .bind(team.map(|team| team.0))
            .bind(name)
            .bind(id.0)
            .execute(&f.pg.0)
            .await
            .unwrap();
        }

        let to = |team| IssueChange { team: Some(team), ..IssueChange::default() };
        let moved = f.change(id, to(ops)).await.unwrap();
        assert_eq!((moved.identifier().as_str(), moved.state), ("OPS-1", f.states(ops).await[3].id));
        let told = f.last_change().await.payload;
        assert_eq!((&told["team"], &told["from"]), (&json!(ops), &json!(f.team)));
        assert_eq!(f.get("ben-1").await.unwrap().id, id);
        let labels: Vec<String> =
            sqlx::query_scalar("SELECT l.name FROM issue_labels x JOIN labels l ON l.id = x.label_id")
                .fetch_all(&f.pg.0)
                .await
                .unwrap();
        assert_eq!(labels, ["Shared"]);

        // Back home it gets a new number, and every name it had still works.
        assert_eq!(f.change(id, to(f.team)).await.unwrap().identifier(), "BEN-2");
        for name in ["BEN-1", "OPS-1", "BEN-2"] {
            assert_eq!(f.get(name).await.unwrap().id, id, "{name}");
        }

        // The state of another team is refused, and nothing of the move stays.
        let bad = IssueChange { state: Some(started), ..to(ops) };
        assert!(matches!(f.change(id, bad).await, Err(StoreError::Invalid(what)) if what == "state"));
        assert_eq!(f.get("BEN-2").await.unwrap().team, f.team);
    }

    #[sqlx::test]
    async fn what_outsiders_create_waits_in_triage_and_deadlines_follow_the_priority(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let ann = new_member(&f.pg, f.ws, "ann@b.c").await;
        let new = |title: &str, priority| NewIssue { title: title.into(), priority, ..NewIssue::default() };
        // Off: an outsider's issue is like any other.
        let before = IssueStore::create(&f.pg, f.ws, ann, f.team, &new("Before", Priority::None)).await.unwrap();
        assert!(!f.get(&before.to_string()).await.unwrap().triage);

        let flow = TeamFlow { triage: true, slas: vec![(Priority::Urgent, 60)], ..TeamFlow::default() };
        f.pg.set_flow(f.ws, f.root, f.team, &flow).await.unwrap();
        assert_eq!(f.pg.flow(f.ws, f.team).await.unwrap(), flow);
        assert!(TeamStore::list(&f.pg, f.ws, f.root).await.unwrap()[0].triage);
        let asked = IssueStore::create(&f.pg, f.ws, ann, f.team, &new("Help", Priority::Urgent)).await.unwrap();
        let own = IssueStore::create(&f.pg, f.ws, f.root, f.team, &new("Own", Priority::Urgent)).await.unwrap();
        let asked_issue = f.get(&asked.to_string()).await.unwrap();
        assert!(asked_issue.triage && asked_issue.sla_due_at.is_none(), "no clock in triage");
        let own_issue = f.get(&own.to_string()).await.unwrap();
        let due = own_issue.sla_due_at.unwrap();
        assert!(!own_issue.triage);
        assert_eq!(due.signed_duration_since(own_issue.created_at), TimeDelta::minutes(60));

        let listed = async |triage| {
            let filter = IssueFilter { teams: vec![f.team], triage, ..IssueFilter::default() };
            let list = IssueStore::list(&f.pg, f.ws, &filter, None, 10).await.unwrap();
            list.into_iter().map(|issue| issue.title).collect::<Vec<_>>()
        };
        assert_eq!(listed(Some(true)).await, ["Help"]);
        assert_eq!(listed(Some(false)).await, ["Own", "Before"]);
        assert_eq!(listed(None).await.len(), 3);

        // Taken in, its clock starts; a priority without a deadline has none.
        let taken = f.change(asked, IssueChange { triage: Some(false), ..IssueChange::default() }).await.unwrap();
        assert!(!taken.triage && taken.sla_due_at.is_some());
        let low = IssueChange { priority: Some(Priority::Low), ..IssueChange::default() };
        assert_eq!(f.change(asked, low).await.unwrap().sla_due_at, None);

        // Near, then missed: told once each, to the members of the team while nobody is assigned.
        let kinds = async || -> Vec<String> {
            sqlx::query_scalar("SELECT kind FROM notifications WHERE issue_id = $1 ORDER BY created_at, kind")
                .bind(own.0)
                .fetch_all(&f.pg.0)
                .await
                .unwrap()
        };
        // Minutes away from the deadline.
        let at = |due: DateTime<Utc>, minutes: i64| due.checked_add_signed(TimeDelta::minutes(minutes)).unwrap();
        assert_eq!(f.pg.alert_slas(at(due, -30)).await.unwrap(), 0);
        assert_eq!(f.pg.alert_slas(at(due, -10)).await.unwrap(), 1);
        assert_eq!(f.pg.alert_slas(at(due, -5)).await.unwrap(), 0);
        assert_eq!(kinds().await, ["sla_near"]);
        assert_eq!(f.pg.alert_slas(at(due, 1)).await.unwrap(), 1);
        assert_eq!(f.pg.alert_slas(at(due, 2)).await.unwrap(), 0);
        assert_eq!(kinds().await, ["sla_near", "sla_missed"]);
        let done = f.states(f.team).await[4].id;
        let closed = f.change(own, IssueChange { state: Some(done), ..IssueChange::default() }).await.unwrap();
        assert_eq!(closed.sla_due_at, None, "done stops the clock");
    }

    #[sqlx::test]
    async fn issues_crossing_between_two_teams_do_not_block_each_other(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let ops = f.team("OPS", false).await;
        let (one, two) = (f.add("One").await, f.add("Two").await);
        let to = |team| IssueChange { team: Some(team), ..IssueChange::default() };
        f.change(two, to(ops)).await.unwrap();
        for _ in 0..10 {
            let (a, b) = tokio::join!(f.change(one, to(ops)), f.change(two, to(f.team)));
            a.unwrap();
            b.unwrap();
            let (a, b) = tokio::join!(f.change(one, to(f.team)), f.change(two, to(ops)));
            a.unwrap();
            b.unwrap();
        }
    }

    #[sqlx::test]
    async fn the_assignee_must_be_in_the_team(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let hidden = f.team("HID", true).await;
        let bob = new_member(&f.pg, f.ws, "bob@b.c").await;
        let id = f.add("One").await;
        let assign = |member| IssueChange { assignee: Some(Some(member)), ..IssueChange::default() };
        let refused = |result: Result<Issue>| matches!(result, Err(StoreError::Invalid(what)) if what == "assignee");
        assert!(refused(f.change(id, assign(bob)).await), "seeing an open team is not enough");
        let new = NewIssue { title: "T".into(), assignee: Some(bob), ..NewIssue::default() };
        let created = IssueStore::create(&f.pg, f.ws, f.root, f.team, &new).await;
        assert!(matches!(created, Err(StoreError::Invalid(what)) if what == "assignee"));
        f.pg.join(f.ws, f.root, f.team, bob).await.unwrap();
        assert_eq!(f.change(id, assign(bob)).await.unwrap().assignee, Some(bob));
        let to_hidden = IssueChange { team: Some(hidden), ..IssueChange::default() };
        assert!(refused(f.change(id, to_hidden.clone()).await));
        f.pg.join(f.ws, f.root, hidden, bob).await.unwrap();
        assert_eq!(f.change(id, to_hidden).await.unwrap().assignee, Some(bob));

        let other = other_tenant(&f.pg.0).await;
        assert!(refused(f.change(id, assign(MemberId(other.3))).await));
        let away = IssueChange { team: Some(TeamId(other.1)), ..IssueChange::default() };
        assert!(matches!(f.change(id, away).await, Err(StoreError::NotFound)));
        let stolen = f.pg.read(WorkspaceId(other.0), &IssueRef::Id(id)).await;
        assert!(matches!(stolen, Err(StoreError::NotFound)));
        assert!(matches!(f.pg.trash(WorkspaceId(other.0), bob, id).await, Err(StoreError::NotFound)));
    }

    #[sqlx::test]
    async fn the_trash_is_emptied_with_the_files(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let (one, two, kept) = (f.add("One").await, f.add("Two").await, f.add("Kept").await);
        sqlx::query("UPDATE issues SET parent_id = $1 WHERE id = $2")
            .bind(one.0)
            .bind(kept.0)
            .execute(&f.pg.0)
            .await
            .unwrap();
        let file: Uuid = sqlx::query_scalar(
            "INSERT INTO attachments (id, workspace_id, issue_id, file_name, content_type, size_bytes, uploaded_by)
             VALUES (gen_random_uuid(), $1, $2, 'a.txt', 'text/plain', 1, $3) RETURNING id",
        )
        .bind(f.ws.0)
        .bind(one.0)
        .bind(f.root.0)
        .fetch_one(&f.pg.0)
        .await
        .unwrap();

        for id in [one, one, two] {
            f.pg.trash(f.ws, f.root, id).await.unwrap();
        }
        assert_eq!(f.events(one).await.len(), 2, "nothing for the second time");
        assert!(f.last_change().await.payload["trashed_at"].is_string());
        let rename = IssueChange { title: Some("New".into()), ..IssueChange::default() };
        assert!(matches!(f.change(one, rename).await, Err(StoreError::NotFound)));
        f.pg.restore(f.ws, f.root, two).await.unwrap();
        let titles = async |trashed| -> Vec<String> {
            let filter = IssueFilter { teams: vec![f.team], trashed, ..IssueFilter::default() };
            let list = IssueStore::list(&f.pg, f.ws, &filter, None, 10).await.unwrap();
            list.into_iter().map(|i| i.title).collect()
        };
        assert_eq!((titles(true).await, titles(false).await), (vec!["One".into()], vec!["Kept".into(), "Two".into()]));

        let hour = |n| Utc::now().checked_add_signed(TimeDelta::hours(n)).unwrap();
        assert_eq!(f.pg.purge_trash(hour(-1)).await.unwrap(), PurgedIssues::default());
        let files = vec![format!("workspaces/{}/attachments/{file}", f.ws)];
        assert_eq!(f.pg.purge_trash(hour(1)).await.unwrap(), PurgedIssues { issues: 1, files });
        assert_eq!(f.pg.purge_trash(hour(1)).await.unwrap(), PurgedIssues::default());
        assert!(matches!(f.get("BEN-1").await, Err(StoreError::NotFound)));
        assert_eq!((f.last_change().await.entity_id, f.last_change().await.op), (one.0, ChangeOp::Delete));
        assert_eq!(f.events(one).await.pop().map(|e| (e.name, e.actor)), Some(("issue.deleted".into(), None)));
        let documents: i64 = sqlx::query_scalar("SELECT count(*) FROM documents").fetch_one(&f.pg.0).await.unwrap();
        assert_eq!(documents, 2, "the description went too");
        // A number is never given again.
        f.add("Four").await;
        assert_eq!(f.get("BEN-4").await.unwrap().title, "Four");
        assert!(DocumentStore::create(&f.pg, f.ws, "x").await.is_ok());
    }
}
