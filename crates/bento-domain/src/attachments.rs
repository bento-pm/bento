use chrono::{DateTime, Utc};

use crate::{AttachmentId, IssueId, MemberId, WorkspaceId};

/// A file added to an issue. Its bytes are in the file storage, under `key`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub id: AttachmentId,
    pub issue: IssueId,
    pub file_name: String,
    pub content_type: String,
    pub size: i64,
    pub uploaded_by: MemberId,
    pub created_at: DateTime<Utc>,
}

/// Where the bytes of an attachment are kept.
pub fn attachment_key(workspace: WorkspaceId, id: AttachmentId) -> String {
    format!("workspaces/{workspace}/attachments/{id}")
}
