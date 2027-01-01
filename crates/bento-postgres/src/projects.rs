//! Projects and their milestones. Each change writes the events of the project and one change that names its
//! teams, before and after, for the live feed to tell whoever sees one of them.

use async_trait::async_trait;
use bento_domain::ports::{ProjectStore, Result, StoreError};
use bento_domain::{
    ChangeOp, Description, DocumentId, Health, InitiativeId, IssueId, MemberId, Milestone, MilestoneChange,
    MilestoneId, Progress, Project, ProjectChange, ProjectDetails, ProjectId, ProjectStatus, TeamId, WorkspaceId,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, documents, error, issues, log};

/// How far the issues of `$scope` went: `$scope` is the condition on `i`.
macro_rules! progress {
    ($scope:literal) => {
        concat!(
            "(SELECT count(*) FILTER (WHERE i.canceled_at IS NULL)
                   ||'/'|| count(*) FILTER (WHERE i.started_at IS NOT NULL AND i.completed_at IS NULL
                                              AND i.canceled_at IS NULL)
                   ||'/'|| count(*) FILTER (WHERE i.completed_at IS NOT NULL)
              FROM issues i WHERE i.deleted_at IS NULL AND ",
            $scope,
            ")"
        )
    };
}

/// A query that returns `Row`s.
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT p.id, p.name, p.summary, p.color, p.status, p.lead_id, p.start_date, p.target_date, p.creator_id,
                    p.created_at, p.updated_at, p.started_at, p.completed_at, p.canceled_at, p.initiative_id,
                    p.repositories,
                    ARRAY(SELECT x.team_id FROM project_teams x WHERE x.project_id = p.id ORDER BY x.team_id) AS teams,
                    ",
            progress!("i.project_id = p.id"),
            " AS progress,
                    (SELECT u.health FROM project_updates u WHERE u.project_id = p.id
                     ORDER BY u.created_at DESC, u.id DESC LIMIT 1) AS health
             FROM projects p ",
            $rest
        )
    };
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    summary: String,
    color: String,
    status: String,
    lead_id: Option<Uuid>,
    start_date: Option<NaiveDate>,
    target_date: Option<NaiveDate>,
    creator_id: Option<Uuid>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    started_at: Option<DateTime<Utc>>,
    completed_at: Option<DateTime<Utc>>,
    canceled_at: Option<DateTime<Utc>>,
    teams: Vec<Uuid>,
    progress: String,
    health: Option<String>,
    initiative_id: Option<Uuid>,
    repositories: Vec<String>,
}

pub(crate) fn health(health: &str) -> Result<Health> {
    Health::parse(health).ok_or_else(|| StoreError::backend(format!("unknown health {health}")))
}

/// `issues/started/completed`, as `progress!` writes it.
pub(crate) fn progress(counts: &str) -> Result<Progress> {
    let mut counts = counts.split('/').map(str::parse::<u32>);
    match (counts.next(), counts.next(), counts.next()) {
        (Some(Ok(issues)), Some(Ok(started)), Some(Ok(completed))) => Ok(Progress { issues, started, completed }),
        _ => Err(StoreError::backend(format!("progress {counts:?}"))),
    }
}

impl TryFrom<Row> for Project {
    type Error = StoreError;

    fn try_from(row: Row) -> Result<Self> {
        Ok(Self {
            id: ProjectId(row.id),
            details: ProjectDetails {
                name: row.name,
                summary: row.summary,
                color: row.color,
                status: ProjectStatus::parse(&row.status)
                    .ok_or_else(|| StoreError::backend(format!("unknown status {}", row.status)))?,
                lead: row.lead_id.map(MemberId),
                start_date: row.start_date,
                target_date: row.target_date,
                teams: row.teams.into_iter().map(TeamId).collect(),
                initiative: row.initiative_id.map(InitiativeId),
                repositories: row.repositories,
            },
            creator: row.creator_id.map(MemberId),
            progress: progress(&row.progress)?,
            health: row.health.as_deref().map(health).transpose()?,
            created_at: row.created_at,
            updated_at: row.updated_at,
            started_at: row.started_at,
            completed_at: row.completed_at,
            canceled_at: row.canceled_at,
        })
    }
}

type MilestoneRow = (Uuid, Uuid, String, Option<NaiveDate>, i32, String);

fn milestone((id, project, name, target_date, position, counts): MilestoneRow) -> Result<Milestone> {
    Ok(Milestone {
        id: MilestoneId(id),
        project: ProjectId(project),
        name,
        target_date,
        position: u32::try_from(position).map_err(StoreError::backend)?,
        progress: progress(&counts)?,
    })
}

/// Reads a project that is not deleted, and keeps others from changing it until the end of the transaction.
pub(crate) async fn lock(tx: &mut PgConnection, workspace: WorkspaceId, id: ProjectId) -> Result<Project> {
    let row = sqlx::query_as::<_, Row>(select!(
        "WHERE p.workspace_id = $1 AND p.id = $2 AND p.deleted_at IS NULL FOR UPDATE OF p"
    ))
    .bind(workspace.0)
    .bind(id.0)
    .fetch_optional(tx)
    .await
    .map_err(error)?;
    row.ok_or(StoreError::NotFound)?.try_into()
}

/// What people edit, for the activity of the project.
fn fields(details: &ProjectDetails) -> serde_json::Map<String, Value> {
    serde_json::Map::from_iter([
        ("name".into(), json!(details.name)),
        ("summary".into(), json!(details.summary)),
        ("color".into(), json!(details.color)),
        ("status".into(), json!(details.status.as_str())),
        ("lead".into(), json!(details.lead)),
        ("start_date".into(), json!(details.start_date)),
        ("target_date".into(), json!(details.target_date)),
        ("teams".into(), json!(details.teams)),
        ("initiative".into(), json!(details.initiative)),
        ("repositories".into(), json!(details.repositories)),
    ])
}

/// Tells the clients of the teams it had and has that the project changed, or went.
async fn told(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    id: ProjectId,
    teams: &[TeamId],
    before: &[TeamId],
    op: ChangeOp,
) -> Result<()> {
    let payload = json!({ "teams": teams, "before": before });
    log::change(tx, workspace, ("project", id.0), op, &payload).await
}

/// Teams of the workspace, and a lead who is an active member of it.
async fn check(tx: &mut PgConnection, workspace: WorkspaceId, details: &ProjectDetails) -> Result<()> {
    let ids: Vec<Uuid> = details.teams.iter().map(|team| team.0).collect();
    let teams: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM teams WHERE workspace_id = $1 AND id = ANY($2) AND deleted_at IS NULL",
    )
    .bind(workspace.0)
    .bind(&ids)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    if ids.is_empty() || usize::try_from(teams).ok() != Some(ids.len()) {
        return Err(StoreError::Invalid("teams".into()));
    }
    if let Some(lead) = details.lead {
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND id = $2
                            AND deactivated_at IS NULL AND kind = 'user')",
        )
        .bind(workspace.0)
        .bind(lead.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        if !active {
            return Err(StoreError::Invalid("lead".into()));
        }
    }
    if let Some(initiative) = details.initiative
        && !crate::initiatives::exists(tx, workspace, initiative).await?
    {
        return Err(StoreError::Invalid("initiative".into()));
    }
    Ok(())
}

/// Puts an issue of `team` in a project and one of its milestones, or out: the team joins the project.
/// `Invalid("project")`: no such project, or deleted; `Invalid("milestone")`: not one of the project.
pub(crate) async fn take_in(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    project: Option<ProjectId>,
    milestone: Option<MilestoneId>,
    team: TeamId,
) -> Result<()> {
    let Some(project) = project else {
        return if milestone.is_some() { Err(StoreError::Invalid("milestone".into())) } else { Ok(()) };
    };
    let teams: Option<Vec<Uuid>> = sqlx::query_scalar(
        "SELECT ARRAY(SELECT team_id FROM project_teams WHERE project_id = p.id ORDER BY team_id) FROM projects p
         WHERE p.workspace_id = $1 AND p.id = $2 AND p.deleted_at IS NULL FOR SHARE OF p",
    )
    .bind(workspace.0)
    .bind(project.0)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    let Some(teams) = teams else { return Err(StoreError::Invalid("project".into())) };
    if let Some(milestone) = milestone {
        let of_it: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM project_milestones WHERE project_id = $1 AND id = $2)")
                .bind(project.0)
                .bind(milestone.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        if !of_it {
            return Err(StoreError::Invalid("milestone".into()));
        }
    }
    if !teams.contains(&team.0) {
        sqlx::query("INSERT INTO project_teams (workspace_id, project_id, team_id) VALUES ($1, $2, $3)")
            .bind(workspace.0)
            .bind(project.0)
            .bind(team.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let before: Vec<TeamId> = teams.into_iter().map(TeamId).collect();
        let mut after = before.clone();
        after.push(team);
        after.sort_by_key(|team| team.0);
        told(tx, workspace, project, &after, &before, ChangeOp::Upsert).await?;
    }
    Ok(())
}

async fn milestones(tx: &mut PgConnection, project: ProjectId) -> Result<Vec<Milestone>> {
    sqlx::query_as::<_, MilestoneRow>(concat!(
        "SELECT m.id, m.project_id, m.name, m.target_date, m.position, ",
        progress!("i.milestone_id = m.id"),
        " FROM project_milestones m WHERE m.project_id = $1 ORDER BY m.position, m.id"
    ))
    .bind(project.0)
    .fetch_all(tx)
    .await
    .map_err(error)?
    .into_iter()
    .map(milestone)
    .collect()
}

/// Numbers the milestones from 0, `moved` at `to` and the others in their order around it.
async fn renumber(tx: &mut PgConnection, project: ProjectId, moved: Option<(MilestoneId, u32)>) -> Result<()> {
    let mut ids: Vec<MilestoneId> = milestones(tx, project).await?.into_iter().map(|m| m.id).collect();
    if let Some((id, to)) = moved {
        ids.retain(|other| *other != id);
        let at = usize::try_from(to).unwrap_or(usize::MAX).min(ids.len());
        ids.insert(at, id);
    }
    let ids: Vec<Uuid> = ids.into_iter().map(|id| id.0).collect();
    sqlx::query(
        "UPDATE project_milestones m SET position = x.at - 1
         FROM unnest($2::uuid[]) WITH ORDINALITY AS x(id, at) WHERE m.project_id = $1 AND m.id = x.id",
    )
    .bind(project.0)
    .bind(&ids)
    .execute(tx)
    .await
    .map_err(error)?;
    Ok(())
}

/// Says in the events what happened to a milestone or an update, and tells the clients of its project.
pub(crate) async fn logged(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    name: &str,
    project: &Project,
    payload: &Value,
) -> Result<()> {
    sqlx::query("UPDATE projects SET updated_at = clock_timestamp() WHERE id = $1")
        .bind(project.id.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    log::event(tx, workspace, by, name, ("project", project.id.0), payload).await?;
    let teams = &project.details.teams;
    told(tx, workspace, project.id, teams, teams, ChangeOp::Upsert).await
}

/// The project of a milestone, locked. `NotFound` once it is deleted.
async fn lock_of(tx: &mut PgConnection, workspace: WorkspaceId, milestone: MilestoneId) -> Result<Project> {
    let project: Uuid =
        sqlx::query_scalar("SELECT project_id FROM project_milestones WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(milestone.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
    lock(tx, workspace, ProjectId(project)).await
}

/// Where the description of a project is.
async fn document(tx: &mut PgConnection, workspace: WorkspaceId, id: ProjectId) -> Result<DocumentId> {
    sqlx::query_scalar("SELECT description_id FROM projects WHERE workspace_id = $1 AND id = $2")
        .bind(workspace.0)
        .bind(id.0)
        .fetch_one(tx)
        .await
        .map(DocumentId)
        .map_err(error)
}

/// Dates the project and tells the clients, if its description `d` was written and it is time to tell.
async fn touch(tx: &mut PgConnection, workspace: WorkspaceId, id: ProjectId, when: &'static str) -> Result<()> {
    let touched = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE projects p SET updated_at = clock_timestamp() FROM documents d
         WHERE p.workspace_id = $1 AND p.id = $2 AND p.deleted_at IS NULL AND d.id = p.description_id AND {when}"
    )))
    .bind(workspace.0)
    .bind(id.0)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if touched.rows_affected() > 0 {
        let project = lock(tx, workspace, id).await?;
        let teams = &project.details.teams;
        told(tx, workspace, id, teams, teams, ChangeOp::Upsert).await?;
    }
    Ok(())
}

#[async_trait]
impl ProjectStore for Postgres {
    async fn projects(&self, workspace: WorkspaceId, teams: &[TeamId]) -> Result<Vec<Project>> {
        let mut tx = self.tenant(workspace).await?;
        let teams: Vec<Uuid> = teams.iter().map(|team| team.0).collect();
        sqlx::query_as::<_, Row>(select!(
            "WHERE p.workspace_id = $1 AND p.deleted_at IS NULL
               AND EXISTS (SELECT 1 FROM project_teams x WHERE x.project_id = p.id AND x.team_id = ANY($2))
             ORDER BY lower(p.name), p.id"
        ))
        .bind(workspace.0)
        .bind(&teams)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?
        .into_iter()
        .map(Project::try_from)
        .collect()
    }

    async fn project(&self, workspace: WorkspaceId, id: ProjectId) -> Result<(Project, Description, Vec<Milestone>)> {
        let mut tx = self.tenant(workspace).await?;
        let row = sqlx::query_as::<_, Row>(select!("WHERE p.workspace_id = $1 AND p.id = $2 AND p.deleted_at IS NULL"))
            .bind(workspace.0)
            .bind(id.0)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?;
        let project = Project::try_from(row.ok_or(StoreError::NotFound)?)?;
        let (text, version) = sqlx::query_as(
            "SELECT d.markdown, d.last_seq FROM documents d JOIN projects p ON p.description_id = d.id WHERE p.id = $1",
        )
        .bind(id.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let milestones = milestones(&mut tx, id).await?;
        tx.commit().await.map_err(error)?;
        Ok((project, Description { text, version }, milestones))
    }

    async fn create_project(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        details: &ProjectDetails,
        description: &str,
    ) -> Result<ProjectId> {
        let mut tx = self.tenant(workspace).await?;
        let mut details = details.clone();
        details.teams.sort_by_key(|team| team.0);
        details.teams.dedup();
        check(&mut tx, workspace, &details).await?;
        let document = documents::insert(&mut tx, workspace, description).await?;
        let id = ProjectId::new();
        sqlx::query(
            "INSERT INTO projects (id, workspace_id, name, summary, color, description_id, status, lead_id, start_date,
                                   target_date, creator_id, started_at, completed_at, canceled_at, initiative_id,
                                   repositories)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11,
                     CASE WHEN $7 IN ('started', 'paused', 'completed') THEN now() END,
                     CASE WHEN $7 = 'completed' THEN now() END, CASE WHEN $7 = 'canceled' THEN now() END, $12, $13)",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(&details.name)
        .bind(&details.summary)
        .bind(&details.color)
        .bind(document.0)
        .bind(details.status.as_str())
        .bind(details.lead.map(|lead| lead.0))
        .bind(details.start_date)
        .bind(details.target_date)
        .bind(by.0)
        .bind(details.initiative.map(|i| i.0))
        .bind(&details.repositories)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let teams: Vec<Uuid> = details.teams.iter().map(|team| team.0).collect();
        sqlx::query("INSERT INTO project_teams (workspace_id, project_id, team_id) SELECT $1, $2, unnest($3::uuid[])")
            .bind(workspace.0)
            .bind(id.0)
            .bind(&teams)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        log::event(&mut tx, workspace, by, "project.created", ("project", id.0), &fields(&details).into()).await?;
        told(&mut tx, workspace, id, &details.teams, &[], ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn change_project(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: ProjectId,
        change: &ProjectChange,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let old = lock(&mut tx, workspace, id).await?;
        let new = old.details.changed(change);
        let rewritten = match &change.description {
            Some(description) => {
                let document = document(&mut tx, workspace, id).await?;
                documents::rewrite(&mut tx, workspace, document, description).await?
            }
            None => false,
        };
        if new == old.details && !rewritten {
            return Ok(());
        }
        check(&mut tx, workspace, &new).await?;
        if new.teams != old.details.teams {
            let kept: Vec<Uuid> = new.teams.iter().map(|team| team.0).collect();
            // The issues of a team that leaves would be in a project of which their team is not.
            let held: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM issues WHERE project_id = $1 AND deleted_at IS NULL
                                AND NOT team_id = ANY($2))",
            )
            .bind(id.0)
            .bind(&kept)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
            if held {
                return Err(StoreError::Invalid("teams_with_issues".into()));
            }
            sqlx::query("DELETE FROM project_teams WHERE project_id = $1 AND NOT team_id = ANY($2)")
                .bind(id.0)
                .bind(&kept)
                .execute(&mut *tx)
                .await
                .map_err(error)?;
            sqlx::query(
                "INSERT INTO project_teams (workspace_id, project_id, team_id) SELECT $1, $2, unnest($3::uuid[])
                 ON CONFLICT DO NOTHING",
            )
            .bind(workspace.0)
            .bind(id.0)
            .bind(&kept)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        }
        sqlx::query(
            "UPDATE projects SET name = $2, summary = $3, color = $4, status = $5, lead_id = $6, start_date = $7,
                 target_date = $8, initiative_id = $9, repositories = $10, updated_at = clock_timestamp(),
                 started_at = CASE WHEN $5 IN ('started', 'paused', 'completed') THEN coalesce(started_at, now())
                                   WHEN $5 = 'canceled' THEN started_at END,
                 completed_at = CASE WHEN $5 = 'completed' THEN coalesce(completed_at, now()) END,
                 canceled_at = CASE WHEN $5 = 'canceled' THEN coalesce(canceled_at, now()) END
             WHERE id = $1",
        )
        .bind(id.0)
        .bind(&new.name)
        .bind(&new.summary)
        .bind(&new.color)
        .bind(new.status.as_str())
        .bind(new.lead.map(|lead| lead.0))
        .bind(new.start_date)
        .bind(new.target_date)
        .bind(new.initiative.map(|i| i.0))
        .bind(&new.repositories)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let (mut before, mut after) = (fields(&old.details), fields(&new));
        before.retain(|name, value| after.get(name) != Some(value));
        after.retain(|name, _| before.contains_key(name));
        if rewritten {
            before.insert("description".into(), Value::Null);
            after.insert("description".into(), Value::Null);
        }
        let event = json!({ "before": before, "after": after });
        log::event(&mut tx, workspace, by, "project.updated", ("project", id.0), &event).await?;
        told(&mut tx, workspace, id, &new.teams, &old.details.teams, ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_project(&self, workspace: WorkspaceId, by: MemberId, id: ProjectId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let old = lock(&mut tx, workspace, id).await?;
        // Locked as any change of an issue locks it, so that none is put in the project meanwhile.
        let held: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM issues WHERE project_id = $1 ORDER BY id FOR UPDATE")
            .bind(id.0)
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query("UPDATE issues SET project_id = NULL, milestone_id = NULL WHERE project_id = $1")
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query("DELETE FROM project_milestones WHERE project_id = $1")
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query("DELETE FROM project_updates WHERE project_id = $1")
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query("UPDATE projects SET deleted_at = now(), updated_at = clock_timestamp() WHERE id = $1")
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        // Out of the project, they would show to those who do not see its teams.
        crate::docs::delete_of_project(&mut tx, workspace, by, id).await?;
        log::event(&mut tx, workspace, by, "project.deleted", ("project", id.0), &json!({ "issues": held.len() }))
            .await?;
        // shortcut: one change per issue of the project, in this transaction. Do it in batches if that shows.
        for issue in held {
            issues::retold(&mut tx, workspace, IssueId(issue)).await?;
        }
        let teams = &old.details.teams;
        told(&mut tx, workspace, id, teams, teams, ChangeOp::Delete).await?;
        tx.commit().await.map_err(error)
    }

    async fn create_milestone(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        project: ProjectId,
        name: &str,
        target_date: Option<NaiveDate>,
    ) -> Result<MilestoneId> {
        let mut tx = self.tenant(workspace).await?;
        let locked = lock(&mut tx, workspace, project).await?;
        let id = MilestoneId::new();
        sqlx::query(
            "INSERT INTO project_milestones (id, workspace_id, project_id, name, target_date, position)
             SELECT $1, $2, $3, $4, $5, coalesce(max(position) + 1, 0) FROM project_milestones WHERE project_id = $3",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(project.0)
        .bind(name)
        .bind(target_date)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "milestone": id, "name": name, "target_date": target_date });
        logged(&mut tx, workspace, by, "milestone.created", &locked, &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn change_milestone(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: MilestoneId,
        change: &MilestoneChange,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let project = lock_of(&mut tx, workspace, id).await?;
        let old =
            milestones(&mut tx, project.id).await?.into_iter().find(|m| m.id == id).ok_or(StoreError::NotFound)?;
        let name = change.name.clone().unwrap_or_else(|| old.name.clone());
        let target_date = change.target_date.unwrap_or(old.target_date);
        let moved = change.position.filter(|to| *to != old.position);
        if (name.as_str(), target_date, moved) == (old.name.as_str(), old.target_date, None) {
            return Ok(());
        }
        sqlx::query("UPDATE project_milestones SET name = $2, target_date = $3 WHERE id = $1")
            .bind(id.0)
            .bind(&name)
            .bind(target_date)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        if let Some(to) = moved {
            renumber(&mut tx, project.id, Some((id, to))).await?;
        }
        let payload = json!({
            "milestone": id,
            "before": { "name": old.name, "target_date": old.target_date, "position": old.position },
            "after": { "name": name, "target_date": target_date, "position": moved.unwrap_or(old.position) },
        });
        logged(&mut tx, workspace, by, "milestone.updated", &project, &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_milestone(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: MilestoneId,
        move_to: Option<MilestoneId>,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let project = lock_of(&mut tx, workspace, id).await?;
        let all = milestones(&mut tx, project.id).await?;
        let old = all.iter().find(|m| m.id == id).ok_or(StoreError::NotFound)?;
        if move_to.is_some_and(|to| to == id || all.iter().all(|m| m.id != to)) {
            return Err(StoreError::Invalid("move_to".into()));
        }
        let held: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM issues WHERE milestone_id = $1 ORDER BY id FOR UPDATE")
                .bind(id.0)
                .fetch_all(&mut *tx)
                .await
                .map_err(error)?;
        sqlx::query("UPDATE issues SET milestone_id = $2 WHERE milestone_id = $1")
            .bind(id.0)
            .bind(move_to.map(|to| to.0))
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query("DELETE FROM project_milestones WHERE id = $1")
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        renumber(&mut tx, project.id, None).await?;
        let payload = json!({ "milestone": id, "name": old.name, "issues": held.len(), "move_to": move_to });
        logged(&mut tx, workspace, by, "milestone.deleted", &project, &payload).await?;
        for issue in held {
            issues::retold(&mut tx, workspace, IssueId(issue)).await?;
        }
        tx.commit().await.map_err(error)
    }

    async fn project_of(&self, workspace: WorkspaceId, milestone: MilestoneId) -> Result<ProjectId> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_scalar("SELECT project_id FROM project_milestones WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(milestone.0)
            .fetch_one(&mut *tx)
            .await
            .map(ProjectId)
            .map_err(error)
    }

    async fn document(&self, workspace: WorkspaceId, id: ProjectId) -> Result<DocumentId> {
        document(&mut *self.tenant(workspace).await?, workspace, id).await
    }

    async fn edit(&self, workspace: WorkspaceId, by: MemberId, id: ProjectId, update: &[u8]) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        lock(&mut tx, workspace, id).await?;
        let document = document(&mut tx, workspace, id).await?;
        if !documents::edit(&mut tx, workspace, document, update).await? {
            return Ok(());
        }
        let told: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM events WHERE workspace_id = $1 AND subject_id = $2 AND actor_id = $3
                            AND name = 'project.updated' AND payload->'after' ? 'description'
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
            log::event(&mut tx, workspace, by, "project.updated", ("project", id.0), &event).await?;
        }
        touch(&mut tx, workspace, id, "p.updated_at < clock_timestamp() - interval '10 seconds'").await?;
        tx.commit().await.map_err(error)
    }

    async fn settle(&self, workspace: WorkspaceId, id: ProjectId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        touch(&mut tx, workspace, id, "p.updated_at < d.updated_at").await?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{IssueStore, TeamStore};
    use bento_domain::{IssueChange, NewIssue, TeamDetails, TeamKey};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;
    use crate::teams::tests::admin;

    fn details(name: &str, teams: &[TeamId]) -> ProjectDetails {
        ProjectDetails {
            name: name.into(),
            color: "#5e6ad2".into(),
            teams: teams.to_vec(),
            ..ProjectDetails::default()
        }
    }

    #[sqlx::test]
    async fn a_project_counts_its_issues_and_takes_in_their_teams(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let ann = admin(&pg, ws).await;
        let first = TeamStore::list(&pg, ws, ann).await.unwrap()[0].id;
        let other =
            TeamDetails { key: TeamKey::try_from("OPS".to_owned()).unwrap(), name: "Ops".into(), private: false };
        let ops = TeamStore::create(&pg, ws, ann, &other).await.unwrap();

        assert!(matches!(pg.create_project(ws, ann, &details("None", &[]), "").await, Err(StoreError::Invalid(_))));
        let id = pg.create_project(ws, ann, &details("Launch", &[first]), "# Plan").await.unwrap();
        assert_eq!(pg.projects(ws, &[ops]).await.unwrap(), [], "seen by its teams only");
        let (project, _, milestones) = pg.project(ws, id).await.unwrap();
        assert_eq!((project.details.name.as_str(), project.creator, milestones), ("Launch", Some(ann), vec![]));

        // Milestones in order; an issue of another team brings its team in.
        let beta = pg.create_milestone(ws, ann, id, "Beta", None).await.unwrap();
        let ga = pg.create_milestone(ws, ann, id, "GA", None).await.unwrap();
        let new = NewIssue { title: "Ship".into(), project: Some(id), milestone: Some(beta), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, ann, ops, &new).await.unwrap();
        let other_issue = NewIssue { title: "Docs".into(), project: Some(id), ..NewIssue::default() };
        IssueStore::create(&pg, ws, ann, first, &other_issue).await.unwrap();
        let (project, _, milestones) = pg.project(ws, id).await.unwrap();
        assert_eq!(project.details.teams.len(), 2);
        assert_eq!(project.progress, Progress { issues: 2, started: 0, completed: 0 });
        assert_eq!(
            milestones.iter().map(|m| (m.name.as_str(), m.progress.issues)).collect::<Vec<_>>(),
            [("Beta", 1), ("GA", 0)]
        );

        // Done counts; a milestone of another project is refused; another project leaves the milestone.
        let states = pg.states(ws, ops).await.unwrap();
        let done = states.iter().find(|s| s.category == bento_domain::StateCategory::Completed).unwrap().id;
        IssueStore::change(&pg, ws, ann, issue, &IssueChange { state: Some(done), ..IssueChange::default() })
            .await
            .unwrap();
        assert_eq!(pg.project(ws, id).await.unwrap().2[0].progress.completed, 1);
        let elsewhere = pg.create_project(ws, ann, &details("Other", &[first]), "").await.unwrap();
        let wrong = IssueChange { project: Some(Some(elsewhere)), milestone: Some(Some(ga)), ..IssueChange::default() };
        assert!(matches!(IssueStore::change(&pg, ws, ann, issue, &wrong).await, Err(StoreError::Invalid(_))));
        let moved = IssueChange { project: Some(Some(elsewhere)), ..IssueChange::default() };
        IssueStore::change(&pg, ws, ann, issue, &moved).await.unwrap();
        let (read, _) = IssueStore::read(&pg, ws, &bento_domain::IssueRef::Id(issue)).await.unwrap();
        assert_eq!((read.project, read.milestone), (Some(elsewhere), None));

        // A team with issues in the project stays in it.
        let keep_ops = ProjectChange { teams: Some(vec![first]), ..ProjectChange::default() };
        let back = IssueChange { project: Some(Some(id)), milestone: Some(Some(ga)), ..IssueChange::default() };
        IssueStore::change(&pg, ws, ann, issue, &back).await.unwrap();
        assert!(matches!(pg.change_project(ws, ann, id, &keep_ops).await, Err(StoreError::Invalid(_))));
        let started = ProjectChange { status: Some(ProjectStatus::Started), ..ProjectChange::default() };
        pg.change_project(ws, ann, id, &started).await.unwrap();
        assert!(pg.project(ws, id).await.unwrap().0.started_at.is_some());

        // Moved milestones; a deleted one hands its issues to another.
        pg.change_milestone(ws, ann, ga, &MilestoneChange { position: Some(0), ..MilestoneChange::default() })
            .await
            .unwrap();
        let names = |list: Vec<Milestone>| list.into_iter().map(|m| (m.name, m.position)).collect::<Vec<_>>();
        assert_eq!(names(pg.project(ws, id).await.unwrap().2), [("GA".into(), 0), ("Beta".into(), 1)]);
        assert!(matches!(pg.delete_milestone(ws, ann, ga, Some(ga)).await, Err(StoreError::Invalid(_))));
        pg.delete_milestone(ws, ann, ga, Some(beta)).await.unwrap();
        let (read, _) = IssueStore::read(&pg, ws, &bento_domain::IssueRef::Id(issue)).await.unwrap();
        assert_eq!(read.milestone, Some(beta));

        // Its repositories are kept as given, in order, told in the event and to the clients, and on others too.
        let addresses = |list: &[&str]| Some(list.iter().map(ToString::to_string).collect::<Vec<_>>());
        let two = addresses(&["git@github.com:o/app.git", "https://codeberg.org/o/api"]);
        for on in [id, elsewhere] {
            let linked = ProjectChange { repositories: two.clone(), ..ProjectChange::default() };
            pg.change_project(ws, ann, on, &linked).await.unwrap();
        }
        let renamed = ProjectChange { name: Some("Launch 2".into()), ..ProjectChange::default() };
        pg.change_project(ws, ann, id, &renamed).await.unwrap();
        assert_eq!(Some(pg.project(ws, id).await.unwrap().0.details.repositories), two);
        let told: Value = sqlx::query_scalar(
            "SELECT payload->'after'->'repositories' FROM events
             WHERE name = 'project.updated' AND payload->'after' ? 'repositories' LIMIT 1",
        )
        .fetch_one(&pg.0)
        .await
        .unwrap();
        assert_eq!(told, json!(two));
        let none = ProjectChange { repositories: Some(vec![]), ..ProjectChange::default() };
        pg.change_project(ws, ann, id, &none).await.unwrap();
        assert_eq!(pg.project(ws, id).await.unwrap().0.details.repositories, Vec::<String>::new());
        let blank = ProjectChange { repositories: addresses(&[""]), ..ProjectChange::default() };
        assert!(matches!(pg.change_project(ws, ann, id, &blank).await, Err(StoreError::Invalid(_))));

        // Deleted: its issues stay, out of it.
        pg.delete_project(ws, ann, id).await.unwrap();
        assert!(matches!(pg.project(ws, id).await, Err(StoreError::NotFound)));
        let (read, _) = IssueStore::read(&pg, ws, &bento_domain::IssueRef::Id(issue)).await.unwrap();
        assert_eq!((read.project, read.milestone, read.trashed_at), (None, None, None));
        let gone = NewIssue { title: "Late".into(), project: Some(id), ..NewIssue::default() };
        assert!(matches!(IssueStore::create(&pg, ws, ann, first, &gone).await, Err(StoreError::Invalid(_))));
    }
}
