//! Postgres behind the domain's ports. All the SQL of Bento is in this crate.

mod accounts;
mod agent_sessions;
mod agents;
mod api_keys;
mod attachments;
mod attention;
mod budgets;
mod comments;
mod cycles;
mod docs;
mod documents;
mod exports;
mod extensions;
mod identity;
pub mod inbox;
mod initiatives;
mod instance;
mod issues;
mod labels;
mod links;
mod log;
mod members;
mod merge_rules;
mod oauth;
mod projects;
mod recurring_tasks;
mod results;
mod reviews;
mod runners;
mod suggestions;
mod teams;
mod views;
mod webhooks;
mod workspaces;

use bento_domain::ports::{Result, StoreError};
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

#[derive(Clone)]
pub struct Postgres(PgPool);

impl Postgres {
    /// Connects and brings the schema up to date.
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = PgPoolOptions::new().max_connections(10).connect(url).await.map_err(StoreError::backend)?;
        sqlx::migrate!().run(&pool).await.map_err(StoreError::backend)?;
        Ok(Self(pool))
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
