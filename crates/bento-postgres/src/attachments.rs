use async_trait::async_trait;
use bento_domain::ports::{AttachmentStore, Result, StoreError};
use bento_domain::{Attachment, AttachmentId, CommentId, IssueId, MemberId, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::issues::{lock_open, retold};
use crate::{Postgres, error, links, log};

type Row = (Uuid, Uuid, Option<Uuid>, String, String, i64, Uuid, DateTime<Utc>);

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT id, issue_id, comment_id, file_name, content_type, size_bytes, uploaded_by, created_at FROM attachments ",
            $rest
        )
    };
}

fn attachment((id, issue, comment, file_name, content_type, size, uploaded_by, created_at): Row) -> Attachment {
    Attachment {
        id: AttachmentId(id),
        issue: IssueId(issue),
        comment: comment.map(CommentId),
        file_name,
        content_type,
        size,
        uploaded_by: MemberId(uploaded_by),
        created_at,
    }
}

/// Writes it in the activity of its issue, and tells the clients the issue changed.
async fn told(tx: &mut PgConnection, workspace: WorkspaceId, by: MemberId, of: &Attachment, added: bool) -> Result<()> {
    let name = json!(of.file_name);
    let (before, after) = if added { (Value::Null, name) } else { (name, Value::Null) };
    let event = json!({ "before": { "attachments": before }, "after": { "attachments": after } });
    log::event(tx, workspace, by, "issue.updated", ("issue", of.issue.0), &event).await?;
    retold(tx, workspace, of.issue).await
}

#[async_trait]
impl AttachmentStore for Postgres {
    async fn list(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<Attachment>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<Row> = sqlx::query_as(select!("WHERE workspace_id = $1 AND issue_id = $2 ORDER BY id"))
            .bind(workspace.0)
            .bind(issue.0)
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?;
        Ok(rows.into_iter().map(attachment).collect())
    }

    async fn read(&self, workspace: WorkspaceId, id: AttachmentId) -> Result<Attachment> {
        let mut tx = self.tenant(workspace).await?;
        let row: Option<Row> = sqlx::query_as(select!("WHERE workspace_id = $1 AND id = $2"))
            .bind(workspace.0)
            .bind(id.0)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?;
        row.map(attachment).ok_or(StoreError::NotFound)
    }

    async fn create(&self, workspace: WorkspaceId, by: MemberId, of: &Attachment) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        lock_open(&mut tx, workspace, of.issue).await?;
        sqlx::query(
            "INSERT INTO attachments (id, workspace_id, issue_id, comment_id, file_name, content_type, size_bytes, uploaded_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(of.id.0)
        .bind(workspace.0)
        .bind(of.issue.0)
        .bind(of.comment.map(|c| c.0))
        .bind(&of.file_name)
        .bind(&of.content_type)
        .bind(of.size)
        .bind(by.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        told(&mut tx, workspace, by, of, true).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete(&self, workspace: WorkspaceId, by: MemberId, id: AttachmentId) -> Result<Attachment> {
        let of = self.read(workspace, id).await?;
        let mut tx = self.tenant(workspace).await?;
        lock_open(&mut tx, workspace, of.issue).await?;
        let shown = links::showing(&mut tx, &[id.0]).await?;
        let gone = sqlx::query("DELETE FROM attachments WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        if gone.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        told(&mut tx, workspace, by, &of, false).await?;
        links::unattached(&mut tx, workspace, by, shown).await?;
        tx.commit().await.map_err(error)?;
        Ok(of)
    }
}
