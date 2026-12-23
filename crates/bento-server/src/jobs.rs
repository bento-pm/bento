use std::sync::Arc;
use std::time::Duration;

use actix_web::web::Data;
use bento_domain::ports::{ChangeLog, EventStore, WebhookStore};
use chrono::{DateTime, TimeDelta, Utc};

use crate::Stores;
use crate::config::Retention;
use crate::storage::Storage;

const TRASH_DAYS: u16 = 30;
const DELIVERY_DAYS: u16 = 30;

/// Deletes what is past its retention, at start then every hour.
pub async fn purge(
    changes: Arc<dyn ChangeLog>,
    events: Arc<dyn EventStore>,
    webhooks: Arc<dyn WebhookStore>,
    keep: Retention,
) {
    let mut hourly = tokio::time::interval(Duration::from_secs(3600));
    loop {
        hourly.tick().await;
        if let Some(before) = days_ago(keep.change_log_days.get()) {
            report("changes", changes.purge_before(before).await);
        }
        if let Some(before) = keep.events_days.and_then(|days| days_ago(days.get())) {
            report("events", events.purge_before(before).await);
        }
        if let Some(before) = days_ago(DELIVERY_DAYS) {
            report("webhook deliveries", webhooks.purge_deliveries_before(before).await);
        }
    }
}

/// Deletes for good what stayed in the trash too long, at start then every hour.
pub async fn empty_trash(stores: Data<Stores>, files: Data<Storage>) {
    let mut hourly = tokio::time::interval(Duration::from_secs(3600));
    loop {
        hourly.tick().await;
        let Some(before) = days_ago(TRASH_DAYS) else { continue };
        let mut total = 0u64;
        let result = loop {
            match stores.issues.purge_trash(before).await {
                Ok(purged) if purged.issues == 0 => break Ok(total),
                Ok(purged) => {
                    total = total.saturating_add(u64::try_from(purged.issues).unwrap_or(u64::MAX));
                    for key in &purged.files {
                        files.delete(key).await;
                    }
                }
                Err(e) => break Err(e),
            }
        };
        report("trashed issues", result);
    }
}

/// Plans the cycles ahead and ends those that are over, at start then every minute: cycles end at midnight, and
/// an ending that failed is tried again a minute later.
pub async fn roll_cycles(stores: Data<Stores>) {
    let mut each_minute = tokio::time::interval(Duration::from_secs(60));
    loop {
        each_minute.tick().await;
        match stores.cycles.roll(Utc::now()).await {
            Ok(0) => {}
            Ok(n) => tracing::info!("ended {n} cycles, their unfinished issues went to the next ones"),
            Err(e) => tracing::error!(error = ?e, "cannot roll the cycles, next try in a minute"),
        }
    }
}

fn days_ago(days: u16) -> Option<DateTime<Utc>> {
    Utc::now().checked_sub_signed(TimeDelta::days(days.into()))
}

fn report(what: &str, result: bento_domain::ports::Result<u64>) {
    match result {
        Ok(0) => {}
        Ok(n) => tracing::info!("purged {n} old {what}"),
        Err(e) => tracing::error!(error = ?e, "cannot purge old {what}, next try in an hour"),
    }
}

/// Takes back the sessions whose runner stopped calling, every 15 seconds.
pub async fn release_sessions(stores: Data<Stores>) {
    let mut every = tokio::time::interval(Duration::from_secs(15));
    loop {
        every.tick().await;
        match stores.sessions.release_expired(crate::api::agent_sessions::CLAIMS_MAX).await {
            Ok(0) => {}
            Ok(n) => tracing::info!("took back {n} agent sessions whose runner stopped calling"),
            Err(e) => tracing::warn!("could not take back agent sessions: {e}"),
        }
    }
}
