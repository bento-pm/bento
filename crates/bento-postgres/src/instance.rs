use std::collections::HashMap;

use async_trait::async_trait;
use bento_domain::ports::{InstanceStore, Result};

use crate::{Postgres, error};

#[async_trait]
impl InstanceStore for Postgres {
    async fn settings(&self) -> Result<HashMap<String, String>> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT key, value FROM instance_settings").fetch_all(&self.0).await.map_err(error)?;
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
        .execute(&self.0)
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
        .fetch_all(&self.0)
        .await
        .map_err(error)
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
}
