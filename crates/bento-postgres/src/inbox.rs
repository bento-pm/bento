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
    Actor, ChangeOp, IssueId, IssueSummary, Kind, MemberId, NewNotification, Notification, NotificationId,
    StateCategory, UserId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, error, log};

/// Whether `m`, a row of `workspace_members`, may see the issue `i` of team `t`; `x` is `m` in `team_members`.
macro_rules! sees {
    () => {
        "(x.member_id IS NOT NULL OR m.role IN ('admin', 'owner') OR (NOT t.private AND m.role <> 'guest'))"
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
    let mut seen = Vec::with_capacity(to.len());
    for &member in to {
        if seen.contains(&member) || Some(member) == actor {
            continue;
        }
        seen.push(member);
        let id = NotificationId::new();
        let told = sqlx::query(concat!(
            "INSERT INTO notifications (id, workspace_id, recipient_id, actor_id, kind, issue_id, comment_id, payload)
             SELECT $1, $2, m.id, $4, $5, $6, $7, $8 FROM workspace_members m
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
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        if told.rows_affected() > 0 {
            changed(tx, workspace, member, id, ChangeOp::Upsert).await?;
        }
    }
    Ok(())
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
async fn changed(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    member: MemberId,
    id: NotificationId,
    op: ChangeOp,
) -> Result<()> {
    log::change(tx, workspace, ("notification", id.0), op, &json!({ "member": member })).await
}

#[derive(sqlx::FromRow)]
struct Row {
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
}

fn notification(row: Row) -> Result<Notification> {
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
    })
}

#[async_trait]
impl InboxStore for Postgres {
    async fn notifications(&self, workspace: WorkspaceId, member: MemberId, limit: u16) -> Result<Vec<Notification>> {
        let rows: Vec<Row> = sqlx::query_as(concat!(
            "SELECT n.id, n.kind, n.actor_id AS actor, a.user_id AS user, coalesce(u.name, a.name) AS name,
                    u.avatar_key, i.id AS issue, t.key, i.number, i.title, s.name AS state, s.category, s.color,
                    CASE WHEN c.deleted_at IS NULL THEN c.body END AS comment, n.payload, n.created_at, n.read_at
             FROM notifications n
             JOIN workspace_members m ON m.id = n.recipient_id
             LEFT JOIN workspace_members a ON a.id = n.actor_id
             LEFT JOIN users u ON u.id = a.user_id
             LEFT JOIN issues i ON i.id = n.issue_id
             LEFT JOIN teams t ON t.id = i.team_id
             LEFT JOIN workflow_states s ON s.id = i.state_id
             LEFT JOIN comments c ON c.id = n.comment_id
             LEFT JOIN team_members x ON x.team_id = t.id AND x.member_id = m.id
             WHERE n.workspace_id = $1 AND n.recipient_id = $2 AND n.archived_at IS NULL
               AND (n.issue_id IS NULL OR (i.deleted_at IS NULL AND ",
            sees!(),
            "))
             ORDER BY n.created_at DESC, n.id DESC LIMIT $3"
        ))
        .bind(workspace.0)
        .bind(member.0)
        .bind(i64::from(limit))
        .fetch_all(&self.0)
        .await
        .map_err(error)?;
        rows.into_iter().map(notification).collect()
    }

    async fn set_read(&self, workspace: WorkspaceId, member: MemberId, id: NotificationId, read: bool) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
        let done = sqlx::query(
            "UPDATE notifications SET read_at = CASE WHEN $4 THEN coalesce(read_at, now()) END
             WHERE workspace_id = $1 AND recipient_id = $2 AND id = $3 AND archived_at IS NULL",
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
        let mut tx = self.0.begin().await.map_err(error)?;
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
        let mut tx = self.0.begin().await.map_err(error)?;
        let read: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE notifications SET read_at = now()
             WHERE workspace_id = $1 AND recipient_id = $2 AND read_at IS NULL AND archived_at IS NULL RETURNING id",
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

    async fn subscribed(&self, workspace: WorkspaceId, member: MemberId, issue: IssueId) -> Result<bool> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM issue_subscribers WHERE workspace_id = $1 AND issue_id = $2 AND member_id = $3)",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .bind(member.0)
        .fetch_one(&self.0)
        .await
        .map_err(error)
    }

    async fn subscribe(&self, workspace: WorkspaceId, member: MemberId, issue: IssueId, on: bool) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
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

    async fn purge_archived(&self, before: DateTime<Utc>) -> Result<u64> {
        let delete = "DELETE FROM notifications WHERE id IN
             (SELECT id FROM notifications WHERE archived_at < $1 LIMIT $2)";
        crate::purge(&self.0, delete, before).await
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{CommentStore, IssueStore, TeamStore};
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
}
