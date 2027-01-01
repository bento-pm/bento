use async_trait::async_trait;
use bento_domain::ports::{Result, StoreError, TeamStore};
use bento_domain::{AiMode, TeamFlow};
use bento_domain::{
    ChangeOp, DEFAULT_STATES, MemberId, NewState, StateChange, StateRole, Team, TeamDetails, TeamId, TeamKey,
    TeamPerson, UserId, WorkflowState, WorkflowStateId, WorkspaceId,
};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::issues::{priority, priority_of};
use crate::{Postgres, error, log, states};

type TeamRow = (Uuid, String, String, bool, i64, bool, bool, bool);
type PersonRow = (Uuid, Option<Uuid>, String, Option<String>, bool);

fn payload(details: &TeamDetails) -> Value {
    json!({ "key": details.key.as_str(), "name": details.name, "private": details.private })
}

fn details((key, name, private): (String, String, bool)) -> Result<TeamDetails> {
    Ok(TeamDetails { key: TeamKey::try_from(key).map_err(StoreError::backend)?, name, private })
}

/// Creates a team in the transaction of the caller.
pub async fn insert(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    details: &TeamDetails,
) -> Result<TeamId> {
    let team = TeamId::new();
    sqlx::query("INSERT INTO teams (id, workspace_id, key, name, private) VALUES ($1, $2, $3, $4, $5)")
        .bind(team.0)
        .bind(workspace.0)
        .bind(details.key.as_str())
        .bind(&details.name)
        .bind(details.private)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    sqlx::query(
        "INSERT INTO team_members (workspace_id, team_id, member_id)
         SELECT workspace_id, $2, id FROM workspace_members
         WHERE workspace_id = $1 AND deactivated_at IS NULL AND (id = $4 OR (kind = 'user' AND role <> 'guest' AND NOT $3))",
    )
    .bind(workspace.0)
    .bind(team.0)
    .bind(details.private)
    .bind(by.0)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    for (position, state) in (0i32..).zip(&DEFAULT_STATES) {
        sqlx::query(
            "INSERT INTO workflow_states (id, workspace_id, team_id, name, category, color, role, position)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(WorkflowStateId::new().0)
        .bind(workspace.0)
        .bind(team.0)
        .bind(state.name)
        .bind(state.category.as_str())
        .bind(state.color)
        .bind(state.role.map(StateRole::as_str))
        .bind(position)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    }
    let payload = payload(details);
    log::event(tx, workspace, by, "team.created", ("team", team.0), &payload).await?;
    log::change(tx, workspace, ("team", team.0), ChangeOp::Upsert, &payload).await?;
    Ok(team)
}

/// Tells about someone who joined or left.
async fn log_member(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    (team, member): (TeamId, MemberId),
    (name, op): (&str, ChangeOp),
) -> Result<()> {
    log::event(tx, workspace, by, name, ("team", team.0), &json!({ "member": member.0 })).await?;
    log::change(tx, workspace, ("team_member", member.0), op, &json!({ "team": team.0 })).await
}

#[async_trait]
impl TeamStore for Postgres {
    async fn list(&self, workspace: WorkspaceId, viewer: MemberId) -> Result<Vec<Team>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<TeamRow> = sqlx::query_as(
            "SELECT t.id, t.key, t.name, t.private,
                    (SELECT count(*) FROM team_members x WHERE x.team_id = t.id), m.team_id IS NOT NULL,
                    EXISTS (SELECT 1 FROM team_cycles c WHERE c.team_id = t.id), t.triage
             FROM teams t
             JOIN workspace_members v ON v.workspace_id = t.workspace_id AND v.id = $2 AND v.deactivated_at IS NULL
             LEFT JOIN team_members m ON m.team_id = t.id AND m.member_id = v.id
             WHERE t.workspace_id = $1 AND t.deleted_at IS NULL
               -- A guest sees only the teams they are in; admins and owners see the private ones too.
               AND (m.team_id IS NOT NULL OR v.role IN ('admin', 'owner') OR (NOT t.private AND v.role <> 'guest'))
             ORDER BY lower(t.name), t.key",
        )
        .bind(workspace.0)
        .bind(viewer.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter()
            .map(|(id, key, name, private, members, joined, cycles, triage)| {
                Ok(Team { id: TeamId(id), details: details((key, name, private))?, members, joined, cycles, triage })
            })
            .collect()
    }

    async fn create(&self, workspace: WorkspaceId, by: MemberId, details: &TeamDetails) -> Result<TeamId> {
        let mut tx = self.tenant(workspace).await?;
        let team = insert(&mut tx, workspace, by, details).await?;
        tx.commit().await.map_err(error)?;
        Ok(team)
    }

    async fn change(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, new: &TeamDetails) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let old = sqlx::query_as(
            "SELECT key, name, private FROM teams
             WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(workspace.0)
        .bind(team.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let old = details(old)?;
        if old == *new {
            return Ok(());
        }
        sqlx::query("UPDATE teams SET key = $3, name = $4, private = $5 WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(team.0)
            .bind(new.key.as_str())
            .bind(&new.name)
            .bind(new.private)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        if old.key != new.key {
            // Two teams may have had the same key one after the other: the last one keeps the identifier.
            sqlx::query(
                "INSERT INTO issue_aliases (workspace_id, team_key, number, issue_id)
                 SELECT workspace_id, $3, number, id FROM issues WHERE workspace_id = $1 AND team_id = $2
                 ON CONFLICT (workspace_id, team_key, number) DO UPDATE SET issue_id = excluded.issue_id",
            )
            .bind(workspace.0)
            .bind(team.0)
            .bind(old.key.as_str())
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        }
        let event = json!({ "before": payload(&old), "after": payload(new) });
        let change =
            json!({ "key": new.key.as_str(), "name": new.name, "private": new.private, "before": payload(&old) });
        log::event(&mut tx, workspace, by, "team.updated", ("team", team.0), &event).await?;
        log::change(&mut tx, workspace, ("team", team.0), ChangeOp::Upsert, &change).await?;
        tx.commit().await.map_err(error)
    }

    async fn people(&self, workspace: WorkspaceId, team: TeamId) -> Result<Vec<TeamPerson>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<PersonRow> = sqlx::query_as(
            "SELECT w.id, u.id, coalesce(u.name, w.name), u.avatar_key, m.team_id IS NOT NULL
             FROM workspace_members w
             LEFT JOIN users u ON u.id = w.user_id
             LEFT JOIN team_members m ON m.member_id = w.id AND m.team_id = $2
             WHERE w.workspace_id = $1 AND w.deactivated_at IS NULL
             ORDER BY lower(coalesce(u.name, w.name)), w.id",
        )
        .bind(workspace.0)
        .bind(team.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        Ok(rows
            .into_iter()
            .map(|(id, user, name, avatar_key, joined)| TeamPerson {
                id: MemberId(id),
                user: user.map(UserId),
                name,
                avatar_key,
                joined,
            })
            .collect())
    }

    async fn states(&self, workspace: WorkspaceId, team: TeamId) -> Result<Vec<WorkflowState>> {
        let mut tx = self.tenant(workspace).await?;
        states::read(&mut tx, workspace, team).await
    }

    async fn add_state(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, new: &NewState) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        states::add(&mut tx, workspace, by, team, new).await?;
        tx.commit().await.map_err(error)
    }

    async fn change_state(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        state: WorkflowStateId,
        change: &StateChange,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        states::change(&mut tx, workspace, by, (team, state), change).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_state(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        state: WorkflowStateId,
        to: WorkflowStateId,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        states::delete(&mut tx, workspace, by, team, (state, to)).await?;
        tx.commit().await.map_err(error)
    }

    async fn join(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, member: MemberId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let added = sqlx::query(
            "INSERT INTO team_members (workspace_id, team_id, member_id) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(workspace.0)
        .bind(team.0)
        .bind(member.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        if added.rows_affected() > 0 {
            let what = ("team.member_added", ChangeOp::Upsert);
            log_member(&mut tx, workspace, by, (team, member), what).await?;
        }
        tx.commit().await.map_err(error)
    }

    async fn leave(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, member: MemberId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let removed =
            sqlx::query("DELETE FROM team_members WHERE workspace_id = $1 AND team_id = $2 AND member_id = $3")
                .bind(workspace.0)
                .bind(team.0)
                .bind(member.0)
                .execute(&mut *tx)
                .await
                .map_err(error)?;
        if removed.rows_affected() > 0 {
            let what = ("team.member_removed", ChangeOp::Delete);
            log_member(&mut tx, workspace, by, (team, member), what).await?;
            crate::recurring_tasks::left_team(&mut tx, team, member).await?;
        }
        tx.commit().await.map_err(error)
    }

    async fn flow(&self, workspace: WorkspaceId, team: TeamId) -> Result<TeamFlow> {
        let mut tx = self.tenant(workspace).await?;
        let (triage, ai, ai_agent): (bool, Option<String>, Option<Uuid>) = sqlx::query_as(
            "SELECT triage, ai_mode, ai_agent_id FROM teams WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL",
        )
        .bind(workspace.0)
        .bind(team.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let slas: Vec<(i16, i32)> =
            sqlx::query_as("SELECT priority, minutes FROM team_slas WHERE team_id = $1 ORDER BY priority")
                .bind(team.0)
                .fetch_all(&mut *tx)
                .await
                .map_err(error)?;
        let slas = slas
            .into_iter()
            .map(|(level, minutes)| Ok((priority_of(level)?, u32::try_from(minutes).map_err(StoreError::backend)?)))
            .collect::<Result<_>>()?;
        let ai = ai
            .map(|mode| AiMode::parse(&mode).ok_or_else(|| StoreError::backend(format!("unknown AI mode {mode}"))))
            .transpose()?;
        Ok(TeamFlow { triage, slas, ai, ai_agent: ai_agent.map(MemberId) })
    }

    async fn set_flow(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, flow: &TeamFlow) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        if let Some(agent) = flow.ai_agent {
            crate::suggestions::check_agent(&mut tx, workspace, agent).await?;
            let named: Option<Uuid> =
                sqlx::query_scalar("SELECT ai_agent_id FROM teams WHERE workspace_id = $1 AND id = $2 FOR UPDATE")
                    .bind(workspace.0)
                    .bind(team.0)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(error)?
                    .flatten();
            // Suggestions skip the grant: whoever names the agent for everyone must have it.
            if named != Some(agent.0) && !crate::agents::may_start(&mut tx, Some(by), team, agent).await? {
                return Err(StoreError::Invalid("granted".into()));
            }
        }
        sqlx::query(
            "UPDATE teams SET triage = $3, ai_mode = $4, ai_agent_id = $5
             WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL RETURNING id",
        )
        .bind(workspace.0)
        .bind(team.0)
        .bind(flow.triage)
        .bind(flow.ai.map(AiMode::as_str))
        .bind(flow.ai_agent.map(|agent| agent.0))
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        sqlx::query("DELETE FROM team_slas WHERE team_id = $1").bind(team.0).execute(&mut *tx).await.map_err(error)?;
        let (levels, minutes): (Vec<i16>, Vec<i32>) = flow
            .slas
            .iter()
            .map(|&(level, minutes)| Ok((priority(level), i32::try_from(minutes).map_err(StoreError::backend)?)))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .unzip();
        sqlx::query(
            "INSERT INTO team_slas (workspace_id, team_id, priority, minutes)
             SELECT $1, $2, unnest($3::smallint[]), unnest($4::int[])",
        )
        .bind(workspace.0)
        .bind(team.0)
        .bind(&levels)
        .bind(&minutes)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let slas: serde_json::Map<String, Value> =
            levels.iter().zip(&minutes).map(|(level, minutes)| (level.to_string(), json!(minutes))).collect();
        let payload = json!({
            "triage": flow.triage,
            "slas": slas,
            "ai": flow.ai.map(AiMode::as_str),
            "ai_agent": flow.ai_agent,
        });
        log::event(&mut tx, workspace, by, "team.flow_changed", ("team", team.0), &payload).await?;
        log::change(&mut tx, workspace, ("team", team.0), ChangeOp::Upsert, &json!({ "triage": flow.triage })).await?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
pub mod tests {
    use bento_domain::Changes;
    use bento_domain::ports::{ChangeLog, DocumentStore, EventStore};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::{first_workspace, new_user};

    fn team(key: &str, private: bool) -> TeamDetails {
        TeamDetails { key: TeamKey::try_from(key.to_string()).unwrap(), name: format!("Team {key}"), private }
    }

    pub async fn new_member(pg: &Postgres, ws: WorkspaceId, email: &str) -> MemberId {
        let user = new_user(pg, email).await;
        sqlx::query_scalar(
            "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'member') RETURNING id",
        )
        .bind(ws.0)
        .bind(user.0)
        .fetch_one(&pg.0)
        .await
        .map(MemberId)
        .unwrap()
    }

    pub async fn admin(pg: &Postgres, ws: WorkspaceId) -> MemberId {
        sqlx::query_scalar("SELECT id FROM workspace_members WHERE workspace_id = $1 AND role = 'owner'")
            .bind(ws.0)
            .fetch_one(&pg.0)
            .await
            .map(MemberId)
            .unwrap()
    }

    #[sqlx::test]
    async fn a_private_team_is_seen_by_its_members_and_the_admins(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let root = admin(&pg, ws).await;
        let [ann, bob] = [new_member(&pg, ws, "ann@b.c").await, new_member(&pg, ws, "bob@b.c").await];
        let open = TeamStore::create(&pg, ws, ann, &team("OPEN", false)).await.unwrap();
        let hidden = TeamStore::create(&pg, ws, ann, &team("HID", true)).await.unwrap();
        let seen = async |viewer| -> Vec<(String, i64, bool)> {
            let list = TeamStore::list(&pg, ws, viewer).await.unwrap();
            list.into_iter().map(|t| (t.details.key.to_string(), t.members, t.joined)).collect()
        };
        // BEN is older than Ann and Bob.
        let row = |key: &str, members, joined| (key.to_string(), members, joined);
        assert_eq!(seen(ann).await, [row("BEN", 1, false), row("HID", 1, true), row("OPEN", 3, true)]);
        assert_eq!(seen(bob).await, [row("BEN", 1, false), row("OPEN", 3, true)]);
        assert_eq!(seen(root).await, [row("BEN", 1, true), row("HID", 1, false), row("OPEN", 3, true)]);
        assert!(TeamStore::list(&pg, WorkspaceId::new(), root).await.unwrap().is_empty());

        pg.join(ws, ann, hidden, bob).await.unwrap();
        pg.join(ws, ann, hidden, bob).await.unwrap();
        pg.leave(ws, bob, open, bob).await.unwrap();
        assert_eq!(seen(bob).await, [row("BEN", 1, false), row("HID", 2, true), row("OPEN", 2, false)]);
        let names = pg.about(ws, hidden.0, None, 10).await.unwrap();
        let names: Vec<_> = names.iter().map(|e| (e.name.as_str(), e.actor)).collect();
        assert_eq!(
            names,
            [("team.created", Some(ann)), ("team.member_added", Some(ann))],
            "nothing for the second join"
        );
        let people = pg.people(ws, hidden).await.unwrap();
        let joined: Vec<_> = people.iter().filter(|p| p.joined).map(|p| p.id).collect();
        assert_eq!((people.len(), joined.len(), joined.contains(&root)), (3, 2, false));
    }

    #[sqlx::test]
    async fn a_team_and_its_people_stay_in_their_workspace(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let root = admin(&pg, ws).await;
        let own = TeamStore::list(&pg, ws, root).await.unwrap().remove(0);
        let other = crate::schema_tests::other_tenant(&pg.0).await;
        let (other_ws, other_team, bot) = (WorkspaceId(other.0), TeamId(other.1), MemberId(other.3));
        assert!(matches!(pg.join(ws, root, own.id, bot).await, Err(StoreError::Invalid(_))));
        assert!(matches!(pg.join(ws, root, other_team, root).await, Err(StoreError::Invalid(_))));
        let stolen = TeamStore::change(&pg, ws, root, other_team, &team("MINE", false)).await;
        assert!(matches!(stolen, Err(StoreError::NotFound)));
        assert!(!pg.people(ws, own.id).await.unwrap().iter().any(|p| p.id == bot));
        assert_eq!(pg.people(other_ws, other_team).await.unwrap()[0].name, "Bot");
    }

    #[sqlx::test]
    async fn issues_keep_the_identifiers_of_the_old_key(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let root = admin(&pg, ws).await;
        let first = TeamStore::list(&pg, ws, root).await.unwrap().remove(0).id;
        let issue = async |team: TeamId| {
            let doc = DocumentStore::create(&pg, ws, "").await.unwrap();
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO issues (id, workspace_id, team_id, number, title, description_id, state_id, creator_id)
                 SELECT gen_random_uuid(), $1, $2, 1, 'T', $3, id, $4 FROM workflow_states
                 WHERE team_id = $2 AND position = 0 RETURNING id",
            )
            .bind(ws.0)
            .bind(team.0)
            .bind(doc.0)
            .bind(root.0)
            .fetch_one(&pg.0)
            .await
            .unwrap()
        };
        let alias = async |key: &str| {
            sqlx::query_scalar::<_, Uuid>("SELECT issue_id FROM issue_aliases WHERE team_key = $1 AND number = 1")
                .bind(key)
                .fetch_optional(&pg.0)
                .await
                .unwrap()
        };
        let one = issue(first).await;
        TeamStore::change(&pg, ws, root, first, &team("DEV", false)).await.unwrap();
        let last = pg.last(ws).await.unwrap();
        let Changes::Next(told) = pg.since(ws, last.saturating_sub(1), 1).await.unwrap() else { panic!("expired") };
        assert_eq!((&told[0].payload["key"], &told[0].payload["before"]["key"]), (&json!("DEV"), &json!("BEN")));
        assert_eq!(alias("BEN").await, Some(one));

        // Another team takes the free key, then leaves it too.
        let second = TeamStore::create(&pg, ws, root, &team("BEN", false)).await.unwrap();
        let taken = TeamStore::change(&pg, ws, root, second, &team("DEV", false)).await;
        assert!(matches!(taken, Err(StoreError::Conflict(_))));
        let two = issue(second).await;
        TeamStore::change(&pg, ws, root, second, &team("OPS", false)).await.unwrap();
        assert_eq!(alias("BEN").await, Some(two));
        assert_eq!(alias("DEV").await, None);

        let count = pg.about(ws, second.0, None, 10).await.unwrap().len();
        TeamStore::change(&pg, ws, root, second, &team("OPS", false)).await.unwrap();
        assert_eq!(pg.about(ws, second.0, None, 10).await.unwrap().len(), count, "nothing changed, nothing to tell");
    }

    /// Runs the migration again on a database that lost its teams, as one from before them.
    #[sqlx::test]
    async fn older_workspaces_get_a_first_team(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        sqlx::raw_sql(
            "DELETE FROM teams;
             INSERT INTO workspaces (name, url_key) VALUES ('My Team!', 'my-team'), ('42', 'forty-two'), ('É', 'accent');",
        )
        .execute(&pg.0)
        .await
        .unwrap();
        let mut tx = pg.0.begin().await.unwrap();
        sqlx::raw_sql(include_str!("../migrations/0005_first_team.sql")).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        let keys: Vec<String> =
            sqlx::query_scalar("SELECT key FROM teams ORDER BY key").fetch_all(&pg.0).await.unwrap();
        assert_eq!(keys, ["BEN", "MYT", "TEAM", "TEAM"]);
        let root = admin(&pg, ws).await;
        assert!(TeamStore::list(&pg, ws, root).await.unwrap()[0].joined);
        // The same states as a team the application makes.
        TeamStore::create(&pg, ws, root, &team("NEW", false)).await.unwrap();
        let states = async |key: &str| -> Vec<(String, String, String, i32)> {
            sqlx::query_as(
                "SELECT s.name, s.category, s.color, s.position FROM workflow_states s JOIN teams t ON t.id = s.team_id
                 WHERE t.workspace_id = $1 AND t.key = $2 ORDER BY s.position",
            )
            .bind(ws.0)
            .bind(key)
            .fetch_all(&pg.0)
            .await
            .unwrap()
        };
        assert_eq!(states("BEN").await, states("NEW").await);
    }
}
