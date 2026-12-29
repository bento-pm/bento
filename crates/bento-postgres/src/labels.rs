use async_trait::async_trait;
use bento_domain::ports::{LabelStore, Result, StoreError};
use bento_domain::{
    ChangeOp, IssueId, Label, LabelDetails, LabelGroup, LabelGroupId, LabelId, MemberId, TeamId, WorkspaceId,
};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, error, issues, log};

type LabelRow = (Uuid, Option<Uuid>, Option<Uuid>, String, String);
type GroupRow = (Uuid, Option<Uuid>, String);

fn label((id, team, group, name, color): LabelRow) -> Label {
    Label {
        id: LabelId(id),
        team: team.map(TeamId),
        details: LabelDetails { name, color, group: group.map(LabelGroupId) },
    }
}

fn group((id, team, name): GroupRow) -> LabelGroup {
    LabelGroup { id: LabelGroupId(id), team: team.map(TeamId), name }
}

async fn one_label(tx: &mut PgConnection, workspace: WorkspaceId, id: LabelId) -> Result<Label> {
    let row =
        sqlx::query_as("SELECT id, team_id, group_id, name, color FROM labels WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(id.0)
            .fetch_optional(tx)
            .await
            .map_err(error)?;
    row.map(label).ok_or(StoreError::NotFound)
}

async fn one_group(tx: &mut PgConnection, workspace: WorkspaceId, id: LabelGroupId) -> Result<LabelGroup> {
    let row = sqlx::query_as("SELECT id, team_id, name FROM label_groups WHERE workspace_id = $1 AND id = $2")
        .bind(workspace.0)
        .bind(id.0)
        .fetch_optional(tx)
        .await
        .map_err(error)?;
    row.map(group).ok_or(StoreError::NotFound)
}

/// A label goes only in a group of the same team, or a shared one in a shared group.
async fn check_group(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    team: Option<TeamId>,
    details: &LabelDetails,
) -> Result<()> {
    let Some(id) = details.group else { return Ok(()) };
    match one_group(tx, workspace, id).await {
        Ok(group) if group.team == team => Ok(()),
        Ok(_) | Err(StoreError::NotFound) => Err(StoreError::Invalid("group".into())),
        Err(e) => Err(e),
    }
}

/// Writes it in the events, and tells the clients of the team, or of all, to read the labels again.
async fn logged(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    name: &str,
    entity: (&'static str, Uuid),
    team: Option<TeamId>,
    op: ChangeOp,
) -> Result<()> {
    log::event(tx, workspace, by, name, entity, &json!({ "team": team })).await?;
    log::change(tx, workspace, entity, op, &json!({ "team": team })).await
}

/// The label of this name shared by the workspace, made if there is none, in the caller's transaction.
pub(crate) async fn shared(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    name: &str,
    color: &str,
) -> Result<LabelId> {
    let new = LabelId::new();
    let made = sqlx::query(
        "INSERT INTO labels (id, workspace_id, name, color) VALUES ($1, $2, $3, $4)
         ON CONFLICT (workspace_id, team_id, name) DO NOTHING",
    )
    .bind(new.0)
    .bind(workspace.0)
    .bind(name)
    .bind(color)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if made.rows_affected() > 0 {
        logged(tx, workspace, by, "label.created", ("label", new.0), None, ChangeOp::Upsert).await?;
        return Ok(new);
    }
    sqlx::query_scalar("SELECT id FROM labels WHERE workspace_id = $1 AND team_id IS NULL AND name = $2")
        .bind(workspace.0)
        .bind(name)
        .fetch_one(tx)
        .await
        .map(LabelId)
        .map_err(error)
}

#[async_trait]
impl LabelStore for Postgres {
    async fn labels(&self, workspace: WorkspaceId, teams: &[TeamId]) -> Result<(Vec<LabelGroup>, Vec<Label>)> {
        let teams: Vec<Uuid> = teams.iter().map(|team| team.0).collect();
        let groups = sqlx::query_as(
            "SELECT id, team_id, name FROM label_groups
             WHERE workspace_id = $1 AND (team_id IS NULL OR team_id = ANY($2)) ORDER BY lower(name), id",
        )
        .bind(workspace.0)
        .bind(&teams)
        .fetch_all(&self.0)
        .await
        .map_err(error)?;
        let labels = sqlx::query_as(
            "SELECT id, team_id, group_id, name, color FROM labels
             WHERE workspace_id = $1 AND (team_id IS NULL OR team_id = ANY($2)) ORDER BY lower(name), id",
        )
        .bind(workspace.0)
        .bind(&teams)
        .fetch_all(&self.0)
        .await
        .map_err(error)?;
        Ok((groups.into_iter().map(group).collect(), labels.into_iter().map(label).collect()))
    }

    async fn label(&self, workspace: WorkspaceId, id: LabelId) -> Result<Label> {
        one_label(&mut *self.0.acquire().await.map_err(error)?, workspace, id).await
    }

    async fn group(&self, workspace: WorkspaceId, id: LabelGroupId) -> Result<LabelGroup> {
        one_group(&mut *self.0.acquire().await.map_err(error)?, workspace, id).await
    }

    async fn create_label(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: Option<TeamId>,
        details: &LabelDetails,
    ) -> Result<LabelId> {
        let mut tx = self.0.begin().await.map_err(error)?;
        check_group(&mut tx, workspace, team, details).await?;
        let id = LabelId::new();
        sqlx::query(
            "INSERT INTO labels (id, workspace_id, team_id, group_id, name, color) VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(team.map(|team| team.0))
        .bind(details.group.map(|group| group.0))
        .bind(&details.name)
        .bind(&details.color)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        logged(&mut tx, workspace, by, "label.created", ("label", id.0), team, ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn change_label(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: LabelId,
        details: &LabelDetails,
    ) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
        let old = one_label(&mut tx, workspace, id).await?;
        if old.details == *details {
            return Ok(());
        }
        check_group(&mut tx, workspace, old.team, details).await?;
        if let Some(group) = details.group.filter(|group| old.details.group != Some(*group)) {
            let taken: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM issue_labels x JOIN issue_labels y ON y.issue_id = x.issue_id
                                JOIN labels l ON l.id = y.label_id
                                WHERE x.label_id = $1 AND l.group_id = $2 AND l.id <> $1)",
            )
            .bind(id.0)
            .bind(group.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
            if taken {
                return Err(StoreError::Invalid("group_taken".into()));
            }
        }
        sqlx::query("UPDATE labels SET name = $3, color = $4, group_id = $5 WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(id.0)
            .bind(&details.name)
            .bind(&details.color)
            .bind(details.group.map(|group| group.0))
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        logged(&mut tx, workspace, by, "label.updated", ("label", id.0), old.team, ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_label(&self, workspace: WorkspaceId, by: MemberId, id: LabelId) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
        let old = one_label(&mut tx, workspace, id).await?;
        // Locked as any change of an issue locks it, so that none is written meanwhile with the label.
        let held: Vec<Uuid> = sqlx::query_scalar(
            "SELECT i.id FROM issues i JOIN issue_labels x ON x.issue_id = i.id WHERE x.label_id = $1
             ORDER BY i.id FOR UPDATE OF i",
        )
        .bind(id.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        sqlx::query("DELETE FROM labels WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        // shortcut: one change per issue that had it, in this transaction; a label on very many issues makes
        // it long. Do it in batches if that shows.
        for issue in held {
            issues::retold(&mut tx, workspace, IssueId(issue)).await?;
        }
        logged(&mut tx, workspace, by, "label.deleted", ("label", id.0), old.team, ChangeOp::Delete).await?;
        tx.commit().await.map_err(error)
    }

    async fn create_group(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: Option<TeamId>,
        name: &str,
    ) -> Result<LabelGroupId> {
        let mut tx = self.0.begin().await.map_err(error)?;
        let id = LabelGroupId::new();
        sqlx::query("INSERT INTO label_groups (id, workspace_id, team_id, name) VALUES ($1, $2, $3, $4)")
            .bind(id.0)
            .bind(workspace.0)
            .bind(team.map(|team| team.0))
            .bind(name)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        logged(&mut tx, workspace, by, "label_group.created", ("label_group", id.0), team, ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn rename_group(&self, workspace: WorkspaceId, by: MemberId, id: LabelGroupId, name: &str) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
        let old = one_group(&mut tx, workspace, id).await?;
        if old.name == name {
            return Ok(());
        }
        sqlx::query("UPDATE label_groups SET name = $3 WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(id.0)
            .bind(name)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let entity = ("label_group", id.0);
        logged(&mut tx, workspace, by, "label_group.updated", entity, old.team, ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_group(&self, workspace: WorkspaceId, by: MemberId, id: LabelGroupId) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
        let old = one_group(&mut tx, workspace, id).await?;
        sqlx::query("DELETE FROM label_groups WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let entity = ("label_group", id.0);
        logged(&mut tx, workspace, by, "label_group.deleted", entity, old.team, ChangeOp::Delete).await?;
        tx.commit().await.map_err(error)
    }
}
