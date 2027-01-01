use chrono::{DateTime, Utc};

use crate::{ExportId, MemberId, WorkspaceId};

/// How long an archive is kept once made, or a failure shown.
pub const EXPORT_DAYS: u16 = 7;

/// The JSON files of an archive, each the list of one kind of thing (wiki/Export.md).
pub const EXPORT_FILES: [&str; 18] = [
    "workspace",
    "members",
    "teams",
    "labels",
    "projects",
    "cycles",
    "initiatives",
    "docs",
    "issues",
    "comments",
    "relations",
    "links",
    "reviews",
    "decisions",
    "attachments",
    "views",
    "recurring_tasks",
    "issue_templates",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportStatus {
    Queued,
    Running,
    Done,
    Failed,
}

/// An archive of a whole workspace, made in the background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export {
    pub id: ExportId,
    pub workspace: WorkspaceId,
    pub requested_by: MemberId,
    pub status: ExportStatus,
    /// Of the archive, once done.
    pub size: Option<i64>,
    /// Why it failed.
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// Once finished: it is deleted then.
    pub expires_at: Option<DateTime<Utc>>,
}

/// Where its archive is in the file storage.
pub fn export_key(workspace: WorkspaceId, export: ExportId) -> String {
    format!("workspaces/{workspace}/exports/{export}.tar.gz")
}
