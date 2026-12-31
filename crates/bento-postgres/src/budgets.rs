//! What agents may spend (#319, ADR-0039). A limit of the workspace holds for each of its teams, beside the team's own.

use bento_domain::ports::{Result, StoreError};
use bento_domain::{AgentSessionId, Budget, BudgetUse, IssueId, Kind, MemberId, NewNotification, TeamId, WorkspaceId};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{error, inbox, log};

/// When this month began, in UTC.
macro_rules! month {
    () => {
        "(date_trunc('month', now() AT TIME ZONE 'UTC') AT TIME ZONE 'UTC')"
    };
}

/// What counts against the budget `b`: the money of the month, and the sessions that run.
// shortcut: a session counts whole in the month it was opened in; keep each cost with its date if months ever overlap much.
macro_rules! spent {
    () => {
        concat!(
            "(SELECT coalesce(sum(u.cost_micros), 0)::bigint FROM agent_sessions u JOIN issues ui ON ui.id = u.issue_id
              WHERE u.workspace_id = b.workspace_id AND u.created_at >= ",
            $crate::budgets::month!(),
            " AND (b.team_id IS NULL OR ui.team_id = b.team_id))"
        )
    };
}

macro_rules! running {
    () => {
        "(SELECT count(*) FROM agent_sessions u JOIN issues ui ON ui.id = u.issue_id
          WHERE u.workspace_id = b.workspace_id AND u.status IN ('running', 'waiting')
            AND (b.team_id IS NULL OR ui.team_id = b.team_id))"
    };
}

/// Whether the budgets let the pending session `c` start.
macro_rules! may_run {
    () => {
        concat!(
            "NOT EXISTS (SELECT 1 FROM agent_budgets b JOIN issues bi ON bi.id = c.issue_id
                         WHERE b.workspace_id = c.workspace_id AND (b.team_id IS NULL OR b.team_id = bi.team_id)
                           AND (b.running <= ",
            $crate::budgets::running!(),
            " OR b.month_micros <= ",
            $crate::budgets::spent!(),
            "))"
        )
    };
}
pub(crate) use {may_run, month, running, spent};

/// Two claims at once would both see the last free place: they take turns where a budget counts them.
pub(crate) async fn take_turns(tx: &mut PgConnection, workspace: Uuid) -> Result<()> {
    sqlx::query(
        "SELECT 1 FROM agent_budgets WHERE workspace_id = $1 AND running IS NOT NULL ORDER BY team_id FOR UPDATE",
    )
    .bind(workspace)
    .execute(tx)
    .await
    .map_err(error)?;
    Ok(())
}

/// Whether a session of `agent` may open on the issue. `Invalid`: `budget` (the month's is spent), `unpriced` (its last
/// session said no cost, and a budget wants one). One whose steps show that no model ran cost nothing indeed, as when a
/// recurring task finds nothing to do: the one before it tells.
pub(crate) async fn check(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    issue: IssueId,
    agent: MemberId,
) -> Result<()> {
    let (over, unpriced): (bool, bool) = sqlx::query_as(concat!(
        "SELECT coalesce(bool_or(b.month_micros <= ",
        spent!(),
        "), FALSE),
                coalesce(bool_or(b.priced_only), FALSE) AND coalesce(
                    (SELECT l.cost_micros = 0 FROM agent_sessions l
                     WHERE l.workspace_id = $1 AND l.agent_id = $3 AND l.status = 'succeeded'
                       AND (l.cost_micros > 0 OR l.input_tokens + l.output_tokens > 0
                            OR NOT EXISTS (SELECT 1 FROM events e WHERE e.workspace_id = $1
                                             AND e.subject_kind = 'agent_session' AND e.subject_id = l.id
                                             AND e.name = 'agent_session.step')
                            OR EXISTS (SELECT 1 FROM events e WHERE e.workspace_id = $1
                                         AND e.subject_kind = 'agent_session' AND e.subject_id = l.id
                                         AND e.name = 'agent_session.step' AND e.payload->>'kind' IN ('message', 'tool')))
                     ORDER BY l.ended_at DESC LIMIT 1), FALSE)
         FROM agent_budgets b JOIN issues i ON i.id = $2
         WHERE b.workspace_id = $1 AND (b.team_id IS NULL OR b.team_id = i.team_id)"
    ))
    .bind(workspace.0)
    .bind(issue.0)
    .bind(agent.0)
    .fetch_one(tx)
    .await
    .map_err(error)?;
    match (over, unpriced) {
        (true, _) => Err(StoreError::Invalid("budget".into())),
        (_, true) => Err(StoreError::Invalid("unpriced".into())),
        _ => Ok(()),
    }
}

/// The limit a session went past, the lowest of its team's and its workspace's, if it did.
pub(crate) async fn past_limit(tx: &mut PgConnection, session: AgentSessionId) -> Result<Option<i64>> {
    sqlx::query_scalar(
        "SELECT min(b.session_micros) FROM agent_sessions s JOIN issues i ON i.id = s.issue_id
         JOIN agent_budgets b ON b.workspace_id = s.workspace_id AND (b.team_id IS NULL OR b.team_id = i.team_id)
         WHERE s.id = $1 AND s.cost_micros > b.session_micros",
    )
    .bind(session.0)
    .fetch_one(tx)
    .await
    .map_err(error)
}

/// Tells the admins, once a month, that 80 % of a budget is spent, on the issue whose session went past it.
pub(crate) async fn warn(tx: &mut PgConnection, workspace: WorkspaceId, issue: IssueId) -> Result<()> {
    let near: Vec<Option<Uuid>> = sqlx::query_scalar(concat!(
        "UPDATE agent_budgets b SET told_month = ",
        month!(),
        "::date
         WHERE b.workspace_id = $1 AND (b.team_id IS NULL OR b.team_id = (SELECT team_id FROM issues WHERE id = $2))
           AND b.told_month IS DISTINCT FROM ",
        month!(),
        "::date AND b.month_micros * 0.8 <= ",
        spent!(),
        " RETURNING b.team_id"
    ))
    .bind(workspace.0)
    .bind(issue.0)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    if near.is_empty() {
        return Ok(());
    }
    let admins: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM workspace_members WHERE workspace_id = $1 AND role IN ('admin', 'owner') ORDER BY id",
    )
    .bind(workspace.0)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    let admins: Vec<MemberId> = admins.into_iter().map(MemberId).collect();
    inbox::notify(tx, workspace, None, &admins, &NewNotification::about_issue(Kind::BudgetNear, issue)).await
}

fn body(budget: &Budget) -> Value {
    json!({
        "session_micros": budget.session_micros, "month_micros": budget.month_micros, "running": budget.running,
        "priced_only": budget.priced_only,
    })
}

type Row = (Option<i64>, Option<i64>, Option<i32>, bool);

fn budget((session_micros, month_micros, running, priced_only): Row) -> Budget {
    Budget { session_micros, month_micros, running, priced_only }
}

pub(crate) async fn read(tx: &mut PgConnection, workspace: WorkspaceId, team: Option<TeamId>) -> Result<BudgetUse> {
    type Used = (Option<i64>, Option<i64>, Option<i32>, bool, i64, i64);
    let (session, month, most, priced, spent_micros, running): Used = sqlx::query_as(concat!(
        "SELECT k.session_micros, k.month_micros, k.running, coalesce(k.priced_only, FALSE), ",
        spent!(),
        ", ",
        running!(),
        " FROM (SELECT $1::uuid AS workspace_id, $2::uuid AS team_id) b
         LEFT JOIN agent_budgets k ON k.workspace_id = b.workspace_id AND k.team_id IS NOT DISTINCT FROM b.team_id"
    ))
    .bind(workspace.0)
    .bind(team.map(|team| team.0))
    .fetch_one(tx)
    .await
    .map_err(error)?;
    Ok(BudgetUse { budget: budget((session, month, most, priced)), spent_micros, running })
}

pub(crate) async fn write(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    team: Option<TeamId>,
    new: &Budget,
) -> Result<()> {
    // One change at a time: the event says what was there before.
    sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR UPDATE")
        .bind(workspace.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    let before = read(tx, workspace, team).await?.budget;
    sqlx::query(
        "INSERT INTO agent_budgets AS b (workspace_id, team_id, session_micros, month_micros, running, priced_only)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (workspace_id, team_id) DO UPDATE
         SET session_micros = excluded.session_micros, month_micros = excluded.month_micros,
             running = excluded.running, priced_only = excluded.priced_only,
             told_month = CASE WHEN b.month_micros IS NOT DISTINCT FROM excluded.month_micros THEN b.told_month END",
    )
    .bind(workspace.0)
    .bind(team.map(|team| team.0))
    .bind(new.session_micros)
    .bind(new.month_micros)
    .bind(new.running)
    .bind(new.priced_only)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    let subject = team.map_or(("workspace", workspace.0), |team| ("team", team.0));
    let payload = json!({ "before": body(&before), "after": body(new) });
    log::event(tx, workspace, by, "budget.changed", subject, &payload).await
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{
        AgentSessionStore as _, AgentStore as _, InboxStore as _, IssueStore, MemberStore as _, TeamStore,
    };
    use bento_domain::{
        AgentDetails, LaunchMode, NewAgent, NewApiKey, NewIssue, RunnerSign, SessionEnd, SessionStatus, Step, Usage,
    };
    use sqlx::PgPool;

    use super::*;
    use crate::{Postgres, schema_tests::first_workspace};

    #[sqlx::test]
    async fn agents_stop_at_their_budget(pool: PgPool) {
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
        pg.join(ws, admin, team, agent).await.unwrap();
        let runner = RunnerSign { name: "r".into(), labels: vec![], person: false };
        let new = |assignee| NewIssue { title: "T".into(), assignee, ..NewIssue::default() };
        let launch = async || {
            let issue = IssueStore::create(&pg, ws, admin, team, &new(None)).await.unwrap();
            pg.launch(ws, admin, issue, agent, &[]).await.map(|session| (issue, session))
        };
        let claim = async || pg.claim(ws, agent, &runner, None, 60).await.unwrap();
        let cost = |cost_micros| Usage { cost_micros, ..Usage::default() };
        let end = |cost_micros| SessionEnd {
            status: SessionStatus::Succeeded,
            summary: None,
            branch: None,
            pull_request: None,
            usage: cost(cost_micros),
            decisions: vec![],
        };
        let refused =
            |r: Result<(IssueId, AgentSessionId)>, why: &str| matches!(r, Err(StoreError::Invalid(w)) if w == why);
        let told = async || {
            let all = pg.notifications(ws, admin, 50).await.unwrap();
            all.iter().filter(|n| n.kind == Kind::BudgetNear).count()
        };

        // The team's own session limit is over the workspace's: the lowest counts.
        let ceiling = Budget { session_micros: Some(100), ..Budget::default() };
        pg.set_budget(ws, admin, None, &ceiling).await.unwrap();
        let limits = Budget { session_micros: Some(500), month_micros: Some(200), running: Some(1), priced_only: true };
        pg.set_budget(ws, admin, Some(team), &limits).await.unwrap();
        assert_eq!(
            pg.budget(ws, Some(team)).await.unwrap(),
            BudgetUse { budget: limits.clone(), ..BudgetUse::default() }
        );

        let (issue, session) = launch().await.unwrap();
        launch().await.unwrap();
        let (_, token) = claim().await.unwrap();
        assert!(claim().await.is_none(), "one at once");
        assert_eq!(pg.budget(ws, Some(team)).await.unwrap().running, 1);
        pg.add_steps(ws, agent, session, token, &[], cost(100)).await.unwrap();
        assert_eq!(pg.heartbeat(ws, agent, session, token, 60).await.unwrap().status, SessionStatus::Running, "at it");
        pg.add_steps(ws, agent, session, token, &[], cost(1)).await.unwrap();
        assert_eq!(pg.heartbeat(ws, agent, session, token, 60).await.unwrap().status, SessionStatus::Canceled);
        let kept = pg.sessions(ws, issue).await.unwrap().remove(0);
        assert!(kept.summary.unwrap().contains("$0.0001"), "the issue says why");
        assert!(kept.ended_at.is_some());
        assert_eq!(told().await, 0, "half of it");

        // Its last cost comes with its end: the work is kept, and the month is over.
        let (second, token) = claim().await.unwrap();
        launch().await.unwrap();
        pg.finish(ws, agent, second.id, token, &end(99)).await.unwrap();
        assert_eq!(told().await, 1);
        assert_eq!(pg.budget(ws, Some(team)).await.unwrap().spent_micros, 200);
        assert!(refused(launch().await, "budget"));
        assert!(claim().await.is_none(), "one opened before does not start either");
        let assigned = IssueStore::create(&pg, ws, admin, team, &new(Some(agent))).await;
        assert!(matches!(assigned, Err(StoreError::Invalid(why)) if why == "budget"), "nor by giving it an issue");

        // An admin raises it: told again only when most of the new one is spent.
        let raised = Budget { month_micros: Some(1000), ..limits };
        pg.set_budget(ws, admin, Some(team), &raised).await.unwrap();
        let (third, token) = claim().await.unwrap();
        pg.finish(ws, agent, third.id, token, &end(0)).await.unwrap();
        assert_eq!(told().await, 1);
        assert!(refused(launch().await, "unpriced"), "its last session said no cost");

        // One that ran no model cost nothing: it says nothing of the agent, for good or bad.
        let priced = async |only: bool| {
            sqlx::query("UPDATE agent_budgets SET priced_only = $1 WHERE team_id = $2")
                .bind(only)
                .bind(team.0)
                .execute(&pg.0)
                .await
                .unwrap();
        };
        let ended = async |kind: &str| {
            priced(false).await;
            let (_, session) = launch().await.unwrap();
            let (taken, token) = claim().await.unwrap();
            assert_eq!(taken.id, session);
            let step = Step { kind: kind.into(), text: None, tool: None, at: None };
            pg.add_steps(ws, agent, session, token, &[step], cost(0)).await.unwrap();
            pg.finish(ws, agent, session, token, &end(0)).await.unwrap();
            priced(true).await;
        };
        ended("step").await;
        assert!(refused(launch().await, "unpriced"), "the one before it still said none");
        sqlx::query("UPDATE agent_sessions SET cost_micros = 1 WHERE id = $1")
            .bind(third.id.0)
            .execute(&pg.0)
            .await
            .unwrap();
        let (_, session) = launch().await.unwrap();
        pg.cancel(ws, admin, session).await.unwrap();
        ended("message").await;
        assert!(refused(launch().await, "unpriced"), "a model ran, and its cost is not said");
        let free = Budget { priced_only: false, ..raised };
        pg.set_budget(ws, admin, Some(team), &free).await.unwrap();
        launch().await.unwrap();

        // What was spent last month does not count.
        sqlx::query("UPDATE agent_sessions SET created_at = created_at - interval '32 days'")
            .execute(&pg.0)
            .await
            .unwrap();
        assert_eq!(pg.budget(ws, None).await.unwrap().spent_micros, 0);
        let events: Vec<Value> =
            sqlx::query_scalar("SELECT payload FROM events WHERE name = 'budget.changed' ORDER BY id")
                .fetch_all(&pg.0)
                .await
                .unwrap();
        assert_eq!(events.len(), 4);
        assert_eq!(
            (&events[2]["before"]["month_micros"], &events[2]["after"]["month_micros"]),
            (&json!(200), &json!(1000))
        );
    }

    #[sqlx::test]
    async fn two_claims_at_once_do_not_share_the_last_place(pool: PgPool) {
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
        pg.set_budget(ws, admin, None, &Budget { running: Some(1), ..Budget::default() }).await.unwrap();
        for _ in 0..4 {
            let new = NewIssue { title: "T".into(), ..NewIssue::default() };
            let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
            pg.launch(ws, admin, issue, agent, &[]).await.unwrap();
        }
        // The first claim is not over yet when the second one comes, from another machine.
        let mut first = pg.0.begin().await.unwrap();
        take_turns(&mut first, ws.0).await.unwrap();
        sqlx::query(
            "UPDATE agent_sessions SET status = 'running', runner = 'a', lease_until = now() + interval '1 minute',
                                       claim_id = gen_random_uuid()
             WHERE id = (SELECT id FROM agent_sessions ORDER BY id LIMIT 1)",
        )
        .execute(&mut *first)
        .await
        .unwrap();
        let other = RunnerSign { name: "b".into(), labels: vec![], person: false };
        let (second, ()) = tokio::join!(pg.claim(ws, agent, &other, None, 60), async {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            first.commit().await.unwrap();
        });
        assert!(second.unwrap().is_none(), "it waited, then saw the place taken");
    }
}
