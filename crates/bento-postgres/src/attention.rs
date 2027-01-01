//! What waits for a person (#307): one query per kind, whatever the number of sessions.

use bento_domain::ports::{Result, StoreError};
use bento_domain::{
    Actor, AgentSessionId, AttentionItem, AttentionKind, CiStatus, IssueId, IssueSummary, MemberId, StateCategory,
    ToReview, WorkspaceId,
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::agent_sessions::owner;
use crate::error;
use crate::inbox::sees;

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    since: DateTime<Utc>,
    issue_id: Uuid,
    key: String,
    number: i64,
    issue_title: String,
    state: String,
    category: String,
    color: String,
    session_id: Option<Uuid>,
    agent_id: Option<Uuid>,
    agent_name: Option<String>,
    waiting_for: Option<String>,
    choices: Option<Vec<String>>,
    summary: Option<String>,
    cost_micros: Option<i64>,
    url: Option<String>,
    title: Option<String>,
    head: Option<String>,
    ci_status: Option<String>,
    ci_url: Option<String>,
    diff_bytes: Option<i64>,
    criteria: i64,
    proved: i64,
}

/// What `m`, the member `$2`, sees and `$rest` keeps, of the sessions `s` and links `l` that `$from` joins to issues `i`.
macro_rules! select {
    ($id:literal, $since:literal, $from:literal, $($rest:expr),+) => {
        concat!(
            "SELECT ", $id, " AS id, ", $since, " AS since, i.id AS issue_id, t.key, i.number, i.title AS issue_title,
                    w.name AS state, w.category, w.color, s.id AS session_id, a.id AS agent_id, a.name AS agent_name,
                    s.waiting_for, s.choices, s.summary, s.cost_micros, l.url, l.title, l.head, l.ci_status, l.ci_url,
                    (SELECT d.size_bytes FROM attachments d WHERE d.id = l.attachment_id) AS diff_bytes,
                    (SELECT count(*) FROM issue_criteria c WHERE c.issue_id = i.id) AS criteria,
                    (SELECT count(*) FROM session_evidence e
                     JOIN issue_criteria c ON c.issue_id = i.id AND c.id = e.criterion_id AND c.text = e.criterion
                     WHERE e.session_id = s.id AND e.result = 'met'
                       AND (e.head IS NULL OR l.head IS NULL OR e.head = l.head
                            OR (length(e.head) >= 7 AND starts_with(l.head, e.head)))) AS proved
             FROM ", $from, "
             JOIN teams t ON t.id = i.team_id JOIN workflow_states w ON w.id = i.state_id
             JOIN workspace_members m ON m.workspace_id = i.workspace_id AND m.id = $2 AND m.kind = 'user'
             LEFT JOIN workspace_members a ON a.id = s.agent_id
             LEFT JOIN team_members x ON x.team_id = t.id AND x.member_id = m.id
             WHERE i.workspace_id = $1 AND i.deleted_at IS NULL AND ", sees!(), " AND ", $($rest),+
        )
    };
}

const ANSWERS: &str = select!(
    "s.id",
    "s.updated_at",
    "agent_sessions s JOIN issues i ON i.id = s.issue_id LEFT JOIN external_links l ON FALSE",
    "s.workspace_id = $1 AND s.status = 'waiting' AND s.answer IS NULL
     AND (EXISTS (SELECT 1 FROM agent_session_answerers r WHERE r.session_id = s.id AND r.member_id = m.id)
          OR coalesce(",
    owner!(),
    " = m.id, m.role IN ('admin', 'owner')))"
);
// Without its commit, nothing can be said of a merge request.
const REVIEWS: &str = select!(
    "l.id",
    "l.updated_at",
    "external_links l JOIN issues i ON i.id = l.issue_id LEFT JOIN agent_sessions s ON s.id = l.session_id",
    "l.workspace_id = $1 AND l.kind = 'merge_request' AND l.state = 'open' AND l.head IS NOT NULL
     AND l.ci_status NOT IN ('pending', 'running')
     AND NOT EXISTS (SELECT 1 FROM reviews r WHERE r.issue_id = l.issue_id AND r.url = l.url AND r.head = l.head)
     AND (i.assignee_id = m.id OR ",
    owner!(),
    " = m.id)"
);
const FAILURES: &str = select!(
    "s.id",
    "coalesce(s.ended_at, s.updated_at)",
    "agent_sessions s JOIN issues i ON i.id = s.issue_id LEFT JOIN external_links l ON FALSE",
    "s.workspace_id = $1 AND s.status = 'failed' AND s.purpose = 'work'
     AND w.category NOT IN ('completed', 'canceled')
     AND NOT EXISTS (SELECT 1 FROM agent_sessions n WHERE n.issue_id = s.issue_id AND n.purpose = 'work'
                                                      AND (n.created_at, n.id) > (s.created_at, s.id))
     AND NOT EXISTS (SELECT 1 FROM attention_dismissals d WHERE d.member_id = m.id AND d.session_id = s.id) AND ",
    owner!(),
    " = m.id"
);

fn item(kind: AttentionKind, row: Row) -> Result<AttentionItem> {
    let unknown = |what: &str| StoreError::backend(format!("unknown in what waits: {what}"));
    let review = match (row.url, row.head) {
        (Some(url), Some(head)) => {
            let ci = row.ci_status.unwrap_or_default();
            Some(ToReview {
                url,
                title: row.title,
                head,
                ci_status: CiStatus::parse(&ci).ok_or_else(|| unknown(&ci))?,
                ci_url: row.ci_url,
                diff_bytes: row.diff_bytes,
            })
        }
        _ => None,
    };
    let agent = row.agent_id.zip(row.agent_name);
    Ok(AttentionItem {
        id: row.id,
        kind,
        since: row.since,
        issue: IssueSummary {
            id: IssueId(row.issue_id),
            identifier: format!("{}-{}", row.key, row.number),
            title: row.issue_title,
            state: row.state,
            category: StateCategory::parse(&row.category).ok_or_else(|| unknown(&row.category))?,
            color: row.color,
        },
        session: row.session_id.map(AgentSessionId),
        agent: agent.map(|(id, name)| Actor { member: MemberId(id), user: None, name, avatar_key: None }),
        question: row.waiting_for.filter(|_| kind == AttentionKind::Answer),
        choices: row.choices.unwrap_or_default(),
        summary: row.summary,
        review,
        criteria: row.criteria,
        proved: row.proved,
        cost_micros: row.cost_micros.unwrap_or_default(),
    })
}

// shortcut: all of one person's items are read and sorted here, then cut into pages; sort in the database if someone
// ever has thousands waiting.
pub(crate) async fn list(
    tx: &mut sqlx::PgConnection,
    workspace: WorkspaceId,
    member: MemberId,
) -> Result<Vec<AttentionItem>> {
    let kinds = [(AttentionKind::Answer, ANSWERS), (AttentionKind::Review, REVIEWS), (AttentionKind::Failed, FAILURES)];
    let mut items = Vec::new();
    for (kind, query) in kinds {
        let rows: Vec<Row> =
            sqlx::query_as(query).bind(workspace.0).bind(member.0).fetch_all(&mut *tx).await.map_err(error)?;
        for row in rows {
            items.push(item(kind, row)?);
        }
    }
    items.sort_by_key(AttentionItem::rank);
    Ok(items)
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{
        AgentSessionStore, AgentStore, InboxStore, IssueStore, LinkStore, MemberStore, ReviewStore, TeamStore,
    };
    use bento_domain::{
        AgentDetails, ExternalLink, LaunchMode, LinkKind, LinkProvider, LinkState, NewAgent, NewApiKey, NewIssue,
        NewReview, Proof, RunnerSign, SessionEnd, SessionReport, SessionStatus, Usage, Verdict,
    };
    use bento_domain::{EvidenceKind, EvidenceResult};
    use sqlx::PgPool;

    use super::*;
    use crate::Postgres;
    use crate::schema_tests::first_workspace;

    struct Fixture {
        pg: Postgres,
        ws: WorkspaceId,
        /// An admin, who launches the agent.
        ann: MemberId,
        /// A member.
        bob: MemberId,
        agent: MemberId,
        team: bento_domain::TeamId,
        issue: IssueId,
    }

    impl Fixture {
        async fn new(pool: PgPool) -> Self {
            let pg = Postgres(pool);
            let ws = first_workspace(&pg).await;
            let ann = pg.members(ws).await.unwrap().remove(0).id;
            let bob = MemberId(
                sqlx::query_scalar(
                    "WITH u AS (INSERT INTO users (id, email, name) VALUES (gen_random_uuid(), 'bob@b.c', 'Bob')
                                RETURNING id)
                     INSERT INTO workspace_members (id, workspace_id, user_id, kind, role)
                     SELECT gen_random_uuid(), $1, id, 'user', 'member' FROM u RETURNING id",
                )
                .bind(ws.0)
                .fetch_one(&pg.0)
                .await
                .unwrap(),
            );
            let details = AgentDetails {
                name: "Fixer".into(),
                mode: LaunchMode::Headless,
                settings: Default::default(),
                on_owner_leave: Default::default(),
            };
            let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "h".into(), expires_at: None };
            let agent = pg.add_agent(ws, ann, &NewAgent { details, key }).await.unwrap();
            let team = TeamStore::list(&pg, ws, ann).await.unwrap().remove(0).id;
            let new = NewIssue {
                title: "T".into(),
                criteria: vec!["It saves".into(), "It says so".into()],
                ..NewIssue::default()
            };
            let issue = IssueStore::create(&pg, ws, ann, team, &new).await.unwrap();
            Self { pg, ws, ann, bob, agent, team, issue }
        }

        async fn kinds(&self, who: MemberId) -> Vec<AttentionKind> {
            self.pg.attention(self.ws, who).await.unwrap().iter().map(|item| item.kind).collect()
        }

        /// Launches the agent, and takes its session.
        async fn run(&self) -> (AgentSessionId, Uuid) {
            let session = self.pg.launch(self.ws, self.ann, self.issue, self.agent, &[]).await.unwrap();
            let sign = RunnerSign { name: "box".into(), labels: vec![], person: false };
            let taken = self.pg.claim(self.ws, self.agent, &sign, Some(session), 60).await.unwrap().unwrap();
            (session, taken.1)
        }

        async fn finish(&self, (session, claim): (AgentSessionId, Uuid), status: SessionStatus, url: Option<&str>) {
            let end = SessionEnd {
                status,
                summary: Some("So it went.".into()),
                branch: None,
                pull_request: url.map(str::to_owned),
                usage: Usage { cost_micros: 5, ..Usage::default() },
                decisions: vec![],
            };
            self.pg.finish(self.ws, self.agent, session, claim, &end).await.unwrap();
        }

        async fn push(&self, head: &str, ci_status: CiStatus, state: LinkState) {
            let mut link: ExternalLink = LinkStore::list(&self.pg, self.ws, self.issue).await.unwrap().remove(0);
            (link.head, link.ci_status, link.state) = (Some(head.into()), ci_status, Some(state));
            self.pg.upsert(self.ws, self.ann, &link, (None, None)).await.unwrap();
        }
    }

    #[sqlx::test]
    async fn a_question_waits_for_who_may_answer(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let (session, claim) = f.run().await;
        assert!(f.kinds(f.ann).await.is_empty(), "it works");
        let ask = SessionReport {
            status: Some(SessionStatus::Waiting),
            waiting_for: Some("Which one?".into()),
            choices: Some(vec!["A".into(), "B".into()]),
            external_url: None,
        };
        f.pg.report(f.ws, f.agent, session, claim, &ask).await.unwrap();
        let item = f.pg.attention(f.ws, f.ann).await.unwrap().remove(0);
        assert_eq!((item.kind, item.question.as_deref()), (AttentionKind::Answer, Some("Which one?")));
        assert_eq!((item.choices.len(), item.agent.unwrap().name.as_str()), (2, "Fixer"));
        assert!(f.kinds(f.bob).await.is_empty() && f.kinds(f.agent).await.is_empty());
        AgentSessionStore::invite(&f.pg, f.ws, f.ann, session, f.bob, true).await.unwrap();
        assert_eq!(f.kinds(f.bob).await, [AttentionKind::Answer], "invited");
        f.pg.answer(f.ws, f.bob, session, "A").await.unwrap();
        assert!(f.kinds(f.ann).await.is_empty() && f.kinds(f.bob).await.is_empty(), "answered, for both");

        // Without an owner, the admins answer.
        f.pg.report(
            f.ws,
            f.agent,
            session,
            claim,
            &SessionReport { status: Some(SessionStatus::Running), ..Default::default() },
        )
        .await
        .unwrap();
        f.pg.report(f.ws, f.agent, session, claim, &ask).await.unwrap();
        AgentSessionStore::invite(&f.pg, f.ws, f.ann, session, f.bob, false).await.unwrap();
        sqlx::query("UPDATE agent_sessions SET started_by = NULL").execute(&f.pg.0).await.unwrap();
        assert_eq!((f.kinds(f.ann).await.len(), f.kinds(f.bob).await.len()), (1, 0));
    }

    #[sqlx::test]
    async fn a_merge_request_waits_for_a_review_of_its_commit(pool: PgPool) {
        const URL: &str = "https://g.example/pr/1";
        let f = Fixture::new(pool).await;
        let (session, claim) = f.run().await;
        let criterion = f.pg.criteria(f.ws, f.issue).await.unwrap()[0].id;
        let proof = Proof {
            criterion,
            result: EvidenceResult::Met,
            kind: EvidenceKind::Note,
            text: "Seen".into(),
            attachment: None,
            url: None,
            head: Some("aaaaaaaaaa".into()),
        };
        f.pg.prove(f.ws, f.agent, session, claim, &[proof]).await.unwrap();
        f.finish((session, claim), SessionStatus::Succeeded, Some(URL)).await;
        assert!(f.kinds(f.ann).await.is_empty(), "its commit is not known yet");
        f.push("aaaaaaaaaa", CiStatus::Running, LinkState::Open).await;
        assert!(f.kinds(f.ann).await.is_empty(), "its CI runs");
        f.push("aaaaaaaaaa", CiStatus::Failure, LinkState::Open).await;
        let item = f.pg.attention(f.ws, f.ann).await.unwrap().remove(0);
        assert_eq!((item.criteria, item.proved, item.cost_micros), (2, 1, 5));
        assert_eq!(item.review.unwrap().ci_status, CiStatus::Failure);

        assert!(f.kinds(f.bob).await.is_empty(), "neither his run nor his issue");
        sqlx::query("INSERT INTO team_members (workspace_id, team_id, member_id) VALUES ($1, $2, $3)")
            .bind(f.ws.0)
            .bind(f.team.0)
            .bind(f.bob.0)
            .execute(&f.pg.0)
            .await
            .unwrap();
        let mine = bento_domain::IssueChange { assignee: Some(Some(f.bob)), ..Default::default() };
        IssueStore::change(&f.pg, f.ws, f.ann, f.issue, &mine).await.unwrap();
        assert_eq!(f.kinds(f.bob).await, [AttentionKind::Review], "his issue");
        let approve = NewReview {
            issue: f.issue,
            url: URL.into(),
            head: "aaaaaaaaaa".into(),
            verdict: Verdict::Approved,
            text: String::new(),
            notes: vec![],
            via: None,
        };
        f.pg.review(f.ws, f.ann, &approve).await.unwrap();
        assert!(f.kinds(f.ann).await.is_empty() && f.kinds(f.bob).await.is_empty(), "reviewed, for both");
        f.push("bbbbbbbbbb", CiStatus::Success, LinkState::Open).await;
        let item = f.pg.attention(f.ws, f.ann).await.unwrap().remove(0);
        assert_eq!((item.kind, item.proved), (AttentionKind::Review, 0), "a push brings it back, with old proofs");
        f.push("bbbbbbbbbb", CiStatus::Success, LinkState::Merged).await;
        assert!(f.kinds(f.ann).await.is_empty(), "merged");

        // One a person made, in a team that becomes private.
        let link = ExternalLink {
            issue: f.issue,
            session: None,
            kind: LinkKind::MergeRequest,
            provider: LinkProvider::Other,
            url: "https://g.example/pr/2".into(),
            title: None,
            state: Some(LinkState::Open),
            head: Some("ccc".into()),
            ci_status: CiStatus::None,
            ci_url: None,
            attachment: None,
            attachment_at: None,
            mergeable: None,
            undone: None,
            merge: None,
            updated_at: Utc::now(),
        };
        f.pg.upsert(f.ws, f.ann, &link, (None, None)).await.unwrap();
        let item = f.pg.attention(f.ws, f.bob).await.unwrap().remove(0);
        assert_eq!((item.agent, item.session), (None, None));
        sqlx::query("UPDATE teams SET private = true WHERE id = $1").bind(f.team.0).execute(&f.pg.0).await.unwrap();
        assert_eq!(f.kinds(f.bob).await, [AttentionKind::Review], "he is in the team");
        sqlx::query("DELETE FROM team_members WHERE member_id = $1").bind(f.bob.0).execute(&f.pg.0).await.unwrap();
        assert!(f.kinds(f.bob).await.is_empty(), "he no longer sees the issue");
    }

    #[sqlx::test]
    async fn a_failure_waits_until_it_is_tried_again_or_dismissed(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let first = f.run().await;
        f.finish(first, SessionStatus::Failed, None).await;
        let item = f.pg.attention(f.ws, f.ann).await.unwrap().remove(0);
        assert_eq!((item.kind, item.summary.as_deref()), (AttentionKind::Failed, Some("So it went.")));
        assert!(f.kinds(f.bob).await.is_empty());
        let second = f.run().await;
        assert!(f.kinds(f.ann).await.is_empty(), "tried again");
        f.finish(second, SessionStatus::Failed, None).await;
        assert_eq!(f.kinds(f.ann).await.len(), 1, "only the last one");
        assert!(matches!(f.pg.dismiss(f.ws, f.bob, second.0).await, Err(StoreError::NotFound)), "not his");
        f.pg.dismiss(f.ws, f.ann, second.0).await.unwrap();
        f.pg.dismiss(f.ws, f.ann, second.0).await.unwrap();
        assert!(f.kinds(f.ann).await.is_empty());
    }
}
