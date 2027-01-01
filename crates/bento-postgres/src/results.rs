//! What agents worked on, for their results (#318).

use std::collections::HashMap;

use bento_domain::ports::{Result, StoreError};
use bento_domain::{
    AgentSessionId, IssueId, LabelId, LinkState, MemberId, Request, Run, SessionStatus, TeamId, Verdict, Worked,
    WorkspaceId,
};
use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::error;

#[derive(sqlx::FromRow)]
struct RunRow {
    id: Uuid,
    issue_id: Uuid,
    agent_id: Uuid,
    name: String,
    model: Option<String>,
    status: String,
    taken: bool,
    cost_micros: i64,
    follows_id: Option<Uuid>,
    pull_request: Option<String>,
    waited: i64,
    created_at: DateTime<Utc>,
}

/// The time a session waited is read from its events, while they are kept: from each `waiting` to the next status.
pub(crate) async fn worked(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    team: TeamId,
    since: DateTime<Utc>,
) -> Result<Vec<Worked>> {
    let issues: Vec<(Uuid, Vec<Uuid>)> = sqlx::query_as(
        "SELECT i.id, ARRAY(SELECT l.label_id FROM issue_labels l WHERE l.issue_id = i.id)
         FROM issues i WHERE i.workspace_id = $1 AND i.team_id = $2 AND i.deleted_at IS NULL
           AND EXISTS (SELECT 1 FROM agent_sessions s
                       WHERE s.issue_id = i.id AND s.purpose = 'work' AND s.created_at >= $3)
         ORDER BY i.id",
    )
    .bind(workspace.0)
    .bind(team.0)
    .bind(since)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    let ids: Vec<Uuid> = issues.iter().map(|(id, _)| *id).collect();
    let runs: Vec<RunRow> = sqlx::query_as(
        "SELECT s.id, s.issue_id, s.agent_id, m.name, s.model, s.status, s.runner IS NOT NULL AS taken, s.cost_micros,
                s.follows_id, s.pull_request, s.created_at, coalesce(w.waited, 0)::bigint AS waited
         FROM agent_sessions s JOIN workspace_members m ON m.id = s.agent_id
         LEFT JOIN LATERAL (
             SELECT sum(extract(epoch FROM e.until - e.occurred_at)) AS waited
             FROM (SELECT occurred_at, payload ->> 'status' AS status, lead(occurred_at) OVER (ORDER BY id) AS until
                   FROM events WHERE workspace_id = $1 AND subject_id = s.id AND payload ? 'status') e
             WHERE e.status = 'waiting') w ON true
         WHERE s.workspace_id = $1 AND s.issue_id = ANY($2) AND s.purpose = 'work' ORDER BY s.id DESC",
    )
    .bind(workspace.0)
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    type RequestRow = (Uuid, String, Option<Uuid>, Option<String>, bool);
    let requests: Vec<RequestRow> = sqlx::query_as(
        "SELECT issue_id, url, session_id, state, undone FROM external_links
         WHERE workspace_id = $1 AND issue_id = ANY($2) AND kind = 'merge_request' ORDER BY id",
    )
    .bind(workspace.0)
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    let reviews: Vec<(Uuid, String, String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT issue_id, url, verdict, first_at
         FROM (SELECT DISTINCT ON (issue_id, url, head) issue_id, url, verdict, seq,
                      min(created_at) OVER (PARTITION BY issue_id, url, head) AS first_at
               FROM reviews
               WHERE workspace_id = $1 AND issue_id = ANY($2) AND author_id IS NOT NULL
               ORDER BY issue_id, url, head, seq DESC) r
         ORDER BY seq",
    )
    .bind(workspace.0)
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;

    let unknown = |what: &str| StoreError::backend(format!("unknown in the results: {what}"));
    let mut found: HashMap<Uuid, (Vec<Run>, Vec<Request>)> = HashMap::new();
    for row in runs {
        let status = SessionStatus::parse(&row.status).ok_or_else(|| unknown(&row.status))?;
        found.entry(row.issue_id).or_default().0.push(Run {
            id: AgentSessionId(row.id),
            agent: MemberId(row.agent_id),
            name: row.name,
            model: row.model,
            status,
            taken: row.taken,
            cost_micros: row.cost_micros,
            follows: row.follows_id.map(AgentSessionId),
            pull_request: row.pull_request,
            waited_seconds: row.waited,
            created_at: row.created_at,
        });
    }
    type Reviews = Vec<(Verdict, DateTime<Utc>)>;
    let mut verdicts: HashMap<(Uuid, String), Reviews> = HashMap::new();
    for (issue, url, verdict, at) in reviews {
        let verdict = Verdict::parse(&verdict).ok_or_else(|| unknown(&verdict))?;
        verdicts.entry((issue, url)).or_default().push((verdict, at));
    }
    for (issue, url, session, state, undone) in requests {
        let state = state.map(|s| LinkState::parse(&s).ok_or_else(|| unknown(&s))).transpose()?;
        let reviews = verdicts.remove(&(issue, url.clone())).unwrap_or_default();
        let request = Request { url, session: session.map(AgentSessionId), state, undone, reviews };
        found.entry(issue).or_default().1.push(request);
    }
    let whole = issues.into_iter().map(|(id, labels)| {
        let (runs, requests) = found.remove(&id).unwrap_or_default();
        Worked { issue: IssueId(id), labels: labels.into_iter().map(LabelId).collect(), runs, requests }
    });
    Ok(whole.collect())
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{
        AgentSessionStore as _, AgentStore as _, IssueStore, LinkStore, MemberStore as _, TeamStore,
    };
    use bento_domain::{
        AgentDetails, LaunchMode, NewAgent, NewApiKey, NewIssue, RunnerSign, SessionEnd, SessionReport, Usage,
        agent_results,
    };
    use chrono::TimeDelta;
    use sqlx::PgPool;

    use super::*;
    use crate::{Postgres, schema_tests::first_workspace};

    #[sqlx::test]
    async fn what_a_team_s_agents_worked_on_is_read_whole(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let details = AgentDetails {
            name: "Coder".into(),
            mode: LaunchMode::Headless,
            settings: Default::default(),
            on_owner_leave: Default::default(),
        };
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "h".into(), expires_at: None };
        let agent = pg.add_agent(ws, admin, &NewAgent { details, key }).await.unwrap();
        let new = NewIssue { title: "T".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
        let session = pg.launch(ws, admin, issue, agent, &[]).await.unwrap();
        let runner = RunnerSign { name: "r".into(), labels: vec![], person: false };
        let (_, claim) = pg.claim(ws, agent, &runner, Some(session), 60).await.unwrap().unwrap();
        let said = |status| SessionReport { status: Some(status), ..SessionReport::default() };
        pg.report(ws, agent, session, claim, &said(SessionStatus::Waiting)).await.unwrap();
        pg.report(ws, agent, session, claim, &said(SessionStatus::Running)).await.unwrap();
        sqlx::query(
            "UPDATE events SET occurred_at = occurred_at - interval '1 hour'
             WHERE subject_id = $1 AND payload ->> 'status' = 'waiting'",
        )
        .bind(session.0)
        .execute(&pg.0)
        .await
        .unwrap();
        let usage = Usage { cost_micros: 70, model: Some("opus".into()), ..Usage::default() };
        pg.add_steps(ws, agent, session, claim, &[], usage).await.unwrap();
        let url = "https://github.com/o/r/pull/1";
        let end = SessionEnd {
            status: SessionStatus::Succeeded,
            summary: None,
            branch: None,
            pull_request: Some(url.into()),
            usage: Usage { cost_micros: 5, ..Usage::default() },
            decisions: vec![],
        };
        pg.finish(ws, agent, session, claim, &end).await.unwrap();
        // The first commit is refused then approved by someone else, the second approved: two rounds, not three.
        for (head, verdict) in [("aaa", "approved"), ("aaa", "changes_requested"), ("bbb", "approved")] {
            sqlx::query(
                "INSERT INTO reviews (id, workspace_id, issue_id, url, head, author_id, verdict, text)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, '')",
            )
            .bind(Uuid::now_v7())
            .bind(ws.0)
            .bind(issue.0)
            .bind(url)
            .bind(head)
            .bind(admin.0)
            .bind(verdict)
            .execute(&pg.0)
            .await
            .unwrap();
        }
        let link = LinkStore::list(&pg, ws, issue).await.unwrap().remove(0);
        let merged = bento_domain::ExternalLink { state: Some(LinkState::Merged), undone: Some(true), ..link };
        LinkStore::upsert(&pg, ws, admin, &merged, (None, None)).await.unwrap();
        let again = bento_domain::ExternalLink { undone: None, ..merged };
        LinkStore::upsert(&pg, ws, admin, &again, (None, None)).await.unwrap();

        let since = Utc::now().checked_sub_signed(TimeDelta::days(1)).unwrap();
        let found = pg.worked(ws, team, since).await.unwrap();
        let ((of, model), result) = agent_results(&found, since).remove(0);
        assert_eq!((of, model.as_deref(), result.name.as_str()), (agent, Some("opus"), "Coder"));
        assert_eq!((result.finished, result.merged, result.cost_per_merged), (1, 1, Some(75)));
        assert_eq!((result.reviewed, result.approved_first, result.rounds), (1, 0, Some(2.0)));
        assert!((1.0..1.1).contains(&result.waited_hours), "{}", result.waited_hours);
        assert_eq!(result.undone, 1, "who does not say leaves it");

        assert!(
            pg.worked(ws, team, Utc::now().checked_add_signed(TimeDelta::hours(1)).unwrap()).await.unwrap().is_empty(),
            "before"
        );
        assert!(pg.worked(ws, TeamId::new(), since).await.unwrap().is_empty(), "another team");
        sqlx::query("UPDATE issues SET deleted_at = now() WHERE id = $1").bind(issue.0).execute(&pg.0).await.unwrap();
        assert!(pg.worked(ws, team, since).await.unwrap().is_empty(), "in the trash");
    }
}
