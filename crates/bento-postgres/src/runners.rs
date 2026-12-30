//! The runners an admin registers, each with its own key (ADR-0034).

use async_trait::async_trait;
use bento_domain::ports::{Result, RunnerStore, StoreError};
use bento_domain::{
    AgentSession, AgentSessionId, IssueId, MemberId, RegisteredRunner, RunnerDetails, RunnerId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::agent_sessions::{Taker, sessions_for, take};
use crate::{Postgres, error, log};

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    workspace_id: Uuid,
    name: String,
    labels: Vec<String>,
    agents: Vec<Uuid>,
    created_at: DateTime<Utc>,
    last_seen_at: Option<DateTime<Utc>>,
    online: bool,
}

fn runner(row: Row) -> RegisteredRunner {
    RegisteredRunner {
        id: RunnerId(row.id),
        workspace: WorkspaceId(row.workspace_id),
        details: RunnerDetails {
            name: row.name,
            labels: row.labels,
            agents: row.agents.into_iter().map(MemberId).collect(),
        },
        created_at: row.created_at,
        last_seen_at: row.last_seen_at,
        online: row.online,
    }
}

/// The columns of a runner `r`, with its agents not deactivated.
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT r.id, r.workspace_id, r.name, r.labels, r.created_at, r.last_seen_at,
                    coalesce(r.last_seen_at > now() - interval '90 seconds', FALSE) AS online,
                    ARRAY(SELECT x.agent_id FROM runner_agents x JOIN workspace_members m ON m.id = x.agent_id
                          WHERE x.runner_id = r.id AND m.deactivated_at IS NULL ORDER BY x.agent_id) AS agents
             FROM runners r ",
            $rest
        )
    };
}

fn payload(details: &RunnerDetails) -> Value {
    json!({ "name": details.name, "labels": details.labels, "agents": details.agents })
}

/// Lets it run these agents, and no other.
async fn assign(tx: &mut PgConnection, workspace: WorkspaceId, id: RunnerId, agents: &[MemberId]) -> Result<()> {
    let agents: Vec<Uuid> = agents.iter().map(|agent| agent.0).collect();
    sqlx::query("DELETE FROM runner_agents WHERE runner_id = $1").bind(id.0).execute(&mut *tx).await.map_err(error)?;
    let done = sqlx::query(
        "INSERT INTO runner_agents (workspace_id, runner_id, agent_id) SELECT $1, $2, a FROM unnest($3::uuid[]) a
         ON CONFLICT DO NOTHING",
    )
    .bind(workspace.0)
    .bind(id.0)
    .bind(agents)
    .execute(&mut *tx)
    .await;
    match done {
        Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => Err(StoreError::Invalid("agents".into())),
        done => done.map(|_| ()).map_err(error),
    }
}

impl Postgres {
    /// As it is now: an admin may have changed or removed it while its claim waited.
    async fn runner_now(&self, id: RunnerId) -> Result<RegisteredRunner> {
        let row: Row =
            sqlx::query_as(select!("WHERE r.id = $1")).bind(id.0).fetch_one(self.everywhere()).await.map_err(error)?;
        Ok(runner(row))
    }
}

#[async_trait]
impl RunnerStore for Postgres {
    async fn registered(&self, workspace: WorkspaceId) -> Result<Vec<RegisteredRunner>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<Row> = sqlx::query_as(select!("WHERE r.workspace_id = $1 ORDER BY r.name"))
            .bind(workspace.0)
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?;
        Ok(rows.into_iter().map(runner).collect())
    }

    async fn register(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        details: &RunnerDetails,
        token_hash: &str,
    ) -> Result<RunnerId> {
        let mut tx = self.tenant(workspace).await?;
        let id = RunnerId::new();
        sqlx::query("INSERT INTO runners (id, workspace_id, name, labels, token_hash) VALUES ($1, $2, $3, $4, $5)")
            .bind(id.0)
            .bind(workspace.0)
            .bind(&details.name)
            .bind(&details.labels)
            .bind(token_hash)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        assign(&mut tx, workspace, id, &details.agents).await?;
        log::event(&mut tx, workspace, by, "runner.created", ("runner", id.0), &payload(details)).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn change_runner(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: RunnerId,
        details: &RunnerDetails,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let _: Uuid = sqlx::query_scalar(
            "UPDATE runners SET name = $3, labels = $4 WHERE workspace_id = $1 AND id = $2 RETURNING id",
        )
        .bind(workspace.0)
        .bind(id.0)
        .bind(&details.name)
        .bind(&details.labels)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        assign(&mut tx, workspace, id, &details.agents).await?;
        log::event(&mut tx, workspace, by, "runner.updated", ("runner", id.0), &payload(details)).await?;
        tx.commit().await.map_err(error)
    }

    async fn remove_runner(&self, workspace: WorkspaceId, by: MemberId, id: RunnerId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let name: String = sqlx::query_scalar("DELETE FROM runners WHERE workspace_id = $1 AND id = $2 RETURNING name")
            .bind(workspace.0)
            .bind(id.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
        log::event(&mut tx, workspace, by, "runner.deleted", ("runner", id.0), &json!({ "name": name })).await?;
        tx.commit().await.map_err(error)
    }

    async fn runner_bearer(&self, token_hash: &str) -> Result<Option<RegisteredRunner>> {
        // Any call says it is there. Not written each time: online is to the minute and a half.
        sqlx::query(
            "UPDATE runners SET last_seen_at = now()
             WHERE token_hash = $1 AND (last_seen_at IS NULL OR last_seen_at < now() - interval '15 seconds')",
        )
        .bind(token_hash)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        let row: Option<Row> = sqlx::query_as(select!("WHERE r.token_hash = $1"))
            .bind(token_hash)
            .fetch_optional(self.everywhere())
            .await
            .map_err(error)?;
        Ok(row.map(runner))
    }

    async fn runner_sessions(&self, id: RunnerId) -> Result<Vec<AgentSession>> {
        let runner = self.runner_now(id).await?;
        sessions_for(&mut *self.tenant(runner.workspace).await?, &Taker::registered(&runner)).await
    }

    async fn claim_as(
        &self,
        id: RunnerId,
        only: Option<AgentSessionId>,
        lease: u16,
    ) -> Result<Option<(AgentSession, Uuid)>> {
        let runner = self.runner_now(id).await?;
        let mut tx = self.tenant(runner.workspace).await?;
        let taken = take(&mut tx, &Taker::registered(&runner), only, lease).await?;
        tx.commit().await.map_err(error)?;
        Ok(taken)
    }

    async fn held_by(&self, id: RunnerId, session: AgentSessionId) -> Result<(MemberId, IssueId)> {
        let (agent, issue): (Uuid, Uuid) = sqlx::query_as(
            "SELECT s.agent_id, s.issue_id FROM agent_sessions s
             JOIN runner_agents x ON x.runner_id = s.runner_id AND x.agent_id = s.agent_id
             WHERE s.runner_id = $1 AND s.id = $2",
        )
        .bind(id.0)
        .bind(session.0)
        .fetch_one(self.everywhere())
        .await
        .map_err(error)?;
        Ok((MemberId(agent), IssueId(issue)))
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{AgentSessionStore, AgentStore, IssueStore, MemberStore, StoreError, TeamStore};
    use bento_domain::{AgentDetails, LaunchMode, NewAgent, NewApiKey, NewIssue, RunnerSign, SessionStatus};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    #[sqlx::test]
    async fn a_registered_runner_only_sees_and_takes_what_its_admin_lets_it(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let agent = async |name: &str| {
            let details = AgentDetails {
                name: name.into(),
                mode: LaunchMode::Interactive,
                settings: Default::default(),
                on_owner_leave: Default::default(),
            };
            let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: name.into(), expires_at: None };
            pg.add_agent(ws, admin, &NewAgent { details, key }).await.unwrap()
        };
        let (mine, other) = (agent("Mine").await, agent("Other").await);
        let launch = async |agent, runs_on: &[&str]| {
            let new = NewIssue { title: "T".into(), ..NewIssue::default() };
            let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
            let runs_on: Vec<String> = runs_on.iter().map(|&l| l.to_owned()).collect();
            pg.launch(ws, admin, issue, agent, &runs_on).await.unwrap()
        };
        let details = |name: &str, labels: &[&str], agents: &[MemberId]| RunnerDetails {
            name: name.into(),
            labels: labels.iter().map(|&l| l.to_owned()).collect(),
            agents: agents.to_vec(),
        };
        let sign = RunnerSign { name: "liar".into(), labels: vec!["gpu".into()], person: false };
        assert!(pg.claim(ws, mine, &sign, None, 60).await.unwrap().is_none(), "no registered runner: as before");

        let id = pg.register(ws, admin, &details("box", &["gpu"], &[mine]), "k1").await.unwrap();
        let taken = pg.register(ws, admin, &details("box", &[], &[]), "k2").await;
        assert!(matches!(taken, Err(StoreError::Conflict(_))), "a name once");
        let nobody = pg.register(ws, admin, &details("b2", &[], &[MemberId::new()]), "k3").await;
        assert!(matches!(nobody, Err(StoreError::Invalid(what)) if what == "agents"));
        let person = pg.register(ws, admin, &details("b3", &[], &[admin]), "k4").await;
        assert!(matches!(person, Err(StoreError::Invalid(what)) if what == "agents"), "a person is no agent");
        assert!(pg.runner_bearer("k3").await.unwrap().is_none(), "nothing kept");
        assert!(!pg.registered(ws).await.unwrap()[0].online);
        assert!(pg.runner_bearer("k1").await.unwrap().unwrap().online, "its call says it is there");

        let refused = pg.claim(ws, mine, &sign, None, 60).await;
        assert!(matches!(refused, Err(StoreError::Invalid(what)) if what == "registered"), "the agent's key");
        assert!(matches!(pg.seen(ws, mine, &sign).await, Err(StoreError::Invalid(_))));
        assert!(pg.claim(ws, other, &sign, None, 60).await.unwrap().is_none(), "another agent's still works");
        let listed: Vec<_> = pg.runners(ws).await.unwrap().into_iter().map(|r| (r.agent, r.name, r.online)).collect();
        assert!(listed.contains(&(mine, "box".into(), true)) && listed.contains(&(other, "liar".into(), true)));
        assert!(!listed.iter().any(|(agent, name, _)| *agent == mine && name == "liar"), "no longer offered");

        let (far, elsewhere, on_label) =
            (launch(mine, &["cpu"]).await, launch(other, &["gpu"]).await, launch(mine, &["gpu", "box"]).await);
        let seen: Vec<_> = pg.runner_sessions(id).await.unwrap().iter().map(|s| s.id).collect();
        assert_eq!(seen, [on_label]);
        for not_its in [far, elsewhere] {
            assert!(pg.claim_as(id, Some(not_its), 60).await.unwrap().is_none());
        }
        let (session, claim) = pg.claim_as(id, None, 60).await.unwrap().unwrap();
        assert_eq!((session.id, session.runner.as_deref()), (on_label, Some("box")));
        assert_eq!(pg.held_by(id, on_label).await.unwrap(), (mine, session.issue));
        assert_eq!(pg.heartbeat(ws, mine, on_label, claim, 60).await.unwrap().status, SessionStatus::Running);
        assert_eq!(pg.runner_sessions(id).await.unwrap()[0].status, SessionStatus::Running, "those it runs too");
        let running = pg.runners(ws).await.unwrap().into_iter().find(|r| r.name == "box").unwrap().running;
        assert_eq!(running, 1);

        // Another machine has nothing to say of it, nor this one once the agent is no longer its own.
        let second = pg.register(ws, admin, &details("second", &["gpu", "box"], &[mine]), "k5").await.unwrap();
        assert!(matches!(pg.held_by(second, on_label).await, Err(StoreError::NotFound)));
        assert!(pg.runner_sessions(second).await.unwrap().is_empty());
        pg.change_runner(ws, admin, id, &details("box", &["gpu"], &[other])).await.unwrap();
        assert!(matches!(pg.held_by(id, on_label).await, Err(StoreError::NotFound)));
        assert_eq!(pg.claim_as(id, None, 60).await.unwrap().unwrap().0.id, elsewhere, "its new agent's");

        pg.remove_runner(ws, admin, id).await.unwrap();
        assert!(pg.runner_bearer("k1").await.unwrap().is_none());
        assert!(matches!(pg.claim_as(id, None, 60).await, Err(StoreError::NotFound)));
        assert!(matches!(pg.remove_runner(ws, admin, id).await, Err(StoreError::NotFound)));
        assert!(pg.claim(ws, other, &sign, None, 60).await.unwrap().is_none(), "none left: its key again");
        // What it ran waits for another one.
        sqlx::query("UPDATE agent_sessions SET lease_until = now() - interval '1 second' WHERE status = 'running'")
            .execute(&pg.0)
            .await
            .unwrap();
        assert_eq!(pg.release_expired(3).await.unwrap(), 2);
        assert_eq!(pg.claim_as(second, None, 60).await.unwrap().unwrap().0.id, on_label);
        let names: Vec<String> =
            sqlx::query_scalar("SELECT name FROM events WHERE subject_kind = 'runner' ORDER BY id")
                .fetch_all(&pg.0)
                .await
                .unwrap();
        assert_eq!(names, ["runner.created", "runner.created", "runner.updated", "runner.deleted"]);
    }
}
