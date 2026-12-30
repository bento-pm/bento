use async_trait::async_trait;
use bento_domain::ports::{Result, StoreError, WebhookStore};
use bento_domain::{
    Delivery, DeliveryStatus, DueDelivery, EventId, MemberId, NewWebhook, Outcome, Webhook, WebhookDeliveryId,
    WebhookId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Postgres, error, log};

type DeliveryRow =
    (Uuid, Uuid, String, String, i16, DateTime<Utc>, Option<DateTime<Utc>>, DateTime<Utc>, Option<i16>, Option<String>);

fn status(name: &str) -> Result<DeliveryStatus> {
    match name {
        "pending" => Ok(DeliveryStatus::Pending),
        "delivered" => Ok(DeliveryStatus::Delivered),
        "failed" => Ok(DeliveryStatus::Failed),
        other => Err(StoreError::backend(format!("unknown delivery status {other}"))),
    }
}

/// Counts and HTTP statuses are small and positive: anything else reads as none.
fn small(n: Option<i16>) -> Option<u16> {
    n.and_then(|n| u16::try_from(n).ok())
}

#[async_trait]
impl WebhookStore for Postgres {
    async fn webhooks(&self, workspace: WorkspaceId) -> Result<Vec<Webhook>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<(Uuid, String, Vec<String>, DateTime<Utc>)> = sqlx::query_as(
            "SELECT id, url, event_names, created_at FROM webhooks WHERE workspace_id = $1 ORDER BY id DESC",
        )
        .bind(workspace.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        Ok(rows
            .into_iter()
            .map(|(id, url, event_names, created_at)| Webhook { id: WebhookId(id), url, event_names, created_at })
            .collect())
    }

    async fn add_webhook(&self, workspace: WorkspaceId, by: MemberId, hook: &NewWebhook) -> Result<WebhookId> {
        let id = WebhookId::new();
        let mut tx = self.tenant(workspace).await?;
        sqlx::query(
            "INSERT INTO webhooks (id, workspace_id, url, sealed_secret, event_names) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(&hook.url)
        .bind(&hook.sealed_secret)
        .bind(&hook.event_names)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        // The webhook hears of itself first: its first delivery tells whether it is reached.
        let payload = json!({ "url": hook.url, "event_names": hook.event_names });
        log::event(&mut tx, workspace, by, "webhook.created", ("webhook", id.0), &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn delete_webhook(&self, workspace: WorkspaceId, by: MemberId, hook: WebhookId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let url: String = sqlx::query_scalar("DELETE FROM webhooks WHERE workspace_id = $1 AND id = $2 RETURNING url")
            .bind(workspace.0)
            .bind(hook.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
        log::event(&mut tx, workspace, by, "webhook.deleted", ("webhook", hook.0), &json!({ "url": url })).await?;
        tx.commit().await.map_err(error)
    }

    async fn deliveries(&self, workspace: WorkspaceId, hook: WebhookId, limit: u16) -> Result<Vec<Delivery>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<DeliveryRow> = sqlx::query_as(
            "SELECT d.id, d.event_id, d.event_name, d.status, d.attempts, d.created_at, d.last_attempt_at,
                        d.next_attempt_at, d.response_status, d.error
                 FROM webhook_deliveries d JOIN webhooks w ON w.id = d.webhook_id
                 WHERE w.workspace_id = $1 AND w.id = $2 ORDER BY d.created_at DESC, d.event_id DESC LIMIT $3",
        )
        .bind(workspace.0)
        .bind(hook.0)
        .bind(i64::from(limit))
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter().map(delivery).collect()
    }

    async fn take_due(&self, limit: u16, lease: u16) -> Result<Vec<DueDelivery>> {
        let rows: Vec<(Uuid, String, Vec<u8>, String, i16, Value)> = sqlx::query_as(
            "UPDATE webhook_deliveries d SET next_attempt_at = now() + make_interval(secs => $2)
             FROM webhooks w
             WHERE w.id = d.webhook_id AND d.id IN (
                 SELECT id FROM webhook_deliveries WHERE status = 'pending' AND next_attempt_at <= now()
                 ORDER BY next_attempt_at LIMIT $1 FOR UPDATE SKIP LOCKED)
             RETURNING d.id, w.url, w.sealed_secret, d.event_name, d.attempts, d.body",
        )
        .bind(i64::from(limit))
        .bind(f64::from(lease))
        .fetch_all(self.everywhere())
        .await
        .map_err(error)?;
        Ok(rows
            .into_iter()
            .map(|(id, url, sealed_secret, event_name, attempts, body)| DueDelivery {
                id: WebhookDeliveryId(id),
                url,
                sealed_secret,
                event_name,
                attempts: small(Some(attempts)).unwrap_or(0),
                body,
            })
            .collect())
    }

    async fn record(&self, delivery: WebhookDeliveryId, outcome: &Outcome) -> Result<()> {
        sqlx::query(
            "UPDATE webhook_deliveries SET attempts = attempts + 1, last_attempt_at = now(), response_status = $2,
                    error = $3, next_attempt_at = COALESCE($4, next_attempt_at),
                    status = CASE WHEN $3 IS NULL THEN 'delivered' WHEN $4 IS NULL THEN 'failed' ELSE 'pending' END
             WHERE id = $1",
        )
        .bind(delivery.0)
        .bind(outcome.response_status.and_then(|s| i16::try_from(s).ok()))
        .bind(&outcome.error)
        .bind(outcome.retry_at)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        Ok(())
    }

    async fn next_due(&self) -> Result<Option<DateTime<Utc>>> {
        sqlx::query_scalar("SELECT min(next_attempt_at) FROM webhook_deliveries WHERE status = 'pending'")
            .fetch_one(self.everywhere())
            .await
            .map_err(error)
    }

    async fn purge_deliveries_before(&self, before: DateTime<Utc>) -> Result<u64> {
        sqlx::query("DELETE FROM webhook_deliveries WHERE status <> 'pending' AND created_at < $1")
            .bind(before)
            .execute(self.everywhere())
            .await
            .map(|done| done.rows_affected())
            .map_err(error)
    }
}

fn delivery(row: DeliveryRow) -> Result<Delivery> {
    let (id, event, event_name, state, attempts, created_at, last_attempt_at, next_attempt_at, response, error) = row;
    let status = status(&state)?;
    Ok(Delivery {
        id: WebhookDeliveryId(id),
        event: EventId(event),
        event_name,
        status,
        attempts: small(Some(attempts)).unwrap_or(0),
        created_at,
        last_attempt_at,
        next_attempt_at: (status == DeliveryStatus::Pending).then_some(next_attempt_at),
        response_status: small(response),
        error,
    })
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    fn new(event_names: &[&str]) -> NewWebhook {
        NewWebhook {
            url: "https://example.com/hook".into(),
            event_names: event_names.iter().map(|&name| name.to_owned()).collect(),
            sealed_secret: vec![1, 2, 3],
        }
    }

    async fn admin(pg: &Postgres, workspace: WorkspaceId) -> MemberId {
        use bento_domain::ports::MemberStore;
        pg.members(workspace).await.unwrap().remove(0).id
    }

    async fn event(pg: &Postgres, workspace: WorkspaceId, name: &str) {
        let mut tx = pg.0.begin().await.unwrap();
        log::event(&mut tx, workspace, None, name, ("issue", Uuid::now_v7()), &json!({ "title": "Hi" })).await.unwrap();
        tx.commit().await.unwrap();
    }

    #[sqlx::test]
    async fn an_event_is_queued_for_the_webhooks_that_want_it(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let by = admin(&pg, workspace).await;
        let all = pg.add_webhook(workspace, by, &new(&[])).await.unwrap();
        let some = pg.add_webhook(workspace, by, &new(&["issue.deleted"])).await.unwrap();
        event(&pg, workspace, "issue.created").await;
        event(&pg, workspace, "issue.deleted").await;
        event(&pg, workspace, "notification.archived").await;

        let names = async |hook| {
            let list = pg.deliveries(workspace, hook, 50).await.unwrap();
            list.into_iter().map(|d| d.event_name).collect::<Vec<_>>()
        };
        // Each hears of itself, the first of the second too.
        assert_eq!(names(all).await, ["issue.deleted", "issue.created", "webhook.created", "webhook.created"]);
        assert_eq!(names(some).await, ["issue.deleted"]);
        let body =
            &pg.take_due(50, 60).await.unwrap().into_iter().find(|d| d.event_name == "issue.created").unwrap().body;
        assert_eq!(body["payload"]["title"], "Hi");
        assert_eq!(body["workspace"], json!(workspace.0));
        assert_eq!(body["subject"]["kind"], "issue");
        assert!(pg.deliveries(WorkspaceId::new(), all, 50).await.unwrap().is_empty(), "another workspace");
    }

    #[sqlx::test]
    async fn a_delivery_is_taken_once_tried_again_then_given_up(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let by = admin(&pg, workspace).await;
        let hook = pg.add_webhook(workspace, by, &new(&["issue.created"])).await.unwrap();
        event(&pg, workspace, "issue.created").await;

        assert!(pg.next_due().await.unwrap().unwrap() <= Utc::now());
        let due = pg.take_due(10, 60).await.unwrap();
        assert_eq!(due.len(), 1);
        assert!(pg.next_due().await.unwrap().unwrap() > Utc::now(), "at the end of the lease");
        assert_eq!(
            (due[0].url.as_str(), due[0].sealed_secret.as_slice()),
            ("https://example.com/hook", &[1u8, 2, 3][..])
        );
        assert!(pg.take_due(10, 60).await.unwrap().is_empty(), "taken");

        let soon = Utc::now().checked_sub_signed(TimeDelta::seconds(1)).unwrap();
        let failed = Outcome { response_status: Some(500), error: Some("HTTP 500".into()), retry_at: Some(soon) };
        pg.record(due[0].id, &failed).await.unwrap();
        let again = pg.take_due(10, 60).await.unwrap();
        assert_eq!(again[0].attempts, 1);
        pg.record(again[0].id, &Outcome { retry_at: None, ..failed }).await.unwrap();
        let [last] = pg.deliveries(workspace, hook, 50).await.unwrap().try_into().unwrap();
        assert_eq!((last.status, last.attempts, last.response_status), (DeliveryStatus::Failed, 2, Some(500)));
        assert_eq!(last.next_attempt_at, None);

        event(&pg, workspace, "issue.created").await;
        let due = pg.take_due(10, 60).await.unwrap();
        pg.record(due[0].id, &Outcome { response_status: Some(204), error: None, retry_at: None }).await.unwrap();
        let statuses: Vec<_> = pg.deliveries(workspace, hook, 50).await.unwrap().iter().map(|d| d.status).collect();
        assert_eq!(statuses, [DeliveryStatus::Delivered, DeliveryStatus::Failed]);
        let mut counted = bento_domain::ports::InstanceStore::gauges(&pg).await.unwrap().webhook_deliveries;
        counted.sort();
        assert_eq!(counted, [("delivered".to_owned(), 1), ("failed".to_owned(), 1)]);

        assert_eq!(
            pg.purge_deliveries_before(Utc::now().checked_add_signed(TimeDelta::seconds(1)).unwrap()).await.unwrap(),
            2
        );
        pg.delete_webhook(workspace, by, hook).await.unwrap();
        assert!(pg.webhooks(workspace).await.unwrap().is_empty());
        assert!(matches!(pg.delete_webhook(workspace, by, hook).await, Err(StoreError::NotFound)));
        let names: Vec<String> =
            sqlx::query_scalar("SELECT name FROM events WHERE subject_kind = 'webhook' ORDER BY id")
                .fetch_all(&pg.0)
                .await
                .unwrap();
        assert_eq!(names, ["webhook.created", "webhook.deleted"]);
    }

    #[sqlx::test]
    async fn a_queued_delivery_wakes_the_deliverers(pool: PgPool) {
        use bento_domain::Notice;
        use bento_domain::ports::ChangeLog;
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let by = admin(&pg, workspace).await;
        let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
        let heard = move |notice| tell.send(notice).unwrap();
        let check = async {
            assert_eq!(told.recv().await.unwrap(), Notice::Missed, "listening");
            // The webhook hears of itself.
            pg.add_webhook(workspace, by, &new(&[])).await.unwrap();
            while told.recv().await.unwrap() != Notice::Deliveries {}
        };
        tokio::select! {
            stopped = pg.watch(&heard) => panic!("{stopped:?}"),
            () = check => {}
        }
    }
}
