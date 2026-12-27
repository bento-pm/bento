//! Where each pass left off, kept across restarts in a schema of its own of Bento's database (#277, ADR-0033): without
//! it, the first pass after a start reads every issue of both sides again. And what both sides last had in common of each
//! issue (#282), which tells the side that changed a field.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use sqlx::Connection;
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use sqlx::types::Json;

use crate::forge::Field;

#[derive(Debug, thiserror::Error)]
pub enum MarksError {
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
    #[error("the database: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("database.schema must be lowercase letters, digits and underscores, starting with a letter")]
    BadSchema,
}

/// A side's mark: the forge's own text, and Bento's time.
pub type Mark = (Option<String>, Option<DateTime<Utc>>);

/// A digest of each field's value when both sides last had the same.
pub type Agreed = BTreeMap<Field, String>;

pub struct Marks {
    pool: PgPool,
}

impl Marks {
    /// Makes `schema` if it is missing (a role of its own may have been given one made for it), and its table there.
    pub async fn connect(options: PgConnectOptions, schema: &str) -> Result<Self, MarksError> {
        let mut letters = schema.bytes();
        let named = letters.next().is_some_and(|b| b.is_ascii_lowercase())
            && letters.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !named || schema.len() > 63 {
            return Err(MarksError::BadSchema);
        }
        let mut connection = sqlx::PgConnection::connect_with(&options).await?;
        let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = $1)")
            .bind(schema)
            .fetch_one(&mut connection)
            .await?;
        if !exists {
            // The name was checked above: it cannot be a bound parameter.
            sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}"))).execute(&mut connection).await?;
        }
        connection.close().await?;
        let options = options.options([("search_path", schema)]);
        let pool = PgPoolOptions::new().max_connections(2).connect_with(options).await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool })
    }

    /// Where the pass of the project's sync left off, if one ever ended.
    pub async fn load(&self, project: &str) -> Result<Option<Mark>, MarksError> {
        let query = sqlx::query_as("SELECT forge, bento FROM marks WHERE project = $1").bind(project);
        Ok(query.fetch_optional(&self.pool).await?)
    }

    pub async fn save(&self, project: &str, (forge, bento): &Mark) -> Result<(), MarksError> {
        sqlx::query(
            "INSERT INTO marks (project, forge, bento) VALUES ($1, $2, $3)
             ON CONFLICT (project) DO UPDATE SET forge = excluded.forge, bento = excluded.bento",
        )
        .bind(project)
        .bind(forge)
        .bind(bento)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// What both sides last had in common of this forge issue.
    pub async fn agreed(&self, project: &str, number: i64) -> Result<Agreed, MarksError> {
        let query = sqlx::query_scalar("SELECT fields FROM agreed WHERE project = $1 AND number = $2");
        let found: Option<Json<Agreed>> = query.bind(project).bind(number).fetch_optional(&self.pool).await?;
        Ok(found.map(|Json(agreed)| agreed).unwrap_or_default())
    }

    pub async fn agree(&self, project: &str, number: i64, agreed: &Agreed) -> Result<(), MarksError> {
        sqlx::query(
            "INSERT INTO agreed (project, number, fields) VALUES ($1, $2, $3)
             ON CONFLICT (project, number) DO UPDATE SET fields = excluded.fields",
        )
        .bind(project)
        .bind(number)
        .bind(Json(agreed))
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrations = false)]
    async fn kept_in_a_schema_of_its_own(_: PgPoolOptions, options: PgConnectOptions) {
        assert!(matches!(Marks::connect(options.clone(), "git;").await, Err(MarksError::BadSchema)));
        let marks = Marks::connect(options.clone(), "git").await.unwrap();
        assert_eq!(marks.load("p").await.unwrap(), None);
        let at = DateTime::parse_from_rfc3339("2026-12-27T10:00:00Z").unwrap().with_timezone(&Utc);
        marks.save("p", &(Some("2026-12-27T09:00:00Z".into()), None)).await.unwrap();
        marks.save("p", &(Some("2026-12-27T10:00:00Z".into()), Some(at))).await.unwrap();
        let again = Marks::connect(options.clone(), "git").await.unwrap();
        assert_eq!(again.load("p").await.unwrap(), Some((Some("2026-12-27T10:00:00Z".into()), Some(at))));
        let mut bento = sqlx::PgConnection::connect_with(&options).await.unwrap();
        let public: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_tables WHERE schemaname = 'public'")
            .fetch_one(&mut bento)
            .await
            .unwrap();
        assert_eq!(public, 0, "nothing in Bento's schema");
    }
}
