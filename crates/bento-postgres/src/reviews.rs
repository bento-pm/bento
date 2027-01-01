use async_trait::async_trait;
use bento_domain::ports::{Result, ReviewStore, StoreError};
use bento_domain::{
    AgentSessionId, AttachmentId, ChangeOp, IssueChange, IssueId, LinkKind, LinkState, MemberId, NewReview, Review,
    ReviewId, ReviewNote, RuleSignature, SentBack, Side, Verdict, WorkflowStateId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, agent_sessions, error, issues, links, log};

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    issue_id: Uuid,
    url: String,
    session_id: Option<Uuid>,
    attachment_id: Option<Uuid>,
    head: String,
    author_id: Option<Uuid>,
    rule: Option<String>,
    rule_by: Option<Uuid>,
    verdict: String,
    text: String,
    via: Option<String>,
    created_at: DateTime<Utc>,
    outdated: bool,
    replaced: bool,
}

/// The work is back: the issue goes to its team's first `started` state but the one of reviews. One closed, or
/// there already, stays.
async fn to_work(tx: &mut PgConnection, workspace: WorkspaceId, by: MemberId, issue: IssueId) -> Result<()> {
    let first: Option<Uuid> = sqlx::query_scalar(
        "SELECT f.id FROM issues i JOIN workflow_states s ON s.id = i.state_id
         JOIN LATERAL (SELECT d.id FROM workflow_states d WHERE d.team_id = i.team_id AND d.category = 'started'
                       ORDER BY (d.role = 'review') IS TRUE, d.position, d.id LIMIT 1) f ON f.id <> i.state_id
         WHERE i.id = $1 AND s.category NOT IN ('completed', 'canceled')",
    )
    .bind(issue.0)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    let Some(first) = first else { return Ok(()) };
    let change = IssueChange { state: Some(WorkflowStateId(first)), ..IssueChange::default() };
    issues::change(tx, workspace, by, (issue, &change), &[]).await.map(drop)
}

#[async_trait]
impl ReviewStore for Postgres {
    async fn reviews(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<Review>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT r.*, l.head IS DISTINCT FROM r.head AS outdated,
                    EXISTS (SELECT 1 FROM reviews n WHERE n.issue_id = r.issue_id AND n.url = r.url
                                                      AND n.head = r.head AND n.seq > r.seq) AS replaced
             FROM reviews r LEFT JOIN external_links l ON l.issue_id = r.issue_id AND l.url = r.url
             WHERE r.workspace_id = $1 AND r.issue_id = $2 ORDER BY r.seq DESC",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
        let mut notes: Vec<(Uuid, String, i32, String, String)> = sqlx::query_as(
            "SELECT review_id, path, line, side, text FROM review_notes
             WHERE review_id = ANY($1) ORDER BY review_id, position",
        )
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter()
            .map(|row| {
                let unknown = |what: &str| StoreError::backend(format!("unknown in a review: {what}"));
                let own = notes.extract_if(.., |note| note.0 == row.id).map(|(_, path, line, side, text)| {
                    let side = Side::parse(&side).ok_or_else(|| unknown(&side))?;
                    Ok(ReviewNote { path, line, side, text })
                });
                Ok(Review {
                    id: ReviewId(row.id),
                    author: row.author_id.map(MemberId),
                    rule: row.rule.zip(row.rule_by).map(|(name, by)| RuleSignature { name, author: MemberId(by) }),
                    session: row.session_id.map(AgentSessionId),
                    diff: row.attachment_id.map(AttachmentId),
                    said: NewReview {
                        notes: own.collect::<Result<_>>()?,
                        issue: IssueId(row.issue_id),
                        url: row.url,
                        head: row.head,
                        verdict: Verdict::parse(&row.verdict).ok_or_else(|| unknown(&row.verdict))?,
                        text: row.text,
                        via: row.via,
                    },
                    created_at: row.created_at,
                    outdated: row.outdated,
                    replaced: row.replaced,
                })
            })
            .collect()
    }

    async fn review(&self, workspace: WorkspaceId, by: MemberId, new: &NewReview) -> Result<SentBack> {
        let mut tx = self.tenant(workspace).await?;
        // Whoever writes a link holds its issue too: the commit cannot move before this is kept.
        let issue = issues::lock_open(&mut tx, workspace, new.issue).await?;
        let link = links::one(&mut tx, new.issue, &new.url).await?;
        let link = link
            .filter(|link| link.kind == LinkKind::MergeRequest)
            .ok_or_else(|| StoreError::Invalid("link".into()))?;
        if matches!(link.state, Some(LinkState::Merged | LinkState::Closed)) {
            return Err(StoreError::Invalid("closed".into()));
        }
        if link.head.as_ref() != Some(&new.head) {
            return Err(StoreError::Invalid("head".into()));
        }
        let id = ReviewId::new();
        sqlx::query(
            "INSERT INTO reviews (id, workspace_id, issue_id, url, session_id, head, author_id, verdict, text,
                                  attachment_id, via)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(new.issue.0)
        .bind(&new.url)
        .bind(link.session.map(|s| s.0))
        .bind(&new.head)
        .bind(by.0)
        .bind(new.verdict.as_str())
        .bind(&new.text)
        .bind(link.attachment.map(|a| a.0))
        .bind(&new.via)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        for (position, note) in (0_i32..).zip(&new.notes) {
            sqlx::query(
                "INSERT INTO review_notes (review_id, position, path, line, side, text) VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(id.0)
            .bind(position)
            .bind(&note.path)
            .bind(note.line)
            .bind(note.side.as_str())
            .bind(&note.text)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        }
        let mut sent = SentBack::No;
        if new.verdict == Verdict::ChangesRequested {
            links::call_off_merge(&mut tx, new.issue, &new.url).await?;
            to_work(&mut tx, workspace, by, new.issue).await?;
            if let Some(session) = link.session {
                sent = agent_sessions::send_back(&mut tx, workspace, by, new, session).await?;
            }
        }
        let next = if let SentBack::To(next) = sent { Some(next) } else { None };
        let payload = json!({
            "review": id, "url": new.url, "head": new.head, "verdict": new.verdict.as_str(), "text": new.text,
            "notes": new.notes.len(), "session": link.session, "next_session": next, "via": new.via,
        });
        log::event(&mut tx, workspace, by, "review.submitted", ("issue", new.issue.0), &payload).await?;
        // Reviews are read with the links they are of.
        let concerned = json!({ "team": issue.team, "issue": new.issue });
        log::change(&mut tx, workspace, ("links", new.issue.0), ChangeOp::Upsert, &concerned).await?;
        tx.commit().await.map_err(error)?;
        Ok(sent)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{
        AgentSessionStore, AgentStore, AttachmentStore, EventStore, InboxStore, IssueStore, LinkStore, MemberStore,
        TeamStore,
    };
    use bento_domain::{
        AgentDetails, AgentSession, Attachment, IssueRef, LaunchMode, NewAgent, NewApiKey, NewIssue, RunnerSign,
        SessionEnd, SessionStatus, StateCategory, Usage,
    };
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    const URL: &str = "https://g.example/pr/1";

    #[sqlx::test]
    async fn a_review_is_of_one_commit_and_sends_the_work_back(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let details = AgentDetails {
            name: "Fixer".into(),
            mode: LaunchMode::Headless,
            settings: Default::default(),
            on_owner_leave: Default::default(),
        };
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "h".into(), expires_at: None };
        let agent = pg.add_agent(ws, admin, &NewAgent { details, key }).await.unwrap();
        let new = NewIssue { title: "T".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
        let sign = RunnerSign { name: "box".into(), labels: vec![], person: false };
        let run = async |session| -> AgentSession {
            let (taken, claim) = pg.claim(ws, agent, &sign, Some(session), 60).await.unwrap().unwrap();
            let end = SessionEnd {
                status: SessionStatus::Succeeded,
                summary: None,
                branch: Some("fix/x".into()),
                pull_request: Some(URL.into()),
                usage: Usage::default(),
                decisions: vec![],
            };
            pg.finish(ws, agent, session, claim, &end).await.unwrap();
            taken
        };
        let first = pg.launch(ws, admin, issue, agent, &[]).await.unwrap();
        run(first).await;
        let wanted = pg.notifications(ws, admin, 50).await.unwrap();
        assert_eq!(wanted.iter().filter(|n| n.kind == bento_domain::Kind::ReviewWanted).count(), 1);

        let review = |head: &str, verdict| NewReview {
            issue,
            url: URL.into(),
            head: head.into(),
            verdict,
            text: "Almost.".into(),
            notes: vec![ReviewNote { path: "a.rs".into(), line: 3, side: Side::Old, text: "Why?".into() }],
            via: Some("Cli".into()),
        };
        let refused = |r: Result<SentBack>, why: &str| matches!(r, Err(StoreError::Invalid(w)) if w == why);
        assert!(refused(pg.review(ws, admin, &review("aaa", Verdict::Approved)).await, "head"), "none known yet");
        let push = async |head: &str, state| {
            let mut link = LinkStore::list(&pg, ws, issue).await.unwrap().remove(0);
            (link.head, link.state) = (Some(head.into()), Some(state));
            pg.upsert(ws, admin, &link, (None, None)).await.unwrap();
        };
        push("aaa", LinkState::Open).await;
        assert_eq!(pg.review(ws, admin, &review("aaa", Verdict::Approved)).await.unwrap(), SentBack::No);
        let marks = async || {
            let list = pg.reviews(ws, issue).await.unwrap();
            list.into_iter().map(|r| (r.said.verdict, r.outdated, r.replaced)).collect::<Vec<_>>()
        };
        assert_eq!(marks().await, [(Verdict::Approved, false, false)]);
        assert_eq!(pg.reviews(ws, issue).await.unwrap()[0].said.via.as_deref(), Some("Cli"));
        push("bbb", LinkState::Open).await;
        assert_eq!(marks().await, [(Verdict::Approved, true, false)], "a push after an approval");
        assert!(refused(pg.review(ws, admin, &review("aaa", Verdict::Approved)).await, "head"));

        let state = async || {
            let (read, _) = IssueStore::read(&pg, ws, &IssueRef::Id(issue)).await.unwrap();
            let states: Vec<_> = pg.states(ws, team).await.unwrap();
            states.into_iter().filter(|s| s.category == StateCategory::Started).position(|s| s.id == read.state)
        };
        assert_ne!(state().await, Some(0), "in review");
        let ask = review("bbb", Verdict::ChangesRequested);
        let SentBack::To(second) = pg.review(ws, admin, &ask).await.unwrap() else { panic!("not sent back") };
        assert_eq!(state().await, Some(0), "back to work");
        assert_eq!(pg.review(ws, admin, &ask).await.unwrap(), SentBack::Busy);
        assert_eq!(
            marks().await,
            [
                (Verdict::ChangesRequested, false, false),
                (Verdict::ChangesRequested, false, true),
                (Verdict::Approved, true, false)
            ]
        );
        assert_eq!(pg.reviews(ws, issue).await.unwrap()[0].said, ask, "kept as it was sent");
        let events = pg.about(ws, issue.0, None, 100).await.unwrap();
        assert_eq!(events.iter().filter(|e| e.name == "review.submitted").count(), 3);

        let taken = run(second).await;
        assert_eq!((taken.follows, taken.from_branch.as_deref()), (Some(first), Some("fix/x")));
        assert_eq!(taken.instructions, Some(ask.instructions()));
        pg.deactivate_agent(ws, admin, agent).await.unwrap();
        assert_eq!(pg.review(ws, admin, &ask).await.unwrap(), SentBack::Gone);
        push("bbb", LinkState::Merged).await;
        assert!(refused(pg.review(ws, admin, &review("bbb", Verdict::Approved)).await, "closed"));
        LinkStore::delete(&pg, ws, admin, issue, URL).await.unwrap();
        assert_eq!(marks().await.len(), 4, "decisions stay once the link is gone");
    }

    #[sqlx::test]
    async fn the_work_of_a_person_is_reviewed_too(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let new = NewIssue { title: "T".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
        let link = bento_domain::ExternalLink {
            issue,
            session: None,
            kind: LinkKind::MergeRequest,
            provider: bento_domain::LinkProvider::Other,
            url: URL.into(),
            title: None,
            state: Some(LinkState::Draft),
            head: Some("aaa".into()),
            ci_status: bento_domain::CiStatus::None,
            ci_url: None,
            attachment: None,
            attachment_at: None,
            mergeable: None,
            undone: None,
            merge: None,
            updated_at: Utc::now(),
        };
        pg.upsert(ws, admin, &link, (None, None)).await.unwrap();
        for verdict in [Verdict::ChangesRequested, Verdict::Approved] {
            let said = NewReview {
                issue,
                url: URL.into(),
                head: "aaa".into(),
                verdict,
                text: "Almost.".into(),
                notes: vec![],
                via: None,
            };
            assert_eq!(pg.review(ws, admin, &said).await.unwrap(), SentBack::No);
        }
        assert_eq!(pg.reviews(ws, issue).await.unwrap()[0].diff, None);
        let kept = pg.reviews(ws, issue).await.unwrap();
        assert_eq!((kept[0].replaced, kept[1].replaced), (false, true), "the last one counts");
        assert!(pg.sessions(ws, issue).await.unwrap().is_empty());
    }

    #[sqlx::test]
    async fn the_diff_a_review_was_made_on_is_kept_until_the_merge_request_closes(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let new = NewIssue { title: "T".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
        let push = async |head: &str, state| {
            let id = AttachmentId::new();
            let diff = Attachment {
                id,
                issue,
                comment: None,
                file_name: format!("diff-{head}.diff"),
                content_type: "text/plain".into(),
                size: 1,
                uploaded_by: admin,
                created_at: Utc::now(),
            };
            AttachmentStore::create(&pg, ws, admin, &diff).await.unwrap();
            let link = bento_domain::ExternalLink {
                issue,
                session: None,
                kind: LinkKind::MergeRequest,
                provider: bento_domain::LinkProvider::Other,
                url: URL.into(),
                title: None,
                state: Some(state),
                head: Some(head.into()),
                ci_status: bento_domain::CiStatus::None,
                ci_url: None,
                attachment: Some(id),
                attachment_at: None,
                mergeable: None,
                undone: None,
                merge: None,
                updated_at: Utc::now(),
            };
            (id, pg.upsert(ws, admin, &link, (None, None)).await.unwrap().1)
        };
        let review = async |head: &str| {
            let said = NewReview {
                issue,
                url: URL.into(),
                head: head.into(),
                verdict: Verdict::Approved,
                text: String::new(),
                notes: vec![],
                via: None,
            };
            pg.review(ws, admin, &said).await.unwrap();
        };
        let diffs = async || -> Vec<_> { pg.reviews(ws, issue).await.unwrap().into_iter().map(|r| r.diff).collect() };
        let (one, _) = push("aaa", LinkState::Open).await;
        review("aaa").await;
        let (two, gone) = push("bbb", LinkState::Open).await;
        assert!(gone.is_empty(), "it was reviewed");
        let (three, gone) = push("ccc", LinkState::Open).await;
        assert_eq!(gone, [two], "no one reviewed that one");
        review("ccc").await;
        assert_eq!(diffs().await, [Some(three), Some(one)]);
        let (last, mut gone) = push("ddd", LinkState::Merged).await;
        gone.sort_by_key(|id| id.0);
        assert_eq!(gone, [one, three]);
        assert_eq!(diffs().await, [None, None]);
        review_refused(&pg, ws, admin, issue).await;
        assert_eq!(LinkStore::delete(&pg, ws, admin, issue, URL).await.unwrap(), [last]);
    }

    async fn review_refused(pg: &Postgres, ws: WorkspaceId, by: MemberId, issue: IssueId) {
        let said = NewReview {
            issue,
            url: URL.into(),
            head: "ddd".into(),
            verdict: Verdict::Approved,
            text: String::new(),
            notes: vec![],
            via: None,
        };
        assert!(pg.review(ws, by, &said).await.is_err(), "merged");
    }
}
