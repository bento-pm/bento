use async_trait::async_trait;
use bento_domain::ports::{Result, StoreError, WorkspaceStore};
use bento_domain::{
    FirstAgent, FirstSteps, MemberId, Role, StoredImage, TeamDetails, TeamId, UserId, Workspace, WorkspaceDetails,
    WorkspaceId,
};
use uuid::Uuid;

use crate::{Postgres, error, teams};

type WorkspaceRow = (Uuid, String, String, String, bool, i64, Uuid, String, bool, i64, i64, Vec<String>, bool);

/// A workspace as one of its members sees it: join `workspace_members m` after it.
macro_rules! workspaces {
    () => {
        "SELECT w.id, w.name, w.url_key, w.color, w.icon_key IS NOT NULL,
        extract(epoch FROM w.updated_at)::bigint, m.id, m.role, m.create_agents,
        (SELECT count(*) FROM workspace_members x
         WHERE x.workspace_id = w.id AND x.kind = 'user' AND x.deactivated_at IS NULL),
        w.change_seq, w.join_domains, w.first_steps
    FROM workspaces w"
    };
}

fn workspace(
    (
        id,
        name,
        url_key,
        color,
        has_icon,
        version,
        member,
        role,
        create_agents,
        members,
        last_change,
        join_domains,
        first_steps,
    ): WorkspaceRow,
) -> Result<Workspace> {
    let role = Role::parse(&role).ok_or_else(|| StoreError::backend(format!("unknown role {role}")))?;
    let (id, member) = (WorkspaceId(id), MemberId(member));
    Ok(Workspace {
        id,
        name,
        url_key,
        color,
        has_icon,
        version,
        member,
        role,
        create_agents,
        members,
        last_change,
        join_domains,
        first_steps,
    })
}

#[async_trait]
impl WorkspaceStore for Postgres {
    async fn of(&self, user: UserId) -> Result<Vec<Workspace>> {
        let sql = concat!(
            workspaces!(),
            " JOIN workspace_members m ON m.workspace_id = w.id AND m.user_id = $1
             AND m.deactivated_at IS NULL ORDER BY lower(w.name)"
        );
        let rows: Vec<WorkspaceRow> =
            sqlx::query_as(sql).bind(user.0).fetch_all(self.everywhere()).await.map_err(error)?;
        rows.into_iter().map(workspace).collect()
    }

    async fn of_member(&self, member: MemberId) -> Result<Option<Workspace>> {
        let sql = concat!(
            workspaces!(),
            " JOIN workspace_members m ON m.workspace_id = w.id AND m.id = $1
             AND m.deactivated_at IS NULL"
        );
        let row: Option<WorkspaceRow> =
            sqlx::query_as(sql).bind(member.0).fetch_optional(self.everywhere()).await.map_err(error)?;
        row.map(workspace).transpose()
    }

    async fn create(&self, details: &WorkspaceDetails, team: &TeamDetails, admin: UserId) -> Result<WorkspaceId> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let id = WorkspaceId::new();
        let member = sqlx::query_scalar(
            "WITH w AS (INSERT INTO workspaces (id, name, url_key, color, join_domains) VALUES ($1, $2, $3, $4, $6)
                        RETURNING id),
                  u AS (UPDATE users SET current_workspace_id = (SELECT id FROM w) WHERE id = $5)
             INSERT INTO workspace_members (workspace_id, user_id, role) SELECT id, $5, 'owner' FROM w RETURNING id",
        )
        .bind(id.0)
        .bind(&details.name)
        .bind(&details.url_key)
        .bind(&details.color)
        .bind(admin.0)
        .bind(&details.join_domains)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        teams::insert(&mut tx, id, MemberId(member), team).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn update(&self, id: WorkspaceId, details: &WorkspaceDetails) -> Result<()> {
        let mut tx = self.tenant(id).await?;
        sqlx::query(
            "UPDATE workspaces SET name = $1, url_key = $2, color = $3, join_domains = $5, updated_at = now()
             WHERE id = $4",
        )
        .bind(&details.name)
        .bind(&details.url_key)
        .bind(&details.color)
        .bind(id.0)
        .bind(&details.join_domains)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)
    }

    async fn delete(&self, id: WorkspaceId) -> Result<Vec<String>> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        // Kept from new ones until the commit, so that none is left behind.
        let mut keys: Vec<String> = sqlx::query_scalar(
            "SELECT concat('workspaces/', a.workspace_id, '/attachments/', a.id) FROM attachments a
             JOIN workspaces w ON w.id = a.workspace_id WHERE a.workspace_id = $1 FOR UPDATE OF w",
        )
        .bind(id.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let exports: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM workspace_exports WHERE workspace_id = $1 AND status = 'done'")
                .bind(id.0)
                .fetch_all(&mut *tx)
                .await
                .map_err(error)?;
        keys.extend(exports.into_iter().map(|export| bento_domain::export_key(id, bento_domain::ExportId(export))));
        let icon: Option<String> = sqlx::query_scalar("DELETE FROM workspaces WHERE id = $1 RETURNING icon_key")
            .bind(id.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
        tx.commit().await.map_err(error)?;
        keys.extend(icon);
        Ok(keys)
    }

    async fn switch(&self, user: UserId, to: WorkspaceId) -> Result<()> {
        sqlx::query(
            "UPDATE users SET current_workspace_id = $1
             WHERE id = $2 AND EXISTS (
                 SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL
             )",
        )
        .bind(to.0)
        .bind(user.0)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        Ok(())
    }

    async fn set_icon(&self, id: WorkspaceId, image: Option<&StoredImage>) -> Result<Option<String>> {
        let mut tx = self.tenant(id).await?;
        let old = sqlx::query_scalar(
            "WITH old AS (SELECT icon_key FROM workspaces WHERE id = $3 FOR UPDATE)
             UPDATE workspaces SET icon_key = $1, icon_type = $2, updated_at = now() FROM old
             WHERE workspaces.id = $3 RETURNING old.icon_key",
        )
        .bind(image.map(|i| &i.key))
        .bind(image.map(|i| &i.content_type))
        .bind(id.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)?;
        Ok(old)
    }

    async fn icon(&self, id: WorkspaceId, viewer: UserId) -> Result<Option<StoredImage>> {
        let mut tx = self.tenant(id).await?;
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT w.icon_key, w.icon_type FROM workspaces w
             JOIN workspace_members m ON m.workspace_id = w.id AND m.user_id = $2 AND m.deactivated_at IS NULL
             WHERE w.id = $1 AND w.icon_key IS NOT NULL",
        )
        .bind(id.0)
        .bind(viewer.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        Ok(row.map(|(key, content_type)| StoredImage { key, content_type }))
    }

    async fn first_steps(&self, id: WorkspaceId) -> Result<FirstSteps> {
        let mut tx = self.tenant(id).await?;
        let agent: Option<(Uuid, String, Option<Uuid>)> = sqlx::query_as(
            "SELECT m.id, m.name, t.team_id FROM agents a
             JOIN workspace_members m ON m.id = a.member_id AND m.deactivated_at IS NULL
             LEFT JOIN team_members t ON t.member_id = m.id
             WHERE a.workspace_id = $1 ORDER BY t.team_id IS NULL, a.created_at, t.team_id LIMIT 1",
        )
        .bind(id.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        // Those registered, and those that call with the key of an agent.
        let runner: Option<(String, bool)> = sqlx::query_as(
            "SELECT name, seen FROM (
                 SELECT name, last_seen_at IS NOT NULL AS seen, created_at AS at FROM runners WHERE workspace_id = $1
                 UNION ALL SELECT name, TRUE, last_seen_at FROM agent_runners WHERE workspace_id = $1
             ) r ORDER BY seen DESC, at DESC LIMIT 1",
        )
        .bind(id.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let issue: Option<String> = sqlx::query_scalar(
            "SELECT t.key || '-' || i.number FROM agent_sessions s
             JOIN issues i ON i.id = s.issue_id JOIN teams t ON t.id = i.team_id
             WHERE s.workspace_id = $1 ORDER BY s.created_at, s.id LIMIT 1",
        )
        .bind(id.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        // Without a forge connected there is no commit to approve: closing the issue is how a person accepts the work.
        let approved = sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM reviews r JOIN workspace_members m ON m.id = r.author_id AND m.kind = 'user'
                 WHERE r.workspace_id = $1 AND r.verdict = 'approved'
                   AND EXISTS (SELECT 1 FROM agent_sessions s WHERE s.issue_id = r.issue_id)
             ) OR EXISTS (
                 SELECT 1 FROM agent_sessions s
                 JOIN events e ON e.workspace_id = s.workspace_id AND e.subject_id = s.issue_id
                              AND e.name = 'issue.updated' AND e.occurred_at >= s.ended_at
                 JOIN workflow_states w ON w.id::text = e.payload->'after'->>'state' AND w.category = 'completed'
                 JOIN workspace_members m ON m.id = e.actor_id AND m.kind = 'user'
                 WHERE s.workspace_id = $1 AND s.status = 'succeeded'
             )",
        )
        .bind(id.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let agent = agent.map(|(id, name, team)| FirstAgent { id: MemberId(id), name, team: team.map(TeamId) });
        let steps = FirstSteps { agent, runner, issue, approved };
        drop(tx);
        if steps.done() {
            self.end_first_steps(id).await?;
        }
        Ok(steps)
    }

    async fn end_first_steps(&self, id: WorkspaceId) -> Result<()> {
        let mut tx = self.tenant(id).await?;
        sqlx::query("UPDATE workspaces SET first_steps = FALSE WHERE id = $1 AND first_steps")
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{
        AccountStore, AgentSessionStore, AgentStore, InstanceStore, IssueStore, RunnerStore, TeamStore,
    };
    use bento_domain::{
        AgentDetails, Device, IssueChange, LaunchMode, NewAgent, NewApiKey, NewIssue, RunnerDetails, SessionEnd,
        SessionStatus, StateCategory,
    };
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::{first_team, new_user};

    fn details(url_key: &str) -> WorkspaceDetails {
        WorkspaceDetails {
            name: url_key.to_uppercase(),
            url_key: url_key.into(),
            color: "teal".into(),
            join_domains: Vec::new(),
        }
    }

    #[sqlx::test]
    async fn a_workspace_belongs_to_its_members(pool: PgPool) {
        let pg = Postgres(pool);
        let [ann, bob] = [new_user(&pg, "ann@b.c").await, new_user(&pg, "bob@b.c").await];
        let a = WorkspaceStore::create(&pg, &details("aa"), &first_team(), ann).await.unwrap();
        let b = WorkspaceStore::create(&pg, &details("bb"), &first_team(), bob).await.unwrap();

        let list = pg.of(ann).await.unwrap();
        assert_eq!((list.len(), list[0].id, list[0].members, list[0].is_admin()), (1, a, 1, true));
        let taken = WorkspaceStore::create(&pg, &details("aa"), &first_team(), bob).await;
        assert!(matches!(taken, Err(StoreError::Conflict(_))));
        assert!(matches!(pg.update(b, &details("aa")).await, Err(StoreError::Conflict(_))));

        let teams = TeamStore::list(&pg, a, list[0].member).await.unwrap();
        assert_eq!((teams.len(), &teams[0].details, teams[0].joined), (1, &first_team(), true));

        let logo = StoredImage { key: "k".into(), content_type: "image/png".into() };
        assert_eq!(pg.set_icon(a, Some(&logo)).await.unwrap(), None);
        assert_eq!(pg.icon(a, ann).await.unwrap(), Some(logo));
        assert_eq!(pg.icon(a, bob).await.unwrap(), None);
        assert_eq!(pg.files().await.unwrap(), ["k"]);

        pg.open_session("s", ann, &Device::default(), "2100-01-01T00:00:00Z".parse().unwrap()).await.unwrap();
        pg.switch(ann, b).await.unwrap();
        assert_eq!(pg.session_user("s").await.unwrap().unwrap().current_workspace_id, Some(a), "not a member of b");

        assert_eq!(pg.delete(a).await.unwrap(), ["k"]);
        assert!(matches!(pg.delete(a).await, Err(StoreError::NotFound)));
        assert!(pg.of(ann).await.unwrap().is_empty());
    }

    #[sqlx::test]
    async fn the_first_steps_are_done_by_what_happens_and_then_gone(pool: PgPool) {
        let pg = Postgres(pool);
        let ann = new_user(&pg, "ann@b.c").await;
        let ws = WorkspaceStore::create(&pg, &details("aa"), &first_team(), ann).await.unwrap();
        let admin = pg.of(ann).await.unwrap()[0].member;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap()[0].id;
        assert_eq!(pg.first_steps(ws).await.unwrap(), FirstSteps::default());

        let agent = AgentDetails {
            name: "Fixer".into(),
            mode: LaunchMode::Interactive,
            settings: Default::default(),
            on_owner_leave: Default::default(),
        };
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "a".into(), expires_at: None };
        let agent = pg.add_agent(ws, admin, &NewAgent { details: agent, key }).await.unwrap();
        assert_eq!(pg.first_steps(ws).await.unwrap().agent.unwrap().team, None, "in no team yet");
        pg.join(ws, admin, team, agent).await.unwrap();
        assert_eq!(pg.first_steps(ws).await.unwrap().agent.unwrap().team, Some(team));

        let machine = RunnerDetails { name: "laptop".into(), labels: vec![], agents: vec![agent] };
        let machine = pg.register(ws, admin, &machine, "r").await.unwrap();
        assert_eq!(pg.first_steps(ws).await.unwrap().runner, Some(("laptop".into(), false)), "it never called");
        pg.runner_bearer("r").await.unwrap().unwrap();
        assert_eq!(pg.first_steps(ws).await.unwrap().runner, Some(("laptop".into(), true)));

        let new = NewIssue { title: "T".into(), assignee: Some(agent), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
        assert_eq!(pg.first_steps(ws).await.unwrap().issue.as_deref(), Some("ENG-1"));

        let states = pg.states(ws, team).await.unwrap();
        let completed = states.iter().find(|s| s.category == StateCategory::Completed).unwrap().id;
        let close = IssueChange { state: Some(completed), ..IssueChange::default() };
        let (session, claim) = pg.claim_as(machine, None, 60).await.unwrap().unwrap();
        let end = SessionEnd {
            status: SessionStatus::Succeeded,
            summary: None,
            branch: None,
            pull_request: None,
            usage: Default::default(),
            decisions: vec![],
        };
        pg.finish(ws, agent, session.id, claim, &end).await.unwrap();
        IssueStore::change(&pg, ws, agent, issue, &close).await.unwrap();
        assert!(!pg.first_steps(ws).await.unwrap().approved, "the agent does not approve itself");
        assert!(pg.of(ann).await.unwrap()[0].first_steps);

        let open = IssueChange { state: Some(states[0].id), ..IssueChange::default() };
        IssueStore::change(&pg, ws, admin, issue, &open).await.unwrap();
        IssueStore::change(&pg, ws, admin, issue, &close).await.unwrap();
        assert!(pg.first_steps(ws).await.unwrap().done());
        assert!(!pg.of(ann).await.unwrap()[0].first_steps, "gone for good");
    }
}
