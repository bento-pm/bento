//! The inbox (ADR-0007): who follows an issue, and what they are told.
//!
//! To tell people something, call `notify` (or `notify_subscribers`) in the transaction of what happened:
//!
//! ```ignore
//! let what = NewNotification::about_issue(Kind::Assigned, issue.id);
//! inbox::notify(&mut tx, workspace, Some(by), &[assignee], &what).await?;
//! ```
//!
//! It leaves out the actor, people who left, and people who may not see the issue, so callers need not.

use async_trait::async_trait;
use bento_domain::ports::{InboxStore, Result, StoreError};
use bento_domain::{
    Actor, AgentSessionId, AttentionItem, ChangeOp, EmailNotifications, IssueId, IssueSummary, Kind, Mailing, MemberId,
    NewNotification, Notification, NotificationId, StateCategory, UserId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::agent_sessions::owner;
use crate::{Postgres, attention, error, log, snoozes};

/// Whether `m`, a row of `workspace_members`, may see the issue `i` of team `t`; `x` is `m` in `team_members`.
macro_rules! sees {
    () => {
        "(x.member_id IS NOT NULL OR m.role IN ('admin', 'owner') OR (NOT t.private AND m.role <> 'guest'))"
    };
}

pub(crate) use sees;

/// The notifications `n`, to the member `m`, as `Row`s and the `extra` columns.
macro_rules! select {
    ($extra:literal) => {
        concat!(
            "SELECT n.id, n.kind, n.actor_id AS actor, a.user_id AS user, coalesce(u.name, a.name) AS name,
                u.avatar_key, i.id AS issue, t.key, i.number, i.title, s.name AS state, s.category, s.color,
                CASE WHEN c.deleted_at IS NULL THEN c.body END AS comment, n.payload, n.created_at, n.read_at,
                n.snoozed_until, n.returned_at",
            $extra,
            " FROM notifications n
         JOIN workspace_members m ON m.id = n.recipient_id
         LEFT JOIN workspace_members a ON a.id = n.actor_id
         LEFT JOIN users u ON u.id = a.user_id
         LEFT JOIN issues i ON i.id = n.issue_id
         LEFT JOIN teams t ON t.id = i.team_id
         LEFT JOIN workflow_states s ON s.id = i.state_id
         LEFT JOIN comments c ON c.id = n.comment_id
         LEFT JOIN team_members x ON x.team_id = t.id AND x.member_id = m.id"
        )
    };
}

pub(crate) use select;

/// Whether `m` may still see what `n` is about.
macro_rules! in_sight {
    () => {
        concat!("(n.issue_id IS NULL OR (i.deleted_at IS NULL AND ", sees!(), "))")
    };
}

pub(crate) use in_sight;

/// Whether `n` waits to be mailed at `$1`: neither read, mailed nor snoozed, of the last two days or back since, and
/// old enough that someone in the app would have read it.
macro_rules! unmailed {
    () => {
        "n.mailed_at IS NULL AND n.read_at IS NULL AND n.archived_at IS NULL AND n.snoozed_until IS NULL
         AND coalesce(n.returned_at, n.created_at) > $1 - interval '2 days'
         AND coalesce(n.returned_at, n.created_at) <= $1 - interval '2 minutes'"
    };
}

/// Tells each of `to` about `what`. Each one is told once, even if named twice.
pub async fn notify(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    actor: Option<MemberId>,
    to: &[MemberId],
    what: &NewNotification,
) -> Result<()> {
    reach(tx, workspace, actor, to, what).await.map(drop)
}

/// `notify`, which says who was told.
pub async fn reach(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    actor: Option<MemberId>,
    to: &[MemberId],
    what: &NewNotification,
) -> Result<Vec<MemberId>> {
    let mut reached = Vec::new();
    let mut seen = Vec::with_capacity(to.len());
    for &member in to {
        if seen.contains(&member) || Some(member) == actor {
            continue;
        }
        seen.push(member);
        let id = NotificationId::new();
        let told = sqlx::query(concat!(
            "INSERT INTO notifications (id, workspace_id, recipient_id, actor_id, kind, issue_id, comment_id, payload,
                                        snoozed_until)
             SELECT $1, $2, m.id, $4, $5, $6, $7, $8, $9 FROM workspace_members m
             WHERE m.workspace_id = $2 AND m.id = $3 AND m.kind = 'user' AND m.deactivated_at IS NULL
               AND ($6::uuid IS NULL OR EXISTS (
                   SELECT 1 FROM issues i JOIN teams t ON t.id = i.team_id
                   LEFT JOIN team_members x ON x.team_id = t.id AND x.member_id = m.id
                   WHERE i.id = $6 AND i.deleted_at IS NULL AND ",
            sees!(),
            "))"
        ))
        .bind(id.0)
        .bind(workspace.0)
        .bind(member.0)
        .bind(actor.map(|actor| actor.0))
        .bind(what.kind.as_str())
        .bind(what.issue.map(|issue| issue.0))
        .bind(what.comment.map(|comment| comment.0))
        .bind(&what.payload)
        .bind(what.snoozed_until)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        if told.rows_affected() > 0 {
            changed(tx, workspace, member, id, ChangeOp::Upsert).await?;
            reached.push(member);
        }
    }
    Ok(reached)
}

/// Tells those who follow the issue of `what`, but `except`, who were told otherwise.
pub async fn notify_subscribers(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    actor: Option<MemberId>,
    what: &NewNotification,
    except: &[MemberId],
) -> Result<()> {
    let Some(issue) = what.issue else { return Ok(()) };
    let mut to = subscribers(tx, issue).await?;
    to.retain(|member| !except.contains(member));
    notify(tx, workspace, actor, &to, what).await
}

/// They follow the issue from now on. Those who already do stay.
pub async fn subscribe(tx: &mut PgConnection, workspace: WorkspaceId, issue: IssueId, who: &[MemberId]) -> Result<()> {
    let who: Vec<Uuid> = who.iter().map(|member| member.0).collect();
    sqlx::query(
        "INSERT INTO issue_subscribers (workspace_id, issue_id, member_id) SELECT $1, $2, unnest($3::uuid[])
         ON CONFLICT DO NOTHING",
    )
    .bind(workspace.0)
    .bind(issue.0)
    .bind(&who)
    .execute(tx)
    .await
    .map_err(error)?;
    Ok(())
}

async fn subscribers(tx: &mut PgConnection, issue: IssueId) -> Result<Vec<MemberId>> {
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT member_id FROM issue_subscribers WHERE issue_id = $1 ORDER BY 1")
        .bind(issue.0)
        .fetch_all(tx)
        .await
        .map_err(error)?;
    Ok(ids.into_iter().map(MemberId).collect())
}

/// Only its recipient is sent the change, which says nothing but that their inbox moved.
pub(crate) async fn changed(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    member: MemberId,
    id: NotificationId,
    op: ChangeOp,
) -> Result<()> {
    log::change(tx, workspace, ("notification", id.0), op, &json!({ "member": member })).await
}

#[derive(Clone, sqlx::FromRow)]
pub(crate) struct Row {
    id: Uuid,
    kind: String,
    actor: Option<Uuid>,
    user: Option<Uuid>,
    name: Option<String>,
    avatar_key: Option<String>,
    issue: Option<Uuid>,
    key: Option<String>,
    number: Option<i64>,
    title: Option<String>,
    state: Option<String>,
    category: Option<String>,
    color: Option<String>,
    comment: Option<String>,
    payload: Value,
    created_at: DateTime<Utc>,
    read_at: Option<DateTime<Utc>>,
    snoozed_until: Option<DateTime<Utc>>,
    returned_at: Option<DateTime<Utc>>,
}

pub(crate) fn notification(row: Row) -> Result<Notification> {
    let kind = Kind::parse(&row.kind).ok_or_else(|| StoreError::backend(format!("unknown kind {}", row.kind)))?;
    let actor = row.actor.map(|member| Actor {
        member: MemberId(member),
        user: row.user.map(UserId),
        name: row.name.unwrap_or_default(),
        avatar_key: row.avatar_key,
    });
    let issue = match (row.issue, row.key, row.number, row.title, row.state, row.category, row.color) {
        (Some(id), Some(key), Some(number), Some(title), Some(state), Some(category), Some(color)) => {
            let category = StateCategory::parse(&category)
                .ok_or_else(|| StoreError::backend(format!("unknown state category {category}")))?;
            Some(IssueSummary { id: IssueId(id), identifier: format!("{key}-{number}"), title, state, category, color })
        }
        _ => None,
    };
    Ok(Notification {
        id: NotificationId(row.id),
        kind,
        actor,
        issue,
        comment: row.comment,
        payload: row.payload,
        created_at: row.created_at,
        read_at: row.read_at,
        snoozed_until: row.snoozed_until,
        returned_at: row.returned_at,
    })
}

#[derive(sqlx::FromRow)]
struct Mailed {
    #[sqlx(flatten)]
    row: Row,
    user_id: Uuid,
    url_key: String,
}

#[async_trait]
impl InboxStore for Postgres {
    async fn notifications(&self, workspace: WorkspaceId, member: MemberId, limit: u16) -> Result<Vec<Notification>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<Row> = sqlx::query_as(concat!(
            select!(""),
            " WHERE n.workspace_id = $1 AND n.recipient_id = $2 AND n.archived_at IS NULL AND n.snoozed_until IS NULL
                AND ",
            in_sight!(),
            " ORDER BY coalesce(n.returned_at, n.created_at) DESC, n.id DESC LIMIT $3"
        ))
        .bind(workspace.0)
        .bind(member.0)
        .bind(i64::from(limit))
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter().map(notification).collect()
    }

    async fn set_read(&self, workspace: WorkspaceId, member: MemberId, id: NotificationId, read: bool) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let done = sqlx::query(
            "UPDATE notifications SET read_at = CASE WHEN $4 THEN coalesce(read_at, now()) END
             WHERE workspace_id = $1 AND recipient_id = $2 AND id = $3 AND archived_at IS NULL
               AND snoozed_until IS NULL",
        )
        .bind(workspace.0)
        .bind(member.0)
        .bind(id.0)
        .bind(read)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        if done.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        let name = if read { "notification.read" } else { "notification.unread" };
        log::event(&mut tx, workspace, member, name, ("notification", id.0), &json!({})).await?;
        changed(&mut tx, workspace, member, id, ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)
    }

    async fn archive(&self, workspace: WorkspaceId, member: MemberId, id: NotificationId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let done = sqlx::query(
            "UPDATE notifications SET archived_at = now(), read_at = coalesce(read_at, now())
             WHERE workspace_id = $1 AND recipient_id = $2 AND id = $3 AND archived_at IS NULL",
        )
        .bind(workspace.0)
        .bind(member.0)
        .bind(id.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        if done.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        log::event(&mut tx, workspace, member, "notification.archived", ("notification", id.0), &json!({})).await?;
        changed(&mut tx, workspace, member, id, ChangeOp::Delete).await?;
        tx.commit().await.map_err(error)
    }

    async fn read_all(&self, workspace: WorkspaceId, member: MemberId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let read: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE notifications SET read_at = now()
             WHERE workspace_id = $1 AND recipient_id = $2 AND read_at IS NULL AND archived_at IS NULL
               AND snoozed_until IS NULL RETURNING id",
        )
        .bind(workspace.0)
        .bind(member.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let Some(&last) = read.last() else { return Ok(()) };
        let payload = json!({ "count": read.len() });
        log::event(&mut tx, workspace, member, "notification.read_all", ("member", member.0), &payload).await?;
        // One change is enough for their clients to load the inbox again.
        changed(&mut tx, workspace, member, NotificationId(last), ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)
    }

    async fn snoozed(&self, workspace: WorkspaceId, member: MemberId, limit: u16) -> Result<Vec<Notification>> {
        snoozes::list(self, workspace, member, limit).await
    }

    async fn snooze(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        id: NotificationId,
        until: Option<DateTime<Utc>>,
    ) -> Result<()> {
        snoozes::snooze(self, workspace, member, id, until).await
    }

    async fn remind(&self, workspace: WorkspaceId, member: MemberId, issue: IssueId, at: DateTime<Utc>) -> Result<()> {
        snoozes::remind(self, workspace, member, issue, at).await
    }

    async fn wake(&self, now: DateTime<Utc>) -> Result<u64> {
        snoozes::wake(self, now).await
    }

    async fn subscribed(&self, workspace: WorkspaceId, member: MemberId, issue: IssueId) -> Result<bool> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM issue_subscribers WHERE workspace_id = $1 AND issue_id = $2 AND member_id = $3)",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .bind(member.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)
    }

    async fn subscribe(&self, workspace: WorkspaceId, member: MemberId, issue: IssueId, on: bool) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        if on {
            subscribe(&mut tx, workspace, issue, &[member]).await?;
        } else {
            sqlx::query("DELETE FROM issue_subscribers WHERE workspace_id = $1 AND issue_id = $2 AND member_id = $3")
                .bind(workspace.0)
                .bind(issue.0)
                .bind(member.0)
                .execute(&mut *tx)
                .await
                .map_err(error)?;
        }
        let name = if on { "issue.subscribed" } else { "issue.unsubscribed" };
        log::event(&mut tx, workspace, member, name, ("issue", issue.0), &json!({})).await?;
        tx.commit().await.map_err(error)
    }

    async fn attention(&self, workspace: WorkspaceId, member: MemberId) -> Result<Vec<AttentionItem>> {
        attention::list(&mut *self.tenant(workspace).await?, workspace, member).await
    }

    async fn dismiss(&self, workspace: WorkspaceId, member: MemberId, session: AgentSessionId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let issue: Option<Uuid> = sqlx::query_scalar(concat!(
            "WITH d AS (INSERT INTO attention_dismissals (workspace_id, member_id, session_id)
                        SELECT s.workspace_id, $2, s.id FROM agent_sessions s
                        WHERE s.workspace_id = $1 AND s.id = $3 AND s.status = 'failed' AND ",
            owner!(),
            " = $2 ON CONFLICT (member_id, session_id) DO UPDATE SET dismissed_at = now() RETURNING session_id)
             SELECT s.issue_id FROM agent_sessions s JOIN d ON d.session_id = s.id"
        ))
        .bind(workspace.0)
        .bind(member.0)
        .bind(session.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let issue = issue.ok_or(StoreError::NotFound)?;
        let what = ("agent_session", session.0);
        log::event(&mut tx, workspace, member, "agent_session.dismissed", what, &json!({ "issue": issue })).await?;
        let theirs = json!({ "member": member });
        log::change(&mut tx, workspace, ("attention", member.0), ChangeOp::Upsert, &theirs).await?;
        tx.commit().await.map_err(error)
    }

    async fn purge_archived(&self, before: DateTime<Utc>) -> Result<u64> {
        let delete = "DELETE FROM notifications WHERE id IN
             (SELECT id FROM notifications WHERE archived_at < $1 LIMIT $2)";
        crate::purge(self.everywhere(), delete, before).await
    }

    async fn take_mailings(&self, now: DateTime<Utc>, limit: u16) -> Result<Vec<Mailing>> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        // Locked until sent as taken: two servers do not send the same email.
        let people: Vec<(Uuid, String, String, String, String, Option<String>)> = sqlx::query_as(concat!(
            "SELECT u.id, u.email, u.name, u.email_notifications, u.unsubscribe_token, u.language FROM users u
             WHERE u.email_notifications <> 'none'
               AND (u.email_notifications = 'all' OR u.notifications_mailed_at IS NULL
                    OR u.notifications_mailed_at <= $1
                       - CASE u.email_notifications WHEN 'hourly' THEN interval '1 hour' ELSE interval '1 day' END)
               AND EXISTS (SELECT 1 FROM notifications n JOIN workspace_members m ON m.id = n.recipient_id
                           WHERE m.user_id = u.id AND ",
            unmailed!(),
            ")
             ORDER BY u.id LIMIT $2 FOR UPDATE OF u SKIP LOCKED"
        ))
        .bind(now)
        .bind(i64::from(limit))
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let ids: Vec<Uuid> = people.iter().map(|(id, ..)| *id).collect();
        let rows: Vec<Mailed> = sqlx::query_as(concat!(
            select!(", m.user_id, w.url_key"),
            " JOIN workspaces w ON w.id = n.workspace_id
             WHERE m.user_id = ANY($2) AND m.deactivated_at IS NULL AND ",
            unmailed!(),
            " AND ",
            in_sight!(),
            " ORDER BY n.created_at, n.id"
        ))
        .bind(now)
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        // Those out of sight too, so that they are not looked at again.
        sqlx::query(concat!(
            "UPDATE notifications n SET mailed_at = $1 FROM workspace_members m
             WHERE m.id = n.recipient_id AND m.user_id = ANY($2) AND ",
            unmailed!()
        ))
        .bind(now)
        .bind(&ids)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        sqlx::query("UPDATE users SET notifications_mailed_at = $1 WHERE id = ANY($2)")
            .bind(now)
            .bind(&ids)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        tx.commit().await.map_err(error)?;
        let mut mailings = Vec::with_capacity(people.len());
        for (id, email, name, choice, unsubscribe_token, language) in people {
            let mut notifications = Vec::new();
            for mailed in rows.iter().filter(|mailed| mailed.user_id == id) {
                let Mailed { row, url_key, .. } = mailed;
                notifications.push((url_key.clone(), notification(row.clone())?));
            }
            if notifications.is_empty() {
                continue;
            }
            let choice = EmailNotifications::parse(&choice)
                .ok_or_else(|| StoreError::backend(format!("unknown email choice {choice}")))?;
            mailings.push(Mailing { email, name, choice, language, unsubscribe_token, notifications });
        }
        Ok(mailings)
    }

    async fn untake_mailing(&self, ids: &[NotificationId]) -> Result<()> {
        let ids: Vec<Uuid> = ids.iter().map(|id| id.0).collect();
        // Their digest is due again too.
        sqlx::query(
            "WITH back AS (UPDATE notifications SET mailed_at = NULL WHERE id = ANY($1) RETURNING recipient_id)
             UPDATE users SET notifications_mailed_at = NULL
             WHERE id IN (SELECT m.user_id FROM back JOIN workspace_members m ON m.id = back.recipient_id)",
        )
        .bind(&ids)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{AccountStore, CommentStore, IssueStore, TeamStore};
    use bento_domain::{IssueChange, NewIssue, TeamDetails, TeamKey};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;
    use crate::teams::tests::{admin, new_member};

    fn kinds(list: &[Notification]) -> Vec<Kind> {
        list.iter().map(|n| n.kind).collect()
    }

    #[sqlx::test]
    async fn people_hear_of_what_concerns_them_and_not_of_what_they_did(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let ann = admin(&pg, ws).await;
        let bob = new_member(&pg, ws, "bob@b.c").await;
        let team = TeamStore::list(&pg, ws, ann).await.unwrap()[0].id;
        TeamStore::join(&pg, ws, ann, team, bob).await.unwrap();

        let new = NewIssue { title: "Fix it".into(), assignee: Some(bob), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, ann, team, &new).await.unwrap();
        assert!(pg.notifications(ws, ann, 50).await.unwrap().is_empty(), "not told of what they did");
        let told = pg.notifications(ws, bob, 50).await.unwrap();
        assert_eq!(kinds(&told), [Kind::Assigned]);
        let summary = told[0].issue.as_ref().unwrap();
        assert_eq!((summary.title.as_str(), told[0].actor.as_ref().unwrap().member), ("Fix it", ann));
        assert!(pg.subscribed(ws, bob, issue).await.unwrap() && pg.subscribed(ws, ann, issue).await.unwrap());

        // Bob comments: Ann, who made it, hears of it.
        CommentStore::create(&pg, ws, bob, issue, None, "On it").await.unwrap();
        let told = pg.notifications(ws, ann, 50).await.unwrap();
        assert_eq!((kinds(&told), told[0].comment.as_deref()), (vec![Kind::Commented], Some("On it")));

        // Ann moves it: Bob hears, with the names of the states.
        let states = pg.states(ws, team).await.unwrap();
        let change = IssueChange { state: Some(states[2].id), ..IssueChange::default() };
        IssueStore::change(&pg, ws, ann, issue, &change).await.unwrap();
        let told = pg.notifications(ws, bob, 50).await.unwrap();
        assert_eq!(kinds(&told), [Kind::StateChanged, Kind::Assigned], "the last first");
        assert_eq!(told[0].payload, json!({ "from": states[0].name, "to": states[2].name }));

        // Unsubscribed: no more.
        pg.subscribe(ws, bob, issue, false).await.unwrap();
        let change = IssueChange { state: Some(states[1].id), ..IssueChange::default() };
        IssueStore::change(&pg, ws, ann, issue, &change).await.unwrap();
        assert_eq!(pg.notifications(ws, bob, 50).await.unwrap().len(), 2);

        // Read, unread, archived, all read.
        let first = told[0].id;
        pg.set_read(ws, bob, first, true).await.unwrap();
        assert!(pg.notifications(ws, bob, 50).await.unwrap()[0].read_at.is_some());
        pg.set_read(ws, bob, first, false).await.unwrap();
        assert!(pg.notifications(ws, bob, 50).await.unwrap()[0].read_at.is_none());
        assert!(matches!(pg.set_read(ws, ann, first, true).await, Err(StoreError::NotFound)), "not hers");
        pg.archive(ws, bob, first).await.unwrap();
        assert_eq!(kinds(&pg.notifications(ws, bob, 50).await.unwrap()), [Kind::Assigned]);
        assert!(matches!(pg.archive(ws, bob, first).await, Err(StoreError::NotFound)));
        pg.read_all(ws, bob).await.unwrap();
        assert!(pg.notifications(ws, bob, 50).await.unwrap().iter().all(|n| n.read_at.is_some()));
    }

    #[sqlx::test]
    async fn nobody_hears_of_what_they_may_not_see(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let ann = admin(&pg, ws).await;
        let bob = new_member(&pg, ws, "bob@b.c").await;
        let key = TeamKey::try_from("SEC".to_owned()).unwrap();
        let secret = TeamDetails { key, name: "Secret".into(), private: true };
        let team = TeamStore::create(&pg, ws, ann, &secret).await.unwrap();
        let new = NewIssue { title: "Hidden".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, ann, team, &new).await.unwrap();

        let mut tx = pg.0.begin().await.unwrap();
        let what = NewNotification::about_issue(Kind::Assigned, issue);
        notify(&mut tx, ws, Some(ann), &[bob, bob, ann], &what).await.unwrap();
        // Not about an issue: anyone in the workspace, once.
        let what = NewNotification { issue: None, ..what };
        notify(&mut tx, ws, None, &[bob, bob], &what).await.unwrap();
        tx.commit().await.unwrap();
        let told = pg.notifications(ws, bob, 50).await.unwrap();
        assert_eq!((told.len(), told[0].issue.is_none(), told[0].actor.is_none()), (1, true, true));

        // Out of the team later: what they were told about it goes out of sight.
        TeamStore::join(&pg, ws, ann, team, bob).await.unwrap();
        let mut tx = pg.0.begin().await.unwrap();
        notify(&mut tx, ws, Some(ann), &[bob], &NewNotification::about_issue(Kind::Assigned, issue)).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(pg.notifications(ws, bob, 50).await.unwrap().len(), 2);
        TeamStore::leave(&pg, ws, ann, team, bob).await.unwrap();
        assert_eq!(pg.notifications(ws, bob, 50).await.unwrap().len(), 1);
    }

    /// What the devices of someone follow to tell what is new, and to take back what was read on another one (#407).
    #[sqlx::test]
    async fn each_change_of_an_inbox_is_said_to_its_owner_alone(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let ann = admin(&pg, ws).await;
        let [bob, guest] = [new_member(&pg, ws, "bob@b.c").await, new_member(&pg, ws, "guest@b.c").await];
        sqlx::query("UPDATE workspace_members SET role = 'guest' WHERE id = $1")
            .bind(guest.0)
            .execute(&pg.0)
            .await
            .unwrap();
        let said = async || {
            let sql = "DELETE FROM change_log WHERE entity = 'notification' RETURNING (payload->>'member')::uuid";
            sqlx::query_scalar::<_, Uuid>(sql).fetch_all(&pg.0).await.unwrap()
        };
        let team = TeamStore::list(&pg, ws, ann).await.unwrap()[0].id;
        let new = NewIssue { title: "Fix it".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, ann, team, &new).await.unwrap();
        said().await;

        let mut tx = pg.0.begin().await.unwrap();
        // A guest out of the team, and who did it: nothing is written for them.
        let what = NewNotification::about_issue(Kind::Assigned, issue);
        notify(&mut tx, ws, Some(ann), &[bob, guest, ann], &what).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(said().await, [bob.0]);
        assert!(pg.notifications(ws, guest, 50).await.unwrap().is_empty());

        let id = pg.notifications(ws, bob, 50).await.unwrap()[0].id;
        pg.set_read(ws, bob, id, true).await.unwrap();
        assert_eq!(said().await, [bob.0], "read");
        pg.set_read(ws, bob, id, false).await.unwrap();
        said().await;
        pg.read_all(ws, bob).await.unwrap();
        assert_eq!(said().await, [bob.0], "all read");
        pg.archive(ws, bob, id).await.unwrap();
        assert_eq!(said().await, [bob.0], "archived");
    }

    #[sqlx::test]
    async fn the_purge_takes_only_notifications_archived_long_ago(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let ann = admin(&pg, ws).await;
        let bob = new_member(&pg, ws, "bob@b.c").await;
        let team = TeamStore::list(&pg, ws, ann).await.unwrap()[0].id;
        TeamStore::join(&pg, ws, ann, team, bob).await.unwrap();
        for title in ["old", "recent", "kept"] {
            let new = NewIssue { title: title.into(), assignee: Some(bob), ..NewIssue::default() };
            IssueStore::create(&pg, ws, ann, team, &new).await.unwrap();
        }
        let told = pg.notifications(ws, bob, 50).await.unwrap();
        pg.archive(ws, bob, told[1].id).await.unwrap();
        pg.archive(ws, bob, told[2].id).await.unwrap();
        // "old" was archived 100 days ago; "kept" is old too but still in the inbox.
        sqlx::query("UPDATE notifications SET created_at = now() - interval '100 days'").execute(&pg.0).await.unwrap();
        sqlx::query("UPDATE notifications SET archived_at = now() - interval '100 days' WHERE id = $1")
            .bind(told[2].id.0)
            .execute(&pg.0)
            .await
            .unwrap();
        let before = Utc::now().checked_sub_signed(chrono::TimeDelta::days(90)).unwrap();
        assert_eq!(pg.purge_archived(before).await.unwrap(), 1);
        let mut left: Vec<uuid::Uuid> =
            sqlx::query_scalar("SELECT id FROM notifications").fetch_all(&pg.0).await.unwrap();
        left.sort();
        let mut kept = vec![told[0].id.0, told[1].id.0];
        kept.sort();
        assert_eq!(left, kept);
    }

    #[sqlx::test]
    async fn emails_take_what_is_unread_once_as_each_one_chose(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let ann = admin(&pg, ws).await;
        let bob = new_member(&pg, ws, "bob@b.c").await;
        let team = TeamStore::list(&pg, ws, ann).await.unwrap()[0].id;
        TeamStore::join(&pg, ws, ann, team, bob).await.unwrap();
        let assign = async |title: &str| {
            let new = NewIssue { title: title.into(), assignee: Some(bob), ..NewIssue::default() };
            IssueStore::create(&pg, ws, ann, team, &new).await.unwrap();
        };
        let later = |minutes| Utc::now().checked_add_signed(chrono::TimeDelta::minutes(minutes)).unwrap();
        assign("First").await;
        assert!(pg.take_mailings(Utc::now(), 50).await.unwrap().is_empty(), "too new: may be read in the app");

        let taken = pg.take_mailings(later(3), 50).await.unwrap();
        assert_eq!(taken.len(), 1);
        let Mailing { email, choice, notifications, unsubscribe_token, .. } = &taken[0];
        assert_eq!((email.as_str(), *choice, notifications.len()), ("bob@b.c", EmailNotifications::Hourly, 1));
        assert_eq!((notifications[0].0.as_str(), unsubscribe_token.len()), ("bento", 64));
        let token = unsubscribe_token.clone();
        assert!(pg.take_mailings(later(4), 50).await.unwrap().is_empty(), "mailed once");

        // The next one waits for the next hourly digest; one that could not be sent is taken again.
        assign("Second").await;
        assert!(pg.take_mailings(later(6), 50).await.unwrap().is_empty());
        let taken = pg.take_mailings(later(64), 50).await.unwrap();
        assert_eq!(taken[0].notifications[0].1.issue.as_ref().unwrap().title, "Second");
        pg.untake_mailing(&[taken[0].notifications[0].1.id]).await.unwrap();
        assert_eq!(pg.take_mailings(later(65), 50).await.unwrap().len(), 1);

        // Read in the app, or no emails wanted: none.
        assign("Third").await;
        let id = pg.notifications(ws, bob, 1).await.unwrap()[0].id;
        pg.set_read(ws, bob, id, true).await.unwrap();
        assert!(pg.take_mailings(later(200), 50).await.unwrap().is_empty());
        assert!(matches!(AccountStore::unsubscribe(&pg, "nope").await, Err(StoreError::NotFound)));
        AccountStore::unsubscribe(&pg, &token).await.unwrap();
        assign("Fourth").await;
        assert!(pg.take_mailings(later(400), 50).await.unwrap().is_empty());
    }
}
