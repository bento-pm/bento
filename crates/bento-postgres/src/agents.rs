use async_trait::async_trait;
use bento_domain::ports::{AgentStore, Result, StoreError};
use bento_domain::{
    Agent, AgentDetails, ChangeOp, Grantee, LaunchMode, MemberId, NewAgent, NewApiKey, OnOwnerLeave, TeamId,
    WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use uuid::Uuid;

use crate::{Postgres, agent_sessions, api_keys, error, log};

/// Whether the member `$by` may start the agent `a` (ADR-0016): they own it, are an admin or owner of the workspace,
/// or a grant covers them, a team they are in, or the workspace. `$by` NULL is a scheduled tick acting as the team
/// `$team`: a grant to that team or to the workspace.
macro_rules! startable {
    ($by:literal, $team:literal) => {
        concat!(
            "(coalesce(a.owner_id = ",
            $by,
            ", FALSE)
              OR EXISTS (SELECT 1 FROM workspace_members w WHERE w.id = ",
            $by,
            " AND w.role IN ('admin', 'owner'))
              OR EXISTS (SELECT 1 FROM agent_grants g WHERE g.agent_id = a.member_id
                         AND (num_nonnulls(g.member_id, g.team_id) = 0 OR g.member_id = ",
            $by,
            "
                              OR g.team_id IN (SELECT x.team_id FROM team_members x WHERE x.member_id = ",
            $by,
            ")
                              OR (",
            $by,
            " IS NULL AND g.team_id = ",
            $team,
            "))))"
        )
    };
}

pub(crate) use startable;

/// Whether `by` (none: a scheduled tick of `team`) may start a session of `agent`. Yes when `agent` is no agent:
/// there is nothing to start.
pub(crate) async fn may_start(
    tx: &mut PgConnection,
    by: Option<MemberId>,
    team: TeamId,
    agent: MemberId,
) -> Result<bool> {
    sqlx::query_scalar(concat!(
        "SELECT coalesce((SELECT ",
        startable!("$1::uuid", "$2::uuid"),
        " FROM agents a WHERE a.member_id = $3), TRUE)"
    ))
    .bind(by.map(|member| member.0))
    .bind(team.0)
    .bind(agent.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    mode: String,
    settings: Json<Map<String, Value>>,
    owner_id: Option<Uuid>,
    on_owner_leave: String,
    grants: Json<Vec<(Option<Uuid>, Option<Uuid>)>>,
    may_start: bool,
    created_at: DateTime<Utc>,
}

fn agent(row: Row) -> Result<Agent> {
    let mode =
        LaunchMode::parse(&row.mode).ok_or_else(|| StoreError::backend(format!("unknown launch mode {}", row.mode)))?;
    let on_owner_leave = OnOwnerLeave::parse(&row.on_owner_leave)
        .ok_or_else(|| StoreError::backend(format!("unknown on_owner_leave {}", row.on_owner_leave)))?;
    let grants = row
        .grants
        .0
        .into_iter()
        .map(|grant| match grant {
            (Some(member), _) => Grantee::Member(MemberId(member)),
            (None, Some(team)) => Grantee::Team(TeamId(team)),
            (None, None) => Grantee::Workspace,
        })
        .collect();
    Ok(Agent {
        id: MemberId(row.id),
        name: row.name,
        mode,
        settings: row.settings.0,
        owner: row.owner_id.map(MemberId),
        on_owner_leave,
        grants,
        may_start: row.may_start,
        created_at: row.created_at,
    })
}

fn payload(details: &AgentDetails) -> Value {
    json!({
        "name": details.name,
        "mode": details.mode.as_str(),
        "settings": details.settings,
        "on_owner_leave": details.on_owner_leave.as_str(),
    })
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

/// Its keys stop, and its open sessions are canceled: its runners stop at their next call (ADR-0034). `payload` adds to
/// what its event says.
async fn deactivate(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    agent: MemberId,
    mut payload: Value,
) -> Result<()> {
    let name: String =
        sqlx::query_scalar("UPDATE workspace_members SET deactivated_at = now() WHERE id = $1 RETURNING name")
            .bind(agent.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
    revoke_keys(tx, workspace, by, agent).await?;
    agent_sessions::cancel_open(tx, workspace, by, agent).await?;
    if let Some(fields) = payload.as_object_mut() {
        fields.insert("name".into(), json!(name));
    }
    log::event(tx, workspace, by, "agent.deactivated", ("member", agent.0), &payload).await?;
    log::change(tx, workspace, ("member", agent.0), ChangeOp::Delete, &json!({})).await
}

/// `owner` left the workspace (#196), in the transaction of their leaving: each agent of theirs passes to the
/// workspace, its grants unchanged, or is deactivated, as was chosen for it. Should they come back, it stays so.
pub(crate) async fn owner_left(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    owner: MemberId,
) -> Result<()> {
    let owned: Vec<(Uuid, String, String)> = sqlx::query_as(
        "UPDATE agents a SET owner_id = NULL FROM workspace_members m
         WHERE m.id = a.member_id AND a.workspace_id = $1 AND a.owner_id = $2 AND m.deactivated_at IS NULL
         RETURNING a.member_id, a.on_owner_leave, m.name",
    )
    .bind(workspace.0)
    .bind(owner.0)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    for (agent, leave, name) in owned {
        let agent = MemberId(agent);
        if OnOwnerLeave::parse(&leave) == Some(OnOwnerLeave::Deactivate) {
            deactivate(tx, workspace, by, agent, json!({ "reason": "owner_left", "owner": owner })).await?;
        } else {
            let payload = json!({ "name": name, "owner": owner });
            log::event(tx, workspace, by, "agent.transferred", ("member", agent.0), &payload).await?;
            log::change(tx, workspace, ("member", agent.0), ChangeOp::Upsert, &json!({ "owner": null })).await?;
        }
    }
    Ok(())
}

#[async_trait]
impl AgentStore for Postgres {
    async fn agents(&self, workspace: WorkspaceId, viewer: MemberId) -> Result<Vec<Agent>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<Row> = sqlx::query_as(concat!(
            "SELECT m.id, m.name, a.mode, a.settings, a.owner_id, a.on_owner_leave, a.created_at,
                    (SELECT coalesce(jsonb_agg(jsonb_build_array(g.member_id, g.team_id)
                                               ORDER BY g.team_id NULLS FIRST, g.member_id NULLS FIRST), '[]')
                     FROM agent_grants g WHERE g.agent_id = a.member_id) AS grants, ",
            startable!("$2::uuid", "NULL::uuid"),
            " AS may_start
             FROM agents a JOIN workspace_members m ON m.id = a.member_id
             WHERE a.workspace_id = $1 AND m.deactivated_at IS NULL
             ORDER BY lower(m.name)"
        ))
        .bind(workspace.0)
        .bind(viewer.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter().map(agent).collect()
    }

    async fn add_agent(&self, workspace: WorkspaceId, by: MemberId, new: &NewAgent) -> Result<MemberId> {
        let details = &new.details;
        let mut tx = self.tenant(workspace).await?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO workspace_members (workspace_id, kind, name, role) VALUES ($1, 'agent', $2, 'member')
             RETURNING id",
        )
        .bind(workspace.0)
        .bind(&details.name)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        // Its maker owns it, and no one else starts it until they grant it.
        sqlx::query(
            "INSERT INTO agents (member_id, workspace_id, mode, settings, owner_id, on_owner_leave)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(id)
        .bind(workspace.0)
        .bind(details.mode.as_str())
        .bind(Json(&details.settings))
        .bind(by.0)
        .bind(details.on_owner_leave.as_str())
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let payload = payload(details);
        log::event(&mut tx, workspace, by, "agent.created", ("member", id), &payload).await?;
        log::change(&mut tx, workspace, ("member", id), ChangeOp::Upsert, &payload).await?;
        api_keys::insert(&mut tx, workspace, by, MemberId(id), &new.key, None).await?;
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
        let mut tx = self.tenant(workspace).await?;
        active(&mut tx, workspace, agent).await?;
        sqlx::query("UPDATE workspace_members SET name = $2 WHERE id = $1")
            .bind(agent.0)
            .bind(&details.name)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query("UPDATE agents SET mode = $2, settings = $3, on_owner_leave = $4 WHERE member_id = $1")
            .bind(agent.0)
            .bind(details.mode.as_str())
            .bind(Json(&details.settings))
            .bind(details.on_owner_leave.as_str())
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let payload = payload(details);
        log::event(&mut tx, workspace, by, "agent.updated", ("member", agent.0), &payload).await?;
        log::change(&mut tx, workspace, ("member", agent.0), ChangeOp::Upsert, &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn deactivate_agent(&self, workspace: WorkspaceId, by: MemberId, agent: MemberId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        active(&mut tx, workspace, agent).await?;
        deactivate(&mut tx, workspace, by, agent, json!({})).await?;
        tx.commit().await.map_err(error)
    }

    async fn grant_agent(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        agent: MemberId,
        to: Grantee,
        on: bool,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        active(&mut tx, workspace, agent).await?;
        let (member, team) = match to {
            Grantee::Workspace => (None, None),
            Grantee::Team(team) => (None, Some(team.0)),
            Grantee::Member(member) => (Some(member.0), None),
        };
        let query = if on {
            "INSERT INTO agent_grants (workspace_id, agent_id, member_id, team_id) VALUES ($1, $2, $3, $4)
             ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM agent_grants
             WHERE workspace_id = $1 AND agent_id = $2 AND member_id IS NOT DISTINCT FROM $3
               AND team_id IS NOT DISTINCT FROM $4"
        };
        let done = sqlx::query(query).bind(workspace.0).bind(agent.0).bind(member).bind(team).execute(&mut *tx).await;
        match done {
            Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => {
                return Err(StoreError::Invalid("grantee".into()));
            }
            done => done.map_err(error)?,
        };
        let payload = json!({ "member": member, "team": team });
        let name = if on { "agent.granted" } else { "agent.ungranted" };
        log::event(&mut tx, workspace, by, name, ("member", agent.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn replace_agent_key(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        agent: MemberId,
        key: &NewApiKey,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        active(&mut tx, workspace, agent).await?;
        revoke_keys(&mut tx, workspace, by, agent).await?;
        api_keys::insert(&mut tx, workspace, by, agent, key, None).await?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{AgentSessionStore, ApiKeyStore, IssueStore, MemberStore, TeamStore, WorkspaceStore};
    use bento_domain::{IssueChange, NewIssue, TeamDetails, TeamKey};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;
    use crate::teams::tests::new_member;

    fn details(name: &str) -> AgentDetails {
        let settings = json!({ "runs_on": ["linux"], "pipeline": "review" });
        let settings = settings.as_object().cloned().unwrap_or_default();
        AgentDetails { name: name.into(), mode: LaunchMode::Headless, settings, on_owner_leave: Default::default() }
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
        let agents = pg.agents(workspace, admin).await.unwrap();
        assert_eq!((agents.len(), agents[0].id, agents[0].name.as_str()), (1, id, "Reviewer"));
        assert_eq!(agents[0].settings["runs_on"], json!(["linux"]));
        // Not a person: no account, not counted, not listed among the people who sign in.
        assert!(pg.members(workspace).await.unwrap().iter().all(|m| m.id != id));

        let bearer = pg.key_bearer("a1").await.unwrap().unwrap();
        assert_eq!(
            (bearer.member(workspace), bearer.name.as_str(), bearer.user, bearer.scopes.write),
            (Some(id), "Reviewer", None, true)
        );
        let seen = pg.of_member(id).await.unwrap().unwrap();
        assert_eq!((seen.id, seen.member, seen.members), (workspace, id, 1));

        // In the people of a team, so it can be added to it and assigned.
        let team = TeamStore::list(&pg, workspace, admin).await.unwrap().remove(0).id;
        let people = pg.people(workspace, team).await.unwrap();
        assert!(people.iter().any(|p| p.id == id && p.user.is_none() && p.name == "Reviewer"));

        assert!(matches!(pg.add_agent(workspace, admin, &new("reviewer", "a2")).await, Err(StoreError::Conflict(_))));

        let mut renamed = details("Triage");
        renamed.mode = LaunchMode::Interactive;
        renamed.on_owner_leave = OnOwnerLeave::Deactivate;
        pg.change_agent(workspace, admin, id, &renamed).await.unwrap();
        let agents = pg.agents(workspace, admin).await.unwrap();
        assert_eq!(
            (agents[0].name.as_str(), agents[0].mode, agents[0].on_owner_leave),
            ("Triage", LaunchMode::Interactive, OnOwnerLeave::Deactivate)
        );

        pg.replace_agent_key(workspace, admin, id, &new("x", "a3").key).await.unwrap();
        assert!(pg.key_bearer("a1").await.unwrap().is_none());
        assert!(pg.key_bearer("a3").await.unwrap().is_some());

        pg.deactivate_agent(workspace, admin, id).await.unwrap();
        assert!(pg.agents(workspace, admin).await.unwrap().is_empty());
        assert!(pg.key_bearer("a3").await.unwrap().is_none());
        assert!(pg.of_member(id).await.unwrap().is_none());
        assert!(matches!(pg.deactivate_agent(workspace, admin, id).await, Err(StoreError::NotFound)));
        // Its name is free again.
        pg.add_agent(workspace, admin, &new("Triage", "a4")).await.unwrap();
    }

    #[sqlx::test]
    async fn its_owner_the_admins_and_its_grants_start_it(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let [bob, cy, dan] = [
            new_member(&pg, ws, "bob@b.c").await,
            new_member(&pg, ws, "cy@b.c").await,
            new_member(&pg, ws, "dan@b.c").await,
        ];
        for member in [bob, cy, dan] {
            pg.join(ws, admin, team, member).await.unwrap();
        }
        let ops = TeamDetails { key: TeamKey::try_from("OPS".to_owned()).unwrap(), name: "Ops".into(), private: true };
        let ops = TeamStore::create(&pg, ws, admin, &ops).await.unwrap();
        pg.join(ws, admin, ops, cy).await.unwrap();
        // Bob's own agent, made as an admin makes one.
        let agent = pg.add_agent(ws, bob, &new("Reviewer", "a1")).await.unwrap();
        pg.join(ws, admin, team, agent).await.unwrap();
        let issue = async || {
            let new = NewIssue { title: "T".into(), ..NewIssue::default() };
            IssueStore::create(&pg, ws, admin, team, &new).await.unwrap()
        };
        let starts = async |by| pg.launch(ws, by, issue().await, agent, &[]).await.map(|_| ());
        let listed = async |by| pg.agents(ws, by).await.unwrap().remove(0);
        let granted = |e: &Result<()>| matches!(e, Err(StoreError::Invalid(what)) if what == "granted");

        let seen = listed(cy).await;
        assert_eq!((seen.owner, seen.grants.as_slice(), seen.may_start), (Some(bob), [].as_slice(), false));
        assert!(starts(bob).await.is_ok(), "its owner");
        assert!(starts(admin).await.is_ok(), "an admin");
        assert!(granted(&starts(cy).await), "no one else");
        // Assigning it the issue is refused alike, and changes nothing.
        let refused = issue().await;
        let assign = IssueChange { assignee: Some(Some(agent)), ..IssueChange::default() };
        assert!(granted(&IssueStore::change(&pg, ws, cy, refused, &assign).await.map(|_| ())));
        assert!(pg.sessions(ws, refused).await.unwrap().is_empty());
        let made = NewIssue { title: "T".into(), assignee: Some(agent), ..NewIssue::default() };
        assert!(granted(&IssueStore::create(&pg, ws, cy, team, &made).await.map(|_| ())));

        pg.grant_agent(ws, bob, agent, Grantee::Member(cy), true).await.unwrap();
        assert!(listed(cy).await.may_start && !listed(dan).await.may_start);
        assert!(starts(cy).await.is_ok(), "a grant to them");
        pg.grant_agent(ws, bob, agent, Grantee::Member(cy), false).await.unwrap();
        assert!(granted(&starts(cy).await), "taken back");

        pg.grant_agent(ws, bob, agent, Grantee::Team(ops), true).await.unwrap();
        assert!(starts(cy).await.is_ok(), "a grant to a team they are in, whichever the issue's");
        assert!(granted(&starts(dan).await));
        pg.grant_agent(ws, bob, agent, Grantee::Workspace, true).await.unwrap();
        pg.grant_agent(ws, bob, agent, Grantee::Workspace, true).await.unwrap();
        assert!(starts(dan).await.is_ok(), "a grant to the workspace");
        assert_eq!(listed(dan).await.grants, [Grantee::Workspace, Grantee::Team(ops)], "once each");
        assert!(IssueStore::change(&pg, ws, dan, refused, &assign).await.is_ok());
        assert_eq!(pg.sessions(ws, refused).await.unwrap().len(), 1);

        let elsewhere = Grantee::Team(TeamId(Uuid::now_v7()));
        assert!(matches!(pg.grant_agent(ws, bob, agent, elsewhere, true).await, Err(StoreError::Invalid(_))));
    }

    #[sqlx::test(migrations = false)]
    async fn an_agent_made_before_owners_starts_for_everyone(pool: PgPool) {
        let migrations = sqlx::migrate!();
        migrations.run_to(24, &pool).await.unwrap();
        let pg = Postgres(pool);
        let ws = crate::schema_tests::old_workspace(&pg).await;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO workspace_members (workspace_id, kind, name, role) VALUES ($1, 'agent', 'Old', 'member')
             RETURNING id",
        )
        .bind(ws.0)
        .fetch_one(&pg.0)
        .await
        .unwrap();
        sqlx::query("INSERT INTO agents (member_id, workspace_id, mode) VALUES ($1, $2, 'headless')")
            .bind(id)
            .bind(ws.0)
            .execute(&pg.0)
            .await
            .unwrap();
        migrations.run(&pg.0).await.unwrap();

        let bob = new_member(&pg, ws, "bob@b.c").await;
        let old = pg.agents(ws, bob).await.unwrap().remove(0);
        assert_eq!((old.owner, old.on_owner_leave), (None, OnOwnerLeave::Transfer));
        assert_eq!((old.grants.as_slice(), old.may_start), ([Grantee::Workspace].as_slice(), true));
    }
}
