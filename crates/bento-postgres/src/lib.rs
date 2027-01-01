//! Postgres behind the domain's ports. All the SQL of Bento is in this crate.

mod accounts;
mod agent_sessions;
mod agents;
mod api_keys;
mod attachments;
mod attention;
mod budgets;
mod comments;
mod conditions;
mod cycles;
mod docs;
mod documents;
mod exports;
mod extensions;
mod github;
mod identity;
pub mod inbox;
mod initiatives;
mod instance;
mod issue_templates;
mod issues;
mod labels;
mod links;
mod log;
mod members;
mod mentions;
mod merge_rules;
mod oauth;
mod project_updates;
mod projects;
mod pull_requests;
mod recurring_tasks;
mod results;
mod reviews;
mod runners;
mod search;
mod snoozes;
mod states;
mod suggestions;
mod teams;
mod views;
mod webhooks;
mod workspaces;

use bento_domain::WorkspaceId;
use bento_domain::ports::{Result, StoreError};
use chrono::{DateTime, Utc};
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, PgPool, Transaction};

#[derive(Clone)]
pub struct Postgres(PgPool);

impl Postgres {
    /// Connects and brings the schema up to date.
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = PgPoolOptions::new().max_connections(10).connect(url).await.map_err(StoreError::backend)?;
        sqlx::migrate!().run(&pool).await.map_err(StoreError::backend)?;
        // One server at a time: two that give the same rights at once refuse each other.
        let guard = "SELECT bento_guard() FROM pg_advisory_xact_lock(46)";
        if sqlx::query_scalar(guard).fetch_one(&pool).await.map_err(StoreError::backend)? {
            return Ok(Self(pool));
        }
        tracing::warn!(
            "Row-Level Security is off: this database user can neither make nor take the role bento_tenant. \
             As an administrator: CREATE ROLE bento_tenant NOLOGIN; GRANT bento_tenant TO <this user>; then restart."
        );
        pool.close().await;
        Self::unguarded(PgPoolOptions::new().max_connections(10), url).await
    }

    /// Transactions of a workspace keep the role of the connection, which no policy holds.
    async fn unguarded(options: PgPoolOptions, url: &str) -> Result<Self> {
        let options = options.after_connect(|connection, _| {
            Box::pin(async move { sqlx::query("SET bento.role = 'none'").execute(connection).await.map(|_| ()) })
        });
        options.connect(url).await.map(Self).map_err(StoreError::backend)
    }

    /// For what belongs to no workspace, or to several: signing in, finding whose token this is, the jobs, the purges.
    /// No policy holds it: each of its queries is one to read twice. Anything else goes through `tenant`.
    const fn everywhere(&self) -> &PgPool {
        &self.0
    }

    /// A transaction that sees the rows of this workspace only, whatever its queries forget (ADR-0046). Dropped, it is
    /// rolled back, which is all that a read needs.
    async fn tenant(&self, workspace: WorkspaceId) -> Result<Transaction<'static, sqlx::Postgres>> {
        // In one message, so that it costs one round trip. The id is a UUID: nothing to escape.
        let begin = format!(
            "BEGIN; SET LOCAL bento.workspace = '{}';
             SELECT set_config('role', coalesce(nullif(current_setting('bento.role', true), ''), 'bento_tenant'), true)",
            workspace.0
        );
        self.0.begin_with(AssertSqlSafe(begin)).await.map_err(error)
    }
}

/// Constraint violations are the caller's data, everything else is ours.
fn error(e: sqlx::Error) -> StoreError {
    match &e {
        sqlx::Error::RowNotFound => StoreError::NotFound,
        sqlx::Error::Database(db) if db.is_unique_violation() => {
            StoreError::Conflict(db.constraint().unwrap_or_default().to_string())
        }
        sqlx::Error::Database(db) if db.constraint().is_some() => {
            StoreError::Invalid(db.constraint().unwrap_or_default().to_string())
        }
        _ => StoreError::backend(e),
    }
}

const PURGE_BATCH: i64 = 10_000;

/// Runs `delete`, which binds `$1` to `before` and takes at most `$2` rows, until it deletes nothing: short
/// transactions, no long lock. Returns how many rows went.
async fn purge(pool: &PgPool, delete: &'static str, before: DateTime<Utc>) -> Result<u64> {
    let mut total = 0u64;
    loop {
        let deleted =
            sqlx::query(delete).bind(before).bind(PURGE_BATCH).execute(pool).await.map_err(error)?.rows_affected();
        if deleted == 0 {
            return Ok(total);
        }
        total = total.saturating_add(deleted);
    }
}

#[cfg(test)]
mod schema_tests;
#[cfg(test)]
mod tenant_tests;
