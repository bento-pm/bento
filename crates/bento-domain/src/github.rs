use chrono::{DateTime, Utc};

/// The GitHub App a workspace reads its repositories with (ADR-0049). It has no `Debug`, so that no log shows its keys.
#[derive(Clone, PartialEq, Eq)]
pub struct GitHubApp {
    /// Its number on GitHub.
    pub app_id: i64,
    /// In its addresses on GitHub.
    pub slug: String,
    pub name: String,
    /// The PEM of its private key, sealed with the instance key.
    pub sealed_key: Vec<u8>,
    /// What GitHub signs its webhooks with, sealed the same way. `None`: it was made without a webhook.
    pub sealed_secret: Option<Vec<u8>>,
    /// Set by the store.
    pub created_at: DateTime<Utc>,
}
