use async_trait::async_trait;
use bento_domain::ports::{AgentSessionStore, Result, StoreError};
use bento_domain::{
    AgentSession, AgentSessionId, AttachmentId, Budget, BudgetUse, ChangeOp, CriterionId, Decision, Evidence,
    EvidenceKind, EvidenceResult, Held, IssueChange, IssueId, Kind, MemberId, NewNotification, NewReview, Proof,
    RegisteredRunner, Runner, RunnerSign, SentBack, SessionEnd, SessionFilter, SessionOrder, SessionReport,
    SessionStatus, Step, TeamId, Usage, Worked, WorkflowStateId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::inbox::sees;
use crate::{Postgres, agents, budgets, error, inbox, issues, links, log, pull_requests, recurring_tasks, results};

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    issue_id: Uuid,
    agent_id: Uuid,
    started_by: Option<Uuid>,
    // shortcut: not read on claim, where a runner has no use of them; read them there if it ever needs them.
    #[sqlx(default)]
    owner: Option<Uuid>,
    #[sqlx(default)]
    invited: Vec<Uuid>,
    purpose: String,
    status: String,
    runs_on: Vec<String>,
    instructions: Option<String>,
    from_branch: Option<String>,
    follows_id: Option<Uuid>,
    runner: Option<String>,
    external_url: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    cost_micros: i64,
    summary: Option<String>,
    branch: Option<String>,
    pull_request: Option<String>,
    waiting_for: Option<String>,
    choices: Vec<String>,
    answer: Option<String>,
    lease_until: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
}

fn session(row: Row) -> Result<AgentSession> {
    let status = SessionStatus::parse(&row.status)
        .ok_or_else(|| StoreError::backend(format!("unknown session status {}", row.status)))?;
    Ok(AgentSession {
        id: AgentSessionId(row.id),
        issue: IssueId(row.issue_id),
        agent: MemberId(row.agent_id),
        started_by: row.started_by.map(MemberId),
        owner: row.owner.map(MemberId),
        invited: row.invited.into_iter().map(MemberId).collect(),
        suggest: row.purpose == "suggest",
        status,
        runs_on: row.runs_on,
        instructions: row.instructions,
        from_branch: row.from_branch,
        follows: row.follows_id.map(AgentSessionId),
        runner: row.runner,
        external_url: row.external_url,
        input_tokens: row.input_tokens,
        output_tokens: row.output_tokens,
        cost_micros: row.cost_micros,
        summary: row.summary,
        branch: row.branch,
        pull_request: row.pull_request,
        waiting_for: row.waiting_for,
        choices: row.choices,
        answer: row.answer,
        lease_until: row.lease_until,
        created_at: row.created_at,
        updated_at: row.updated_at,
        ended_at: row.ended_at,
        evidence: Vec::new(),
        decisions: Vec::new(),
    })
}

#[derive(sqlx::FromRow)]
struct EvidenceRow {
    session_id: Uuid,
    criterion_id: Uuid,
    criterion: String,
    result: String,
    kind: String,
    text: String,
    attachment_id: Option<Uuid>,
    url: Option<String>,
    head: Option<String>,
    updated_at: DateTime<Utc>,
    reworded: bool,
    outdated: bool,
}

/// The sessions, each with what was decided, and what it says of the criteria of its issue. A proof is outdated once the merge request its
/// session made or worked on is at a commit that is not its own, given in full or by its first characters.
async fn complete(tx: &mut PgConnection, rows: Vec<Row>) -> Result<Vec<AgentSession>> {
    let mut sessions = rows.into_iter().map(session).collect::<Result<Vec<_>>>()?;
    let ids: Vec<Uuid> = sessions.iter().map(|s| s.id.0).collect();
    if ids.is_empty() {
        return Ok(sessions);
    }
    let rows: Vec<EvidenceRow> = sqlx::query_as(
        "SELECT e.session_id, e.criterion_id, e.criterion, e.result, e.kind, e.text, e.attachment_id, e.url, e.head,
                e.updated_at, c.text IS DISTINCT FROM e.criterion AS reworded,
                coalesce((SELECT NOT bool_or(l.head = e.head
                                             OR (length(e.head) >= 7 AND starts_with(l.head, e.head)))
                          FROM external_links l
                          WHERE l.issue_id = e.issue_id AND l.kind = 'merge_request' AND l.head IS NOT NULL
                            AND (l.session_id = e.session_id OR l.url = s.pull_request)), false) AS outdated
         FROM session_evidence e JOIN agent_sessions s ON s.id = e.session_id
         LEFT JOIN issue_criteria c ON c.issue_id = e.issue_id AND c.id = e.criterion_id
         WHERE e.session_id = ANY($1) ORDER BY c.position, e.criterion_id",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    type DecisionRow = (Uuid, String, Option<String>, Option<String>, Option<String>, Option<Uuid>, DateTime<Utc>);
    let decided: Vec<DecisionRow> = sqlx::query_as(
        "SELECT session_id, what, why, instead_of, question, answered_by, created_at FROM session_decisions
         WHERE session_id = ANY($1) ORDER BY id",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    for (of, what, why, instead_of, question, answered_by, created_at) in decided {
        if let Some(session) = sessions.iter_mut().find(|s| s.id.0 == of) {
            let answered_by = answered_by.map(MemberId);
            session.decisions.push(Decision { what, why, instead_of, question, answered_by, created_at });
        }
    }
    for row in rows {
        let unknown = |what: &str| StoreError::backend(format!("unknown evidence {what}"));
        let evidence = Evidence {
            proof: Proof {
                criterion: CriterionId(row.criterion_id),
                result: EvidenceResult::parse(&row.result).ok_or_else(|| unknown(&row.result))?,
                kind: EvidenceKind::parse(&row.kind).ok_or_else(|| unknown(&row.kind))?,
                text: row.text,
                attachment: row.attachment_id.map(AttachmentId),
                url: row.url,
                head: row.head,
            },
            wording: row.criterion,
            reworded: row.reworded,
            outdated: row.outdated,
            updated_at: row.updated_at,
        };
        if let Some(session) = sessions.iter_mut().find(|s| s.id.0 == row.session_id) {
            session.evidence.push(evidence);
        }
    }
    Ok(sessions)
}

/// Who owns the session `s` (ADR-0015).
macro_rules! owner {
    () => {
        "coalesce(s.started_by, (SELECT r.created_by FROM issues i
             JOIN recurring_tasks r ON r.id = i.recurring_task_id
             JOIN workspace_members m ON m.id = r.created_by AND m.deactivated_at IS NULL
             JOIN team_members t ON t.team_id = i.team_id AND t.member_id = r.created_by
             WHERE i.id = s.issue_id))"
    };
}
pub(crate) use owner;

/// The columns of a session `s`, with who owns it (ADR-0015) and who was invited to answer it.
macro_rules! select {
    ($($rest:expr),+) => {
        concat!(
            "SELECT s.*,
                    ",
            owner!(),
            " AS owner,
                    ARRAY(SELECT a.member_id FROM agent_session_answerers a WHERE a.session_id = s.id
                          ORDER BY a.member_id) AS invited
             FROM agent_sessions s ",
            $($rest),+
        )
    };
}

/// Notes that a runner of `agent` is there, with its labels now. `Invalid("registered")`: only the runners registered
/// for this agent run it (ADR-0034), not whoever has its key.
async fn seen(tx: &mut PgConnection, workspace: WorkspaceId, agent: MemberId, runner: &RunnerSign) -> Result<()> {
    let registered: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM runner_agents WHERE agent_id = $1)")
        .bind(agent.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    if registered {
        return Err(StoreError::Invalid("registered".into()));
    }
    sqlx::query(
        "INSERT INTO agent_runners (workspace_id, agent_id, name, labels) VALUES ($1, $2, $3, $4)
         ON CONFLICT (agent_id, name) DO UPDATE SET labels = excluded.labels, last_seen_at = now()",
    )
    .bind(workspace.0)
    .bind(agent.0)
    .bind(&runner.name)
    .bind(&runner.labels)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    Ok(())
}

/// Who takes sessions: with an agent's key, or a registered runner's.
pub(crate) struct Taker<'a> {
    workspace: Uuid,
    agents: Vec<Uuid>,
    name: &'a str,
    /// Its labels, and its name.
    matches: Vec<&'a str>,
    registered: Option<Uuid>,
    person: bool,
}

impl<'a> Taker<'a> {
    fn new(workspace: WorkspaceId, agents: Vec<Uuid>, name: &'a str, labels: &'a [String]) -> Self {
        let matches = labels.iter().map(String::as_str).chain([name]).collect();
        Self { workspace: workspace.0, agents, name, matches, registered: None, person: false }
    }

    pub(crate) fn registered(runner: &'a RegisteredRunner) -> Self {
        let details = &runner.details;
        let agents = details.agents.iter().map(|agent| agent.0).collect();
        Self { registered: Some(runner.id.0), ..Self::new(runner.workspace, agents, &details.name, &details.labels) }
    }
}

/// The pending sessions a registered runner may take, and those it runs, the oldest first.
pub(crate) async fn sessions_for(tx: &mut PgConnection, by: &Taker<'_>) -> Result<Vec<AgentSession>> {
    let rows: Vec<Row> = sqlx::query_as(select!(
        "WHERE s.workspace_id = $1 AND s.agent_id = ANY($2)
           AND ((s.status = 'pending' AND s.runs_on <@ $3::text[])
                OR (s.status IN ('running', 'waiting') AND s.runner_id = $4))
         ORDER BY s.created_at, s.id LIMIT $5"
    ))
    .bind(by.workspace)
    .bind(&by.agents)
    .bind(&by.matches)
    .bind(by.registered)
    .bind(i64::from(bento_domain::AGENT_SESSIONS_MAX))
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    complete(tx, rows).await
}

/// Takes the oldest pending session it may, or `only` that one, with the token of this claim.
pub(crate) async fn take(
    tx: &mut PgConnection,
    by: &Taker<'_>,
    only: Option<AgentSessionId>,
    lease: u16,
) -> Result<Option<(AgentSession, Uuid)>> {
    let token = Uuid::new_v4();
    budgets::take_turns(tx, by.workspace).await?;
    let row: Option<Row> = sqlx::query_as(concat!(
        "WITH next AS (
             SELECT c.id FROM agent_sessions c
             WHERE c.workspace_id = $1 AND c.agent_id = ANY($2) AND c.status = 'pending' AND c.runs_on <@ $3::text[]
               AND ($4::uuid IS NULL OR c.id = $4) AND ",
        budgets::may_run!(),
        " ORDER BY c.created_at, c.id LIMIT 1 FOR UPDATE OF c SKIP LOCKED)
         UPDATE agent_sessions s
         SET status = 'running', runner = $5, lease_until = now() + make_interval(secs => $6),
             claims = s.claims + CASE WHEN $9 THEN 0 ELSE 1 END, waiting_for = NULL, updated_at = now(), claim_id = $7, runner_id = $8
         FROM next WHERE s.id = next.id RETURNING s.*"
    ))
    .bind(by.workspace)
    .bind(&by.agents)
    .bind(&by.matches)
    .bind(only.map(|id| id.0))
    .bind(by.name)
    .bind(seconds(lease))
    .bind(token)
    .bind(by.registered)
    .bind(by.person)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    let Some(row) = row else { return Ok(None) };
    let claimed = session(row)?;
    let (workspace, agent) = (WorkspaceId(by.workspace), claimed.agent);
    let payload = json!({ "issue": claimed.issue, "agent": agent, "status": "running", "runner": by.name });
    log::event(tx, workspace, agent, "agent_session.claimed", ("agent_session", claimed.id.0), &payload).await?;
    changed(tx, workspace, claimed.id.0, payload).await?;
    Ok(Some((claimed, token)))
}

/// Writes what became of a session to `events` and `change_log`.
async fn log_status(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: impl Into<Option<MemberId>>,
    name: &str,
    (id, issue, agent): (Uuid, Uuid, Uuid),
    status: SessionStatus,
) -> Result<()> {
    let payload = json!({ "issue": issue, "agent": agent, "status": status.as_str() });
    log::event(tx, workspace, by, name, ("agent_session", id), &payload).await?;
    changed(tx, workspace, id, payload).await
}

/// Writes a change of the session, with the team of its issue: the live view only sends it to those who see it.
async fn changed(tx: &mut PgConnection, workspace: WorkspaceId, session: Uuid, mut payload: Value) -> Result<()> {
    let team: Uuid =
        sqlx::query_scalar("SELECT i.team_id FROM agent_sessions s JOIN issues i ON i.id = s.issue_id WHERE s.id = $1")
            .bind(session)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
    if let Some(fields) = payload.as_object_mut() {
        fields.insert("team".into(), json!(team));
    }
    log::change(tx, workspace, ("agent_session", session), ChangeOp::Upsert, &payload).await
}

/// A session that suggests about the issue (#67), of the agent the team or workspace chose for it: who asks need not
/// be granted the agent (ADR-0016), since an admin, or someone of the team who is granted it, picked it for this.
pub(crate) async fn open_suggestion(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: Option<MemberId>,
    issue: IssueId,
    agent: MemberId,
) -> Result<Option<AgentSessionId>> {
    insert(tx, workspace, by, (issue, agent), (&SessionOrder::default(), "suggest")).await
}

/// A pending session, unless the agent is not one in use or already has one open on the issue. `runs_on` empty:
/// the agent's own. `Invalid("granted")`: `by` may not start this agent (ADR-0016), the one check every session goes
/// through.
async fn open(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: Option<MemberId>,
    issue: IssueId,
    agent: MemberId,
    order: &SessionOrder,
) -> Result<Option<AgentSessionId>> {
    let team: Uuid = sqlx::query_scalar("SELECT team_id FROM issues WHERE workspace_id = $1 AND id = $2")
        .bind(workspace.0)
        .bind(issue.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    if !agents::may_start(tx, by, TeamId(team), agent).await? {
        return Err(StoreError::Invalid("granted".into()));
    }
    insert(tx, workspace, by, (issue, agent), (order, "work")).await
}

/// Whether it is an agent in use, that sees the issue: its runner reads it with the agent's key.
async fn in_use(tx: &mut PgConnection, workspace: WorkspaceId, agent: MemberId, issue: IssueId) -> Result<bool> {
    sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM agents a JOIN workspace_members m ON m.id = a.member_id
                 JOIN issues i ON i.workspace_id = a.workspace_id AND i.id = $3 JOIN teams t ON t.id = i.team_id
                 WHERE a.workspace_id = $1 AND a.member_id = $2 AND m.deactivated_at IS NULL
                   AND (NOT t.private
                        OR EXISTS (SELECT 1 FROM team_members x WHERE x.team_id = t.id AND x.member_id = a.member_id)))",
        )
        .bind(workspace.0)
        .bind(agent.0)
        .bind(issue.0)
        .fetch_one(tx)
        .await
        .map_err(error)
}

/// After a review that asks for changes: the agent of `session` goes on from it, told what to change.
pub(crate) async fn send_back(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    review: &NewReview,
    session: AgentSessionId,
) -> Result<SentBack> {
    let found: Option<(Uuid, bool)> = sqlx::query_as(
        "SELECT agent_id, ended_at IS NULL FROM agent_sessions WHERE issue_id = $1 AND id = $2 AND purpose = 'work'",
    )
    .bind(review.issue.0)
    .bind(session.0)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    let Some((agent, running)) = found else { return Ok(SentBack::No) };
    let agent = MemberId(agent);
    if running {
        return Ok(SentBack::Busy);
    }
    if !in_use(tx, workspace, agent, review.issue).await? {
        return Ok(SentBack::Gone);
    }
    let order =
        SessionOrder { instructions: Some(review.instructions()), follows: Some(session), ..SessionOrder::default() };
    match open(tx, workspace, Some(by), review.issue, agent, &order).await {
        Ok(next) => Ok(next.map_or(SentBack::Busy, SentBack::To)),
        Err(StoreError::Invalid(what)) if what == "granted" => Ok(SentBack::NotGranted),
        Err(StoreError::Invalid(what)) if what == "budget" || what == "unpriced" => Ok(SentBack::OverBudget),
        Err(e) => Err(e),
    }
}

async fn insert(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: Option<MemberId>,
    (issue, agent): (IssueId, MemberId),
    (order, purpose): (&SessionOrder, &str),
) -> Result<Option<AgentSessionId>> {
    budgets::check(tx, workspace, issue, agent).await?;
    let id = AgentSessionId::new();
    let mut branch = order.branch.clone();
    if let Some(follows) = order.follows {
        let earlier: Option<Option<String>> = sqlx::query_scalar(
            "SELECT branch FROM agent_sessions
             WHERE issue_id = $1 AND id = $2 AND purpose = 'work' AND ended_at IS NOT NULL",
        )
        .bind(issue.0)
        .bind(follows.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let made = earlier.ok_or_else(|| StoreError::Invalid("follows".into()))?;
        branch = branch.or(made);
    }
    let made = sqlx::query(
        "INSERT INTO agent_sessions (id, workspace_id, issue_id, agent_id, started_by, runs_on, purpose,
                                     instructions, from_branch, follows_id)
         SELECT $1, $2, $3, a.member_id, $5,
                CASE WHEN cardinality($6::text[]) > 0 THEN $6
                     ELSE ARRAY(SELECT jsonb_array_elements_text(a.settings -> 'runs_on')) END, $7, $8, $9, $10
         FROM agents a JOIN workspace_members m ON m.id = a.member_id
         WHERE a.workspace_id = $2 AND a.member_id = $4 AND m.deactivated_at IS NULL
         ON CONFLICT DO NOTHING",
    )
    .bind(id.0)
    .bind(workspace.0)
    .bind(issue.0)
    .bind(agent.0)
    .bind(by.map(|member| member.0))
    .bind(&order.runs_on)
    .bind(purpose)
    .bind(&order.instructions)
    .bind(&branch)
    .bind(order.follows.map(|f| f.0))
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if made.rows_affected() == 0 {
        return Ok(None);
    }
    let what = (id.0, issue.0, agent.0);
    log_status(tx, workspace, by, "agent_session.created", what, SessionStatus::Pending).await?;
    // In the activity of the issue too: an agent whose runner does not know of instructions finds them there.
    if let Some(instructions) = &order.instructions {
        let event = json!({ "before": { "instructions": null }, "after": { "instructions": instructions } });
        log::event(tx, workspace, by, "issue.updated", ("issue", issue.0), &event).await?;
    }
    log::pending(tx, agent).await?;
    Ok(Some(id))
}

/// Cancels every open session of `agent`, deactivated: its runners stop at their next call (ADR-0034).
pub(crate) async fn cancel_open(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    agent: MemberId,
) -> Result<()> {
    let dropped: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE agent_sessions SET status = 'canceled', ended_at = now(), updated_at = now()
         WHERE workspace_id = $1 AND agent_id = $2 AND status IN ('pending', 'running', 'waiting')
         RETURNING id, issue_id",
    )
    .bind(workspace.0)
    .bind(agent.0)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    for (id, issue) in dropped {
        log_status(tx, workspace, by, "agent_session.canceled", (id, issue, agent.0), SessionStatus::Canceled).await?;
    }
    Ok(())
}

/// After an issue changed hands: an agent given it gets a session, one it was taken from loses those no runner took.
pub(crate) async fn assigned(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: impl Into<Option<MemberId>>,
    issue: IssueId,
    (old, new): (Option<MemberId>, Option<MemberId>),
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let by = by.into();
    if let Some(old) = old {
        let dropped: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE agent_sessions SET status = 'canceled', ended_at = now(), updated_at = now()
             WHERE issue_id = $1 AND agent_id = $2 AND status = 'pending' RETURNING id",
        )
        .bind(issue.0)
        .bind(old.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        for id in dropped {
            log_status(tx, workspace, by, "agent_session.canceled", (id, issue.0, old.0), SessionStatus::Canceled)
                .await?;
        }
    }
    if let Some(new) = new {
        match open(tx, workspace, by, issue, new, &SessionOrder::default()).await {
            // A schedule has no one to refuse: its issue waits for a person to launch the agent.
            Err(StoreError::Invalid(what)) if by.is_none() && (what == "budget" || what == "unpriced") => {}
            opened => drop(opened?),
        }
    }
    Ok(())
}

/// Locks a session of `agent` that `claim` holds, and tells where it is. `NotFound`: not one of its sessions.
/// `Invalid("claim")`: another claim took it since, or this one's lease ran out.
async fn held(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    agent: MemberId,
    session: AgentSessionId,
    claim: Uuid,
) -> Result<(SessionStatus, Uuid)> {
    // Only a holder locks: a refused transaction is rolled back later by sqlx, and its lock would make a claim's
    // `SKIP LOCKED` pass a released session by meanwhile.
    let held: Option<(String, Uuid)> = sqlx::query_as(
        "SELECT status, issue_id FROM agent_sessions
         WHERE workspace_id = $1 AND id = $2 AND agent_id = $3 AND claim_id = $4 FOR UPDATE",
    )
    .bind(workspace.0)
    .bind(session.0)
    .bind(agent.0)
    .bind(claim)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    let Some((status, issue)) = held else {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM agent_sessions WHERE workspace_id = $1 AND id = $2 AND agent_id = $3)",
        )
        .bind(workspace.0)
        .bind(session.0)
        .bind(agent.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        return Err(if exists { StoreError::Invalid("claim".into()) } else { StoreError::NotFound });
    };
    let status =
        SessionStatus::parse(&status).ok_or_else(|| StoreError::backend(format!("unknown status {status}")))?;
    Ok((status, issue))
}

/// Locks a session its runner still holds: running or waiting.
async fn running(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    agent: MemberId,
    session: AgentSessionId,
    claim: Uuid,
) -> Result<Uuid> {
    match held(tx, workspace, agent, session, claim).await? {
        (SessionStatus::Running | SessionStatus::Waiting, issue) => Ok(issue),
        _ => Err(StoreError::Invalid("status".into())),
    }
}

/// A session succeeded with a pull request: the agent moves its issue to its team's review state, as any change, in the
/// caller's transaction (ADR-0034, ADR-0051). An issue there already, closed, or of a team without
/// one stays. `owner` is told that a review is wanted instead.
async fn to_review(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    agent: MemberId,
    issue: IssueId,
    owner: &[MemberId],
) -> Result<()> {
    let review: Option<Uuid> = sqlx::query_scalar(
        "SELECT r.id FROM issues i JOIN workflow_states s ON s.id = i.state_id
         JOIN LATERAL (SELECT d.id FROM workflow_states d WHERE d.team_id = i.team_id AND d.category = 'started'
                       ORDER BY (d.role = 'review') IS TRUE DESC, d.position DESC, d.id DESC LIMIT 1) r ON r.id <> i.state_id
         WHERE i.id = $1 AND i.deleted_at IS NULL AND s.category NOT IN ('completed', 'canceled')",
    )
    .bind(issue.0)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    let Some(review) = review else { return Ok(()) };
    let change = IssueChange { state: Some(WorkflowStateId(review)), ..IssueChange::default() };
    issues::change(tx, workspace, agent, (issue, &change), owner).await.map(drop)
}

async fn add_usage(tx: &mut PgConnection, session: AgentSessionId, usage: &Usage) -> Result<()> {
    if *usage == Usage::default() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE agent_sessions SET input_tokens = input_tokens + $2, output_tokens = output_tokens + $3,
                cost_micros = cost_micros + $4, model = coalesce($5, model), updated_at = now()
         WHERE id = $1",
    )
    .bind(session.0)
    .bind(usage.input_tokens)
    .bind(usage.output_tokens)
    .bind(usage.cost_micros)
    .bind(&usage.model)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    Ok(())
}

/// Cancels a session that cost more than its budget lets one: its runner learns it from the answer to this call.
async fn stop_past_limit(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    (session, issue, agent): (AgentSessionId, Uuid, MemberId),
) -> Result<()> {
    let Some(limit) = budgets::past_limit(tx, session).await? else { return Ok(()) };
    let summary = format!("Stopped: it went past the {} a session may cost.", dollars(limit));
    sqlx::query(
        "UPDATE agent_sessions SET status = 'canceled', summary = $2, waiting_for = NULL, ended_at = now(),
                                   updated_at = now() WHERE id = $1",
    )
    .bind(session.0)
    .bind(&summary)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    let payload = json!({ "issue": issue, "agent": agent, "status": "canceled", "reason": "budget", "limit": limit });
    log::event(tx, workspace, None, "agent_session.canceled", ("agent_session", session.0), &payload).await?;
    changed(tx, workspace, session.0, payload).await
}

/// `$12.50`, with more digits only when cents do not say it all.
fn dollars(micros: i64) -> String {
    let (whole, part) = (micros.div_euclid(1_000_000), micros.rem_euclid(1_000_000));
    let digits = format!("{part:06}");
    let (cents, rest) = digits.split_at_checked(2).unwrap_or((&digits, ""));
    format!("${whole}.{cents}{}", rest.trim_end_matches('0'))
}

/// Seconds as a Postgres interval.
fn seconds(lease: u16) -> f64 {
    f64::from(lease)
}

#[async_trait]
impl AgentSessionStore for Postgres {
    async fn sessions(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<AgentSession>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<Row> =
            sqlx::query_as(select!("WHERE s.workspace_id = $1 AND s.issue_id = $2 ORDER BY s.id DESC"))
                .bind(workspace.0)
                .bind(issue.0)
                .fetch_all(&mut *tx)
                .await
                .map_err(error)?;
        complete(&mut tx, rows).await
    }

    async fn agent_sessions(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        status: Option<SessionStatus>,
    ) -> Result<Vec<AgentSession>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<Row> = sqlx::query_as(select!(
            "WHERE s.workspace_id = $1 AND s.agent_id = $2
                       AND coalesce(s.status = $3, s.status IN ('pending', 'running', 'waiting'))
                     ORDER BY s.created_at, s.id LIMIT $4"
        ))
        .bind(workspace.0)
        .bind(agent.0)
        .bind(status.map(SessionStatus::as_str))
        .bind(i64::from(bento_domain::AGENT_SESSIONS_MAX))
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        complete(&mut tx, rows).await
    }

    async fn seen_sessions(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        filter: &SessionFilter,
    ) -> Result<Vec<AgentSession>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<Row> = sqlx::query_as(select!(
            "JOIN issues i ON i.id = s.issue_id JOIN teams t ON t.id = i.team_id
             JOIN workspace_members m ON m.workspace_id = s.workspace_id AND m.id = $2
             LEFT JOIN team_members x ON x.team_id = t.id AND x.member_id = m.id
             WHERE s.workspace_id = $1 AND i.deleted_at IS NULL AND ",
            sees!(),
            " AND ($3::uuid IS NULL OR s.id = $3) AND ($4::uuid IS NULL OR s.issue_id = $4)
              AND ($5::uuid IS NULL OR s.agent_id = $5)
              AND (NOT $6 OR s.status IN ('pending', 'running', 'waiting'))
              AND ($7::uuid IS NULL OR ",
            owner!(),
            " = $7)
             ORDER BY s.created_at DESC, s.id DESC LIMIT $8"
        ))
        .bind(workspace.0)
        .bind(member.0)
        .bind(filter.id.map(|id| id.0))
        .bind(filter.issue.map(|id| id.0))
        .bind(filter.agent.map(|id| id.0))
        .bind(filter.open)
        .bind(filter.owner.map(|id| id.0))
        .bind(i64::from(bento_domain::AGENT_SESSIONS_MAX))
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        complete(&mut tx, rows).await
    }

    async fn budget(&self, workspace: WorkspaceId, team: Option<TeamId>) -> Result<BudgetUse> {
        budgets::read(&mut *self.tenant(workspace).await?, workspace, team).await
    }

    async fn set_budget(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: Option<TeamId>,
        budget: &Budget,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        budgets::write(&mut tx, workspace, by, team, budget).await?;
        tx.commit().await.map_err(error)
    }

    async fn worked(&self, workspace: WorkspaceId, team: TeamId, since: DateTime<Utc>) -> Result<Vec<Worked>> {
        results::worked(&mut *self.tenant(workspace).await?, workspace, team, since).await
    }

    async fn driven_by(&self, workspace: WorkspaceId, member: MemberId, session: AgentSessionId) -> Result<MemberId> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_scalar(concat!(
            "SELECT s.agent_id FROM agent_sessions s JOIN agents a ON a.member_id = s.agent_id
             JOIN issues i ON i.id = s.issue_id JOIN teams t ON t.id = i.team_id
             JOIN workspace_members m ON m.workspace_id = s.workspace_id AND m.id = $2 AND m.deactivated_at IS NULL
             LEFT JOIN team_members x ON x.team_id = t.id AND x.member_id = m.id
             WHERE s.workspace_id = $1 AND s.id = $3 AND s.started_by = $2 AND a.mode = 'interactive'
               AND i.deleted_at IS NULL AND ",
            sees!(),
            " AND ",
            agents::startable!("$2", "t.id")
        ))
        .bind(workspace.0)
        .bind(member.0)
        .bind(session.0)
        .fetch_one(&mut *tx)
        .await
        .map(MemberId)
        .map_err(error)
    }

    async fn launch_with(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        agent: MemberId,
        order: &SessionOrder,
    ) -> Result<AgentSessionId> {
        let mut tx = self.tenant(workspace).await?;
        if !in_use(&mut tx, workspace, agent, issue).await? {
            return Err(StoreError::Invalid("agent".into()));
        }
        let id = open(&mut tx, workspace, Some(by), issue, agent, order)
            .await?
            .ok_or_else(|| StoreError::Conflict("agent_sessions_open".into()))?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn answer(&self, workspace: WorkspaceId, by: MemberId, session: AgentSessionId, answer: &str) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        type Asked = (String, Uuid, Uuid, Vec<String>, Option<String>, Option<String>);
        let (status, issue, agent, choices, given, question): Asked = sqlx::query_as(
            "SELECT status, issue_id, agent_id, choices, answer, waiting_for FROM agent_sessions
                 WHERE workspace_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind(workspace.0)
        .bind(session.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        if status != SessionStatus::Waiting.as_str() {
            return Err(StoreError::Invalid("status".into()));
        }
        if given.is_some() {
            return Err(StoreError::Invalid("answered".into()));
        }
        if !choices.is_empty() && !choices.iter().any(|c| c == answer) {
            return Err(StoreError::Invalid("choice".into()));
        }
        sqlx::query("UPDATE agent_sessions SET answer = $2, updated_at = now() WHERE id = $1")
            .bind(session.0)
            .bind(answer)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query(
            "INSERT INTO session_decisions (workspace_id, issue_id, session_id, what, question, answered_by)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(workspace.0)
        .bind(issue)
        .bind(session.0)
        .bind(answer)
        .bind(question)
        .bind(by.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "issue": issue, "agent": agent, "status": status, "answer": answer });
        log::event(&mut tx, workspace, by, "agent_session.answered", ("agent_session", session.0), &payload).await?;
        changed(&mut tx, workspace, session.0, payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn invite(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        session: AgentSessionId,
        member: MemberId,
        on: bool,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let (issue, agent): (Uuid, Uuid) = sqlx::query_as(
            "SELECT issue_id, agent_id FROM agent_sessions WHERE workspace_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind(workspace.0)
        .bind(session.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let query = if on {
            "INSERT INTO agent_session_answerers (workspace_id, session_id, member_id) VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM agent_session_answerers WHERE workspace_id = $1 AND session_id = $2 AND member_id = $3"
        };
        let done = sqlx::query(query).bind(workspace.0).bind(session.0).bind(member.0).execute(&mut *tx).await;
        done.map_err(error)?;
        let payload = json!({ "issue": issue, "agent": agent, "member": member });
        let name = if on { "agent_session.invited" } else { "agent_session.uninvited" };
        log::event(&mut tx, workspace, by, name, ("agent_session", session.0), &payload).await?;
        changed(&mut tx, workspace, session.0, payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn seen(&self, workspace: WorkspaceId, agent: MemberId, runner: &RunnerSign) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        seen(&mut tx, workspace, agent, runner).await?;
        tx.commit().await.map_err(error)
    }

    async fn cancel(&self, workspace: WorkspaceId, by: MemberId, session: AgentSessionId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let (status, issue, agent): (String, Uuid, Uuid) = sqlx::query_as(
            "SELECT status, issue_id, agent_id FROM agent_sessions WHERE workspace_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind(workspace.0)
        .bind(session.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        if !SessionStatus::parse(&status).is_some_and(SessionStatus::is_open) {
            return Err(StoreError::Invalid("status".into()));
        }
        sqlx::query(
            "UPDATE agent_sessions SET status = 'canceled', ended_at = now(), updated_at = now() WHERE id = $1",
        )
        .bind(session.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let what = (session.0, issue, agent);
        log_status(&mut tx, workspace, by, "agent_session.canceled", what, SessionStatus::Canceled).await?;
        tx.commit().await.map_err(error)
    }

    async fn runners(&self, workspace: WorkspaceId) -> Result<Vec<Runner>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<(Uuid, String, Vec<String>, DateTime<Utc>, i64, bool)> = sqlx::query_as(
            "SELECT r.agent_id, r.name, r.labels, r.last_seen_at,
                    (SELECT count(*) FROM agent_sessions s
                     WHERE s.agent_id = r.agent_id AND s.runner = r.name AND s.status IN ('running', 'waiting')),
                    r.last_seen_at > now() - interval '90 seconds'
             FROM agent_runners r WHERE r.workspace_id = $1
               AND NOT EXISTS (SELECT 1 FROM runner_agents x WHERE x.agent_id = r.agent_id)
             UNION ALL
             SELECT x.agent_id, r.name, r.labels, coalesce(r.last_seen_at, r.created_at),
                    (SELECT count(*) FROM agent_sessions s
                     WHERE s.agent_id = x.agent_id AND s.runner_id = r.id AND s.status IN ('running', 'waiting')),
                    coalesce(r.last_seen_at > now() - interval '90 seconds', FALSE)
             FROM runners r JOIN runner_agents x ON x.runner_id = r.id WHERE r.workspace_id = $1
             ORDER BY 4 DESC, 2",
        )
        .bind(workspace.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        Ok(rows
            .into_iter()
            .map(|(agent, name, labels, last_seen_at, running, online)| Runner {
                agent: MemberId(agent),
                name,
                labels,
                last_seen_at,
                running,
                online,
            })
            .collect())
    }

    async fn claim(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        runner: &RunnerSign,
        only: Option<AgentSessionId>,
        lease: u16,
    ) -> Result<Option<(AgentSession, Uuid)>> {
        let mut tx = self.tenant(workspace).await?;
        seen(&mut tx, workspace, agent, runner).await?;
        let by = Taker { person: runner.person, ..Taker::new(workspace, vec![agent.0], &runner.name, &runner.labels) };
        let taken = take(&mut tx, &by, only, lease).await?;
        tx.commit().await.map_err(error)?;
        Ok(taken)
    }

    async fn heartbeat(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: AgentSessionId,
        claim: Uuid,
        lease: u16,
    ) -> Result<Held> {
        let mut tx = self.tenant(workspace).await?;
        let (status, _) = held(&mut tx, workspace, agent, session, claim).await?;
        let answer: Option<String> = sqlx::query_scalar("SELECT answer FROM agent_sessions WHERE id = $1")
            .bind(session.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
        if matches!(status, SessionStatus::Running | SessionStatus::Waiting) {
            sqlx::query(
                "WITH s AS (UPDATE agent_sessions SET lease_until = now() + make_interval(secs => $2)
                            WHERE id = $1 RETURNING agent_id, runner)
                 UPDATE agent_runners r SET last_seen_at = now() FROM s
                 WHERE r.agent_id = s.agent_id AND r.name = s.runner",
            )
            .bind(session.0)
            .bind(seconds(lease))
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        }
        tx.commit().await.map_err(error)?;
        Ok(Held { status, answer })
    }

    async fn report(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: AgentSessionId,
        claim: Uuid,
        report: &SessionReport,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let issue = running(&mut tx, workspace, agent, session, claim).await?;
        // Saying where it is takes up the answer, if any: the runner got it, or moved on.
        type Reported = (String, Option<String>, Vec<String>, Option<String>, String);
        let (status, waiting_for, choices, external_url, was): Reported = sqlx::query_as(
            "UPDATE agent_sessions
                 SET status = coalesce($2, status),
                     waiting_for = CASE coalesce($2, status) WHEN 'waiting' THEN coalesce($3, waiting_for) END,
                     choices = CASE WHEN coalesce($2, status) <> 'waiting' THEN '{}'
                                    WHEN $2 IS NULL THEN choices ELSE coalesce($5, '{}') END,
                     answer = CASE WHEN $2 IS NULL THEN answer END,
                     external_url = coalesce($4, external_url), updated_at = now()
                 WHERE id = $1 RETURNING status, waiting_for, choices, external_url,
                                         (SELECT o.status FROM agent_sessions o WHERE o.id = $1)",
        )
        .bind(session.0)
        .bind(report.status.map(SessionStatus::as_str))
        .bind(&report.waiting_for)
        .bind(&report.external_url)
        .bind(&report.choices)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({
            "issue": issue, "agent": agent, "status": status, "waiting_for": waiting_for, "choices": choices,
            "external_url": external_url,
        });
        log::event(&mut tx, workspace, agent, "agent_session.updated", ("agent_session", session.0), &payload).await?;
        changed(&mut tx, workspace, session.0, payload).await?;
        if status == SessionStatus::Waiting.as_str() && was != status {
            // Those who may answer, but the admins, who are many and answer only when no one else does.
            let row: Row =
                sqlx::query_as(select!("WHERE s.id = $1")).bind(session.0).fetch_one(&mut *tx).await.map_err(error)?;
            let to: Vec<MemberId> = row.owner.into_iter().chain(row.invited).map(MemberId).collect();
            let what = NewNotification::about_issue(Kind::AnswerWanted, IssueId(issue));
            inbox::notify(&mut tx, workspace, Some(agent), &to, &what).await?;
        }
        tx.commit().await.map_err(error)
    }

    async fn add_steps(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: AgentSessionId,
        claim: Uuid,
        steps: &[Step],
        usage: Usage,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let issue = running(&mut tx, workspace, agent, session, claim).await?;
        for step in steps {
            let payload =
                json!({ "issue": issue, "kind": step.kind, "text": step.text, "tool": step.tool, "at": step.at });
            log::event(&mut tx, workspace, agent, "agent_session.step", ("agent_session", session.0), &payload).await?;
        }
        add_usage(&mut tx, session, &usage).await?;
        if usage.cost_micros > 0 {
            stop_past_limit(&mut tx, workspace, (session, issue, agent)).await?;
            budgets::warn(&mut tx, workspace, IssueId(issue)).await?;
        }
        let payload = json!({ "issue": issue, "agent": agent, "steps": steps.len() });
        changed(&mut tx, workspace, session.0, payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn prove(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: AgentSessionId,
        claim: Uuid,
        proofs: &[Proof],
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let issue = running(&mut tx, workspace, agent, session, claim).await?;
        for proof in proofs {
            let attachment = proof.attachment.map(|a| a.0);
            let own: bool = sqlx::query_scalar(
                "SELECT $2::uuid IS NULL OR EXISTS (SELECT 1 FROM attachments WHERE issue_id = $1 AND id = $2)",
            )
            .bind(issue)
            .bind(attachment)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
            if !own {
                return Err(StoreError::Invalid("attachment".into()));
            }
            // The wording comes from the criterion as it is now.
            let kept = sqlx::query(
                "INSERT INTO session_evidence (workspace_id, issue_id, session_id, criterion_id, criterion, result,
                                               kind, text, attachment_id, url, head)
                 SELECT $1, $2, $3, id, text, $5, $6, $7, $8, $9, $10 FROM issue_criteria
                 WHERE issue_id = $2 AND id = $4
                 ON CONFLICT (session_id, criterion_id) DO UPDATE
                 SET criterion = excluded.criterion, result = excluded.result, kind = excluded.kind,
                     text = excluded.text, attachment_id = excluded.attachment_id, url = excluded.url,
                     head = excluded.head, updated_at = now()",
            )
            .bind(workspace.0)
            .bind(issue)
            .bind(session.0)
            .bind(proof.criterion.0)
            .bind(proof.result.as_str())
            .bind(proof.kind.as_str())
            .bind(&proof.text)
            .bind(attachment)
            .bind(&proof.url)
            .bind(&proof.head)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
            if kept.rows_affected() == 0 {
                return Err(StoreError::Invalid("criterion".into()));
            }
        }
        // Their texts stay in the table: the event says what was claimed of what.
        let said: Vec<Value> = proofs
            .iter()
            .map(|p| json!({ "criterion": p.criterion, "result": p.result.as_str(), "head": p.head }))
            .collect();
        let payload = json!({ "issue": issue, "agent": agent, "evidence": said });
        log::event(&mut tx, workspace, agent, "agent_session.proved", ("agent_session", session.0), &payload).await?;
        changed(&mut tx, workspace, session.0, payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn finish(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: AgentSessionId,
        claim: Uuid,
        end: &SessionEnd,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        // The issue before its session, as when an issue changes: closing it below cannot deadlock.
        sqlx::query("SELECT 1 FROM issues WHERE id = (SELECT issue_id FROM agent_sessions WHERE id = $1) FOR UPDATE")
            .bind(session.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let issue = running(&mut tx, workspace, agent, session, claim).await?;
        add_usage(&mut tx, session, &end.usage).await?;
        if end.usage.cost_micros > 0 {
            budgets::warn(&mut tx, workspace, IssueId(issue)).await?;
        }
        sqlx::query(
            "UPDATE agent_sessions
             SET status = $2, summary = $3, branch = $4, pull_request = $5, ended_at = now(), updated_at = now(),
                 lease_until = NULL, waiting_for = NULL
             WHERE id = $1",
        )
        .bind(session.0)
        .bind(end.status.as_str())
        .bind(&end.summary)
        .bind(&end.branch)
        .bind(&end.pull_request)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        for decision in &end.decisions {
            sqlx::query(
                "INSERT INTO session_decisions (workspace_id, issue_id, session_id, what, why, instead_of)
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(workspace.0)
            .bind(issue)
            .bind(session.0)
            .bind(&decision.what)
            .bind(&decision.why)
            .bind(&decision.instead_of)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        }
        let payload = json!({
            "issue": issue, "agent": agent, "status": end.status.as_str(), "summary": end.summary,
            "branch": end.branch, "pull_request": end.pull_request,
        });
        log::event(&mut tx, workspace, agent, "agent_session.finished", ("agent_session", session.0), &payload).await?;
        changed(&mut tx, workspace, session.0, payload).await?;
        recurring_tasks::finished(&mut tx, workspace, agent, IssueId(issue), end).await?;
        let url = end.pull_request.as_deref().filter(|url| !url.is_empty());
        let request = match url {
            Some(url) => Some(links::pull_request(&mut tx, workspace, agent, (IssueId(issue), session), url).await?),
            None => None,
        };
        if end.status == SessionStatus::Succeeded && end.pull_request.is_some() {
            let row: Row =
                sqlx::query_as(select!("WHERE s.id = $1")).bind(session.0).fetch_one(&mut *tx).await.map_err(error)?;
            let owner: Vec<MemberId> = row.owner.into_iter().map(MemberId).collect();
            to_review(&mut tx, workspace, agent, IssueId(issue), &owner).await?;
            let what = NewNotification::about_issue(Kind::ReviewWanted, IssueId(issue));
            inbox::notify(&mut tx, workspace, Some(agent), &owner, &what).await?;
        }
        if let Some((before, now)) = &request {
            // After the review state: an issue moves once, unless its team sends it further.
            pull_requests::follow(&mut tx, workspace, agent, (before.as_ref(), now), false).await?;
        }
        tx.commit().await.map_err(error)
    }

    async fn release_expired(&self, tries: i32) -> Result<u64> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let released: Vec<(Uuid, Uuid, Uuid, Uuid, String)> = sqlx::query_as(
            "UPDATE agent_sessions
             SET status = CASE WHEN claims >= $1 THEN 'failed' ELSE 'pending' END,
                 ended_at = CASE WHEN claims >= $1 THEN now() END,
                 summary = CASE WHEN claims >= $1 THEN 'Its runner stopped answering.' ELSE summary END,
                 runner = CASE WHEN claims >= $1 THEN runner END,
                 runner_id = CASE WHEN claims >= $1 THEN runner_id END,
                 lease_until = NULL, waiting_for = NULL, choices = '{}', answer = NULL,
                 updated_at = now(), claim_id = NULL
             WHERE status IN ('running', 'waiting') AND lease_until < now()
             RETURNING id, workspace_id, issue_id, agent_id, status",
        )
        .bind(tries)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        for (id, workspace, issue, agent, status) in &released {
            let name = if status == "failed" { "agent_session.finished" } else { "agent_session.released" };
            let payload = json!({ "issue": issue, "agent": agent, "status": status });
            let workspace = WorkspaceId(*workspace);
            log::event(&mut tx, workspace, None, name, ("agent_session", *id), &payload).await?;
            changed(&mut tx, workspace, *id, payload).await?;
            if status == "pending" {
                log::pending(&mut tx, MemberId(*agent)).await?;
            }
        }
        tx.commit().await.map_err(error)?;
        Ok(u64::try_from(released.len()).unwrap_or(u64::MAX))
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{AgentStore, IssueStore, MemberStore, TeamStore};
    use bento_domain::{AgentDetails, IssueChange, LaunchMode, NewAgent, NewApiKey, NewIssue};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    #[sqlx::test]
    async fn one_runs_the_interactive_sessions_one_started_while_one_may(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let user = crate::schema_tests::new_user(&pg, "bob@b.c").await;
        let mut tx = pg.0.begin().await.unwrap();
        crate::members::enter(&mut tx, ws, user, "member", &[], json!({})).await.unwrap();
        tx.commit().await.unwrap();
        let bob = pg.members(ws).await.unwrap().into_iter().find(|m| m.user == user).unwrap().id;
        let issue = async || {
            let new = NewIssue { title: "T".into(), ..NewIssue::default() };
            IssueStore::create(&pg, ws, admin, team, &new).await.unwrap()
        };
        let agent = async |name: &str, mode: LaunchMode| {
            let details = AgentDetails {
                name: name.into(),
                mode,
                settings: Default::default(),
                on_owner_leave: Default::default(),
            };
            let key = NewApiKey { name: name.into(), writes: true, token_hash: name.into(), expires_at: None };
            let agent = pg.add_agent(ws, admin, &NewAgent { details, key }).await.unwrap();
            pg.join(ws, admin, team, agent).await.unwrap();
            pg.grant_agent(ws, admin, agent, bento_domain::Grantee::Member(bob), true).await.unwrap();
            agent
        };
        let (shell, robot) =
            (agent("Shell", LaunchMode::Interactive).await, agent("Robot", LaunchMode::Headless).await);
        let mine = pg.launch(ws, bob, issue().await, shell, &[]).await.unwrap();
        let admins = pg.launch(ws, admin, issue().await, shell, &[]).await.unwrap();
        let headless = pg.launch(ws, bob, issue().await, robot, &[]).await.unwrap();

        assert_eq!(pg.driven_by(ws, bob, mine).await.unwrap(), shell);
        let refused = async |session| matches!(pg.driven_by(ws, bob, session).await, Err(StoreError::NotFound));
        assert!(refused(admins).await && refused(headless).await);
        pg.grant_agent(ws, admin, shell, bento_domain::Grantee::Member(bob), false).await.unwrap();
        assert!(refused(mine).await, "the agent is no longer theirs to start");
        pg.grant_agent(ws, admin, shell, bento_domain::Grantee::Member(bob), true).await.unwrap();
        assert!(!refused(mine).await);
        sqlx::query("UPDATE teams SET private = TRUE").execute(&pg.0).await.unwrap();
        sqlx::query("DELETE FROM team_members WHERE member_id = $1").bind(bob.0).execute(&pg.0).await.unwrap();
        assert!(refused(mine).await, "nor is the issue theirs to read");
    }

    #[sqlx::test]
    async fn one_lists_the_sessions_of_the_issues_one_sees(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let mut agents = Vec::new();
        for name in ["One", "Two"] {
            let details = AgentDetails {
                name: name.into(),
                mode: LaunchMode::Headless,
                settings: Default::default(),
                on_owner_leave: Default::default(),
            };
            let key = NewApiKey { name: name.into(), writes: true, token_hash: name.into(), expires_at: None };
            let agent = pg.add_agent(ws, admin, &NewAgent { details, key }).await.unwrap();
            pg.join(ws, admin, team, agent).await.unwrap();
            agents.push(agent);
        }
        let new = NewIssue { title: "T".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
        let first = pg.launch(ws, admin, issue, agents[0], &[]).await.unwrap();
        let second = pg.launch(ws, admin, issue, agents[1], &[]).await.unwrap();
        pg.cancel(ws, admin, first).await.unwrap();

        let list = async |member: MemberId, filter: SessionFilter| -> Vec<AgentSessionId> {
            pg.seen_sessions(ws, member, &filter).await.unwrap().iter().map(|s| s.id).collect()
        };
        let all = SessionFilter::default;
        assert_eq!(list(admin, all()).await, [second, first], "the last first");
        assert_eq!(list(admin, SessionFilter { open: true, ..all() }).await, [second]);
        assert_eq!(list(admin, SessionFilter { id: Some(first), ..all() }).await, [first]);
        assert_eq!(list(admin, SessionFilter { agent: Some(agents[0]), ..all() }).await, [first]);
        assert_eq!(list(admin, SessionFilter { issue: Some(issue), owner: Some(admin), ..all() }).await.len(), 2);
        assert!(list(admin, SessionFilter { owner: Some(agents[0]), ..all() }).await.is_empty());

        // The team turns private: only its members, and the admins, still see them.
        sqlx::query("UPDATE teams SET private = TRUE").execute(&pg.0).await.unwrap();
        sqlx::query("DELETE FROM team_members WHERE member_id = $1").bind(agents[1].0).execute(&pg.0).await.unwrap();
        assert_eq!(list(agents[0], all()).await.len(), 2);
        assert!(list(agents[1], all()).await.is_empty());
        sqlx::query("UPDATE issues SET deleted_at = now()").execute(&pg.0).await.unwrap();
        assert!(list(admin, all()).await.is_empty(), "in the trash");
    }

    #[sqlx::test]
    async fn assigning_an_agent_opens_a_session(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let settings = json!({ "runs_on": ["linux"] }).as_object().cloned().unwrap_or_default();
        let details = AgentDetails {
            name: "Reviewer".into(),
            mode: LaunchMode::Headless,
            settings,
            on_owner_leave: Default::default(),
        };
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "h".into(), expires_at: None };
        let agent = pg.add_agent(ws, admin, &NewAgent { details, key }).await.unwrap();
        pg.join(ws, admin, team, agent).await.unwrap();

        let new = NewIssue { title: "T".into(), assignee: Some(agent), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
        let sessions = pg.sessions(ws, issue).await.unwrap();
        assert_eq!(sessions.len(), 1);
        let first = &sessions[0];
        assert_eq!((first.agent, first.started_by, first.status), (agent, Some(admin), SessionStatus::Pending));
        assert_eq!(first.runs_on, ["linux"], "the agent's own");
        assert!(matches!(pg.launch(ws, admin, issue, agent, &[]).await, Err(StoreError::Conflict(_))), "one open");

        // Taken back before a runner took it: canceled. A person assigned gets no session.
        let to_admin = IssueChange { assignee: Some(Some(admin)), ..IssueChange::default() };
        IssueStore::change(&pg, ws, admin, issue, &to_admin).await.unwrap();
        let sessions = pg.sessions(ws, issue).await.unwrap();
        assert_eq!((sessions.len(), sessions[0].status), (1, SessionStatus::Canceled));
        assert!(sessions[0].ended_at.is_some());

        let gpu = pg.launch(ws, admin, issue, agent, &["gpu".to_owned()]).await.unwrap();
        let sessions = pg.sessions(ws, issue).await.unwrap();
        assert_eq!(
            (sessions[0].id, sessions[0].runs_on.as_slice()),
            (gpu, ["gpu".to_owned()].as_slice()),
            "last first"
        );
        pg.cancel(ws, admin, gpu).await.unwrap();
        assert!(matches!(pg.cancel(ws, admin, gpu).await, Err(StoreError::Invalid(what)) if what == "status"));
        assert!(matches!(pg.cancel(ws, admin, AgentSessionId::new()).await, Err(StoreError::NotFound)));
        assert!(
            matches!(pg.launch(ws, admin, issue, admin, &[]).await, Err(StoreError::Invalid(what)) if what == "agent")
        );

        // A private team it is not in: its runner could not read the issue.
        let key = bento_domain::TeamKey::try_from("SEC".to_owned()).unwrap();
        let secret =
            TeamStore::create(&pg, ws, admin, &bento_domain::TeamDetails { key, name: "S".into(), private: true })
                .await
                .unwrap();
        let hidden = IssueStore::create(&pg, ws, admin, secret, &NewIssue { title: "H".into(), ..NewIssue::default() })
            .await
            .unwrap();
        assert!(
            matches!(pg.launch(ws, admin, hidden, agent, &[]).await, Err(StoreError::Invalid(what)) if what == "agent")
        );
        pg.join(ws, admin, secret, agent).await.unwrap();
        let later = pg.launch(ws, admin, hidden, agent, &[]).await.unwrap();
        pg.cancel(ws, admin, later).await.unwrap();

        let names: Vec<String> =
            sqlx::query_scalar("SELECT name FROM events WHERE subject_kind = 'agent_session' ORDER BY occurred_at, id")
                .fetch_all(&pg.0)
                .await
                .unwrap();
        let created_then_canceled = ["agent_session.created", "agent_session.canceled"];
        assert_eq!(names, [created_then_canceled, created_then_canceled, created_then_canceled].concat());
        let changes: i64 = sqlx::query_scalar("SELECT count(*) FROM change_log WHERE entity = 'agent_session'")
            .fetch_one(&pg.0)
            .await
            .unwrap();
        assert_eq!(changes, 6);
        let teams: Vec<Value> =
            sqlx::query_scalar("SELECT payload -> 'team' FROM change_log WHERE entity = 'agent_session'")
                .fetch_all(&pg.0)
                .await
                .unwrap();
        assert!(teams.iter().all(|t| t.as_str().is_some()), "the live view sends them to who sees the team: {teams:?}");
    }

    #[sqlx::test]
    async fn a_pull_request_moves_its_issue_to_review(pool: PgPool) {
        use bento_domain::{IssueRef, StateCategory, TeamDetails, TeamKey};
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
        let states = pg.states(ws, team).await.unwrap();
        let named = |name: &str| states.iter().find(|s| s.name == name).unwrap().id;
        let runner = RunnerSign { name: "r".into(), labels: vec![], person: false };
        let state = |issue| {
            let pg = &pg;
            async move { IssueStore::read(pg, ws, &IssueRef::Id(issue)).await.unwrap().0.state }
        };
        let run = |team, state, status, pull_request: Option<&str>| {
            let (pg, runner) = (&pg, &runner);
            let pull_request = pull_request.map(str::to_owned);
            async move {
                let new = NewIssue { title: "T".into(), state, ..NewIssue::default() };
                let issue = IssueStore::create(pg, ws, admin, team, &new).await.unwrap();
                let session = pg.launch(ws, admin, issue, agent, &[]).await.unwrap();
                let (_, token) = pg.claim(ws, agent, runner, Some(session), 60).await.unwrap().unwrap();
                let end = SessionEnd {
                    status,
                    summary: None,
                    branch: None,
                    pull_request,
                    usage: Usage::default(),
                    decisions: vec![],
                };
                pg.finish(ws, agent, session, token, &end).await.unwrap();
                issue
            }
        };
        let pr = Some("https://github.com/o/r/pull/1");

        let forgejo = bento_domain::Forge { host: "git.example".into(), provider: bento_domain::LinkProvider::Forgejo };
        bento_domain::ports::LinkStore::set_forges(&pg, ws, admin, &[forgejo]).await.unwrap();
        let ours = run(team, None, SessionStatus::Succeeded, Some("https://git.example/o/r/pulls/2")).await;
        let link = bento_domain::ports::LinkStore::list(&pg, ws, ours).await.unwrap().remove(0);
        assert_eq!(link.provider, bento_domain::LinkProvider::Forgejo, "a forge the workspace named");
        let backlog = run(team, Some(named("Backlog")), SessionStatus::Succeeded, pr).await;
        assert_eq!(state(backlog).await, named("In Review"), "the last started state");
        let by_agent: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM events WHERE name = 'issue.updated' AND actor_id = $1 AND subject_id = $2",
        )
        .bind(agent.0)
        .bind(backlog.0)
        .fetch_one(&pg.0)
        .await
        .unwrap();
        assert_eq!(by_agent, 1, "by the agent, as any change");
        let links = bento_domain::ports::LinkStore::list(&pg, ws, backlog).await.unwrap();
        assert_eq!(links.len(), 1, "its pull request is a link of the issue");
        let link = &links[0];
        assert_eq!(
            (link.url.as_str(), link.provider),
            ("https://github.com/o/r/pull/1", bento_domain::LinkProvider::Github)
        );
        assert!(link.session.is_some(), "and of the session");

        for (from, status, pull_request) in [
            ("In Review", SessionStatus::Succeeded, pr),
            ("Done", SessionStatus::Succeeded, pr),
            ("Canceled", SessionStatus::Succeeded, pr),
            ("Backlog", SessionStatus::Failed, pr),
            ("Backlog", SessionStatus::Succeeded, None),
        ] {
            let issue = run(team, Some(named(from)), status, pull_request).await;
            assert_eq!(state(issue).await, named(from), "{from}, {status:?}, {pull_request:?}: stays");
        }

        // What the team chose for an open pull request holds for one that failed, and takes none back.
        let chosen = bento_domain::PullRequestStates {
            open: Some(named("In Progress")),
            ..bento_domain::PullRequestStates::default()
        };
        bento_domain::ports::LinkStore::set_pull_request_states(&pg, ws, admin, team, &chosen).await.unwrap();
        let failed = run(team, Some(named("Backlog")), SessionStatus::Failed, pr).await;
        assert_eq!(state(failed).await, named("In Progress"));
        let reviewed = run(team, Some(named("Backlog")), SessionStatus::Succeeded, pr).await;
        assert_eq!(state(reviewed).await, named("In Review"));

        let key = TeamKey::try_from("NOS".to_owned()).unwrap();
        let bare =
            TeamStore::create(&pg, ws, admin, &TeamDetails { key, name: "N".into(), private: false }).await.unwrap();
        pg.join(ws, admin, bare, agent).await.unwrap();
        sqlx::query("DELETE FROM workflow_states WHERE team_id = $1 AND category = 'started'")
            .bind(bare.0)
            .execute(&pg.0)
            .await
            .unwrap();
        let first = pg.states(ws, bare).await.unwrap().into_iter().find(|s| s.category == StateCategory::Backlog);
        let issue = run(bare, first.as_ref().map(|s| s.id), SessionStatus::Succeeded, pr).await;
        assert_eq!(Some(state(issue).await), first.map(|s| s.id), "no review state: stays");
    }

    #[sqlx::test]
    async fn a_runner_claims_reports_and_finishes(pool: PgPool) {
        use bento_domain::ports::WebhookStore;
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let agent = |name: &str, hash: &str| {
            let details = AgentDetails {
                name: name.into(),
                mode: LaunchMode::Headless,
                settings: Default::default(),
                on_owner_leave: Default::default(),
            };
            let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: hash.into(), expires_at: None };
            NewAgent { details, key }
        };
        let (reviewer, other) = (
            pg.add_agent(ws, admin, &agent("Reviewer", "h1")).await.unwrap(),
            pg.add_agent(ws, admin, &agent("O", "h2")).await.unwrap(),
        );
        let hook =
            bento_domain::NewWebhook { url: "https://x.example".into(), event_names: vec![], sealed_secret: vec![1] };
        pg.add_webhook(ws, admin, &hook).await.unwrap();
        let issue = IssueStore::create(&pg, ws, admin, team, &NewIssue { title: "T".into(), ..NewIssue::default() })
            .await
            .unwrap();
        let mut told = sqlx::postgres::PgListener::connect_with(&pg.0).await.unwrap();
        told.listen("bento_pending_sessions").await.unwrap();
        let gpu = pg.launch(ws, admin, issue, reviewer, &["gpu".to_owned()]).await.unwrap();
        assert_eq!(told.recv().await.unwrap().payload(), reviewer.to_string(), "its runners wake");
        let laptop = RunnerSign { name: "laptop".into(), labels: vec!["linux".into()], person: false };
        let big = RunnerSign { name: "big".into(), labels: vec!["linux".into(), "gpu".into()], person: false };

        let pending = pg.agent_sessions(ws, reviewer, Some(SessionStatus::Pending)).await.unwrap();
        assert_eq!(pending.iter().map(|s| s.id).collect::<Vec<_>>(), [gpu], "what a person may pick");
        assert!(pg.agent_sessions(ws, other, None).await.unwrap().is_empty(), "another agent's");
        let nobody = AgentSessionId::new();
        assert!(pg.claim(ws, reviewer, &laptop, Some(nobody), 60).await.unwrap().is_none(), "seen, takes nothing");
        assert!(pg.claim(ws, reviewer, &laptop, None, 60).await.unwrap().is_none(), "no gpu");
        assert!(pg.claim(ws, other, &big, None, 60).await.unwrap().is_none(), "another agent's");
        let (claimed, token) = pg.claim(ws, reviewer, &big, None, 60).await.unwrap().unwrap();
        assert_eq!((claimed.id, claimed.status, claimed.runner.as_deref()), (gpu, SessionStatus::Running, Some("big")));
        assert!(claimed.lease_until.is_some());
        assert!(pg.claim(ws, reviewer, &big, None, 60).await.unwrap().is_none(), "taken");
        assert!(matches!(pg.heartbeat(ws, other, gpu, token, 60).await, Err(StoreError::NotFound)));
        assert_eq!(pg.heartbeat(ws, reviewer, gpu, token, 60).await.unwrap().status, SessionStatus::Running);
        let forged = Uuid::new_v4();
        assert!(
            matches!(pg.heartbeat(ws, reviewer, gpu, forged, 60).await, Err(StoreError::Invalid(w)) if w == "claim")
        );
        assert!(pg.agent_sessions(ws, reviewer, Some(SessionStatus::Pending)).await.unwrap().is_empty());
        assert_eq!(pg.agent_sessions(ws, reviewer, Some(SessionStatus::Running)).await.unwrap()[0].id, gpu);
        assert_eq!(pg.agent_sessions(ws, reviewer, None).await.unwrap()[0].id, gpu, "open");

        let waiting = SessionReport {
            status: Some(SessionStatus::Waiting),
            waiting_for: Some("A plan to approve".into()),
            choices: Some(vec!["Approve".into(), "Reject".into()]),
            external_url: Some("http://hooked/s/1".into()),
        };
        pg.report(ws, reviewer, gpu, token, &waiting).await.unwrap();
        let step = Step { kind: "message".into(), text: Some("Reading the code".into()), tool: None, at: None };
        let usage = Usage { input_tokens: 100, output_tokens: 20, cost_micros: 1500, ..Usage::default() };
        pg.add_steps(ws, reviewer, gpu, token, &[step.clone(), step], usage).await.unwrap();
        let now = &pg.sessions(ws, issue).await.unwrap()[0];
        assert_eq!((now.status, now.waiting_for.as_deref()), (SessionStatus::Waiting, Some("A plan to approve")));
        assert_eq!(
            (now.input_tokens, now.cost_micros, now.external_url.as_deref()),
            (100, 1500, Some("http://hooked/s/1"))
        );
        // A person answers, among its choices, once; its runner gets it at its next heartbeat.
        let refused = |r: Result<()>, what: &str| matches!(r, Err(StoreError::Invalid(w)) if w == what);
        assert!(refused(pg.answer(ws, admin, gpu, "Maybe").await, "choice"));
        pg.answer(ws, admin, gpu, "Approve").await.unwrap();
        assert!(refused(pg.answer(ws, admin, gpu, "Reject").await, "answered"));
        assert_eq!(pg.heartbeat(ws, reviewer, gpu, token, 60).await.unwrap().answer.as_deref(), Some("Approve"));
        let steps_only = SessionReport { external_url: Some("http://hooked/s/1".into()), ..SessionReport::default() };
        pg.report(ws, reviewer, gpu, token, &steps_only).await.unwrap();
        assert_eq!(pg.sessions(ws, issue).await.unwrap()[0].answer.as_deref(), Some("Approve"), "no status: kept");
        pg.report(
            ws,
            reviewer,
            gpu,
            token,
            &SessionReport { status: Some(SessionStatus::Running), ..SessionReport::default() },
        )
        .await
        .unwrap();
        let now = &pg.sessions(ws, issue).await.unwrap()[0];
        assert_eq!((&now.waiting_for, now.choices.len(), &now.answer), (&None, 0, &None), "no longer waiting");

        let runners = pg.runners(ws).await.unwrap();
        assert_eq!(runners.len(), 3, "laptop and big for the reviewer, big for the other");
        let big_one = runners.iter().find(|r| r.agent == reviewer && r.name == "big").unwrap();
        assert_eq!((big_one.running, big_one.labels.len()), (1, 2));
        assert!(runners.iter().all(|r| r.online), "all just heard from");
        sqlx::query("UPDATE agent_runners SET last_seen_at = now() - interval '91 seconds' WHERE name = 'laptop'")
            .execute(&pg.0)
            .await
            .unwrap();
        let runners = pg.runners(ws).await.unwrap();
        assert!(runners.iter().all(|r| r.online == (r.name != "laptop")), "laptop went quiet");
        pg.seen(ws, reviewer, &RunnerSign { name: "laptop".into(), labels: vec![], person: false }).await.unwrap();
        assert!(pg.runners(ws).await.unwrap().iter().all(|r| r.online), "there again, without a session");

        // A run's steps, the last ones first, then back from there.
        use bento_domain::ports::EventStore;
        let all = pg.before(ws, gpu.0, None, 100).await.unwrap();
        let last_two = pg.before(ws, gpu.0, None, 2).await.unwrap();
        assert_eq!(last_two, all[all.len().saturating_sub(2)..], "the last ones, oldest first");
        let back = pg.before(ws, gpu.0, Some(last_two[0].id), 100).await.unwrap();
        assert_eq!([back, last_two].concat(), all);

        let end = SessionEnd {
            status: SessionStatus::Succeeded,
            summary: Some("Done".into()),
            branch: Some("fix/x".into()),
            pull_request: Some("https://github.com/o/r/pull/1".into()),
            usage: Usage { input_tokens: 1, ..Usage::default() },
            decisions: vec![],
        };
        pg.finish(ws, reviewer, gpu, token, &end).await.unwrap();
        let done = &pg.sessions(ws, issue).await.unwrap()[0];
        assert_eq!((done.status, done.input_tokens, done.lease_until), (SessionStatus::Succeeded, 101, None));
        assert_eq!(pg.heartbeat(ws, reviewer, gpu, token, 60).await.unwrap().status, SessionStatus::Succeeded);
        assert!(
            matches!(pg.finish(ws, reviewer, gpu, token, &end).await, Err(StoreError::Invalid(w)) if w == "status")
        );

        // Canceled while it runs: the heartbeat says so.
        let next = pg.launch(ws, admin, issue, reviewer, &[]).await.unwrap();
        let (taken, held) = pg.claim(ws, reviewer, &laptop, Some(next), 60).await.unwrap().unwrap();
        assert_eq!(taken.id, next);
        pg.cancel(ws, admin, next).await.unwrap();
        assert_eq!(pg.heartbeat(ws, reviewer, next, held, 60).await.unwrap().status, SessionStatus::Canceled);

        // Lost, then taken by another runner: the first one's calls are refused, and do not hold it for the second.
        let shared = pg.launch(ws, admin, issue, reviewer, &[]).await.unwrap();
        let (_, first) = pg.claim(ws, reviewer, &laptop, Some(shared), 0).await.unwrap().unwrap();
        assert_eq!(pg.release_expired(3).await.unwrap(), 1);
        let stale = |w: &str| w == "claim";
        assert!(
            matches!(pg.heartbeat(ws, reviewer, shared, first, 60).await, Err(StoreError::Invalid(w)) if stale(&w))
        );
        let mut refused = pg.0.begin().await.unwrap();
        assert!(
            matches!(super::held(&mut refused, ws, reviewer, shared, first).await, Err(StoreError::Invalid(w)) if stale(&w))
        );
        let free: Option<i32> = sqlx::query_scalar("SELECT 1 FROM agent_sessions WHERE id = $1 FOR UPDATE SKIP LOCKED")
            .bind(shared.0)
            .fetch_optional(&pg.0)
            .await
            .unwrap();
        assert!(free.is_some(), "a refused claim does not lock it");
        drop(refused);
        let (_, second) = pg.claim(ws, reviewer, &big, Some(shared), 60).await.unwrap().unwrap();
        assert_ne!(first, second);
        assert!(
            matches!(pg.heartbeat(ws, reviewer, shared, first, 60).await, Err(StoreError::Invalid(w)) if stale(&w))
        );
        let one = [Step { kind: "message".into(), text: None, tool: None, at: None }];
        let refused = pg.add_steps(ws, reviewer, shared, first, &one, Usage::default()).await;
        assert!(matches!(refused, Err(StoreError::Invalid(w)) if stale(&w)));
        let refused = pg.report(ws, reviewer, shared, first, &SessionReport::default()).await;
        assert!(matches!(refused, Err(StoreError::Invalid(w)) if stale(&w)));
        assert!(matches!(pg.finish(ws, reviewer, shared, first, &end).await, Err(StoreError::Invalid(w)) if stale(&w)));
        assert_eq!(pg.heartbeat(ws, reviewer, shared, second, 60).await.unwrap().status, SessionStatus::Running);
        pg.finish(ws, reviewer, shared, second, &end).await.unwrap();

        // A lease that runs out: back to pending, then failed at the third.
        let lost = pg.launch(ws, admin, issue, reviewer, &[]).await.unwrap();
        for round in 1..=3 {
            assert!(pg.claim(ws, reviewer, &laptop, None, 0).await.unwrap().is_some());
            assert_eq!(pg.release_expired(3).await.unwrap(), 1);
            if round < 3 {
                assert_eq!(told.recv().await.unwrap().payload(), reviewer.to_string(), "pending again: wakes them");
            }
            let after = pg.sessions(ws, issue).await.unwrap().into_iter().find(|s| s.id == lost).unwrap();
            let expected = if round < 3 { SessionStatus::Pending } else { SessionStatus::Failed };
            assert_eq!(after.status, expected, "round {round}");
        }

        // A person's tab closed four times is no failure, and leaves the runner its three tries.
        let tab = RunnerSign { person: true, ..laptop.clone() };
        let kept = pg.launch(ws, admin, issue, reviewer, &[]).await.unwrap();
        for (by, status) in [(&tab, SessionStatus::Pending); 4].into_iter().chain([
            (&laptop, SessionStatus::Pending),
            (&laptop, SessionStatus::Pending),
            (&tab, SessionStatus::Pending),
            (&laptop, SessionStatus::Failed),
        ]) {
            assert!(pg.claim(ws, reviewer, by, Some(kept), 0).await.unwrap().is_some());
            assert_eq!(pg.release_expired(3).await.unwrap(), 1);
            let after = pg.sessions(ws, issue).await.unwrap().into_iter().find(|s| s.id == kept).unwrap();
            assert_eq!(after.status, status);
        }
        assert_eq!(pg.release_expired(3).await.unwrap(), 0);

        let steps: i64 = sqlx::query_scalar("SELECT count(*) FROM events WHERE name = 'agent_session.step'")
            .fetch_one(&pg.0)
            .await
            .unwrap();
        let sent: i64 =
            sqlx::query_scalar("SELECT count(*) FROM webhook_deliveries WHERE event_name = 'agent_session.step'")
                .fetch_one(&pg.0)
                .await
                .unwrap();
        assert_eq!((steps, sent), (2, 0), "steps are kept, not sent to a webhook that names no event");
    }

    #[sqlx::test]
    async fn what_was_decided_outlives_the_events(pool: PgPool) {
        use bento_domain::NewDecision;
        use bento_domain::ports::{EventStore, ExportStore};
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
        let run = pg.launch(ws, admin, issue, agent, &[]).await.unwrap();
        let sign = RunnerSign { name: "box".into(), labels: vec![], person: false };
        let (_, claim) = pg.claim(ws, agent, &sign, Some(run), 60).await.unwrap().unwrap();
        let waiting = SessionReport {
            status: Some(SessionStatus::Waiting),
            waiting_for: Some("Which store?".into()),
            ..SessionReport::default()
        };
        pg.report(ws, agent, run, claim, &waiting).await.unwrap();
        pg.answer(ws, admin, run, "The local one").await.unwrap();
        assert!(pg.answer(ws, admin, run, "Another").await.is_err(), "a refused answer decides nothing");
        let end = SessionEnd {
            status: SessionStatus::Succeeded,
            summary: None,
            branch: None,
            pull_request: None,
            usage: Usage::default(),
            decisions: vec![NewDecision {
                what: "Retry only on 503".into(),
                why: "A 500 is not safe to repeat".into(),
                instead_of: Some("Every 5xx".into()),
            }],
        };
        pg.finish(ws, agent, run, claim, &end).await.unwrap();

        let later = Utc::now().checked_add_signed(chrono::TimeDelta::days(1)).unwrap();
        assert!(EventStore::purge_before(&pg, later).await.unwrap() > 0);
        assert!(pg.before(ws, run.0, None, 100).await.unwrap().is_empty(), "its steps and its question are gone");
        let kept = pg.sessions(ws, issue).await.unwrap().remove(0).decisions;
        let said: Vec<_> = kept
            .iter()
            .map(|d| (d.what.as_str(), d.why.as_deref(), d.instead_of.as_deref(), d.question.as_deref(), d.answered_by))
            .collect();
        assert_eq!(
            said,
            [
                ("The local one", None, None, Some("Which store?"), Some(admin)),
                ("Retry only on 503", Some("A 500 is not safe to repeat"), Some("Every 5xx"), None, None),
            ]
        );
        let exported = pg.dump(ws, "decisions").await.unwrap();
        assert_eq!((&exported[0]["session"], &exported[1]["what"]), (&json!(run), &json!("Retry only on 503")));
    }

    #[sqlx::test]
    async fn a_waiting_session_tells_who_may_answer_it(pool: PgPool) {
        use bento_domain::ports::InboxStore;
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let [bob, cy, dan] = [
            crate::teams::tests::new_member(&pg, ws, "bob@b.c").await,
            crate::teams::tests::new_member(&pg, ws, "cy@b.c").await,
            crate::teams::tests::new_member(&pg, ws, "dan@b.c").await,
        ];
        for member in [bob, cy, dan] {
            pg.join(ws, admin, team, member).await.unwrap();
        }
        let details = AgentDetails {
            name: "Planner".into(),
            mode: LaunchMode::Headless,
            settings: Default::default(),
            on_owner_leave: Default::default(),
        };
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "h".into(), expires_at: None };
        let agent = pg.add_agent(ws, bob, &NewAgent { details, key }).await.unwrap();
        let issue = IssueStore::create(&pg, ws, admin, team, &NewIssue { title: "T".into(), ..NewIssue::default() })
            .await
            .unwrap();
        let session = pg.launch(ws, bob, issue, agent, &[]).await.unwrap();
        AgentSessionStore::invite(&pg, ws, bob, session, cy, true).await.unwrap();
        let runner = RunnerSign { name: "laptop".into(), labels: vec![], person: false };
        let (_, claim) = pg.claim(ws, agent, &runner, None, 60).await.unwrap().unwrap();
        let told = async |member| {
            let list = pg.notifications(ws, member, 10).await.unwrap();
            list.iter().filter(|n| n.kind == Kind::AnswerWanted).count()
        };
        let waiting = SessionReport {
            status: Some(SessionStatus::Waiting),
            waiting_for: Some("A plan".into()),
            ..SessionReport::default()
        };
        pg.report(ws, agent, session, claim, &waiting).await.unwrap();
        assert_eq!([told(bob).await, told(cy).await, told(dan).await, told(admin).await], [1, 1, 0, 0]);
        // Still waiting, or saying more of it, tells no one again.
        pg.report(ws, agent, session, claim, &waiting).await.unwrap();
        assert_eq!([told(bob).await, told(cy).await], [1, 1]);
    }

    #[sqlx::test]
    async fn a_proof_says_when_it_is_for_another_commit_or_wording(pool: PgPool) {
        use bento_domain::ports::LinkStore;
        use bento_domain::{CiStatus, ExternalLink, LinkKind, LinkProvider};
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let details = AgentDetails {
            name: "R".into(),
            mode: LaunchMode::Headless,
            settings: Default::default(),
            on_owner_leave: Default::default(),
        };
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "h".into(), expires_at: None };
        let agent = pg.add_agent(ws, admin, &NewAgent { details, key }).await.unwrap();
        let new = |criteria: &[&str]| NewIssue {
            title: "T".into(),
            criteria: criteria.iter().map(|c| (*c).to_owned()).collect(),
            ..NewIssue::default()
        };
        let issue = IssueStore::create(&pg, ws, admin, team, &new(&["It saves", "It says so"])).await.unwrap();
        let other = IssueStore::create(&pg, ws, admin, team, &new(&["Else"])).await.unwrap();
        let ids: Vec<_> = pg.criteria(ws, issue).await.unwrap().into_iter().map(|c| c.id).collect();
        let elses = pg.criteria(ws, other).await.unwrap()[0].id;

        let run = pg.launch(ws, admin, issue, agent, &[]).await.unwrap();
        let sign = RunnerSign { name: "box".into(), labels: vec![], person: false };
        let (_, claim) = pg.claim(ws, agent, &sign, Some(run), 60).await.unwrap().unwrap();
        let proof = |criterion, head: Option<&str>| Proof {
            criterion,
            result: EvidenceResult::Met,
            kind: EvidenceKind::Test,
            text: "ok".into(),
            attachment: None,
            url: None,
            head: head.map(str::to_owned),
        };
        // All or nothing, by the claim that holds the session.
        let refused = |r: Result<()>, what: &str| matches!(r, Err(StoreError::Invalid(w)) if w == what);
        let mixed = [proof(ids[0], None), proof(elses, None)];
        assert!(refused(pg.prove(ws, agent, run, claim, &mixed).await, "criterion"));
        let lost = Proof { attachment: Some(AttachmentId::new()), ..proof(ids[0], None) };
        assert!(refused(pg.prove(ws, agent, run, claim, &[lost]).await, "attachment"));
        assert!(refused(pg.prove(ws, agent, run, Uuid::new_v4(), &[proof(ids[0], None)]).await, "claim"));
        assert!(pg.sessions(ws, issue).await.unwrap()[0].evidence.is_empty());

        pg.prove(ws, agent, run, claim, &[proof(ids[1], None), proof(ids[0], Some("aaaaaaa"))]).await.unwrap();
        // The criterion of each, whether reworded, whether outdated.
        let marks = async || -> Vec<_> {
            let session = pg.sessions(ws, issue).await.unwrap().remove(0);
            session.evidence.iter().map(|e| (e.proof.criterion, e.reworded, e.outdated)).collect()
        };
        assert_eq!(marks().await, [(ids[0], false, false), (ids[1], false, false)], "in the order of the issue");

        let push = async |head: &str| {
            let link = ExternalLink {
                issue,
                session: Some(run),
                kind: LinkKind::MergeRequest,
                provider: LinkProvider::Github,
                url: "https://github.com/o/r/pull/1".into(),
                title: None,
                state: None,
                head: Some(head.into()),
                ci_status: CiStatus::None,
                ci_url: None,
                attachment: None,
                attachment_at: None,
                mergeable: None,
                undone: None,
                merge: None,
                updated_at: Utc::now(),
            };
            pg.upsert(ws, admin, &link, (None, None)).await.unwrap();
        };
        push("aaaaaaaaaa").await;
        assert!(!marks().await[0].2, "the same commit, in short");
        push("bbbbbbbbbb").await;
        assert_eq!(marks().await, [(ids[0], false, true), (ids[1], false, false)], "one without a commit cannot tell");
        pg.prove(ws, agent, run, claim, &[proof(ids[0], Some("bbbbbbbbbb"))]).await.unwrap();
        assert_eq!(marks().await, [(ids[0], false, false), (ids[1], false, false)], "proved again");

        let reworded = [(Some(ids[1]), "It says so".to_owned()), (Some(ids[0]), "It saves twice".to_owned())];
        pg.set_criteria(ws, (admin, true), issue, &reworded).await.unwrap();
        assert_eq!(marks().await, [(ids[1], false, false), (ids[0], true, false)]);
        assert_eq!(pg.sessions(ws, issue).await.unwrap()[0].evidence[1].wording, "It saves");
        pg.set_criteria(ws, (admin, true), issue, &reworded[1..]).await.unwrap();
        assert_eq!(marks().await, [(ids[0], true, false), (ids[1], true, false)], "kept once its criterion is gone");
    }

    #[sqlx::test]
    async fn a_session_goes_on_from_an_earlier_one_of_its_issue(pool: PgPool) {
        use bento_domain::ports::EventStore;
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let agent = async |name: &str| {
            let details = AgentDetails {
                name: name.into(),
                mode: LaunchMode::Headless,
                settings: Default::default(),
                on_owner_leave: Default::default(),
            };
            let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: name.into(), expires_at: None };
            pg.add_agent(ws, admin, &NewAgent { details, key }).await.unwrap()
        };
        let (fixer, other) = (agent("Fixer").await, agent("Other").await);
        let new = NewIssue { title: "T".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
        let elsewhere = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
        let sign = RunnerSign { name: "box".into(), labels: vec![], person: false };
        let first = pg.launch(ws, admin, issue, fixer, &[]).await.unwrap();
        let after = |follows, branch: Option<&str>| SessionOrder {
            instructions: Some("Handle the empty case".into()),
            branch: branch.map(str::to_owned),
            follows: Some(follows),
            ..SessionOrder::default()
        };
        let refused = |r: Result<AgentSessionId>| matches!(r, Err(StoreError::Invalid(w)) if w == "follows");
        assert!(refused(pg.launch_with(ws, admin, issue, other, &after(first, None)).await), "still open");
        let (plain, claim) = pg.claim(ws, fixer, &sign, Some(first), 60).await.unwrap().unwrap();
        assert_eq!((plain.instructions, plain.from_branch, plain.follows), (None, None, None), "as before");
        let end = SessionEnd {
            status: SessionStatus::Succeeded,
            summary: Some("Done".into()),
            branch: Some("fix/x".into()),
            pull_request: None,
            usage: Usage::default(),
            decisions: vec![],
        };
        pg.finish(ws, fixer, first, claim, &end).await.unwrap();
        assert!(refused(pg.launch_with(ws, admin, elsewhere, fixer, &after(first, None)).await), "another issue's");
        assert!(refused(pg.launch_with(ws, admin, issue, fixer, &after(AgentSessionId::new(), None)).await));

        let second = pg.launch_with(ws, admin, issue, fixer, &after(first, None)).await.unwrap();
        let (taken, _) = pg.claim(ws, fixer, &sign, Some(second), 60).await.unwrap().unwrap();
        assert_eq!((taken.from_branch.as_deref(), taken.follows), (Some("fix/x"), Some(first)), "its branch");
        assert_eq!(taken.instructions.as_deref(), Some("Handle the empty case"));
        let third = pg.launch_with(ws, admin, issue, other, &after(first, Some("main"))).await.unwrap();
        let sessions = pg.sessions(ws, issue).await.unwrap();
        assert_eq!(
            (sessions[0].id, sessions[0].from_branch.as_deref()),
            (third, Some("main")),
            "unless said otherwise"
        );
        let activity = pg.about(ws, issue.0, None, 100).await.unwrap();
        let told = activity.iter().filter(|e| e.payload["after"]["instructions"] == "Handle the empty case").count();
        assert_eq!(told, 2, "an agent that reads the issue finds them");
    }
}
