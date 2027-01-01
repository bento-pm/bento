//! Who is told that a text names them (ADR-0050). Only those it did not name before are.

use bento_collab::mentioned;
use bento_domain::ports::Result;
use bento_domain::{CommentId, IssueId, Kind, MemberId, NewNotification, WorkspaceId};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{error, inbox, issues};

/// Every member, with their name: someone who left still owns theirs, or `@Ann Lee` would call Ann.
async fn names(tx: &mut PgConnection, workspace: WorkspaceId) -> Result<Vec<(String, String)>> {
    sqlx::query_as(
        "SELECT m.id::text, coalesce(u.name, m.name, '') FROM workspace_members m LEFT JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1 ORDER BY m.id",
    )
    .bind(workspace.0)
    .fetch_all(tx)
    .await
    .map_err(error)
}

/// Those only `after` names, then those only `before` does.
async fn compared(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    before: &str,
    after: &str,
) -> Result<(Vec<MemberId>, Vec<MemberId>)> {
    if !before.contains('@') && !after.contains('@') {
        return Ok(Default::default());
    }
    let names = names(tx, workspace).await?;
    let names: Vec<(&str, &str)> = names.iter().map(|(id, name)| (id.as_str(), name.as_str())).collect();
    let (old, new) = (mentioned(before, &names), mentioned(after, &names));
    let only = |these: &[&str], those: &[&str]| -> Vec<MemberId> {
        let gone = these.iter().filter(|id| !those.contains(id));
        gone.filter_map(|id| Uuid::parse_str(id).ok().map(MemberId)).collect()
    };
    Ok((only(&new, &old), only(&old, &new)))
}

/// Tells `to`, who follow the issue from now on. Returns those who were told.
async fn call(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    actor: Option<MemberId>,
    issue: IssueId,
    (to, what): (&[MemberId], &NewNotification),
) -> Result<Vec<MemberId>> {
    let told = inbox::reach(tx, workspace, actor, to, what).await?;
    inbox::subscribe(tx, workspace, issue, &told).await?;
    Ok(told)
}

/// A comment was written, or changed from `before`. Returns those who were told.
pub(crate) async fn commented(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    (issue, comment): (IssueId, CommentId),
    (before, after): (&str, &str),
) -> Result<Vec<MemberId>> {
    let (new, _) = compared(tx, workspace, before, after).await?;
    let what = NewNotification::about_comment(Kind::Mentioned, issue, comment);
    call(tx, workspace, Some(by), issue, (&new, &what)).await
}

/// The description of an issue, as it is now.
pub(crate) async fn text(tx: &mut PgConnection, issue: IssueId) -> Result<String> {
    sqlx::query_scalar("SELECT d.markdown FROM documents d JOIN issues i ON i.description_id = d.id WHERE i.id = $1")
        .bind(issue.0)
        .fetch_one(tx)
        .await
        .map_err(error)
}

/// A description was written in one go: it was `before`.
pub(crate) async fn described(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: Option<MemberId>,
    issue: IssueId,
    before: &str,
) -> Result<()> {
    note(tx, workspace, by, issue, before).await?;
    tell(tx, workspace, issue).await
}

/// A description is being written: it was `before`. Keeps who came and went until `tell`. The caller holds the issue.
pub(crate) async fn note(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: Option<MemberId>,
    issue: IssueId,
    before: &str,
) -> Result<()> {
    let after = text(tx, issue).await?;
    let (came, went) = compared(tx, workspace, before, &after).await?;
    for (members, was_there) in [(came, false), (went, true)] {
        if members.is_empty() {
            continue;
        }
        // The first word on someone says whether they were there when the writing began.
        sqlx::query(
            "INSERT INTO issue_mention_drafts (workspace_id, issue_id, member_id, actor_id, was_there)
             SELECT $1, $2, unnest($3::uuid[]), $4, $5 ON CONFLICT DO NOTHING",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .bind(members.iter().map(|member| member.0).collect::<Vec<_>>())
        .bind(by.map(|member| member.0))
        .bind(was_there)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    }
    Ok(())
}

/// The writing stopped: tells those who came in the description and are still there.
pub(crate) async fn tell(tx: &mut PgConnection, workspace: WorkspaceId, issue: IssueId) -> Result<()> {
    let waiting: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM issue_mention_drafts WHERE workspace_id = $1 AND issue_id = $2)",
    )
    .bind(workspace.0)
    .bind(issue.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    if !waiting {
        return Ok(());
    }
    // The issue before its drafts, as those who write do: no deadlock.
    issues::lock(tx, workspace, issue).await?;
    let drafts: Vec<(Uuid, Option<Uuid>, bool)> = sqlx::query_as(
        "DELETE FROM issue_mention_drafts WHERE workspace_id = $1 AND issue_id = $2
         RETURNING member_id, actor_id, was_there",
    )
    .bind(workspace.0)
    .bind(issue.0)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    let now = text(tx, issue).await?;
    let (still, _) = compared(tx, workspace, "", &now).await?;
    let what = NewNotification::about_issue(Kind::Mentioned, issue);
    for (member, actor, _) in drafts.into_iter().filter(|(_, _, was_there)| !was_there) {
        let member = MemberId(member);
        if still.contains(&member) {
            call(tx, workspace, actor.map(MemberId), issue, (&[member], &what)).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use bento_collab::Document;
    use bento_domain::ports::{CommentStore, DocumentStore, InboxStore, IssueStore, TeamStore};
    use bento_domain::{Description, IssueChange, NewIssue, TeamDetails, TeamId, TeamKey};
    use sqlx::PgPool;

    use super::*;
    use crate::Postgres;
    use crate::schema_tests::first_workspace;
    use crate::teams::tests::{admin, new_member};

    struct Fixture {
        pg: Postgres,
        ws: WorkspaceId,
        team: TeamId,
        root: MemberId,
        ann: MemberId,
        /// "Ann Lee", whose name starts with another's.
        lee: MemberId,
    }

    impl Fixture {
        async fn new(pool: PgPool) -> Self {
            let pg = Postgres(pool);
            let ws = first_workspace(&pg).await;
            let root = admin(&pg, ws).await;
            let team = TeamStore::list(&pg, ws, root).await.unwrap()[0].id;
            let [ann, lee] = [new_member(&pg, ws, "ann@b.c").await, new_member(&pg, ws, "lee@b.c").await];
            let f = Self { pg, ws, team, root, ann, lee };
            for (member, name) in [(root, "Root"), (ann, "Ann"), (lee, "Ann Lee")] {
                f.rename(member, name).await;
            }
            f
        }

        async fn rename(&self, member: MemberId, name: &str) {
            sqlx::query("UPDATE users SET name = $2 WHERE id = (SELECT user_id FROM workspace_members WHERE id = $1)")
                .bind(member.0)
                .bind(name)
                .execute(&self.pg.0)
                .await
                .unwrap();
        }

        async fn issue(&self, team: TeamId, description: &str) -> IssueId {
            let new = NewIssue { title: "Plan".into(), description: description.into(), ..NewIssue::default() };
            IssueStore::create(&self.pg, self.ws, self.root, team, &new).await.unwrap()
        }

        async fn comment(&self, by: MemberId, issue: IssueId, body: &str) -> CommentId {
            CommentStore::create(&self.pg, self.ws, by, issue, None, body).await.unwrap()
        }

        /// What they were told, the oldest first.
        async fn told(&self, member: MemberId) -> Vec<Kind> {
            let list = self.pg.notifications(self.ws, member, 50).await.unwrap();
            list.iter().rev().map(|n| n.kind).collect()
        }

        async fn follows(&self, member: MemberId, issue: IssueId) -> bool {
            self.pg.subscribed(self.ws, member, issue).await.unwrap()
        }

        async fn open(&self, issue: IssueId) -> Document {
            let document = self.pg.document(self.ws, issue).await.unwrap();
            let (updates, _) = self.pg.updates(self.ws, document, -1).await.unwrap();
            Document::from_updates(updates.iter().map(Vec::as_slice)).unwrap()
        }

        async fn write(&self, by: MemberId, issue: IssueId, doc: &Document, text: &str) {
            IssueStore::edit(&self.pg, self.ws, by, issue, &doc.set_markdown(text)).await.unwrap();
        }

        async fn settle(&self, issue: IssueId) {
            self.pg.settle(self.ws, issue).await.unwrap();
        }
    }

    #[sqlx::test]
    async fn a_comment_tells_those_it_mentions_once_and_they_follow(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let issue = f.issue(f.team, "").await;
        f.comment(f.root, issue, "@Ann, see with @Ann and @Root").await;
        assert_eq!(f.told(f.ann).await, [Kind::Mentioned]);
        assert!(f.follows(f.ann, issue).await);
        assert!(f.told(f.root).await.is_empty(), "not for naming oneself");
        assert!(f.told(f.lee).await.is_empty() && !f.follows(f.lee, issue).await);
        let list = f.pg.notifications(f.ws, f.ann, 50).await.unwrap();
        assert_eq!(list[0].comment.as_deref(), Some("@Ann, see with @Ann and @Root"));
        assert_eq!(list[0].actor.as_ref().unwrap().member, f.root);

        // Ann follows now: mentioned or told of a comment, never both.
        f.comment(f.root, issue, "@Ann again").await;
        f.comment(f.root, issue, "No one").await;
        assert_eq!(f.told(f.ann).await, [Kind::Mentioned, Kind::Mentioned, Kind::Commented]);
        f.comment(f.lee, issue, "`@Ann` in code").await;
        assert_eq!(f.told(f.ann).await.last(), Some(&Kind::Commented));
    }

    #[sqlx::test]
    async fn an_edited_comment_tells_only_those_it_newly_mentions(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let issue = f.issue(f.team, "").await;
        let id = f.comment(f.root, issue, "@Ann").await;
        for body in ["@Ann, look", "@Ann, look with @Ann Lee", "@Ann, look with @Ann Lee."] {
            CommentStore::edit(&f.pg, f.ws, f.root, id, body).await.unwrap();
        }
        assert_eq!((f.told(f.ann).await, f.told(f.lee).await), (vec![Kind::Mentioned], vec![Kind::Mentioned]));
        assert!(f.follows(f.lee, issue).await);
    }

    #[sqlx::test]
    async fn a_description_tells_of_a_mention_once_however_often_it_is_saved(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let issue = f.issue(f.team, "For @Ann").await;
        assert_eq!(f.told(f.ann).await, [Kind::Mentioned], "from the start");
        assert!(f.follows(f.ann, issue).await);

        // Through the API, in one go.
        for text in ["For @Ann and @Ann Lee", "For @Ann and @Ann Lee, soon", "@Ann Lee and @Ann"] {
            let (_, now) = IssueStore::read(&f.pg, f.ws, &bento_domain::IssueRef::Id(issue)).await.unwrap();
            let description = Some(Description { text: text.into(), version: now.version });
            let change = IssueChange { description, ..IssueChange::default() };
            IssueStore::change(&f.pg, f.ws, f.root, issue, &change).await.unwrap();
        }
        // Then live, letter by letter.
        let doc = f.open(issue).await;
        for text in ["@Ann Lee and @Ann.", "@Ann Lee and @Ann. Go", "@Ann Lee and @Ann. Go!"] {
            f.write(f.root, issue, &doc, text).await;
            f.settle(issue).await;
        }
        assert_eq!((f.told(f.ann).await, f.told(f.lee).await), (vec![Kind::Mentioned], vec![Kind::Mentioned]));
    }

    #[sqlx::test]
    async fn a_name_half_typed_or_moved_calls_no_one(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let issue = f.issue(f.team, "").await;
        let doc = f.open(issue).await;
        for end in 1..="@Ann Lee".len() {
            f.write(f.root, issue, &doc, &"@Ann Lee"[..end]).await;
        }
        assert!(f.told(f.lee).await.is_empty(), "still being written");
        f.settle(issue).await;
        f.settle(issue).await;
        assert!(f.told(f.ann).await.is_empty(), "only on the way to another name");
        assert_eq!(f.told(f.lee).await, [Kind::Mentioned]);

        // Cut, and pasted elsewhere. Written then taken back. Named by themself.
        for text in ["", "Moved: @Ann Lee", "Moved: @Ann Lee @Ann ", "Moved: @Ann Lee"] {
            f.write(f.root, issue, &doc, text).await;
        }
        f.settle(issue).await;
        f.write(f.ann, issue, &doc, "Moved: @Ann Lee, by @Ann").await;
        f.settle(issue).await;
        assert!(f.told(f.ann).await.is_empty());
        assert_eq!(f.told(f.lee).await, [Kind::Mentioned]);
        let left: i64 =
            sqlx::query_scalar("SELECT count(*) FROM issue_mention_drafts").fetch_one(&f.pg.0).await.unwrap();
        assert_eq!(left, 0);
    }

    #[sqlx::test]
    async fn who_wrote_a_mention_is_who_tells_of_it(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let issue = f.issue(f.team, "").await;
        let doc = f.open(issue).await;
        f.write(f.ann, issue, &doc, "@Ann Lee").await;
        f.write(f.root, issue, &doc, "@Ann Lee, please").await;
        f.settle(issue).await;
        assert_eq!(f.pg.notifications(f.ws, f.lee, 50).await.unwrap()[0].actor.as_ref().unwrap().member, f.ann);

        // In the trash before its writer stops: nothing to tell, nothing breaks.
        f.write(f.root, issue, &doc, "@Ann Lee, please, @Ann").await;
        f.pg.trash(f.ws, f.root, issue).await.unwrap();
        f.settle(issue).await;
        assert!(f.told(f.ann).await.is_empty());
    }

    #[sqlx::test]
    async fn whoever_may_not_see_the_issue_is_not_told(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let (guest, gone, stranger) = (f.ann, f.lee, new_member(&f.pg, f.ws, "eve@b.c").await);
        for (member, name) in [(guest, "Guest"), (gone, "Gone"), (stranger, "Eve")] {
            f.rename(member, name).await;
        }
        sqlx::query("DELETE FROM team_members WHERE member_id = $1").bind(guest.0).execute(&f.pg.0).await.unwrap();
        for (sql, member) in [
            ("UPDATE workspace_members SET role = 'guest' WHERE id = $1", guest),
            ("UPDATE workspace_members SET deactivated_at = now() WHERE id = $1", gone),
        ] {
            sqlx::query(sql).bind(member.0).execute(&f.pg.0).await.unwrap();
        }
        // Someone of another workspace, under a name no one has here.
        let (other, ..) = crate::schema_tests::other_tenant(&f.pg.0).await;
        let outsider = new_member(&f.pg, WorkspaceId(other), "out@b.c").await;
        f.rename(outsider, "Outsider").await;

        let all = "@Guest @Gone @Eve @Outsider";
        let key = TeamKey::try_from("SEC".to_owned()).unwrap();
        let secret = TeamDetails { key, name: "Secret".into(), private: true };
        let secret = TeamStore::create(&f.pg, f.ws, f.root, &secret).await.unwrap();
        for team in [f.team, secret] {
            let issue = f.issue(team, all).await;
            let comment = f.comment(f.root, issue, all).await;
            CommentStore::edit(&f.pg, f.ws, f.root, comment, "-").await.unwrap();
            CommentStore::edit(&f.pg, f.ws, f.root, comment, all).await.unwrap();
            for member in [guest, gone] {
                assert!(f.told(member).await.is_empty() && !f.follows(member, issue).await);
            }
            assert_eq!(f.follows(stranger, issue).await, team == f.team, "a member, but not of the private team");
        }
        assert_eq!(f.told(stranger).await, [Kind::Mentioned; 3], "of the open team only");
        assert!(f.pg.notifications(WorkspaceId(other), outsider, 50).await.unwrap().is_empty());

        // A guest hears of the issues of their own teams.
        sqlx::query("INSERT INTO team_members (workspace_id, team_id, member_id) VALUES ($1, $2, $3)")
            .bind(f.ws.0)
            .bind(f.team.0)
            .bind(guest.0)
            .execute(&f.pg.0)
            .await
            .unwrap();
        f.issue(f.team, "@Guest").await;
        assert_eq!(f.told(guest).await, [Kind::Mentioned]);
    }
}
