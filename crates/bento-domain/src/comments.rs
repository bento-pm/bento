use chrono::{DateTime, Utc};

use crate::{CommentId, IssueId, MemberId};

/// One person writes it, in Markdown. A reply answers a comment that is not itself a reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub id: CommentId,
    pub issue: IssueId,
    pub parent: Option<CommentId>,
    pub author: MemberId,
    /// Empty once deleted.
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub edited_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
}
