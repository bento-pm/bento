//! Notifications put off until later, and reminders, which are put off from the start (ADR-0058).

use bento_domain::ports::{Result, StoreError};
use bento_domain::{ChangeOp, IssueId, Kind, MemberId, NewNotification, Notification, NotificationId, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::inbox::{self, Row, changed, in_sight, notification, sees, select};
use crate::{Postgres, error, log};

const BATCH: i64 = 100;

pub async fn list(pg: &Postgres, workspace: WorkspaceId, member: MemberId, limit: u16) -> Result<Vec<Notification>> {
    let mut tx = pg.tenant(workspace).await?;
    let rows: Vec<Row> = sqlx::query_as(concat!(
        select!(""),
        " WHERE n.workspace_id = $1 AND n.recipient_id = $2 AND n.archived_at IS NULL AND n.snoozed_until IS NOT NULL
            AND ",
        in_sight!(),
        " ORDER BY n.snoozed_until, n.id LIMIT $3"
    ))
    .bind(workspace.0)
    .bind(member.0)
    .bind(i64::from(limit))
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    rows.into_iter().map(notification).collect()
}

pub async fn snooze(
    pg: &Postgres,
    workspace: WorkspaceId,
    member: MemberId,
    id: NotificationId,
    until: Option<DateTime<Utc>>,
) -> Result<()> {
    let mut tx = pg.tenant(workspace).await?;
    let done = sqlx::query(
        "UPDATE notifications SET snoozed_until = $4,
             returned_at = CASE WHEN $4 IS NULL THEN now() ELSE returned_at END,
             read_at = CASE WHEN $4 IS NULL THEN NULL ELSE read_at END
         WHERE workspace_id = $1 AND recipient_id = $2 AND id = $3 AND archived_at IS NULL
           AND ($4 IS NOT NULL OR snoozed_until IS NOT NULL)",
    )
    .bind(workspace.0)
    .bind(member.0)
    .bind(id.0)
    .bind(until)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if done.rows_affected() == 0 {
        return Err(StoreError::NotFound);
    }
    let name = if until.is_some() { "notification.snoozed" } else { "notification.unsnoozed" };
    log::event(&mut tx, workspace, member, name, ("notification", id.0), &json!({ "until": until })).await?;
    changed(&mut tx, workspace, member, id, ChangeOp::Upsert).await?;
    tx.commit().await.map_err(error)
}

pub async fn remind(
    pg: &Postgres,
    workspace: WorkspaceId,
    member: MemberId,
    issue: IssueId,
    until: DateTime<Utc>,
) -> Result<()> {
    let mut tx = pg.tenant(workspace).await?;
    let what = NewNotification::about_issue(Kind::Reminder, issue).until(until);
    if inbox::reach(&mut tx, workspace, None, &[member], &what).await?.is_empty() {
        return Err(StoreError::NotFound);
    }
    // Named as a notification, so that no webhook tells others of it.
    let payload = json!({ "until": until });
    log::event(&mut tx, workspace, member, "notification.reminder_set", ("issue", issue.0), &payload).await?;
    tx.commit().await.map_err(error)
}

/// What is out of sight stays put off: it comes back if its issue does.
pub async fn wake(pg: &Postgres, now: DateTime<Utc>) -> Result<u64> {
    let mut woken = 0;
    loop {
        let mut tx = pg.everywhere().begin().await.map_err(error)?;
        // Another server skips those taken here.
        let mut due: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(concat!(
            "SELECT n.id, n.workspace_id, n.recipient_id FROM notifications n
             JOIN workspace_members m ON m.id = n.recipient_id
             LEFT JOIN issues i ON i.id = n.issue_id
             LEFT JOIN teams t ON t.id = i.team_id
             LEFT JOIN team_members x ON x.team_id = t.id AND x.member_id = m.id
             WHERE n.snoozed_until <= $1 AND n.archived_at IS NULL AND m.deactivated_at IS NULL AND ",
            in_sight!(),
            " ORDER BY n.snoozed_until LIMIT $2 FOR UPDATE OF n SKIP LOCKED"
        ))
        .bind(now)
        .bind(BATCH)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        if due.is_empty() {
            return Ok(woken);
        }
        let ids: Vec<Uuid> = due.iter().map(|(id, ..)| *id).collect();
        // Mailed before or not, it is news again.
        sqlx::query(
            "UPDATE notifications SET snoozed_until = NULL, returned_at = $1, read_at = NULL, mailed_at = NULL
             WHERE id = ANY($2)",
        )
        .bind(now)
        .bind(&ids)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        // `changed` locks each workspace: in one order, or two servers could wait for each other.
        due.sort_unstable_by_key(|(_, workspace, _)| *workspace);
        for &(id, workspace, member) in &due {
            changed(&mut tx, WorkspaceId(workspace), MemberId(member), NotificationId(id), ChangeOp::Upsert).await?;
        }
        tx.commit().await.map_err(error)?;
        woken = woken.saturating_add(u64::try_from(due.len()).unwrap_or(u64::MAX));
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{InboxStore, IssueStore, MemberStore, TeamStore};
    use bento_domain::{NewIssue, Role, TeamDetails, TeamId, TeamKey};
    use chrono::TimeDelta;
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::{first_workspace, other_tenant};
    use crate::teams::tests::{admin, new_member};

    struct Fixture {
        pg: Postgres,
        ws: WorkspaceId,
        ann: MemberId,
        /// In the team, and told of what Ann assigns to them.
        bob: MemberId,
        team: TeamId,
    }

    impl Fixture {
        async fn new(pool: PgPool) -> Self {
            let pg = Postgres(pool);
            let ws = first_workspace(&pg).await;
            let ann = admin(&pg, ws).await;
            let bob = new_member(&pg, ws, "bob@b.c").await;
            let team = TeamStore::list(&pg, ws, ann).await.unwrap()[0].id;
            TeamStore::join(&pg, ws, ann, team, bob).await.unwrap();
            Self { pg, ws, ann, bob, team }
        }

        async fn assign(&self, title: &str) -> IssueId {
            let new = NewIssue { title: title.into(), assignee: Some(self.bob), ..NewIssue::default() };
            IssueStore::create(&self.pg, self.ws, self.ann, self.team, &new).await.unwrap()
        }

        /// The titles in Bob's inbox, and whether each is unread.
        async fn inbox(&self) -> Vec<(String, bool)> {
            let list = self.pg.notifications(self.ws, self.bob, 50).await.unwrap();
            list.into_iter().map(|n| (n.issue.unwrap().title, n.read_at.is_none())).collect()
        }

        async fn snoozed(&self) -> Vec<Notification> {
            self.pg.snoozed(self.ws, self.bob, 50).await.unwrap()
        }

        async fn first(&self) -> NotificationId {
            self.pg.notifications(self.ws, self.bob, 1).await.unwrap()[0].id
        }

        async fn snooze(&self, id: NotificationId, until: Option<DateTime<Utc>>) -> Result<()> {
            self.pg.snooze(self.ws, self.bob, id, until).await
        }
    }

    fn later(minutes: i64) -> DateTime<Utc> {
        Utc::now().checked_add_signed(TimeDelta::minutes(minutes)).unwrap()
    }

    fn unread(titles: &[&str]) -> Vec<(String, bool)> {
        titles.iter().map(|title| ((*title).to_owned(), true)).collect()
    }

    #[sqlx::test]
    async fn a_snoozed_one_leaves_and_comes_back_unread_on_time_above_the_others(pool: PgPool) {
        let f = Fixture::new(pool).await;
        f.assign("Old").await;
        let id = f.first().await;
        f.pg.set_read(f.ws, f.bob, id, true).await.unwrap();
        f.assign("New").await;
        f.snooze(id, Some(later(60))).await.unwrap();
        assert_eq!(f.inbox().await, unread(&["New"]), "it left");
        assert_eq!(f.snoozed().await[0].id, id);

        // Out of the inbox: not marked read there, one by one or with the rest.
        assert!(matches!(f.pg.set_read(f.ws, f.bob, id, true).await, Err(StoreError::NotFound)));
        f.pg.read_all(f.ws, f.bob).await.unwrap();

        assert_eq!(f.pg.wake(later(59)).await.unwrap(), 0, "not yet");
        assert_eq!(f.inbox().await.len(), 1);
        assert_eq!(f.pg.wake(later(61)).await.unwrap(), 1);
        assert_eq!(f.inbox().await, [("Old".to_owned(), true), ("New".to_owned(), false)]);
        let back = f.pg.notifications(f.ws, f.bob, 1).await.unwrap().remove(0);
        assert!(back.returned_at > Some(later(60)) && back.created_at < Utc::now() && back.snoozed_until.is_none());
        assert!(f.snoozed().await.is_empty());
        assert_eq!(f.pg.wake(later(90)).await.unwrap(), 0, "once");
    }

    #[sqlx::test]
    async fn what_is_snoozed_is_moved_taken_back_or_archived(pool: PgPool) {
        let f = Fixture::new(pool).await;
        for title in ["A", "B", "C"] {
            f.assign(title).await;
        }
        let ids: Vec<_> = f.pg.notifications(f.ws, f.bob, 50).await.unwrap().iter().map(|n| n.id).collect();
        for (id, minutes) in ids.iter().zip([10, 20, 30]) {
            f.snooze(*id, Some(later(minutes))).await.unwrap();
        }
        let order = async || f.snoozed().await.into_iter().map(|n| n.id).collect::<Vec<_>>();
        assert_eq!(order().await, ids, "the first to come back first");
        f.snooze(ids[0], Some(later(40))).await.unwrap();
        assert_eq!(order().await, [ids[1], ids[2], ids[0]]);
        assert_eq!(f.pg.wake(later(15)).await.unwrap(), 0, "moved");

        // Back now, and not once more at its time.
        f.snooze(ids[1], None).await.unwrap();
        assert_eq!(f.inbox().await, unread(&["B"]));
        assert!(matches!(f.snooze(ids[1], None).await, Err(StoreError::NotFound)), "no longer snoozed");
        // Archived: it never comes back.
        f.pg.archive(f.ws, f.bob, ids[2]).await.unwrap();
        assert!(matches!(f.snooze(ids[2], Some(later(5))).await, Err(StoreError::NotFound)));
        assert_eq!(f.pg.wake(later(35)).await.unwrap(), 0);
        assert_eq!(f.pg.wake(later(45)).await.unwrap(), 1);
        assert_eq!(f.inbox().await, unread(&["C", "B"]));
    }

    #[sqlx::test]
    async fn a_reminder_arrives_on_time_for_who_set_it_alone(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let new = NewIssue { title: "Look again".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&f.pg, f.ws, f.ann, f.team, &new).await.unwrap();
        f.pg.remind(f.ws, f.bob, issue, later(60)).await.unwrap();
        assert!(f.inbox().await.is_empty());
        assert_eq!(f.snoozed().await[0].kind, Kind::Reminder);
        assert_eq!(f.pg.wake(later(61)).await.unwrap(), 1);
        assert_eq!(f.inbox().await, unread(&["Look again"]));
        let told = f.pg.notifications(f.ws, f.bob, 50).await.unwrap();
        assert_eq!((told[0].kind, told[0].actor.is_none()), (Kind::Reminder, true));
        assert!(f.pg.notifications(f.ws, f.ann, 50).await.unwrap().is_empty());
        assert!(!f.pg.subscribed(f.ws, f.bob, issue).await.unwrap(), "a reminder is not following");
    }

    #[sqlx::test]
    async fn each_one_only_snoozes_their_own_and_what_they_see(pool: PgPool) {
        let f = Fixture::new(pool.clone()).await;
        let open = f.assign("Open").await;
        let id = f.first().await;
        assert!(matches!(f.pg.snooze(f.ws, f.ann, id, Some(later(5))).await, Err(StoreError::NotFound)), "not hers");
        let (other, _, _, stranger) = other_tenant(&pool).await;
        let (other, stranger) = (WorkspaceId(other), MemberId(stranger));
        assert!(matches!(f.pg.snooze(other, f.bob, id, Some(later(5))).await, Err(StoreError::NotFound)));
        assert!(matches!(f.pg.remind(other, stranger, open, later(5)).await, Err(StoreError::NotFound)));
        assert!(matches!(f.pg.remind(other, f.bob, open, later(5)).await, Err(StoreError::NotFound)));

        // A private team, and a guest out of the team.
        let key = TeamKey::try_from("SEC".to_owned()).unwrap();
        let secret = TeamDetails { key, name: "Secret".into(), private: true };
        let secret = TeamStore::create(&f.pg, f.ws, f.ann, &secret).await.unwrap();
        let new = NewIssue { title: "Hidden".into(), ..NewIssue::default() };
        let hidden = IssueStore::create(&f.pg, f.ws, f.ann, secret, &new).await.unwrap();
        assert!(matches!(f.pg.remind(f.ws, f.bob, hidden, later(5)).await, Err(StoreError::NotFound)));
        let guest = new_member(&f.pg, f.ws, "guest@b.c").await;
        f.pg.set_role(f.ws, f.ann, guest, Role::Guest).await.unwrap();
        assert!(matches!(f.pg.remind(f.ws, guest, open, later(5)).await, Err(StoreError::NotFound)));
        TeamStore::join(&f.pg, f.ws, f.ann, f.team, guest).await.unwrap();
        f.pg.remind(f.ws, guest, open, later(5)).await.unwrap();
        IssueStore::trash(&f.pg, f.ws, f.ann, open).await.unwrap();
        assert!(matches!(f.pg.remind(f.ws, guest, open, later(5)).await, Err(StoreError::NotFound)), "in the trash");
    }

    #[sqlx::test]
    async fn nothing_comes_back_on_an_issue_out_of_sight(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let key = TeamKey::try_from("SEC".to_owned()).unwrap();
        let secret = TeamDetails { key, name: "Secret".into(), private: true };
        let secret = TeamStore::create(&f.pg, f.ws, f.ann, &secret).await.unwrap();
        TeamStore::join(&f.pg, f.ws, f.ann, secret, f.bob).await.unwrap();
        let new = NewIssue { title: "Hidden".into(), assignee: Some(f.bob), ..NewIssue::default() };
        let hidden = IssueStore::create(&f.pg, f.ws, f.ann, secret, &new).await.unwrap();
        let told = f.first().await;
        f.snooze(told, Some(later(10))).await.unwrap();
        f.pg.remind(f.ws, f.bob, hidden, later(10)).await.unwrap();
        let trashed = f.assign("Trashed").await;
        f.pg.archive(f.ws, f.bob, f.first().await).await.unwrap();
        f.pg.remind(f.ws, f.bob, trashed, later(10)).await.unwrap();

        TeamStore::leave(&f.pg, f.ws, f.ann, secret, f.bob).await.unwrap();
        IssueStore::trash(&f.pg, f.ws, f.ann, trashed).await.unwrap();
        assert!(f.snoozed().await.is_empty(), "nor listed");
        assert_eq!(f.pg.wake(later(15)).await.unwrap(), 0);
        assert!(f.inbox().await.is_empty());
        assert!(f.pg.take_mailings(later(20), 50).await.unwrap().is_empty(), "nor mailed");

        // In sight again: it comes back.
        IssueStore::restore(&f.pg, f.ws, f.ann, trashed).await.unwrap();
        assert_eq!(f.pg.wake(later(25)).await.unwrap(), 1);
        assert_eq!(f.inbox().await, unread(&["Trashed"]));

        // Someone who left the workspace is not told.
        f.pg.remind(f.ws, f.bob, trashed, later(30)).await.unwrap();
        sqlx::query("UPDATE workspace_members SET deactivated_at = now() WHERE id = $1")
            .bind(f.bob.0)
            .execute(&f.pg.0)
            .await
            .unwrap();
        assert_eq!(f.pg.wake(later(35)).await.unwrap(), 0);
    }

    #[sqlx::test]
    async fn emails_wait_for_it_to_come_back(pool: PgPool) {
        let f = Fixture::new(pool).await;
        f.assign("Later").await;
        let id = f.first().await;
        let week = 7 * 24 * 60;
        f.snooze(id, Some(later(week))).await.unwrap();
        assert!(f.pg.take_mailings(later(3), 50).await.unwrap().is_empty(), "snoozed");
        f.pg.wake(later(week + 1)).await.unwrap();
        assert!(f.pg.take_mailings(later(week + 2), 50).await.unwrap().is_empty(), "may be read in the app");
        let taken = f.pg.take_mailings(later(week + 4), 50).await.unwrap();
        assert_eq!(taken[0].notifications[0].1.id, id, "though it is a week old");
        assert!(f.pg.take_mailings(later(week + 100), 50).await.unwrap().is_empty(), "once");

        // Mailed already, then snoozed: it is news again.
        f.snooze(id, Some(later(week + 200))).await.unwrap();
        f.pg.wake(later(week + 201)).await.unwrap();
        assert_eq!(f.pg.take_mailings(later(week + 204), 50).await.unwrap().len(), 1);
    }

    #[sqlx::test]
    async fn two_servers_wake_each_one_once(pool: PgPool) {
        let f = Fixture::new(pool.clone()).await;
        let issue = f.assign("Once").await;
        f.pg.archive(f.ws, f.bob, f.first().await).await.unwrap();
        for _ in 0..250 {
            f.pg.remind(f.ws, f.bob, issue, later(10)).await.unwrap();
        }
        let told = async || -> i64 {
            sqlx::query_scalar("SELECT count(*) FROM change_log WHERE entity = 'notification'")
                .fetch_one(&f.pg.0)
                .await
                .unwrap()
        };
        let before = told().await;
        // Each with connections of its own, as two processes have.
        let server = async || {
            let options = (*pool.connect_options()).clone();
            Postgres(sqlx::postgres::PgPoolOptions::new().max_connections(2).connect_with(options).await.unwrap())
        };
        let servers = [server().await, server().await, server().await];
        let now = later(11);
        let (a, b, c) = tokio::join!(servers[0].wake(now), servers[1].wake(now), servers[2].wake(now));
        // One that finds all that is left taken by the others stops there: what matters is that none is woken twice.
        let woken = [a, b, c, f.pg.wake(now).await].into_iter().map(Result::unwrap).sum::<u64>();
        assert_eq!((woken, told().await), (250, before.saturating_add(250)));
        assert_eq!(f.pg.notifications(f.ws, f.bob, 500).await.unwrap().len(), 250);

        // While a server holds one, another passes over it rather than wait, and finds it done.
        f.pg.remind(f.ws, f.bob, issue, later(20)).await.unwrap();
        let held = f.snoozed().await[0].id;
        let mut tx = f.pg.0.begin().await.unwrap();
        sqlx::query("UPDATE notifications SET snoozed_until = NULL WHERE id = $1")
            .bind(held.0)
            .execute(&mut *tx)
            .await
            .unwrap();
        assert_eq!(servers[0].wake(later(21)).await.unwrap(), 0);
        tx.commit().await.unwrap();
        assert_eq!(servers[0].wake(later(21)).await.unwrap(), 0);
    }
}
