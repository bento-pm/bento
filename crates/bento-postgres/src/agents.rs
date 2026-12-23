use async_trait::async_trait;
use bento_domain::ports::{AgentStore, Result, StoreError};
use bento_domain::{Agent, AgentDetails, ChangeOp, LaunchMode, MemberId, NewAgent, NewApiKey, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use uuid::Uuid;

use crate::{Postgres, api_keys, error, log};

type AgentRow = (Uuid, String, String, Json<Map<String, Value>>, DateTime<Utc>);

fn agent((id, name, mode, Json(settings), created_at): AgentRow) -> Result<Agent> {
    let mode = LaunchMode::parse(&mode).ok_or_else(|| StoreError::backend(format!("unknown launch mode {mode}")))?;
    Ok(Agent { id: MemberId(id), name, mode, settings, created_at })
}

fn payload(details: &AgentDetails) -> Value {
    json!({ "name": details.name, "mode": details.mode.as_str(), "settings": details.settings })
}

/// Locks an agent in use, or `NotFound`.
async fn active(tx: &mut PgConnection, workspace: WorkspaceId, agent: MemberId) -> Result<()> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM workspace_members
         WHERE workspace_id = $1 AND id = $2 AND kind = 'agent' AND deactivated_at IS NULL FOR UPDATE",
    )
    .bind(workspace.0)
    .bind(agent.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    Ok(())
}

async fn revoke_keys(tx: &mut PgConnection, workspace: WorkspaceId, by: MemberId, agent: MemberId) -> Result<()> {
    let revoked: Vec<(Uuid, String)> = sqlx::query_as(
        "UPDATE api_keys SET revoked_at = now() WHERE workspace_id = $1 AND member_id = $2 AND revoked_at IS NULL
         RETURNING id, name",
    )
    .bind(workspace.0)
    .bind(agent.0)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    for (id, name) in revoked {
        let payload = json!({ "name": name, "member": agent });
        log::event(tx, workspace, by, "api_key.revoked", ("api_key", id), &payload).await?;
    }
    Ok(())
}

#[async_trait]
impl AgentStore for Postgres {
    async fn agents(&self, workspace: WorkspaceId) -> Result<Vec<Agent>> {
        let rows: Vec<AgentRow> = sqlx::query_as(
            "SELECT m.id, m.name, a.mode, a.settings, a.created_at
             FROM agents a JOIN workspace_members m ON m.id = a.member_id
             WHERE a.workspace_id = $1 AND m.deactivated_at IS NULL
             ORDER BY lower(m.name)",
        )
        .bind(workspace.0)
        .fetch_all(&self.0)
        .await
        .map_err(error)?;
        rows.into_iter().map(agent).collect()
    }

    async fn add_agent(&self, workspace: WorkspaceId, by: MemberId, new: &NewAgent) -> Result<MemberId> {
        let details = &new.details;
        let mut tx = self.0.begin().await.map_err(error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO workspace_members (workspace_id, kind, name, role) VALUES ($1, 'agent', $2, 'member')
             RETURNING id",
        )
        .bind(workspace.0)
        .bind(&details.name)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        sqlx::query("INSERT INTO agents (member_id, workspace_id, mode, settings) VALUES ($1, $2, $3, $4)")
            .bind(id)
            .bind(workspace.0)
            .bind(details.mode.as_str())
            .bind(Json(&details.settings))
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let payload = payload(details);
        log::event(&mut tx, workspace, by, "agent.created", ("member", id), &payload).await?;
        log::change(&mut tx, workspace, ("member", id), ChangeOp::Upsert, &payload).await?;
        api_keys::insert(&mut tx, workspace, by, MemberId(id), &new.key).await?;
        tx.commit().await.map_err(error)?;
        Ok(MemberId(id))
    }

    async fn change_agent(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        agent: MemberId,
        details: &AgentDetails,
    ) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
        active(&mut tx, workspace, agent).await?;
        sqlx::query("UPDATE workspace_members SET name = $2 WHERE id = $1")
            .bind(agent.0)
            .bind(&details.name)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query("UPDATE agents SET mode = $2, settings = $3 WHERE member_id = $1")
            .bind(agent.0)
            .bind(details.mode.as_str())
            .bind(Json(&details.settings))
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let payload = payload(details);
        log::event(&mut tx, workspace, by, "agent.updated", ("member", agent.0), &payload).await?;
        log::change(&mut tx, workspace, ("member", agent.0), ChangeOp::Upsert, &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn deactivate_agent(&self, workspace: WorkspaceId, by: MemberId, agent: MemberId) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
        active(&mut tx, workspace, agent).await?;
        let name: String =
            sqlx::query_scalar("UPDATE workspace_members SET deactivated_at = now() WHERE id = $1 RETURNING name")
                .bind(agent.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        revoke_keys(&mut tx, workspace, by, agent).await?;
        log::event(&mut tx, workspace, by, "agent.deactivated", ("member", agent.0), &json!({ "name": name })).await?;
        log::change(&mut tx, workspace, ("member", agent.0), ChangeOp::Delete, &json!({})).await?;
        tx.commit().await.map_err(error)
    }

    async fn replace_agent_key(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        agent: MemberId,
        key: &NewApiKey,
    ) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
        active(&mut tx, workspace, agent).await?;
        revoke_keys(&mut tx, workspace, by, agent).await?;
        api_keys::insert(&mut tx, workspace, by, agent, key).await?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{ApiKeyStore, MemberStore, TeamStore, WorkspaceStore};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    fn details(name: &str) -> AgentDetails {
        let settings = json!({ "runs_on": ["linux"], "pipeline": "review" });
        let settings = settings.as_object().cloned().unwrap_or_default();
        AgentDetails { name: name.into(), mode: LaunchMode::Headless, settings }
    }

    fn new(name: &str, token_hash: &str) -> NewAgent {
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: token_hash.into(), expires_at: None };
        NewAgent { details: details(name), key }
    }

    #[sqlx::test]
    async fn an_agent_is_a_member_with_its_own_key(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let admin = pg.members(workspace).await.unwrap().remove(0).id;

        let id = pg.add_agent(workspace, admin, &new("Reviewer", "a1")).await.unwrap();
        let agents = pg.agents(workspace).await.unwrap();
        assert_eq!((agents.len(), agents[0].id, agents[0].name.as_str()), (1, id, "Reviewer"));
        assert_eq!(agents[0].settings["runs_on"], json!(["linux"]));
        // Not a person: no account, not counted, not listed among the people who sign in.
        assert!(pg.members(workspace).await.unwrap().iter().all(|m| m.id != id));

        let bearer = pg.key_bearer("a1").await.unwrap().unwrap();
        assert_eq!((bearer.member, bearer.name.as_str(), bearer.user, bearer.writes), (id, "Reviewer", None, true));
        let seen = pg.of_member(id).await.unwrap().unwrap();
        assert_eq!((seen.id, seen.member, seen.members), (workspace, id, 1));

        // In the people of a team, so it can be added to it and assigned.
        let team = pg.list(workspace, admin).await.unwrap().remove(0).id;
        let people = pg.people(workspace, team).await.unwrap();
        assert!(people.iter().any(|p| p.id == id && p.user.is_none() && p.name == "Reviewer"));

        assert!(matches!(pg.add_agent(workspace, admin, &new("reviewer", "a2")).await, Err(StoreError::Conflict(_))));

        let mut renamed = details("Triage");
        renamed.mode = LaunchMode::Interactive;
        pg.change_agent(workspace, admin, id, &renamed).await.unwrap();
        let agents = pg.agents(workspace).await.unwrap();
        assert_eq!((agents[0].name.as_str(), agents[0].mode), ("Triage", LaunchMode::Interactive));

        pg.replace_agent_key(workspace, admin, id, &new("x", "a3").key).await.unwrap();
        assert!(pg.key_bearer("a1").await.unwrap().is_none());
        assert!(pg.key_bearer("a3").await.unwrap().is_some());

        pg.deactivate_agent(workspace, admin, id).await.unwrap();
        assert!(pg.agents(workspace).await.unwrap().is_empty());
        assert!(pg.key_bearer("a3").await.unwrap().is_none());
        assert!(pg.of_member(id).await.unwrap().is_none());
        assert!(matches!(pg.deactivate_agent(workspace, admin, id).await, Err(StoreError::NotFound)));
        // Its name is free again.
        pg.add_agent(workspace, admin, &new("Triage", "a4")).await.unwrap();
    }
}
