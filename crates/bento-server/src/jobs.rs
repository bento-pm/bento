use std::sync::Arc;
use std::time::Duration;

use actix_web::web::Data;
use bento_domain::ports::{RecurringTaskStore, StoreError};
use bento_domain::{RecurringTask, RecurringTaskDetails, Trigger};
use chrono::{DateTime, TimeDelta, Utc};

use crate::Stores;
use crate::config::Retention;
use crate::mail::Mail;
use crate::storage::Storage;

const TRASH_DAYS: u16 = 30;
const DELIVERY_DAYS: u16 = 30;
const ARCHIVED_NOTIFICATION_DAYS: u16 = 90;
const RECURRING_BATCH: u16 = 50;
/// A task that failed is taken again when its lease ends, not at each pass (ADR-0015).
const RECURRING_LEASE_SECONDS: u16 = 60;

/// Deletes what is past its retention, at start then every hour.
pub async fn purge(stores: Data<Stores>, files: Data<Storage>, keep: Retention) {
    let mut hourly = tokio::time::interval(Duration::from_secs(3600));
    loop {
        hourly.tick().await;
        if let Some(before) = days_ago(keep.change_log_days.get()) {
            report("changes", stores.changes.purge_before(before).await);
        }
        if let Some(before) = days_ago(keep.events_days.get()) {
            report("events", stores.events.purge_before(before).await);
        }
        if let Some(before) = days_ago(DELIVERY_DAYS) {
            report("webhook deliveries", stores.webhooks.purge_deliveries_before(before).await);
        }
        report("expired sessions", stores.accounts.purge_sessions(Utc::now()).await);
        report("expired invitations", stores.members.purge_invitations(Utc::now()).await);
        report("expired sign-ups", stores.accounts.purge_sign_ups(Utc::now()).await);
        if let Some(before) = days_ago(ARCHIVED_NOTIFICATION_DAYS) {
            report("archived notifications", stores.inbox.purge_archived(before).await);
        }
        match stores.exports.purge_exports(Utc::now()).await {
            Ok(keys) => {
                for key in &keys {
                    files.delete(key).await;
                }
                report("exports", Ok(u64::try_from(keys.len()).unwrap_or(u64::MAX)));
            }
            Err(e) => report("exports", Err(e)),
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

/// Tells of the deadlines near and missed, every minute (#66).
pub async fn alert_slas(stores: Data<Stores>) {
    let mut each_minute = tokio::time::interval(Duration::from_secs(60));
    loop {
        each_minute.tick().await;
        match stores.issues.alert_slas(Utc::now()).await {
            Ok(0) => {}
            Ok(n) => tracing::info!("told of {n} deadlines near or missed"),
            Err(e) => tracing::error!(error = ?e, "cannot tell of the deadlines, next try in a minute"),
        }
    }
}

/// Puts back in the inboxes what was snoozed until now, every minute (ADR-0058).
pub async fn wake_snoozed(stores: Data<Stores>) {
    let mut each_minute = tokio::time::interval(Duration::from_secs(60));
    loop {
        each_minute.tick().await;
        match stores.inbox.wake(Utc::now()).await {
            Ok(0) => {}
            Ok(n) => tracing::info!("{n} snoozed notifications came back"),
            Err(e) => tracing::error!(error = ?e, "cannot wake the snoozed notifications, next try in a minute"),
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

/// Sends by email what landed in the inboxes, every minute, when the server sends email (#244).
pub async fn mail_notifications(stores: Data<Stores>, mail: Data<Mail>) {
    let mut each_minute = tokio::time::interval(Duration::from_secs(60));
    loop {
        each_minute.tick().await;
        let Some(mailer) = mail.mailer() else { continue };
        match crate::notify_mail::send_due(stores.inbox.as_ref(), mailer.as_ref(), Utc::now()).await {
            Ok(0) => {}
            Ok(n) => tracing::info!("sent {n} emails of notifications"),
            Err(e) => tracing::error!(error = ?e, "cannot send the emails of notifications, next try in a minute"),
        }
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

/// Reads the manifests of the extensions again, each once a day (#284). At most ten a minute, one after the other.
pub async fn read_extensions(stores: Data<Stores>) {
    let mut each_minute = tokio::time::interval(Duration::from_secs(60));
    loop {
        each_minute.tick().await;
        let due = match stores.extensions.extensions_to_read(10).await {
            Ok(due) => due,
            Err(e) => {
                tracing::error!(error = ?e, "cannot read the extensions, next try in a minute");
                continue;
            }
        };
        for extension in &due {
            match crate::api::extensions::reread(&stores, extension, None).await {
                // Removed in between.
                Ok(()) | Err(StoreError::NotFound) => {}
                Err(e) => tracing::error!(error = ?e, "cannot keep the manifest of an extension, next try in a day"),
            }
        }
    }
}

/// Creates the issues of the recurring tasks that are due, every 30 seconds (ADR-0015).
pub async fn fire_recurring(tasks: Arc<dyn RecurringTaskStore>) {
    let mut every = tokio::time::interval(Duration::from_secs(30));
    loop {
        every.tick().await;
        fire_due(tasks.as_ref()).await;
    }
}

async fn fire_due(tasks: &dyn RecurringTaskStore) {
    loop {
        let due = match tasks.take_due(RECURRING_BATCH, RECURRING_LEASE_SECONDS).await {
            Ok(due) => due,
            Err(e) => return tracing::error!(error = ?e, "cannot read the due recurring tasks, next try in 30 seconds"),
        };
        for task in &due {
            fire_one(tasks, task).await;
        }
        if due.len() < usize::from(RECURRING_BATCH) {
            return;
        }
    }
}

async fn fire_one(tasks: &dyn RecurringTaskStore, task: &RecurringTask) {
    // From now, not from the missed tick: after a downtime it fires once.
    let Ok(next) = task.details.schedule.next_after(Utc::now()) else { return pause(tasks, task).await };
    match tasks.fire(task.workspace, None, task.id, Trigger::Schedule(next)).await {
        Ok(fired) => {
            crate::metrics::recurring_run(true);
            tracing::info!(
                task = %task.id.0, created = fired.created.len(), skipped = fired.skipped.len(), "fired a recurring task"
            );
        }
        Err(StoreError::Conflict(why)) if why == "not_due" => {
            tracing::debug!(task = %task.id.0, "a recurring task was fired by another server");
        }
        Err(e) => {
            crate::metrics::recurring_run(false);
            tracing::error!(
                task = %task.id.0, error = ?e, "cannot fire a recurring task, next try when its lease ends in a minute"
            );
        }
    }
}

/// Its schedule has no run left (or no longer reads): paused, by no one, so that it is not taken again.
async fn pause(tasks: &dyn RecurringTaskStore, task: &RecurringTask) {
    let paused = RecurringTaskDetails { paused: true, ..task.details.clone() };
    match tasks.change_recurring_task(task.workspace, (None, false), task.id, &paused, Utc::now()).await {
        Ok(()) => tracing::warn!(task = %task.id.0, "a recurring task has no run left, it was paused"),
        Err(e) => tracing::error!(task = %task.id.0, error = ?e, "cannot pause a recurring task with no run left"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use bento_domain::ports::Result;
    use bento_domain::{Fired, IssueId, IssueTemplate, MemberId, RecurringTaskId, Schedule, TeamId, WorkspaceId};

    use super::*;

    /// Hands its tasks out once, and records what the job asks of it.
    #[derive(Default)]
    struct Tasks {
        due: Mutex<Vec<RecurringTask>>,
        failing: Vec<RecurringTaskId>,
        fired: Mutex<Vec<(RecurringTaskId, Trigger)>>,
        changed: Mutex<Vec<(RecurringTaskId, RecurringTaskDetails)>>,
    }

    #[async_trait::async_trait]
    impl RecurringTaskStore for Tasks {
        async fn recurring_tasks(&self, _: WorkspaceId, _: TeamId) -> Result<Vec<RecurringTask>> {
            Err(StoreError::NotFound)
        }
        async fn recurring_task(&self, _: WorkspaceId, _: RecurringTaskId) -> Result<RecurringTask> {
            Err(StoreError::NotFound)
        }
        async fn task_subscription(&self, _: WorkspaceId, _: MemberId, _: RecurringTaskId) -> Result<Option<bool>> {
            Err(StoreError::NotFound)
        }
        async fn subscribe_task(&self, _: WorkspaceId, _: MemberId, _: RecurringTaskId, _: Option<bool>) -> Result<()> {
            Err(StoreError::NotFound)
        }
        async fn create_recurring_task(
            &self,
            _: WorkspaceId,
            _: (MemberId, bool),
            _: TeamId,
            _: &RecurringTaskDetails,
            _: DateTime<Utc>,
        ) -> Result<RecurringTaskId> {
            Err(StoreError::NotFound)
        }
        async fn change_recurring_task(
            &self,
            _: WorkspaceId,
            _: (Option<MemberId>, bool),
            id: RecurringTaskId,
            details: &RecurringTaskDetails,
            _: DateTime<Utc>,
        ) -> Result<()> {
            self.changed.lock().unwrap().push((id, details.clone()));
            Ok(())
        }
        async fn delete_recurring_task(&self, _: WorkspaceId, _: MemberId, _: RecurringTaskId) -> Result<()> {
            Err(StoreError::NotFound)
        }
        async fn take_due(&self, limit: u16, lease: u16) -> Result<Vec<RecurringTask>> {
            assert_eq!((limit, lease), (RECURRING_BATCH, 60));
            Ok(std::mem::take(&mut *self.due.lock().unwrap()))
        }
        async fn fire(
            &self,
            _: WorkspaceId,
            by: Option<MemberId>,
            id: RecurringTaskId,
            trigger: Trigger,
        ) -> Result<Fired> {
            assert_eq!(by, None, "the scheduler fires as no one");
            self.fired.lock().unwrap().push((id, trigger));
            if self.failing.contains(&id) {
                return Err(StoreError::Invalid("labels".into()));
            }
            Ok(Fired { created: vec![IssueId::new()], skipped: Vec::new() })
        }
    }

    fn task(cron: &str, next_run_at: DateTime<Utc>) -> RecurringTask {
        RecurringTask {
            id: RecurringTaskId::new(),
            workspace: WorkspaceId::new(),
            team: TeamId::new(),
            details: RecurringTaskDetails {
                name: "Bump deps".into(),
                projects: Vec::new(),
                template: IssueTemplate::default(),
                schedule: Schedule { cron: cron.into(), time_zone: "Europe/Paris".into() },
                paused: false,
                subscribers: Vec::new(),
            },
            next_run_at: Some(next_run_at),
            created_by: MemberId::new(),
            created_at: next_run_at,
        }
    }

    #[tokio::test]
    async fn a_task_missed_for_weeks_fires_once_and_runs_next_after_now() {
        let weeks_ago = Utc::now().checked_sub_signed(TimeDelta::weeks(5)).unwrap();
        let missed = task("0 9 * * 1", weeks_ago);
        let tasks = Tasks { due: Mutex::new(vec![missed.clone()]), ..Tasks::default() };
        let before = Utc::now();
        fire_due(&tasks).await;
        let fired = tasks.fired.into_inner().unwrap();
        assert_eq!(fired.len(), 1, "once, not once per missed Monday");
        let (id, Trigger::Schedule(next)) = fired[0] else { panic!("{fired:?}") };
        assert_eq!(id, missed.id);
        assert!(next > before && next <= before.checked_add_signed(TimeDelta::weeks(1)).unwrap(), "{next}");
    }

    #[tokio::test]
    async fn a_task_that_fails_does_not_stop_the_others() {
        let now = Utc::now();
        let (broken, fine) = (task("0 9 * * 1", now), task("0 9 * * 1", now));
        let tasks =
            Tasks { due: Mutex::new(vec![broken.clone(), fine.clone()]), failing: vec![broken.id], ..Tasks::default() };
        fire_due(&tasks).await;
        let ids: Vec<_> = tasks.fired.into_inner().unwrap().into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, [broken.id, fine.id]);
        assert!(tasks.changed.into_inner().unwrap().is_empty(), "a failure is retried, not paused");
    }

    #[tokio::test]
    async fn a_schedule_with_no_run_left_is_paused() {
        let never = task("0 0 30 2 *", Utc::now());
        let tasks = Tasks { due: Mutex::new(vec![never.clone()]), ..Tasks::default() };
        fire_due(&tasks).await;
        assert!(tasks.fired.into_inner().unwrap().is_empty());
        let changed = tasks.changed.into_inner().unwrap();
        assert_eq!(changed, [(never.id, RecurringTaskDetails { paused: true, ..never.details })]);
    }
}
