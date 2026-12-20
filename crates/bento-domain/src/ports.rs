//! What the application needs from the outside. One method is one business operation and one
//! transaction: an adapter never shows its transactions (ADR-0004).

use std::error::Error;

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::{Changes, DocumentId, Event, EventId, TeamId, TeamKey, WorkspaceId};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("not found")]
    NotFound,
    #[error("rejected: {0}")]
    Invalid(String),
    #[error("storage failed")]
    Backend(#[source] Box<dyn Error + Send + Sync>),
}

impl StoreError {
    pub fn backend(e: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        Self::Backend(e.into())
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[async_trait]
pub trait TeamStore: Send + Sync {
    /// Creates a team with its default states, and adds every active person of the workspace to it.
    async fn create(&self, workspace: WorkspaceId, key: &TeamKey, name: &str) -> Result<TeamId>;
}

/// Read side of the events. Operations write theirs in their own transaction.
#[async_trait]
pub trait EventStore: Send + Sync {
    /// Events about `subject`, oldest first, after `after`.
    async fn about(
        &self,
        workspace: WorkspaceId,
        subject: uuid::Uuid,
        after: Option<EventId>,
        limit: u16,
    ) -> Result<Vec<Event>>;
    /// Returns how many events were deleted.
    async fn purge_before(&self, before: DateTime<Utc>) -> Result<u64>;
}

#[async_trait]
pub trait ChangeLog: Send + Sync {
    async fn since(&self, workspace: WorkspaceId, seq: i64, limit: u16) -> Result<Changes>;
    /// Returns how many changes were deleted.
    async fn purge_before(&self, before: DateTime<Utc>) -> Result<u64>;
}

/// Collaborative texts (ADR-0005). Updates are yrs updates, encoded as v1.
#[async_trait]
pub trait DocumentStore: Send + Sync {
    async fn create(&self, workspace: WorkspaceId, markdown: &str) -> Result<DocumentId>;
    /// The whole document as one update.
    async fn load(&self, workspace: WorkspaceId, id: DocumentId) -> Result<Vec<u8>>;
    async fn markdown(&self, workspace: WorkspaceId, id: DocumentId) -> Result<String>;
    /// Merges an update in. Order does not matter and a repeated update changes nothing.
    async fn apply(&self, workspace: WorkspaceId, id: DocumentId, update: &[u8]) -> Result<()>;
}
