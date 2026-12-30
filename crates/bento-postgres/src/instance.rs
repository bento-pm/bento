use std::collections::HashMap;

use async_trait::async_trait;
use bento_domain::ports::{DatabaseGauges, InstanceStore, Result, StoreError};

use crate::{Postgres, error};

#[async_trait]
impl InstanceStore for Postgres {
    async fn settings(&self) -> Result<HashMap<String, String>> {
        let rows: Vec<(String, String)> = sqlx::query_as("SELECT key, value FROM instance_settings")
            .fetch_all(self.everywhere())
            .await
            .map_err(error)?;
        Ok(rows.into_iter().collect())
    }

    async fn save_settings(&self, settings: &HashMap<String, String>) -> Result<()> {
        let (keys, values): (Vec<&str>, Vec<&str>) =
            settings.iter().map(|(key, value)| (key.as_str(), value.as_str())).unzip();
        sqlx::query(
            "INSERT INTO instance_settings (key, value) SELECT * FROM unnest($1::text[], $2::text[])
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
        )
        .bind(keys)
        .bind(values)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        Ok(())
    }

    async fn files(&self) -> Result<Vec<String>> {
        sqlx::query_scalar(
            "SELECT avatar_key FROM users WHERE avatar_key IS NOT NULL
             UNION ALL SELECT icon_key FROM workspaces WHERE icon_key IS NOT NULL
             UNION ALL SELECT concat('workspaces/', workspace_id, '/attachments/', id) FROM attachments",
        )
        .fetch_all(self.everywhere())
        .await
        .map_err(error)
    }
    async fn ready(&self) -> Result<()> {
        let applied: Option<i64> = sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(self.everywhere())
            .await
            .map_err(error)?;
        let expected = sqlx::migrate!().iter().map(|m| m.version).max();
        if applied < expected {
            return Err(StoreError::Invalid(format!(
                "migrations applied up to {applied:?}, this version needs {expected:?}"
            )));
        }
        Ok(())
    }

    async fn gauges(&self) -> Result<DatabaseGauges> {
        let rows: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT 'webhook', status, count(*) FROM webhook_deliveries GROUP BY status
             UNION ALL SELECT 'session', status, count(*) FROM agent_sessions GROUP BY status",
        )
        .fetch_all(self.everywhere())
        .await
        .map_err(error)?;
        let mut gauges = DatabaseGauges {
            connections: self.everywhere().size(),
            idle_connections: u32::try_from(self.everywhere().num_idle()).unwrap_or(u32::MAX),
            ..DatabaseGauges::default()
        };
        for (table, status, count) in rows {
            let into = if table == "webhook" { &mut gauges.webhook_deliveries } else { &mut gauges.agent_sessions };
            into.push((status, count));
        }
        Ok(gauges)
    }
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;

    #[sqlx::test]
    async fn settings_are_replaced_one_by_one(pool: PgPool) {
        let pg = Postgres(pool);
        let map = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
        };
        pg.save_settings(&map(&[("backend", "fs"), ("fs_path", "x")])).await.unwrap();
        pg.save_settings(&map(&[("backend", "s3")])).await.unwrap();
        pg.save_settings(&map(&[])).await.unwrap();
        assert_eq!(pg.settings().await.unwrap(), map(&[("backend", "s3"), ("fs_path", "x")]));
    }

    #[sqlx::test(migrations = false)]
    async fn ready_once_every_migration_is_applied(pool: PgPool) {
        let migrations = sqlx::migrate!();
        migrations.run_to(24, &pool).await.unwrap();
        let pg = Postgres(pool);
        assert!(matches!(pg.ready().await, Err(StoreError::Invalid(_))));
        migrations.run(&pg.0).await.unwrap();
        pg.ready().await.unwrap();
    }
}
