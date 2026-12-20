use async_trait::async_trait;
use bento_domain::ports::{AccountStore, Credentials, NewAdmin, NewWorkspace, Result, User};
use bento_domain::{ChangeOp, DEFAULT_STATES, MemberId, TeamId, UserId, WorkflowStateId, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::{Postgres, error, log};

#[async_trait]
impl AccountStore for Postgres {
    async fn has_users(&self) -> Result<bool> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)").fetch_one(&self.0).await.map_err(error)
    }

    async fn create_first_admin(&self, admin: NewAdmin) -> Result<()> {
        sqlx::query("INSERT INTO users (id, email, name, password_hash, is_admin) VALUES ($1, $2, 'Admin', $3, TRUE)")
            .bind(UserId::new().0)
            .bind(admin.email)
            .bind(admin.password_hash)
            .execute(&self.0)
            .await
            .map_err(error)?;
        Ok(())
    }

    async fn create_first_workspace(&self, new: NewWorkspace) -> Result<Option<WorkspaceId>> {
        let mut tx = self.0.begin().await.map_err(error)?;
        // Two servers starting together: the second waits, then sees the first one's workspace.
        sqlx::query("LOCK TABLE workspaces IN SHARE ROW EXCLUSIVE MODE").execute(&mut *tx).await.map_err(error)?;
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM workspaces)").fetch_one(&mut *tx).await.map_err(error)?;
        if exists {
            return Ok(None);
        }

        let workspace = WorkspaceId::new();
        sqlx::query("INSERT INTO workspaces (id, slug, name) VALUES ($1, $2, $3)")
            .bind(workspace.0)
            .bind(new.slug.as_str())
            .bind(&new.name)
            .execute(&mut *tx)
            .await
            .map_err(error)?;

        let admins: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM users WHERE is_admin").fetch_all(&mut *tx).await.map_err(error)?;
        let owners: Vec<Uuid> = admins.iter().map(|_| MemberId::new().0).collect();
        sqlx::query(
            "INSERT INTO members (id, workspace_id, kind, user_id, role)
             SELECT m.id, $1, 'user', m.user_id, 'owner' FROM unnest($2::uuid[], $3::uuid[]) AS m(id, user_id)",
        )
        .bind(workspace.0)
        .bind(&owners)
        .bind(&admins)
        .execute(&mut *tx)
        .await
        .map_err(error)?;

        let team = TeamId::new();
        sqlx::query("INSERT INTO teams (id, workspace_id, key, name) VALUES ($1, $2, $3, $4)")
            .bind(team.0)
            .bind(workspace.0)
            .bind(new.team_key.as_str())
            .bind(&new.team_name)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query(
            "INSERT INTO team_members (workspace_id, team_id, member_id)
             SELECT $1, $2, member_id FROM unnest($3::uuid[]) AS m(member_id)",
        )
        .bind(workspace.0)
        .bind(team.0)
        .bind(&owners)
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

        let payload = json!({ "key": new.team_key.as_str(), "name": new.team_name });
        log::event(&mut tx, workspace, "team.created", ("team", team.0), &payload).await?;
        log::change(&mut tx, workspace, ("team", team.0), ChangeOp::Upsert, &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(Some(workspace))
    }

    async fn credentials(&self, email: &str) -> Result<Option<Credentials>> {
        let row: Option<(Uuid, String)> = sqlx::query_as("SELECT id, password_hash FROM users WHERE email = $1")
            .bind(email)
            .fetch_optional(&self.0)
            .await
            .map_err(error)?;
        Ok(row.map(|(id, password_hash)| Credentials { user_id: UserId(id), password_hash }))
    }

    async fn open_session(&self, token_hash: &str, user: UserId, expires_at: DateTime<Utc>) -> Result<()> {
        sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES ($1, $2, $3)")
            .bind(token_hash)
            .bind(user.0)
            .bind(expires_at)
            .execute(&self.0)
            .await
            .map_err(error)?;
        Ok(())
    }

    async fn session_user(&self, token_hash: &str) -> Result<Option<User>> {
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT u.email, u.name FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = $1 AND s.expires_at > now()",
        )
        .bind(token_hash)
        .fetch_optional(&self.0)
        .await
        .map_err(error)?;
        Ok(row.map(|(email, name)| User { email, name }))
    }

    async fn close_session(&self, token_hash: &str) -> Result<()> {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(token_hash)
            .execute(&self.0)
            .await
            .map_err(error)?;
        Ok(())
    }
}
