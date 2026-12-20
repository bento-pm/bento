use async_trait::async_trait;
use bento_collab::Document;
use bento_domain::ports::{DocumentStore, Result, StoreError};
use bento_domain::{DocumentId, WorkspaceId};
use sqlx::PgConnection;

use crate::{Postgres, error};

/// Updates kept beside the state before they are merged into it.
const COMPACT_AFTER: usize = 100;

/// Creates a document in the transaction of the caller.
pub async fn insert(tx: &mut PgConnection, workspace: WorkspaceId, markdown: &str) -> Result<DocumentId> {
    let id = DocumentId::new();
    let doc = Document::default();
    doc.set_markdown(markdown);
    sqlx::query("INSERT INTO documents (id, workspace_id, state, markdown) VALUES ($1, $2, $3, $4)")
        .bind(id.0)
        .bind(workspace.0)
        .bind(doc.encode())
        .bind(markdown)
        .execute(tx)
        .await
        .map_err(error)?;
    Ok(id)
}

#[async_trait]
impl DocumentStore for Postgres {
    async fn create(&self, workspace: WorkspaceId, markdown: &str) -> Result<DocumentId> {
        insert(&mut *self.0.acquire().await.map_err(error)?, workspace, markdown).await
    }

    async fn load(&self, workspace: WorkspaceId, id: DocumentId) -> Result<Vec<u8>> {
        // One statement, so a compaction cannot fall between the state and its updates.
        let (state, updates): (Vec<u8>, Vec<Vec<u8>>) = sqlx::query_as(
            "SELECT d.state, ARRAY(SELECT u.data FROM document_updates u WHERE u.document_id = d.id ORDER BY u.seq)
             FROM documents d WHERE d.workspace_id = $1 AND d.id = $2",
        )
        .bind(workspace.0)
        .bind(id.0)
        .fetch_one(&self.0)
        .await
        .map_err(error)?;
        Ok(merge(&state, &updates)?.encode())
    }

    async fn markdown(&self, workspace: WorkspaceId, id: DocumentId) -> Result<String> {
        sqlx::query_scalar("SELECT markdown FROM documents WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(id.0)
            .fetch_one(&self.0)
            .await
            .map_err(error)
    }

    async fn apply(&self, workspace: WorkspaceId, id: DocumentId, update: &[u8]) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
        let state: Vec<u8> =
            sqlx::query_scalar("SELECT state FROM documents WHERE workspace_id = $1 AND id = $2 FOR UPDATE")
                .bind(workspace.0)
                .bind(id.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        let updates: Vec<Vec<u8>> =
            sqlx::query_scalar("SELECT data FROM document_updates WHERE document_id = $1 ORDER BY seq")
                .bind(id.0)
                .fetch_all(&mut *tx)
                .await
                .map_err(error)?;

        let doc = merge(&state, &updates)?;
        doc.apply(update).map_err(|e| StoreError::Invalid(e.to_string()))?;

        if updates.len() >= COMPACT_AFTER {
            sqlx::query("DELETE FROM document_updates WHERE document_id = $1")
                .bind(id.0)
                .execute(&mut *tx)
                .await
                .map_err(error)?;
            sqlx::query(
                "UPDATE documents SET state = $2, markdown = $3, last_seq = last_seq + 1,
                 compacted_seq = last_seq + 1, updated_at = now() WHERE id = $1",
            )
            .bind(id.0)
            .bind(doc.encode())
            .bind(doc.markdown())
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        } else {
            sqlx::query(
                "WITH d AS (UPDATE documents SET markdown = $2, last_seq = last_seq + 1, updated_at = now()
                            WHERE id = $1 RETURNING id, workspace_id, last_seq)
                 INSERT INTO document_updates (workspace_id, document_id, seq, data)
                 SELECT workspace_id, id, last_seq, $3 FROM d",
            )
            .bind(id.0)
            .bind(doc.markdown())
            .bind(update)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        }
        tx.commit().await.map_err(error)
    }
}

fn merge(state: &[u8], updates: &[Vec<u8>]) -> Result<Document> {
    let all = std::iter::once(state).chain(updates.iter().map(Vec::as_slice));
    Document::from_updates(all).map_err(StoreError::backend)
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    async fn open(pg: &Postgres, ws: WorkspaceId, id: DocumentId) -> Document {
        Document::from_updates([pg.load(ws, id).await.unwrap().as_slice()]).unwrap()
    }

    #[sqlx::test]
    async fn two_clients_writing_at_once_converge(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let id = pg.create(ws, "# Plan\n\nShip it.\n").await.unwrap();
        let (alice, bob) = (open(&pg, ws, id).await, open(&pg, ws, id).await);

        let from_alice = alice.set_markdown("# Plan B\n\nShip it.\n");
        let from_bob = bob.set_markdown("# Plan\n\nShip it on Monday.\n");
        let (a, b) = tokio::join!(pg.apply(ws, id, &from_alice), pg.apply(ws, id, &from_bob));
        a.unwrap();
        b.unwrap();

        let merged = "# Plan B\n\nShip it on Monday.\n";
        assert_eq!(pg.markdown(ws, id).await.unwrap(), merged);
        alice.apply(&pg.load(ws, id).await.unwrap()).unwrap();
        bob.apply(&pg.load(ws, id).await.unwrap()).unwrap();
        assert_eq!((alice.markdown().as_str(), bob.markdown().as_str()), (merged, merged));
    }

    #[sqlx::test]
    async fn compaction_keeps_the_text(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let id = pg.create(ws, "").await.unwrap();
        let client = open(&pg, ws, id).await;
        for i in 0..COMPACT_AFTER + 5 {
            let update = client.set_markdown(&format!("{}{i} ", client.markdown()));
            pg.apply(ws, id, &update).await.unwrap();
        }
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM document_updates").fetch_one(&pg.0).await.unwrap();
        assert_eq!(left, 4);
        assert_eq!(pg.markdown(ws, id).await.unwrap(), client.markdown());
        assert_eq!(open(&pg, ws, id).await.markdown(), client.markdown());
    }

    #[sqlx::test]
    async fn another_workspace_or_a_bad_update_is_refused(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let id = pg.create(ws, "secret").await.unwrap();
        let other = WorkspaceId::new();
        assert!(matches!(pg.load(other, id).await, Err(StoreError::NotFound)));
        assert!(matches!(pg.markdown(other, id).await, Err(StoreError::NotFound)));
        assert!(matches!(pg.apply(other, id, &[0, 0]).await, Err(StoreError::NotFound)));
        assert!(matches!(pg.apply(ws, id, b"garbage").await, Err(StoreError::Invalid(_))));
        assert_eq!(pg.markdown(ws, id).await.unwrap(), "secret");
    }
}
