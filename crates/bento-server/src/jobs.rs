use std::sync::Arc;
use std::time::Duration;

use bento_domain::ports::{ChangeLog, EventStore};
use chrono::{DateTime, TimeDelta, Utc};

use crate::config::Retention;

/// Deletes what is past its retention, at start then every hour.
pub async fn purge(changes: Arc<dyn ChangeLog>, events: Arc<dyn EventStore>, keep: Retention) {
    let mut hourly = tokio::time::interval(Duration::from_secs(3600));
    loop {
        hourly.tick().await;
        if let Some(before) = days_ago(keep.change_log_days.get()) {
            report("changes", changes.purge_before(before).await);
        }
        if let Some(before) = keep.events_days.and_then(|days| days_ago(days.get())) {
            report("events", events.purge_before(before).await);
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
