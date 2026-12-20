use async_trait::async_trait;
use bento_domain::ports::{Result, TeamStore};
use bento_domain::{ChangeOp, DEFAULT_STATES, TeamId, TeamKey, WorkflowStateId, WorkspaceId};
use serde_json::json;

use crate::{Postgres, error, log};

#[async_trait]
impl TeamStore for Postgres {
    async fn create(&self, workspace: WorkspaceId, key: &TeamKey, name: &str) -> Result<TeamId> {
        let mut tx = self.0.begin().await.map_err(error)?;
        let team = TeamId::new();
        sqlx::query("INSERT INTO teams (id, workspace_id, key, name) VALUES ($1, $2, $3, $4)")
            .bind(team.0)
            .bind(workspace.0)
            .bind(key.as_str())
            .bind(name)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query(
            "INSERT INTO team_members (workspace_id, team_id, member_id)
             SELECT workspace_id, $2, id FROM workspace_members
             WHERE workspace_id = $1 AND kind = 'user' AND deactivated_at IS NULL",
        )
        .bind(workspace.0)
        .bind(team.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        for (position, state) in (0i32..).zip(&DEFAULT_STATES) {
            sqlx::query(
                "INSERT INTO workflow_states (id, workspace_id, team_id, name, category, color, position)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(WorkflowStateId::new().0)
            .bind(workspace.0)
            .bind(team.0)
            .bind(state.name)
            .bind(state.category.as_str())
            .bind(state.color)
            .bind(position)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        }

        let payload = json!({ "key": key.as_str(), "name": name });
        log::event(&mut tx, workspace, "team.created", ("team", team.0), &payload).await?;
        log::change(&mut tx, workspace, ("team", team.0), ChangeOp::Upsert, &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(team)
    }
}
