use async_trait::async_trait;
use bento_domain::ports::{GitHubStore, Result};
use bento_domain::{GitHubApp, MemberId, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::json;

use crate::{Postgres, error, log};

type Row = (i64, String, String, Vec<u8>, Option<Vec<u8>>, DateTime<Utc>);

#[async_trait]
impl GitHubStore for Postgres {
    async fn github_app(&self, workspace: WorkspaceId) -> Result<Option<GitHubApp>> {
        let mut tx = self.tenant(workspace).await?;
        let row: Option<Row> = sqlx::query_as(
            "SELECT app_id, slug, name, sealed_key, sealed_secret, created_at FROM github_apps WHERE workspace_id = $1",
        )
        .bind(workspace.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        Ok(row.map(|(app_id, slug, name, sealed_key, sealed_secret, created_at)| GitHubApp {
            app_id,
            slug,
            name,
            sealed_key,
            sealed_secret,
            created_at,
        }))
    }

    async fn connect_github(&self, workspace: WorkspaceId, by: MemberId, app: &GitHubApp) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query(
            "INSERT INTO github_apps (workspace_id, app_id, slug, name, sealed_key, sealed_secret)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(workspace.0)
        .bind(app.app_id)
        .bind(&app.slug)
        .bind(&app.name)
        .bind(&app.sealed_key)
        .bind(&app.sealed_secret)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "app_id": app.app_id, "slug": app.slug });
        log::event(&mut tx, workspace, by, "github.connected", ("workspace", workspace.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn disconnect_github(&self, workspace: WorkspaceId, by: MemberId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let (app_id, slug): (i64, String) =
            sqlx::query_as("DELETE FROM github_apps WHERE workspace_id = $1 RETURNING app_id, slug")
                .bind(workspace.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        let payload = json!({ "app_id": app_id, "slug": slug });
        log::event(&mut tx, workspace, by, "github.disconnected", ("workspace", workspace.0), &payload).await?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{MemberStore, StoreError};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::{first_workspace, other_tenant};

    #[sqlx::test]
    async fn a_workspace_has_one_app_that_no_other_sees(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let other = WorkspaceId(other_tenant(&pg.0).await.0);
        let by = pg.members(workspace).await.unwrap().remove(0).id;
        let app = GitHubApp {
            app_id: 7,
            slug: "bento-umami".into(),
            name: "Bento Umami".into(),
            sealed_key: b"sealed key".to_vec(),
            sealed_secret: Some(b"sealed secret".to_vec()),
            created_at: DateTime::UNIX_EPOCH,
        };
        assert!(pg.github_app(workspace).await.unwrap().is_none());
        pg.connect_github(workspace, by, &app).await.unwrap();
        let kept = pg.github_app(workspace).await.unwrap().unwrap();
        assert!(kept == GitHubApp { created_at: kept.created_at, ..app.clone() });
        assert!(pg.github_app(other).await.unwrap().is_none());
        assert!(matches!(pg.connect_github(workspace, by, &app).await, Err(StoreError::Conflict(_))));

        pg.disconnect_github(workspace, by).await.unwrap();
        assert!(pg.github_app(workspace).await.unwrap().is_none());
        assert!(matches!(pg.disconnect_github(workspace, by).await, Err(StoreError::NotFound)));
        // What the events say is sent to the webhooks: never the keys.
        let said: Vec<String> = sqlx::query_scalar("SELECT payload::text FROM events WHERE name LIKE 'github.%'")
            .fetch_all(&pg.0)
            .await
            .unwrap();
        assert_eq!(said.len(), 2);
        assert!(said.iter().all(|p| p == r#"{"slug": "bento-umami", "app_id": 7}"#), "{said:?}");
    }
}
