use async_trait::async_trait;
use bento_domain::ports::{ChangeLog, EventStore, Result, StoreError};
use bento_domain::{
    Change, ChangeOp, Changes, DocumentId, Event, EventId, EventSubject, MemberId, Notice, Presence, UserId, Within,
    WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgConnection;
use sqlx::postgres::PgListener;
use uuid::Uuid;

use crate::{Postgres, error};

/// Where the workspaces that change are announced.
const CHANNEL: &str = "bento_changes";
/// Where the documents people write in are.
const DOCUMENTS: &str = "bento_documents";
/// Where the people who have one open are. A message takes 8000 bytes at most.
const PRESENCE: &str = "bento_presence";
/// Wakes the runners of an agent that wait for a session.
const PENDING: &str = "bento_pending_sessions";
/// Wakes the webhook deliverers.
const DELIVERIES: &str = "bento_webhook_deliveries";
/// Where the people who signed out of a session are announced.
const SIGNED_OUT: &str = "bento_signed_out";

/// Writes an event in the transaction of the operation it tells about, and queues it for the webhooks of its workspace
/// (ADR-0020), but for what changes in someone's inbox. No actor: the server did it. No workspace: it is about the instance.
pub async fn event(
    tx: &mut PgConnection,
    workspace: impl Into<Option<WorkspaceId>>,
    actor: impl Into<Option<MemberId>>,
    name: &str,
    (subject_kind, subject_id): (&str, Uuid),
    payload: &Value,
) -> Result<()> {
    let queued = sqlx::query(
        "WITH e AS (
             INSERT INTO events (id, workspace_id, occurred_at, actor_id, name, subject_kind, subject_id, payload)
             VALUES ($1, $2, now(), $3, $4, $5, $6, $7) RETURNING *)
         INSERT INTO webhook_deliveries (id, webhook_id, event_id, event_name, body)
         SELECT gen_random_uuid(), w.id, e.id, e.name, jsonb_build_object(
             'id', e.id, 'name', e.name, 'occurred_at', e.occurred_at, 'workspace', e.workspace_id, 'actor', e.actor_id,
             'subject', jsonb_build_object('kind', e.subject_kind, 'id', e.subject_id), 'payload', e.payload)
         FROM e JOIN webhooks w ON w.workspace_id = e.workspace_id
         WHERE w.enabled AND e.name NOT LIKE 'notification.%'
           -- The steps of agents are many: only sent to the webhooks that name them.
           AND (e.name = ANY(w.event_names) OR (cardinality(w.event_names) = 0 AND e.name <> 'agent_session.step'))",
    )
    .bind(EventId::new().0)
    .bind(workspace.into().map(|workspace| workspace.0))
    .bind(actor.into().map(|actor| actor.0))
    .bind(name)
    .bind(subject_kind)
    .bind(subject_id)
    .bind(payload)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if queued.rows_affected() > 0 {
        notify(tx, DELIVERIES, String::new()).await?;
    }
    Ok(())
}

/// Writes a change. Call it last: it locks the workspace's counter until the commit, which is
/// what makes numbers appear to readers in order.
pub async fn change(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    (entity, entity_id): (&str, Uuid),
    op: ChangeOp,
    payload: &Value,
) -> Result<()> {
    sqlx::query(
        "WITH next AS (UPDATE workspaces SET change_seq = change_seq + 1 WHERE id = $1 RETURNING change_seq)
         INSERT INTO change_log (workspace_id, seq, entity, entity_id, op, payload)
         SELECT $1, change_seq, $2, $3, $4, $5 FROM next",
    )
    .bind(workspace.0)
    .bind(entity)
    .bind(entity_id)
    .bind(match op {
        ChangeOp::Upsert => "upsert",
        ChangeOp::Delete => "delete",
    })
    .bind(payload)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    notify(tx, CHANNEL, workspace.to_string()).await
}

/// Tells the servers that someone wrote in a document.
pub async fn written(tx: &mut PgConnection, document: DocumentId) -> Result<()> {
    notify(tx, DOCUMENTS, document.to_string()).await
}

/// Tells the servers that a session of `agent` waits for a runner.
pub async fn pending(tx: &mut PgConnection, agent: MemberId) -> Result<()> {
    notify(tx, PENDING, agent.to_string()).await
}

/// Tells the servers that a session of `user` was closed.
pub async fn signed_out(tx: &mut PgConnection, user: Uuid) -> Result<()> {
    notify(tx, SIGNED_OUT, user.to_string()).await
}

/// Postgres sends it at the commit, once if it is the same.
async fn notify(tx: &mut PgConnection, channel: &str, message: String) -> Result<()> {
    sqlx::query("SELECT pg_notify($1, $2)").bind(channel).bind(message).execute(tx).await.map_err(error)?;
    Ok(())
}

async fn last(tx: &mut PgConnection, workspace: WorkspaceId) -> Result<i64> {
    sqlx::query_scalar("SELECT change_seq FROM workspaces WHERE id = $1")
        .bind(workspace.0)
        .fetch_one(tx)
        .await
        .map_err(error)
}

#[async_trait]
impl ChangeLog for Postgres {
    async fn since(&self, workspace: WorkspaceId, seq: i64, limit: u16) -> Result<Changes> {
        let mut tx = self.tenant(workspace).await?;
        // The counter first: a change committed between the two reads then only adds rows.
        let last = last(&mut tx, workspace).await?;
        let rows: Vec<(i64, String, Uuid, String, Value)> = sqlx::query_as(
            "SELECT seq, entity, entity_id, op, payload FROM change_log
             WHERE workspace_id = $1 AND seq > $2 ORDER BY seq LIMIT $3",
        )
        .bind(workspace.0)
        .bind(seq)
        .bind(i64::from(limit))
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;

        // A number from the future is a client that outlived a restored backup.
        let reachable = match rows.first() {
            Some(first) => first.0 == seq.saturating_add(1),
            None => seq == last,
        };
        if !reachable {
            return Ok(Changes::Expired);
        }
        let changes = rows.into_iter().map(|(seq, entity, entity_id, op, payload)| {
            let op = match op.as_str() {
                "upsert" => ChangeOp::Upsert,
                "delete" => ChangeOp::Delete,
                other => return Err(StoreError::backend(format!("unknown change op {other}"))),
            };
            Ok(Change { seq, entity, entity_id, op, payload })
        });
        Ok(Changes::Next(changes.collect::<Result<_>>()?))
    }

    async fn last(&self, workspace: WorkspaceId) -> Result<i64> {
        last(&mut *self.tenant(workspace).await?, workspace).await
    }

    async fn tell(&self, presence: &Presence) -> Result<()> {
        let message = serde_json::to_string(presence).map_err(StoreError::backend)?;
        notify(&mut *self.everywhere().acquire().await.map_err(error)?, PRESENCE, message).await
    }

    async fn watch(&self, heard: &(dyn Fn(Notice) + Send + Sync)) -> Result<()> {
        let mut listener = PgListener::connect_with(self.everywhere()).await.map_err(error)?;
        listener.listen_all([CHANNEL, DOCUMENTS, PRESENCE, PENDING, DELIVERIES, SIGNED_OUT]).await.map_err(error)?;
        heard(Notice::Missed);
        loop {
            // None: the connection was lost, and is open again.
            let told = listener.try_recv().await.map_err(error)?;
            let notice = told.and_then(|told| {
                let message = told.payload();
                Some(match told.channel() {
                    PRESENCE => Notice::Presence(serde_json::from_str(message).ok()?),
                    DOCUMENTS => Notice::Document(DocumentId(message.parse().ok()?)),
                    PENDING => Notice::Pending(MemberId(message.parse().ok()?)),
                    DELIVERIES => Notice::Deliveries,
                    SIGNED_OUT => Notice::SignedOut(UserId(message.parse().ok()?)),
                    _ => Notice::Workspace(WorkspaceId(message.parse().ok()?)),
                })
            });
            heard(notice.unwrap_or(Notice::Missed));
        }
    }

    async fn purge_before(&self, before: DateTime<Utc>) -> Result<u64> {
        let delete = "DELETE FROM change_log WHERE (workspace_id, seq) IN
             (SELECT workspace_id, seq FROM change_log WHERE created_at < $1 ORDER BY created_at, seq LIMIT $2)";
        crate::purge(self.everywhere(), delete, before).await
    }
}

type EventRow = (Uuid, DateTime<Utc>, String, Option<Uuid>, String, Uuid, Value);

fn event_of((id, occurred_at, name, actor, kind, subject, payload): EventRow) -> Event {
    Event {
        id: EventId(id),
        occurred_at,
        name,
        actor: actor.map(MemberId),
        subject: EventSubject { kind, id: subject },
        payload,
    }
}

#[async_trait]
impl EventStore for Postgres {
    async fn about(
        &self,
        workspace: WorkspaceId,
        subject: Uuid,
        after: Option<EventId>,
        limit: u16,
    ) -> Result<Vec<Event>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<EventRow> = sqlx::query_as(
            "SELECT id, occurred_at, name, actor_id, subject_kind, subject_id, payload FROM events
             WHERE workspace_id = $1 AND subject_id = $2 AND id > $3 ORDER BY id LIMIT $4",
        )
        .bind(workspace.0)
        .bind(subject)
        .bind(after.map_or(Uuid::nil(), |id| id.0))
        .bind(i64::from(limit))
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        Ok(rows.into_iter().map(event_of).collect())
    }

    async fn before(
        &self,
        workspace: WorkspaceId,
        subject: Uuid,
        before: Option<EventId>,
        limit: u16,
    ) -> Result<Vec<Event>> {
        let mut tx = self.tenant(workspace).await?;
        let mut rows: Vec<EventRow> = sqlx::query_as(
            "SELECT id, occurred_at, name, actor_id, subject_kind, subject_id, payload FROM events
             WHERE workspace_id = $1 AND subject_id = $2 AND ($3::uuid IS NULL OR id < $3) ORDER BY id DESC LIMIT $4",
        )
        .bind(workspace.0)
        .bind(subject)
        .bind(before.map(|id| id.0))
        .bind(i64::from(limit))
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.reverse();
        Ok(rows.into_iter().map(event_of).collect())
    }

    async fn issue_history(
        &self,
        workspace: WorkspaceId,
        within: Within,
        since: Option<DateTime<Utc>>,
    ) -> Result<Vec<Event>> {
        let mut tx = self.tenant(workspace).await?;
        let (field, id) = within.field();
        // shortcut: reads every issue event of the workspace, indexed by workspace only; an index on the fields, or
        // ClickHouse (ADR-0004), when a workspace has millions of them.
        let rows: Vec<EventRow> = sqlx::query_as(
            "SELECT id, occurred_at, name, actor_id, subject_kind, subject_id, payload FROM events
             WHERE workspace_id = $1 AND (name = 'workflow_state.deleted' OR subject_kind = 'issue'
               AND subject_id IN (SELECT subject_id FROM events WHERE workspace_id = $1 AND subject_kind = 'issue'
                   AND (payload->>$2 = $3 OR payload->'after'->>$2 = $3 OR payload->'before'->>$2 = $3))
               AND ($4::timestamptz IS NULL OR subject_id IN (SELECT subject_id FROM events
                   WHERE workspace_id = $1 AND subject_kind = 'issue' AND occurred_at >= $4)))
             ORDER BY occurred_at, id",
        )
        .bind(workspace.0)
        .bind(field)
        .bind(id.to_string())
        .bind(since)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        Ok(rows.into_iter().map(event_of).collect())
    }

    async fn purge_before(&self, before: DateTime<Utc>) -> Result<u64> {
        let delete = "DELETE FROM events WHERE id IN
             (SELECT id FROM events WHERE occurred_at < $1 ORDER BY occurred_at LIMIT $2)";
        crate::purge(self.everywhere(), delete, before).await
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;
    use bento_domain::Sign;

    async fn write(pg: &Postgres, ws: WorkspaceId, n: usize) {
        for _ in 0..n {
            let mut tx = pg.0.begin().await.unwrap();
            change(&mut tx, ws, ("issue", Uuid::now_v7()), ChangeOp::Delete, &json!({})).await.unwrap();
            tx.commit().await.unwrap();
        }
    }

    fn days_from_now(days: i64) -> DateTime<Utc> {
        Utc::now().checked_add_signed(chrono::TimeDelta::days(days)).unwrap()
    }

    fn seqs(changes: Changes) -> Vec<i64> {
        match changes {
            Changes::Next(list) => list.iter().map(|c| c.seq).collect(),
            Changes::Expired => panic!("expired"),
        }
    }

    #[sqlx::test]
    async fn clients_catch_up_in_order(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        write(&pg, ws, 3).await;
        // 1 is the team created with the workspace.
        assert_eq!(seqs(pg.since(ws, 0, 100).await.unwrap()), [1, 2, 3, 4]);
        assert_eq!(seqs(pg.since(ws, 1, 2).await.unwrap()), [2, 3]);
        assert_eq!(seqs(pg.since(ws, 4, 100).await.unwrap()), [0i64; 0]);
        assert_eq!(pg.since(ws, 9, 100).await.unwrap(), Changes::Expired);
    }

    #[sqlx::test]
    async fn a_change_is_heard_once_committed(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
        let heard = move |notice| tell.send(notice).unwrap();
        let check = async {
            assert_eq!(told.recv().await.unwrap(), Notice::Missed, "listening");
            let mut tx = pg.0.begin().await.unwrap();
            change(&mut tx, ws, ("issue", Uuid::now_v7()), ChangeOp::Delete, &json!({})).await.unwrap();
            assert!(told.try_recv().is_err());
            tx.commit().await.unwrap();
            assert_eq!(told.recv().await.unwrap(), Notice::Workspace(ws));
            let document = DocumentId::new();
            written(&mut pg.0.acquire().await.unwrap(), document).await.unwrap();
            assert_eq!(told.recv().await.unwrap(), Notice::Document(document));
            assert_eq!(pg.last(ws).await.unwrap(), 2);

            // The largest a server lets through: names take 255 characters.
            let presence = Presence {
                document,
                connection: Uuid::now_v7(),
                member: MemberId(Uuid::now_v7()),
                name: "\u{1f371}".repeat(255),
                sign: Sign::Here(Some((vec![255; 64], vec![255; 64]))),
            };
            pg.tell(&presence).await.unwrap();
            assert_eq!(told.recv().await.unwrap(), Notice::Presence(Box::new(presence)));
        };
        tokio::select! {
            stopped = pg.watch(&heard) => panic!("{stopped:?}"),
            () = check => {}
        }
    }

    #[sqlx::test]
    async fn concurrent_writers_leave_no_gap(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        tokio::join!(write(&pg, ws, 20), write(&pg, ws, 20), write(&pg, ws, 20));
        assert_eq!(seqs(pg.since(ws, 1, 100).await.unwrap()), (2..=61).collect::<Vec<i64>>());
    }

    #[sqlx::test]
    async fn a_client_older_than_the_log_must_reload(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        write(&pg, ws, 2).await;
        sqlx::query("UPDATE change_log SET created_at = now() - interval '40 days' WHERE seq <= 2")
            .execute(&pg.0)
            .await
            .unwrap();
        let before = days_from_now(-30);
        assert_eq!(ChangeLog::purge_before(&pg, before).await.unwrap(), 2);
        assert_eq!(pg.since(ws, 0, 100).await.unwrap(), Changes::Expired);
        assert_eq!(seqs(pg.since(ws, 2, 100).await.unwrap()), [3]);

        // Everything purged: only an up-to-date client may go on.
        ChangeLog::purge_before(&pg, days_from_now(1)).await.unwrap();
        assert_eq!(pg.since(ws, 2, 100).await.unwrap(), Changes::Expired);
        assert_eq!(seqs(pg.since(ws, 3, 100).await.unwrap()), [0i64; 0]);
    }

    #[sqlx::test]
    async fn events_are_read_by_subject_and_workspace(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let team: Uuid = sqlx::query_scalar("SELECT id FROM teams").fetch_one(&pg.0).await.unwrap();
        let events = pg.about(ws, team, None, 10).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].name, "team.created");
        assert!(pg.about(ws, team, Some(events[0].id), 10).await.unwrap().is_empty());
        assert!(pg.about(WorkspaceId::new(), team, None, 10).await.unwrap().is_empty());
        assert_eq!(EventStore::purge_before(&pg, days_from_now(1)).await.unwrap(), 1);
    }
}
