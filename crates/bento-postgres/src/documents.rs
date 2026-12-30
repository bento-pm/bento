use async_trait::async_trait;
use bento_collab::Document;
use bento_domain::ports::{DocumentStore, Result, StoreError};
use bento_domain::{Description, DocumentId, WorkspaceId};
use sqlx::PgConnection;

use crate::{Postgres, error, log};

/// How many updates stay beside the state, at least: a text can be merged if it was written from one of
/// these last versions. They are merged into the state once there are twice as many.
const KEPT: usize = 100;
/// The most a document takes with its updates, in bytes, for people to go on writing in it.
const SIZE_MAX: usize = 4 * 1024 * 1024;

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
        let mut tx = self.tenant(workspace).await?;
        let id = insert(&mut tx, workspace, markdown).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn updates(&self, workspace: WorkspaceId, id: DocumentId, after: i64) -> Result<(Vec<Vec<u8>>, i64)> {
        let mut tx = self.tenant(workspace).await?;
        // One statement, so a compaction cannot fall between the state and its updates.
        let (state, updates, last): (Option<Vec<u8>>, Vec<Vec<u8>>, i64) = sqlx::query_as(
            "SELECT CASE WHEN d.compacted_seq > $3 THEN d.state END,
                    ARRAY(SELECT u.data FROM document_updates u WHERE u.document_id = d.id AND u.seq > $3 ORDER BY u.seq),
                    d.last_seq
             FROM documents d WHERE d.workspace_id = $1 AND d.id = $2",
        )
        .bind(workspace.0)
        .bind(id.0)
        .bind(after)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        Ok((state.into_iter().chain(updates).collect(), last))
    }

    async fn markdown(&self, workspace: WorkspaceId, id: DocumentId) -> Result<String> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_scalar("SELECT markdown FROM documents WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(id.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)
    }
}

/// Merges an update in. Says whether it brought anything.
pub async fn edit(tx: &mut PgConnection, workspace: WorkspaceId, id: DocumentId, update: &[u8]) -> Result<bool> {
    let stored = lock(tx, workspace, id).await?;
    let sizes = stored.updates.iter().map(|(_, update)| update.len()).chain([stored.state.len(), update.len()]);
    if sizes.fold(0, usize::saturating_add) > SIZE_MAX {
        return Err(StoreError::Invalid("size".into()));
    }
    let doc = stored.at(i64::MAX)?;
    let new = doc.take(update).map_err(|e| StoreError::Invalid(e.to_string()))?;
    // Postgres does not hold this character.
    if doc.markdown().contains('\0') {
        return Err(StoreError::Invalid("text".into()));
    }
    if new {
        stored.add(tx, &doc, update).await?;
    }
    Ok(new)
}

/// Merges a text written from a `version` with what changed since. Says whether it changed anything.
/// `Invalid`: the updates since that version are no longer told apart.
pub async fn rewrite(tx: &mut PgConnection, workspace: WorkspaceId, id: DocumentId, new: &Description) -> Result<bool> {
    let stored = lock(tx, workspace, id).await?;
    if new.version < stored.compacted || new.version > stored.last {
        return Err(StoreError::Invalid("version".into()));
    }
    let doc = stored.at(i64::MAX)?;
    let current = doc.markdown();
    // Already so, as when a request is sent again: merging it once more would write its text twice.
    if current == new.text {
        return Ok(false);
    }
    let update = stored.at(new.version)?.set_markdown(&new.text);
    doc.apply(&update).map_err(StoreError::backend)?;
    if doc.markdown() == current {
        return Ok(false);
    }
    stored.add(tx, &doc, &update).await?;
    Ok(true)
}

struct Stored {
    id: DocumentId,
    state: Vec<u8>,
    /// The version `state` is.
    compacted: i64,
    last: i64,
    /// What came after, with the version each one makes.
    updates: Vec<(i64, Vec<u8>)>,
}

/// Reads a document and keeps others from changing it until the end of the transaction.
async fn lock(tx: &mut PgConnection, workspace: WorkspaceId, id: DocumentId) -> Result<Stored> {
    let (state, compacted, last) = sqlx::query_as(
        "SELECT state, compacted_seq, last_seq FROM documents WHERE workspace_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(workspace.0)
    .bind(id.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    let updates = sqlx::query_as("SELECT seq, data FROM document_updates WHERE document_id = $1 ORDER BY seq")
        .bind(id.0)
        .fetch_all(tx)
        .await
        .map_err(error)?;
    Ok(Stored { id, state, compacted, last, updates })
}

impl Stored {
    /// The document as it was at a version.
    fn at(&self, version: i64) -> Result<Document> {
        let updates = self.updates.iter().filter(|(seq, _)| *seq <= version);
        merge(&self.state, updates.map(|(_, update)| update.as_slice()))
    }

    /// Writes one more update, which makes the document `doc`.
    async fn add(&self, tx: &mut PgConnection, doc: &Document, update: &[u8]) -> Result<()> {
        if self.updates.len() >= KEPT.saturating_mul(2)
            && let Some((until, _)) = self.updates.iter().rev().nth(KEPT)
        {
            sqlx::query("DELETE FROM document_updates WHERE document_id = $1 AND seq <= $2")
                .bind(self.id.0)
                .bind(until)
                .execute(&mut *tx)
                .await
                .map_err(error)?;
            sqlx::query("UPDATE documents SET state = $2, compacted_seq = $3 WHERE id = $1")
                .bind(self.id.0)
                .bind(self.at(*until)?.encode())
                .bind(until)
                .execute(&mut *tx)
                .await
                .map_err(error)?;
        }
        sqlx::query(
            "WITH d AS (UPDATE documents SET markdown = $2, last_seq = last_seq + 1, updated_at = clock_timestamp()
                        WHERE id = $1 RETURNING id, workspace_id, last_seq)
             INSERT INTO document_updates (workspace_id, document_id, seq, data)
             SELECT workspace_id, id, last_seq, $3 FROM d",
        )
        .bind(self.id.0)
        .bind(doc.markdown())
        .bind(update)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        log::written(tx, self.id).await
    }
}

fn merge<'a>(state: &'a [u8], updates: impl Iterator<Item = &'a [u8]>) -> Result<Document> {
    Document::from_updates(std::iter::once(state).chain(updates)).map_err(StoreError::backend)
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    impl Postgres {
        async fn load(&self, ws: WorkspaceId, id: DocumentId) -> Result<Vec<u8>> {
            let (updates, _) = self.updates(ws, id, -1).await?;
            Ok(merge(&[0, 0], updates.iter().map(Vec::as_slice))?.encode())
        }

        async fn apply(&self, ws: WorkspaceId, id: DocumentId, update: &[u8]) -> Result<()> {
            let mut tx = self.0.begin().await.unwrap();
            edit(&mut tx, ws, id, update).await?;
            tx.commit().await.map_err(error)
        }
    }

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
        for i in 0..KEPT * 2 + 5 {
            let update = client.set_markdown(&format!("{}{i} ", client.markdown()));
            pg.apply(ws, id, &update).await.unwrap();
        }
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM document_updates").fetch_one(&pg.0).await.unwrap();
        assert_eq!(left, 105, "the last ones are kept");
        // Someone who followed until then, or not since the updates they lack were merged.
        for (after, count) in [(205, 0), (203, 2), (100, 105), (99, 106), (-1, 106)] {
            let (updates, last) = pg.updates(ws, id, after).await.unwrap();
            assert_eq!((updates.len(), last), (count, 205), "after {after}");
        }
        pg.apply(ws, id, &client.encode()).await.unwrap();
        assert_eq!(pg.updates(ws, id, -1).await.unwrap().1, 205, "nothing new, nothing written");
        let big = client.set_markdown(&"x".repeat(SIZE_MAX));
        assert!(matches!(pg.apply(ws, id, &big).await, Err(StoreError::Invalid(what)) if what == "size"));
        client.apply(&pg.load(ws, id).await.unwrap()).unwrap();
        let client = open(&pg, ws, id).await;
        assert_eq!(pg.markdown(ws, id).await.unwrap(), client.markdown());
        assert_eq!(open(&pg, ws, id).await.markdown(), client.markdown());
    }

    #[sqlx::test]
    async fn a_text_is_merged_with_what_was_typed_since_it_was_read(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let id = pg.create(ws, "# Plan\n\nShip it.\n\nThe end.\n").await.unwrap();
        let write = async |version, text: &str| {
            let mut tx = pg.0.begin().await.unwrap();
            let done = rewrite(&mut tx, ws, id, &Description { text: text.into(), version }).await;
            tx.commit().await.unwrap();
            done
        };
        // Someone types while an agent writes from the version 0.
        let client = open(&pg, ws, id).await;
        pg.apply(ws, id, &client.set_markdown("# Plan\n\nShip it on Monday.\n\nThe end.\n")).await.unwrap();
        let written = "# Plan B\n\nShip it.\n\nThe very end.\n";
        assert!(write(0, written).await.unwrap());
        let merged = "# Plan B\n\nShip it on Monday.\n\nThe very end.\n";
        assert_eq!(pg.markdown(ws, id).await.unwrap(), merged);
        client.apply(&pg.load(ws, id).await.unwrap()).unwrap();
        assert_eq!(client.markdown(), merged);

        assert!(!write(2, merged).await.unwrap(), "nothing to change");
        assert!(write(2, "Short.").await.unwrap());
        assert!(!write(2, "Short.").await.unwrap(), "the same request, sent again");
        assert_eq!(pg.markdown(ws, id).await.unwrap(), "Short.");

        // Versions that are not there yet, or not any more.
        for _ in 0..KEPT * 2 {
            pg.apply(
                ws,
                id,
                &open(&pg, ws, id).await.set_markdown(&format!("{}.", pg.markdown(ws, id).await.unwrap())),
            )
            .await
            .unwrap();
        }
        for version in [-1, 0, 99, 204] {
            assert!(
                matches!(write(version, "x").await, Err(StoreError::Invalid(what)) if what == "version"),
                "{version}"
            );
        }
        assert!(write(100, "x").await.unwrap());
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
