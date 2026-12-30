use std::collections::BTreeMap;

use async_trait::async_trait;
use bento_domain::ports::{MemberStore, Result, StoreError};
use bento_domain::{
    ChangeOp, Invitation, InvitationId, InvitationPreview, Member, MemberId, NewInvitation, Role, TeamId, UserId,
    WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, error, log};

type MemberRow = (Uuid, Uuid, String, String, Option<String>, String, bool, DateTime<Utc>);
type InvitationRow = (Uuid, String, String, Vec<Uuid>, Option<String>, DateTime<Utc>, DateTime<Utc>);

pub fn role(text: &str) -> Result<Role> {
    Role::parse(text).ok_or_else(|| StoreError::backend(format!("unknown role {text}")))
}

/// Changes to the people of a workspace wait for each other, so it never loses its last owner.
pub async fn lock(tx: &mut PgConnection, workspace: WorkspaceId) -> Result<()> {
    sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR UPDATE")
        .bind(workspace.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    Ok(())
}

/// The role of someone still in the workspace. `NotFound` for an agent, or someone who left.
async fn role_of(tx: &mut PgConnection, workspace: WorkspaceId, member: MemberId) -> Result<Role> {
    let text: String = sqlx::query_scalar(
        "SELECT role FROM workspace_members
         WHERE workspace_id = $1 AND id = $2 AND kind = 'user' AND deactivated_at IS NULL",
    )
    .bind(workspace.0)
    .bind(member.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    role(&text)
}

async fn other_owners(tx: &mut PgConnection, workspace: WorkspaceId, member: MemberId) -> Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM workspace_members
         WHERE workspace_id = $1 AND id <> $2 AND role = 'owner' AND deactivated_at IS NULL",
    )
    .bind(workspace.0)
    .bind(member.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)
}

const LAST_OWNER: &str = "last_owner";

/// Joins the workspace of an invitation in the transaction of the caller, and uses the invitation up.
async fn join(tx: &mut PgConnection, token_hash: &str, user: UserId) -> Result<WorkspaceId> {
    let (id, workspace, email, role, teams): (Uuid, Uuid, String, String, Vec<Uuid>) = sqlx::query_as(
        "SELECT id, workspace_id, email, role, team_ids FROM invitations
         WHERE token_hash = $1 AND expires_at > now() FOR UPDATE",
    )
    .bind(token_hash)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    let workspace = WorkspaceId(workspace);
    let theirs: String = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(user.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    if theirs != email {
        return Err(StoreError::Invalid("email".into()));
    }
    lock(tx, workspace).await?;
    sqlx::query("DELETE FROM invitations WHERE id = $1").bind(id).execute(&mut *tx).await.map_err(error)?;
    enter(tx, workspace, user, &role, &teams, json!({ "role": role, "invitation": id })).await?;
    Ok(workspace)
}

/// Puts someone in a workspace, in `teams` and the open ones, and makes it their current one. `lock` it first.
pub async fn enter(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    user: UserId,
    role: &str,
    teams: &[Uuid],
    payload: Value,
) -> Result<()> {
    // Someone who left comes back with the new role; someone already in keeps theirs.
    let joined: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, $3)
         ON CONFLICT (workspace_id, user_id) DO UPDATE
             SET role = excluded.role, role_from = NULL, role_before = NULL, deactivated_at = NULL, joined_at = now()
             WHERE workspace_members.deactivated_at IS NOT NULL
         RETURNING id",
    )
    .bind(workspace.0)
    .bind(user.0)
    .bind(role)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    if let Some(member) = joined {
        sqlx::query(
            "INSERT INTO team_members (workspace_id, team_id, member_id)
             SELECT workspace_id, id, $2 FROM teams
             WHERE workspace_id = $1 AND deleted_at IS NULL
               AND (id = ANY($3) OR (NOT private AND $4 <> 'guest'))
             ON CONFLICT DO NOTHING",
        )
        .bind(workspace.0)
        .bind(member)
        .bind(teams)
        .bind(role)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        log::event(tx, workspace, MemberId(member), "member.joined", ("member", member), &payload).await?;
        log::change(tx, workspace, ("member", member), ChangeOp::Upsert, &json!({ "role": role })).await?;
    }
    sqlx::query("UPDATE users SET current_workspace_id = $1 WHERE id = $2")
        .bind(workspace.0)
        .bind(user.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    Ok(())
}

/// `from`: the issuer whose groups give it; `None`: by hand.
async fn change_role(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    member: MemberId,
    (old, new): (Role, Role),
    from: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "UPDATE workspace_members SET role = $3, role_from = $4,
                role_before = CASE WHEN $4 IS NULL THEN NULL WHEN role_from IS NULL THEN role ELSE role_before END
         WHERE workspace_id = $1 AND id = $2",
    )
    .bind(workspace.0)
    .bind(member.0)
    .bind(new.as_str())
    .bind(from)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    let payload = match from {
        Some(issuer) => json!({ "role": new.as_str(), "before": old.as_str(), "issuer": issuer }),
        None => json!({ "role": new.as_str(), "before": old.as_str() }),
    };
    log::event(tx, workspace, by, "member.role_changed", ("member", member.0), &payload).await?;
    let payload = json!({ "role": new.as_str() });
    log::change(tx, workspace, ("member", member.0), ChangeOp::Upsert, &payload).await
}

/// Takes someone out of a workspace. `lock` it first, on a connection of the owner: it changes the account too, and
/// grants that may cover other workspaces.
async fn leave(tx: &mut PgConnection, workspace: WorkspaceId, by: MemberId, member: MemberId) -> Result<()> {
    let old = role_of(tx, workspace, member).await?;
    if old == Role::Owner && other_owners(tx, workspace, member).await? == 0 {
        return Err(StoreError::Invalid(LAST_OWNER.into()));
    }
    // What they wrote keeps their name: the membership stays, closed.
    let user: Uuid = sqlx::query_scalar(
        "UPDATE workspace_members SET deactivated_at = now(), role_from = NULL, role_before = NULL WHERE workspace_id = $1 AND id = $2 RETURNING user_id",
    )
    .bind(workspace.0)
    .bind(member.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    sqlx::query("DELETE FROM team_members WHERE workspace_id = $1 AND member_id = $2")
        .bind(workspace.0)
        .bind(member.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    crate::recurring_tasks::member_left(tx, workspace, member).await?;
    crate::agents::owner_left(tx, workspace, by, member).await?;
    sqlx::query("UPDATE users SET current_workspace_id = NULL WHERE id = $1 AND current_workspace_id = $2")
        .bind(user)
        .bind(workspace.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    // Or they would work again, should this person come back.
    sqlx::query(
        "UPDATE api_keys SET revoked_at = now() WHERE workspace_id = $1 AND member_id = $2 AND revoked_at IS NULL",
    )
    .bind(workspace.0)
    .bind(member.0)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    crate::oauth::leave(tx, workspace, Some(member), None).await?;
    let payload = json!({ "role": old.as_str() });
    log::event(tx, workspace, by, "member.removed", ("member", member.0), &payload).await?;
    log::change(tx, workspace, ("member", member.0), ChangeOp::Delete, &json!({})).await
}

/// Gives someone the roles of their groups at `issuer`, and takes back those that came from groups they left. What was
/// given by hand is raised, never lowered, and comes back after. Owners are left alone.
pub async fn follow_groups(
    tx: &mut PgConnection,
    user: UserId,
    issuer: &str,
    roles: &BTreeMap<String, Role>,
) -> Result<()> {
    let keys: Vec<&str> = roles.keys().map(String::as_str).collect();
    // In one order, so that two sign-ins never wait for each other.
    let known: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT w.id, w.url_key FROM workspaces w
         WHERE w.url_key = ANY($1) OR EXISTS (
             SELECT 1 FROM workspace_members m WHERE m.workspace_id = w.id AND m.user_id = $2 AND m.role_from = $3
                                                 AND m.deactivated_at IS NULL)
         ORDER BY w.id FOR UPDATE OF w",
    )
    .bind(&keys)
    .bind(user.0)
    .bind(issuer)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    for key in keys.iter().filter(|key| !known.iter().any(|(_, known)| known == *key)) {
        tracing::warn!(workspace = key, issuer, "a group gives a role in a workspace that does not exist");
    }
    let current: Option<Uuid> = sqlx::query_scalar("SELECT current_workspace_id FROM users WHERE id = $1")
        .bind(user.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    for (id, key) in known {
        let workspace = WorkspaceId(id);
        let found: Option<(Uuid, String, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT id, role, role_from, role_before FROM workspace_members
             WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL",
        )
        .bind(id)
        .bind(user.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let given = roles.get(&key).copied();
        let Some((member, text, from, before)) = found else {
            let Some(given) = given else { continue };
            enter(tx, workspace, user, given.as_str(), &[], json!({ "role": given.as_str(), "issuer": issuer }))
                .await?;
            sqlx::query("UPDATE workspace_members SET role_from = $3 WHERE workspace_id = $1 AND user_id = $2")
                .bind(id)
                .bind(user.0)
                .bind(issuer)
                .execute(&mut *tx)
                .await
                .map_err(error)?;
            continue;
        };
        let (member, now) = (MemberId(member), role(&text)?);
        let ours = from.as_deref() == Some(issuer);
        let before = before.as_deref().map(role).transpose()?;
        if now == Role::Owner || !ours && from.is_some() {
            continue;
        }
        // Without a higher role from a group, what was given by hand stands.
        let by_hand = if ours { before } else { Some(now) };
        match given.filter(|given| by_hand.is_none_or(|by_hand| *given > by_hand)) {
            Some(given) if !ours || given != now => {
                change_role(tx, workspace, member, member, (now, given), Some(issuer)).await?;
            }
            Some(_) => {}
            None if !ours => {}
            None => match by_hand {
                Some(by_hand) => change_role(tx, workspace, member, member, (now, by_hand), None).await?,
                None => leave(tx, workspace, member, member).await?,
            },
        }
    }
    // `enter` opens the workspace it is given: they stay where they were.
    sqlx::query("UPDATE users SET current_workspace_id = $2 WHERE id = $1 AND $2 IS NOT NULL AND EXISTS (
                     SELECT 1 FROM workspace_members WHERE user_id = $1 AND workspace_id = $2 AND deactivated_at IS NULL)")
        .bind(user.0)
        .bind(current)
        .execute(&mut *tx)
        .await
        .map(drop)
        .map_err(error)
}

#[async_trait]
impl MemberStore for Postgres {
    async fn members(&self, workspace: WorkspaceId) -> Result<Vec<Member>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<MemberRow> = sqlx::query_as(
            "SELECT m.id, u.id, u.name, u.email, u.avatar_key, m.role, m.create_agents, m.joined_at
             FROM workspace_members m JOIN users u ON u.id = m.user_id
             WHERE m.workspace_id = $1 AND m.deactivated_at IS NULL
             ORDER BY lower(u.name), u.email",
        )
        .bind(workspace.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter()
            .map(|(id, user, name, email, avatar_key, text, create_agents, joined_at)| {
                Ok(Member {
                    id: MemberId(id),
                    user: UserId(user),
                    name,
                    email,
                    avatar_key,
                    role: role(&text)?,
                    create_agents,
                    joined_at,
                })
            })
            .collect()
    }

    async fn set_role(&self, workspace: WorkspaceId, by: MemberId, member: MemberId, new: Role) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        lock(&mut tx, workspace).await?;
        let old = role_of(&mut tx, workspace, member).await?;
        if old == new {
            return Ok(());
        }
        if old == Role::Owner && other_owners(&mut tx, workspace, member).await? == 0 {
            return Err(StoreError::Invalid(LAST_OWNER.into()));
        }
        change_role(&mut tx, workspace, by, member, (old, new), None).await?;
        tx.commit().await.map_err(error)
    }

    async fn set_create_agents(&self, workspace: WorkspaceId, by: MemberId, member: MemberId, on: bool) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let changed: Option<bool> = sqlx::query_scalar(
            "UPDATE workspace_members n SET create_agents = $3 FROM workspace_members o
             WHERE n.id = o.id AND n.workspace_id = $1 AND n.id = $2 AND n.kind = 'user' AND n.deactivated_at IS NULL
             RETURNING o.create_agents <> $3",
        )
        .bind(workspace.0)
        .bind(member.0)
        .bind(on)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        if changed == Some(true) {
            let payload = json!({ "create_agents": on });
            log::event(&mut tx, workspace, by, "member.permissions_changed", ("member", member.0), &payload).await?;
            log::change(&mut tx, workspace, ("member", member.0), ChangeOp::Upsert, &payload).await?;
        }
        tx.commit().await.map_err(error)
    }

    async fn remove(&self, workspace: WorkspaceId, by: MemberId, member: MemberId) -> Result<()> {
        // Everywhere: it changes the account too, and grants that may cover other workspaces.
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        lock(&mut tx, workspace).await?;
        leave(&mut tx, workspace, by, member).await?;
        tx.commit().await.map_err(error)
    }

    async fn invitations(&self, workspace: WorkspaceId) -> Result<Vec<Invitation>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<InvitationRow> = sqlx::query_as(
            "SELECT i.id, i.email, i.role, i.team_ids, u.name, i.created_at, i.expires_at
             FROM invitations i
             LEFT JOIN workspace_members b ON b.id = i.invited_by
             LEFT JOIN users u ON u.id = b.user_id
             WHERE i.workspace_id = $1 AND i.expires_at > now()
             ORDER BY i.created_at DESC, i.id DESC",
        )
        .bind(workspace.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter()
            .map(|(id, email, text, teams, invited_by, created_at, expires_at)| {
                Ok(Invitation {
                    id: InvitationId(id),
                    email,
                    role: role(&text)?,
                    teams: teams.into_iter().map(TeamId).collect(),
                    invited_by,
                    created_at,
                    expires_at,
                })
            })
            .collect()
    }

    async fn invite(&self, workspace: WorkspaceId, by: MemberId, new: &NewInvitation) -> Result<InvitationId> {
        if new.role == Role::Owner {
            return Err(StoreError::Invalid("role".into()));
        }
        let mut teams: Vec<Uuid> = new.teams.iter().map(|team| team.0).collect();
        teams.sort_unstable();
        teams.dedup();
        let mut tx = self.tenant(workspace).await?;
        lock(&mut tx, workspace).await?;
        let inside: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM workspace_members m JOIN users u ON u.id = m.user_id
                            WHERE m.workspace_id = $1 AND u.email = $2 AND m.deactivated_at IS NULL)",
        )
        .bind(workspace.0)
        .bind(&new.email)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        if inside {
            return Err(StoreError::Conflict("member".into()));
        }
        let known: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM teams WHERE workspace_id = $1 AND id = ANY($2) AND deleted_at IS NULL",
        )
        .bind(workspace.0)
        .bind(&teams)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        if usize::try_from(known).ok() != Some(teams.len()) {
            return Err(StoreError::Invalid("team".into()));
        }
        sqlx::query("DELETE FROM invitations WHERE workspace_id = $1 AND email = $2")
            .bind(workspace.0)
            .bind(&new.email)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let id = InvitationId::new();
        sqlx::query(
            "INSERT INTO invitations (id, workspace_id, email, role, team_ids, token_hash, invited_by, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(&new.email)
        .bind(new.role.as_str())
        .bind(&teams)
        .bind(&new.token_hash)
        .bind(by.0)
        .bind(new.expires_at)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "email": new.email, "role": new.role.as_str(), "teams": teams });
        log::event(&mut tx, workspace, by, "invitation.created", ("invitation", id.0), &payload).await?;
        let payload = json!({ "role": new.role.as_str() });
        log::change(&mut tx, workspace, ("invitation", id.0), ChangeOp::Upsert, &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn revoke(&self, workspace: WorkspaceId, by: MemberId, invitation: InvitationId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let email: String =
            sqlx::query_scalar("DELETE FROM invitations WHERE workspace_id = $1 AND id = $2 RETURNING email")
                .bind(workspace.0)
                .bind(invitation.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        let payload = json!({ "email": email });
        log::event(&mut tx, workspace, by, "invitation.revoked", ("invitation", invitation.0), &payload).await?;
        log::change(&mut tx, workspace, ("invitation", invitation.0), ChangeOp::Delete, &json!({})).await?;
        tx.commit().await.map_err(error)
    }

    async fn invitation(&self, token_hash: &str) -> Result<Option<InvitationPreview>> {
        let row: Option<(Uuid, String, String, String, Option<String>, bool)> = sqlx::query_as(
            "SELECT w.id, w.name, i.email, i.role, u.name, EXISTS (SELECT 1 FROM users x WHERE x.email = i.email)
             FROM invitations i
             JOIN workspaces w ON w.id = i.workspace_id
             LEFT JOIN workspace_members b ON b.id = i.invited_by
             LEFT JOIN users u ON u.id = b.user_id
             WHERE i.token_hash = $1 AND i.expires_at > now()",
        )
        .bind(token_hash)
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        row.map(|(workspace, workspace_name, email, text, invited_by, has_account)| {
            Ok(InvitationPreview {
                workspace: WorkspaceId(workspace),
                workspace_name,
                email,
                role: role(&text)?,
                invited_by,
                has_account,
            })
        })
        .transpose()
    }

    async fn accept(&self, token_hash: &str, user: UserId) -> Result<WorkspaceId> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let workspace = join(&mut tx, token_hash, user).await?;
        tx.commit().await.map_err(error)?;
        Ok(workspace)
    }

    async fn sign_up(&self, token_hash: &str, name: &str, password_hash: &str) -> Result<UserId> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let email: String =
            sqlx::query_scalar("SELECT email FROM invitations WHERE token_hash = $1 AND expires_at > now()")
                .bind(token_hash)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        let user: Uuid =
            sqlx::query_scalar("INSERT INTO users (email, name, password_hash) VALUES ($1, $2, $3) RETURNING id")
                .bind(&email)
                .bind(name)
                .bind(password_hash)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        join(&mut tx, token_hash, UserId(user)).await?;
        tx.commit().await.map_err(error)?;
        Ok(UserId(user))
    }

    async fn purge_invitations(&self, before: DateTime<Utc>) -> Result<u64> {
        let delete = "DELETE FROM invitations WHERE id IN (SELECT id FROM invitations WHERE expires_at < $1 LIMIT $2)";
        crate::purge(self.everywhere(), delete, before).await
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{AccountStore, AgentStore, ApiKeyStore, IssueStore, TeamStore, WorkspaceStore};
    use bento_domain::{AgentDetails, Grantee, LaunchMode, NewAgent, NewApiKey, NewIssue, OnOwnerLeave};
    use chrono::TimeDelta;
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::{first_team, new_user};
    use crate::teams::tests::{admin, new_member};

    fn invitation(email: &str, role: Role, teams: Vec<TeamId>, token: &str) -> NewInvitation {
        let expires_at = Utc::now().checked_add_signed(TimeDelta::days(7)).unwrap();
        NewInvitation { email: email.into(), role, teams, token_hash: token.into(), expires_at }
    }

    async fn workspace(pg: &Postgres) -> (WorkspaceId, MemberId) {
        let owner = new_user(pg, "own@b.c").await;
        let details = bento_domain::WorkspaceDetails {
            name: "W".into(),
            url_key: "ww".into(),
            color: "red".into(),
            join_domains: Vec::new(),
        };
        let ws = WorkspaceStore::create(pg, &details, &first_team(), owner).await.unwrap();
        (ws, admin(pg, ws).await)
    }

    #[sqlx::test]
    async fn an_admin_lets_a_member_make_agents(pool: PgPool) {
        let pg = Postgres(pool);
        let (ws, owner) = workspace(&pg).await;
        let bob = new_member(&pg, ws, "bob@b.c").await;
        let may = async || pg.members(ws).await.unwrap().into_iter().find(|m| m.id == bob).unwrap().create_agents;
        assert!(!may().await);
        pg.set_create_agents(ws, owner, bob, true).await.unwrap();
        pg.set_create_agents(ws, owner, bob, true).await.unwrap();
        assert!(may().await);
        let events: i64 = sqlx::query_scalar("SELECT count(*) FROM events WHERE name = 'member.permissions_changed'")
            .fetch_one(&pg.0)
            .await
            .unwrap();
        assert_eq!(events, 1, "only what changed");
        pg.set_create_agents(ws, owner, bob, false).await.unwrap();
        assert!(!may().await);
        assert!(matches!(
            pg.set_create_agents(ws, owner, MemberId(Uuid::now_v7()), true).await,
            Err(StoreError::NotFound)
        ));
    }

    #[sqlx::test]
    async fn an_invitation_brings_someone_in_with_its_role(pool: PgPool) {
        let pg = Postgres(pool);
        let (ws, owner) = workspace(&pg).await;
        let team = TeamStore::list(&pg, ws, owner).await.unwrap()[0].id;

        pg.invite(ws, owner, &invitation("new@b.c", Role::Admin, vec![], "t1")).await.unwrap();
        // Asked again: the first link no longer works.
        pg.invite(ws, owner, &invitation("new@b.c", Role::Member, vec![], "t2")).await.unwrap();
        assert_eq!(pg.invitations(ws).await.unwrap().len(), 1);
        assert_eq!(pg.invitation("t1").await.unwrap(), None);
        let preview = pg.invitation("t2").await.unwrap().unwrap();
        assert_eq!((preview.role, preview.has_account, preview.invited_by.is_some()), (Role::Member, false, true));

        let user = pg.sign_up("t2", "New", "hash").await.unwrap();
        assert!(pg.invitations(ws).await.unwrap().is_empty());
        assert!(matches!(pg.accept("t2", user).await, Err(StoreError::NotFound)), "used up");
        let new = pg.members(ws).await.unwrap().into_iter().find(|m| m.user == user).unwrap();
        assert_eq!(new.role, Role::Member);
        assert!(TeamStore::list(&pg, ws, new.id).await.unwrap()[0].joined, "joins the open teams");
        assert!(TeamStore::people(&pg, ws, team).await.unwrap().iter().any(|p| p.id == new.id && p.joined));

        // Already in, or someone else's email.
        let taken = pg.invite(ws, owner, &invitation("new@b.c", Role::Guest, vec![], "t3")).await;
        assert!(matches!(taken, Err(StoreError::Conflict(_))));
        let other = new_user(&pg, "other@b.c").await;
        pg.invite(ws, owner, &invitation("else@b.c", Role::Guest, vec![], "t4")).await.unwrap();
        assert!(matches!(pg.accept("t4", other).await, Err(StoreError::Invalid(_))));
        assert!(pg.sign_up("t4", "Else", "h").await.is_ok());
        assert!(matches!(pg.sign_up("t4", "Else", "h").await, Err(StoreError::NotFound)));
    }

    #[sqlx::test]
    async fn a_guest_sees_only_the_teams_they_are_in(pool: PgPool) {
        let pg = Postgres(pool);
        let (ws, owner) = workspace(&pg).await;
        let open = TeamStore::list(&pg, ws, owner).await.unwrap()[0].id;
        let details = |key: &str| bento_domain::TeamDetails {
            key: bento_domain::TeamKey::try_from(key.to_owned()).unwrap(),
            name: key.into(),
            private: false,
        };
        let other = TeamStore::create(&pg, ws, owner, &details("OTH")).await.unwrap();
        pg.invite(ws, owner, &invitation("g@b.c", Role::Guest, vec![other], "g")).await.unwrap();
        let guest = pg.sign_up("g", "Guest", "h").await.unwrap();
        let guest = pg.members(ws).await.unwrap().into_iter().find(|m| m.user == guest).unwrap().id;
        let seen: Vec<TeamId> = TeamStore::list(&pg, ws, guest).await.unwrap().iter().map(|t| t.id).collect();
        assert_eq!(seen, [other]);
        // A new open team is not theirs either.
        let third = TeamStore::create(&pg, ws, owner, &details("THR")).await.unwrap();
        let seen: Vec<TeamId> = TeamStore::list(&pg, ws, guest).await.unwrap().iter().map(|t| t.id).collect();
        assert!(!seen.contains(&third) && !seen.contains(&open));
        let unknown = invitation("x@b.c", Role::Guest, vec![TeamId::new()], "x");
        assert!(matches!(pg.invite(ws, owner, &unknown).await, Err(StoreError::Invalid(_))));
    }

    #[sqlx::test]
    async fn the_last_owner_stays(pool: PgPool) {
        let pg = Postgres(pool);
        let (ws, owner) = workspace(&pg).await;
        let bob = new_member(&pg, ws, "bob@b.c").await;
        assert!(matches!(pg.set_role(ws, owner, owner, Role::Admin).await, Err(StoreError::Invalid(_))));
        assert!(matches!(pg.remove(ws, owner, owner).await, Err(StoreError::Invalid(_))));
        pg.set_role(ws, owner, bob, Role::Owner).await.unwrap();
        pg.set_role(ws, bob, owner, Role::Member).await.unwrap();
        let roles: Vec<Role> = pg.members(ws).await.unwrap().iter().map(|m| m.role).collect();
        assert_eq!(roles, [Role::Owner, Role::Member], "bob, then own");

        // Who leaves is out of the list and of its teams, and comes back by a new invitation.
        pg.remove(ws, bob, owner).await.unwrap();
        assert_eq!(pg.members(ws).await.unwrap().len(), 1);
        let back = pg.credentials("own@b.c").await.unwrap().unwrap().user;
        assert!(pg.of(back).await.unwrap().is_empty());
        pg.invite(ws, bob, &invitation("own@b.c", Role::Guest, vec![], "back")).await.unwrap();
        assert_eq!(pg.accept("back", back).await.unwrap(), ws);
        assert_eq!(pg.of(back).await.unwrap()[0].role, Role::Guest);
        let names: Vec<String> =
            sqlx::query_scalar("SELECT name FROM events WHERE name LIKE 'member.%' ORDER BY occurred_at")
                .fetch_all(&pg.0)
                .await
                .unwrap();
        assert_eq!(names, ["member.role_changed", "member.role_changed", "member.removed", "member.joined"]);
    }

    #[sqlx::test]
    async fn an_owner_who_leaves_passes_their_agents_on_or_deactivates_them(pool: PgPool) {
        let pg = Postgres(pool);
        let (ws, owner) = workspace(&pg).await;
        let bob = new_member(&pg, ws, "bob@b.c").await;
        let team = TeamStore::list(&pg, ws, owner).await.unwrap().remove(0).id;
        let make = async |name: &str, on_owner_leave| {
            let details = AgentDetails {
                name: name.into(),
                mode: LaunchMode::Headless,
                settings: Default::default(),
                on_owner_leave,
            };
            let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: name.into(), expires_at: None };
            let agent = pg.add_agent(ws, bob, &NewAgent { details, key }).await.unwrap();
            pg.join(ws, owner, team, agent).await.unwrap();
            agent
        };
        let kept = make("Kept", OnOwnerLeave::Transfer).await;
        let gone = make("Gone", OnOwnerLeave::Deactivate).await;
        pg.grant_agent(ws, bob, kept, Grantee::Team(team), true).await.unwrap();
        let issue = IssueStore::create(&pg, ws, owner, team, &NewIssue { title: "T".into(), ..NewIssue::default() })
            .await
            .unwrap();
        let open = bento_domain::ports::AgentSessionStore::launch(&pg, ws, bob, issue, gone, &[]).await.unwrap();

        pg.remove(ws, owner, bob).await.unwrap();
        let agents = pg.agents(ws, owner).await.unwrap();
        assert_eq!(agents.iter().map(|a| a.id).collect::<Vec<_>>(), [kept], "the other is deactivated");
        assert_eq!((agents[0].owner, agents[0].grants.as_slice()), (None, [Grantee::Team(team)].as_slice()));
        assert!(pg.key_bearer("Gone").await.unwrap().is_none() && pg.key_bearer("Kept").await.unwrap().is_some());
        let session = bento_domain::ports::AgentSessionStore::sessions(&pg, ws, issue).await.unwrap().remove(0);
        assert_eq!((session.id, session.status), (open, bento_domain::SessionStatus::Canceled));
        let said: Vec<(String, serde_json::Value)> = sqlx::query_as(
            "SELECT name, payload FROM events WHERE name IN ('agent.transferred', 'agent.deactivated') ORDER BY name",
        )
        .fetch_all(&pg.0)
        .await
        .unwrap();
        assert_eq!(said[0].0, "agent.deactivated");
        assert_eq!((&said[0].1["reason"], &said[0].1["owner"]), (&json!("owner_left"), &json!(bob)));
        assert_eq!((said[1].0.as_str(), &said[1].1["name"]), ("agent.transferred", &json!("Kept")));

        // Back by a new invitation, they find it the workspace's.
        let user = pg.credentials("bob@b.c").await.unwrap().unwrap().user;
        pg.invite(ws, owner, &invitation("bob@b.c", Role::Member, vec![], "again")).await.unwrap();
        pg.accept("again", user).await.unwrap();
        assert_eq!(pg.agents(ws, owner).await.unwrap()[0].owner, None);
    }

    #[sqlx::test]
    async fn the_purge_takes_only_expired_invitations(pool: PgPool) {
        let pg = Postgres(pool);
        let (ws, owner) = workspace(&pg).await;
        pg.invite(ws, owner, &invitation("live@b.c", Role::Member, vec![], "live")).await.unwrap();
        let mut old = invitation("old@b.c", Role::Member, vec![], "old");
        old.expires_at = Utc::now().checked_sub_signed(TimeDelta::hours(1)).unwrap();
        pg.invite(ws, owner, &old).await.unwrap();
        assert_eq!(pg.purge_invitations(Utc::now()).await.unwrap(), 1);
        assert!(pg.invitation("live").await.unwrap().is_some());
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM invitations").fetch_one(&pg.0).await.unwrap();
        assert_eq!(left, 1);
    }
}
