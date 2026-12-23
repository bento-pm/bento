use async_trait::async_trait;
use bento_domain::ports::{AgentSessionStore, Result, StoreError};
use bento_domain::{AgentSession, AgentSessionId, ChangeOp, IssueId, MemberId, SessionStatus, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, error, log};

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    issue_id: Uuid,
    agent_id: Uuid,
    started_by: Uuid,
    status: String,
    runs_on: Vec<String>,
    runner: Option<String>,
    external_url: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    cost_micros: i64,
    summary: Option<String>,
    branch: Option<String>,
    pull_request: Option<String>,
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
        started_by: MemberId(row.started_by),
        status,
        runs_on: row.runs_on,
        runner: row.runner,
        external_url: row.external_url,
        input_tokens: row.input_tokens,
        output_tokens: row.output_tokens,
        cost_micros: row.cost_micros,
        summary: row.summary,
        branch: row.branch,
        pull_request: row.pull_request,
        created_at: row.created_at,
        updated_at: row.updated_at,
        ended_at: row.ended_at,
    })
}

/// Writes what became of a session to `events` and `change_log`.
async fn log_status(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    name: &str,
    (id, issue, agent): (Uuid, Uuid, Uuid),
    status: SessionStatus,
) -> Result<()> {
    let payload = json!({ "issue": issue, "agent": agent, "status": status.as_str() });
    log::event(tx, workspace, by, name, ("agent_session", id), &payload).await?;
    log::change(tx, workspace, ("agent_session", id), ChangeOp::Upsert, &payload).await
}

/// A pending session, unless the agent is not one in use or already has one open on the issue. `runs_on` empty:
/// the agent's own.
async fn open(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    issue: IssueId,
    agent: MemberId,
    runs_on: &[String],
) -> Result<Option<AgentSessionId>> {
    let id = AgentSessionId::new();
    let made = sqlx::query(
        "INSERT INTO agent_sessions (id, workspace_id, issue_id, agent_id, started_by, runs_on)
         SELECT $1, $2, $3, a.member_id, $5,
                CASE WHEN cardinality($6::text[]) > 0 THEN $6
                     ELSE ARRAY(SELECT jsonb_array_elements_text(a.settings -> 'runs_on')) END
         FROM agents a JOIN workspace_members m ON m.id = a.member_id
         WHERE a.workspace_id = $2 AND a.member_id = $4 AND m.deactivated_at IS NULL
         ON CONFLICT DO NOTHING",
    )
    .bind(id.0)
    .bind(workspace.0)
    .bind(issue.0)
    .bind(agent.0)
    .bind(by.0)
    .bind(runs_on)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if made.rows_affected() == 0 {
        return Ok(None);
    }
    let what = (id.0, issue.0, agent.0);
    log_status(tx, workspace, by, "agent_session.created", what, SessionStatus::Pending).await?;
    Ok(Some(id))
}

/// After an issue changed hands: an agent given it gets a session, one it was taken from loses those no runner took.
pub(crate) async fn assigned(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    issue: IssueId,
    (old, new): (Option<MemberId>, Option<MemberId>),
) -> Result<()> {
    if old == new {
        return Ok(());
    }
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
        open(tx, workspace, by, issue, new, &[]).await?;
    }
    Ok(())
}

#[async_trait]
impl AgentSessionStore for Postgres {
    async fn sessions(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<AgentSession>> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, issue_id, agent_id, started_by, status, runs_on, runner, external_url, input_tokens,
                    output_tokens, cost_micros, summary, branch, pull_request, created_at, updated_at, ended_at
             FROM agent_sessions WHERE workspace_id = $1 AND issue_id = $2 ORDER BY id DESC",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .fetch_all(&self.0)
        .await
        .map_err(error)?;
        rows.into_iter().map(session).collect()
    }

    async fn launch(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        agent: MemberId,
        runs_on: &[String],
    ) -> Result<AgentSessionId> {
        let mut tx = self.0.begin().await.map_err(error)?;
        // An agent in use, that sees the issue: its runner reads it with the agent's key.
        let in_use: bool = sqlx::query_scalar(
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
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        if !in_use {
            return Err(StoreError::Invalid("agent".into()));
        }
        let id = open(&mut tx, workspace, by, issue, agent, runs_on)
            .await?
            .ok_or_else(|| StoreError::Conflict("agent_sessions_open".into()))?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn cancel(&self, workspace: WorkspaceId, by: MemberId, session: AgentSessionId) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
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
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{AgentStore, IssueStore, MemberStore, TeamStore};
    use bento_domain::{AgentDetails, IssueChange, LaunchMode, NewAgent, NewApiKey, NewIssue};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    #[sqlx::test]
    async fn assigning_an_agent_opens_a_session(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let settings = json!({ "runs_on": ["linux"] }).as_object().cloned().unwrap_or_default();
        let details = AgentDetails { name: "Reviewer".into(), mode: LaunchMode::Headless, settings };
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "h".into(), expires_at: None };
        let agent = pg.add_agent(ws, admin, &NewAgent { details, key }).await.unwrap();
        pg.join(ws, admin, team, agent).await.unwrap();

        let new = NewIssue { title: "T".into(), assignee: Some(agent), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
        let sessions = pg.sessions(ws, issue).await.unwrap();
        assert_eq!(sessions.len(), 1);
        let first = &sessions[0];
        assert_eq!((first.agent, first.started_by, first.status), (agent, admin, SessionStatus::Pending));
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
    }
}
