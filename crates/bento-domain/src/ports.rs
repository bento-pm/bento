//! What the application needs from the outside. One method is one business operation and one
//! transaction: an adapter never shows its transactions (ADR-0004).

use std::error::Error;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};

use crate::{BlobId, Changes, DocumentId, Event, EventId, Slug, TeamKey, UserId, WorkspaceId};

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub email: String,
    pub name: String,
}

pub struct Credentials {
    pub user_id: UserId,
    pub password_hash: String,
}

/// The first admin. The password is already hashed.
pub struct NewAdmin {
    pub email: String,
    pub password_hash: String,
}

pub struct NewWorkspace {
    pub slug: Slug,
    pub name: String,
    pub team_key: TeamKey,
    pub team_name: String,
}

#[async_trait]
pub trait AccountStore: Send + Sync {
    async fn has_users(&self) -> Result<bool>;
    async fn create_first_admin(&self, admin: NewAdmin) -> Result<()>;
    /// Creates the workspace, its team and the team's default states, owned by every instance
    /// admin. Does nothing and returns `None` when a workspace exists.
    async fn create_first_workspace(&self, workspace: NewWorkspace) -> Result<Option<WorkspaceId>>;
    async fn credentials(&self, email: &str) -> Result<Option<Credentials>>;
    async fn open_session(&self, token_hash: &str, user: UserId, expires_at: DateTime<Utc>) -> Result<()>;
    async fn session_user(&self, token_hash: &str) -> Result<Option<User>>;
    async fn close_session(&self, token_hash: &str) -> Result<()>;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlobKey {
    pub workspace: WorkspaceId,
    pub blob: BlobId,
}

/// File contents. Who may read one is checked before coming here.
#[async_trait]
pub trait BlobStore: Send + Sync {
    async fn put(&self, key: BlobKey, data: Bytes) -> Result<()>;
    async fn get(&self, key: BlobKey) -> Result<Bytes>;
    /// Deleting a missing blob succeeds.
    async fn delete(&self, key: BlobKey) -> Result<()>;
}
