use async_trait::async_trait;
use bento_domain::ports::{CommentStore, Result, StoreError};
use bento_domain::{AttachmentId, ChangeOp, Comment, CommentId, IssueId, Kind, MemberId, NewNotification, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, error, inbox, links, log, mentions};

type Row = (Uuid, Uuid, Option<Uuid>, Uuid, String, DateTime<Utc>, Option<DateTime<Utc>>, Option<DateTime<Utc>>);

fn comment((id, issue, parent, author, body, created_at, edited_at, deleted_at): Row) -> Comment {
    Comment {
        id: CommentId(id),
        issue: IssueId(issue),
        parent: parent.map(CommentId),
        author: MemberId(author),
        body,
        created_at,
        edited_at,
        deleted_at,
    }
}

async fn one(tx: &mut PgConnection, workspace: WorkspaceId, id: CommentId) -> Result<Comment> {
    let row = sqlx::query_as(
        "SELECT c.id, c.issue_id, c.parent_id, c.author_id, c.body, c.created_at, c.edited_at, c.deleted_at
         FROM comments c WHERE c.workspace_id = $1 AND c.id = $2",
    )
    .bind(workspace.0)
    .bind(id.0)
    .fetch_optional(tx)
    .await
    .map_err(error)?;
    row.map(comment).ok_or(StoreError::NotFound)
}

/// Writes it in the activity of its issue, and tells the clients what it has become.
async fn logged(tx: &mut PgConnection, workspace: WorkspaceId, by: MemberId, name: &str, id: CommentId) -> Result<()> {
    let comment = one(tx, workspace, id).await?;
    let team: Uuid = sqlx::query_scalar("SELECT team_id FROM issues WHERE id = $1")
        .bind(comment.issue.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    let subject = ("issue", comment.issue.0);
    log::event(tx, workspace, by, name, subject, &json!({ "comment": id, "parent": comment.parent })).await?;
    let payload = json!({
        "team": team,
        "issue": comment.issue,
        "parent": comment.parent,
        "author": comment.author,
        "body": comment.body,
        "created_at": comment.created_at,
        "edited_at": comment.edited_at,
        "deleted_at": comment.deleted_at,
    });
    log::change(tx, workspace, ("comment", id.0), ChangeOp::Upsert, &payload).await
}

/// Writes a comment and its events in the caller's transaction; its author follows the issue. Tells no one.
pub(crate) async fn insert(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    issue: IssueId,
    parent: Option<CommentId>,
    body: &str,
) -> Result<CommentId> {
    let id = write(tx, workspace, by, issue, parent, (body, None)).await?;
    inbox::subscribe(tx, workspace, issue, &[by]).await?;
    Ok(id)
}

/// `insert`, for a text `by` did not write: they do not follow the issue. `at`: when it was written, if not now.
pub(crate) async fn write(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    issue: IssueId,
    parent: Option<CommentId>,
    (body, at): (&str, Option<DateTime<Utc>>),
) -> Result<CommentId> {
    let id = CommentId::new();
    sqlx::query(
        "INSERT INTO comments (id, workspace_id, issue_id, parent_id, author_id, body, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, coalesce($7, now()))",
    )
    .bind(id.0)
    .bind(workspace.0)
    .bind(issue.0)
    .bind(parent.map(|parent| parent.0))
    .bind(by.0)
    .bind(body)
    .bind(at)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    logged(tx, workspace, by, "comment.created", id).await?;
    Ok(id)
}

/// `NotFound` too once deleted.
pub(crate) async fn rewrite(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    id: CommentId,
    body: &str,
) -> Result<()> {
    let edited = sqlx::query(
        "UPDATE comments SET body = $3, edited_at = now() WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL",
    )
    .bind(workspace.0)
    .bind(id.0)
    .bind(body)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if edited.rows_affected() == 0 {
        return Err(StoreError::NotFound);
    }
    logged(tx, workspace, by, "comment.edited", id).await
}

#[async_trait]
impl CommentStore for Postgres {
    async fn list(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<Comment>> {
        let mut tx = self.tenant(workspace).await?;
        let rows = sqlx::query_as(
            "SELECT c.id, c.issue_id, c.parent_id, c.author_id, c.body, c.created_at, c.edited_at, c.deleted_at FROM comments c WHERE c.workspace_id = $1 AND c.issue_id = $2
             AND (c.deleted_at IS NULL OR EXISTS (SELECT 1 FROM comments r WHERE r.parent_id = c.id AND r.deleted_at IS NULL))
             ORDER BY c.created_at, c.id",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        Ok(rows.into_iter().map(comment).collect())
    }

    async fn read(&self, workspace: WorkspaceId, id: CommentId) -> Result<Comment> {
        one(&mut *self.tenant(workspace).await?, workspace, id).await
    }

    async fn create(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        parent: Option<CommentId>,
        body: &str,
    ) -> Result<CommentId> {
        let mut tx = self.tenant(workspace).await?;
        if let Some(parent) = parent {
            // Kept until the commit: a parent deleted meanwhile would leave a reply to nothing.
            let answerable: Option<bool> = sqlx::query_scalar(
                "SELECT parent_id IS NULL AND deleted_at IS NULL FROM comments
                 WHERE workspace_id = $1 AND issue_id = $2 AND id = $3 FOR SHARE",
            )
            .bind(workspace.0)
            .bind(issue.0)
            .bind(parent.0)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?;
            if answerable != Some(true) {
                return Err(StoreError::Invalid("parent".into()));
            }
        }
        let id = insert(&mut tx, workspace, by, issue, parent, body).await?;
        let mentioned = mentions::commented(&mut tx, workspace, by, (issue, id), ("", body)).await?;
        let what = NewNotification::about_comment(Kind::Commented, issue, id);
        inbox::notify_subscribers(&mut tx, workspace, Some(by), &what, &mentioned).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn edit(&self, workspace: WorkspaceId, by: MemberId, id: CommentId, body: &str) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        // Held until the commit: of two edits at once, the second compares with the first.
        let (issue, before): (Uuid, String) =
            sqlx::query_as("SELECT issue_id, body FROM comments WHERE workspace_id = $1 AND id = $2 FOR UPDATE")
                .bind(workspace.0)
                .bind(id.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        rewrite(&mut tx, workspace, by, id, body).await?;
        mentions::commented(&mut tx, workspace, by, (IssueId(issue), id), (&before, body)).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete(&self, workspace: WorkspaceId, by: MemberId, id: CommentId) -> Result<Vec<AttachmentId>> {
        let mut tx = self.tenant(workspace).await?;
        let deleted = sqlx::query(
            "UPDATE comments SET body = '', deleted_at = now() WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL",
        )
        .bind(workspace.0)
        .bind(id.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        if deleted.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        let held: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM attachments WHERE workspace_id = $1 AND comment_id = $2")
                .bind(workspace.0)
                .bind(id.0)
                .fetch_all(&mut *tx)
                .await
                .map_err(error)?;
        let shown = links::showing(&mut tx, &held).await?;
        let files: Vec<Uuid> =
            sqlx::query_scalar("DELETE FROM attachments WHERE workspace_id = $1 AND comment_id = $2 RETURNING id")
                .bind(workspace.0)
                .bind(id.0)
                .fetch_all(&mut *tx)
                .await
                .map_err(error)?;
        logged(&mut tx, workspace, by, "comment.deleted", id).await?;
        links::unattached(&mut tx, workspace, by, shown).await?;
        tx.commit().await.map_err(error)?;
        Ok(files.into_iter().map(AttachmentId).collect())
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::IssueStore;

    fn refused(result: Result<impl std::fmt::Debug>, what: &str) {
        assert!(matches!(&result, Err(StoreError::Invalid(w)) if w == what), "{result:?}");
    }

    fn missing(result: Result<impl std::fmt::Debug>) {
        assert!(matches!(result, Err(StoreError::NotFound)), "{result:?}");
    }
    use bento_domain::{NewIssue, TeamId};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    #[sqlx::test]
    async fn a_thread_keeps_a_deleted_comment_that_was_answered(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let (team, by): (Uuid, Uuid) =
            sqlx::query_as("SELECT t.id, m.id FROM teams t, workspace_members m").fetch_one(&pg.0).await.unwrap();
        let (team, by) = (TeamId(team), MemberId(by));
        let new = NewIssue { title: "Talk".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, by, team, &new).await.unwrap();
        let other = IssueStore::create(&pg, ws, by, team, &new).await.unwrap();

        let first = CommentStore::create(&pg, ws, by, issue, None, "First").await.unwrap();
        let reply = CommentStore::create(&pg, ws, by, issue, Some(first), "Reply").await.unwrap();
        let alone = CommentStore::create(&pg, ws, by, issue, None, "Alone").await.unwrap();
        for parent in [reply, alone] {
            let wrong = CommentStore::create(&pg, ws, by, other, Some(parent), "No").await;
            refused(wrong, "parent");
        }
        let wrong = CommentStore::create(&pg, ws, by, issue, Some(reply), "Too deep").await;
        refused(wrong, "parent");

        CommentStore::edit(&pg, ws, by, first, "First, again").await.unwrap();
        CommentStore::delete(&pg, ws, by, first).await.unwrap();
        CommentStore::delete(&pg, ws, by, alone).await.unwrap();
        missing(CommentStore::delete(&pg, ws, by, alone).await);
        missing(CommentStore::edit(&pg, ws, by, alone, "Back").await);
        let wrong = CommentStore::create(&pg, ws, by, issue, Some(first), "To nothing").await;
        refused(wrong, "parent");

        let list = CommentStore::list(&pg, ws, issue).await.unwrap();
        let shown: Vec<_> = list.iter().map(|c| (c.id, c.body.as_str(), c.deleted_at.is_some())).collect();
        assert_eq!(shown, [(first, "", true), (reply, "Reply", false)]);
        assert!(list[0].edited_at.is_some());
        let entities: Vec<String> = sqlx::query_scalar("SELECT entity FROM change_log WHERE entity = 'comment'")
            .fetch_all(&pg.0)
            .await
            .unwrap();
        assert_eq!(entities.len(), 6, "each one told");
        let names: Vec<String> = sqlx::query_scalar("SELECT name FROM events WHERE name LIKE 'comment.%' ORDER BY id")
            .fetch_all(&pg.0)
            .await
            .unwrap();
        assert_eq!(
            names,
            [
                "comment.created",
                "comment.created",
                "comment.created",
                "comment.edited",
                "comment.deleted",
                "comment.deleted"
            ]
        );
        assert!(CommentStore::list(&pg, WorkspaceId::new(), issue).await.unwrap().is_empty());
    }
}
