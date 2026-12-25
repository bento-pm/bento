//! Postgres behind the domain's ports. All the SQL of Bento is in this crate.

mod accounts;
mod agent_sessions;
mod agents;
mod api_keys;
mod attachments;
mod comments;
mod cycles;
mod docs;
mod documents;
mod identity;
pub mod inbox;
mod initiatives;
mod instance;
mod issues;
mod labels;
mod links;
mod log;
mod members;
mod oauth;
mod projects;
mod recurring_tasks;
mod suggestions;
mod teams;
mod views;
mod webhooks;
mod workspaces;

use bento_domain::ports::{Result, StoreError};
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

#[cfg(test)]
mod schema_tests;
