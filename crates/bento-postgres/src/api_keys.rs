use async_trait::async_trait;
use bento_domain::ports::{ApiKeyStore, Result};
use bento_domain::{
    ApiKey, ApiKeyId, EmailNotifications, KeyBearer, MemberId, NewApiKey, Scopes, User, UserId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, error, log};

/// The one scope a key has. `write` reads too.
fn scope(writes: bool) -> &'static str {
    if writes { "write" } else { "read" }
}

type KeyRow = (Uuid, String, Uuid, String, bool, DateTime<Utc>, Option<DateTime<Utc>>, Option<DateTime<Utc>>);
pub(crate) type BearerRow = (
    Uuid,
    String,
    Option<Uuid>,
    Option<String>,
    Option<Uuid>,
    Option<bool>,
    Option<String>,
    Option<String>,
    Option<String>,
    Uuid,
    Vec<String>,
    Option<String>,
);

/// A key of `member`, made by `by`.
pub(crate) async fn insert(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    member: MemberId,
    key: &NewApiKey,
) -> Result<ApiKeyId> {
    let id = ApiKeyId::new();
    sqlx::query(
        "INSERT INTO api_keys (id, workspace_id, member_id, name, token_hash, scopes, expires_at)
         VALUES ($1, $2, $3, $4, $5, ARRAY[$6], $7)",
    )
    .bind(id.0)
    .bind(workspace.0)
    .bind(member.0)
    .bind(&key.name)
    .bind(&key.token_hash)
    .bind(scope(key.writes))
    .bind(key.expires_at)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    let payload =
        json!({ "name": key.name, "scope": scope(key.writes), "expires_at": key.expires_at, "member": member });
    log::event(tx, workspace, by, "api_key.created", ("api_key", id.0), &payload).await?;
    Ok(id)
}

#[async_trait]
impl ApiKeyStore for Postgres {
    async fn keys(&self, workspace: WorkspaceId, of: Option<MemberId>) -> Result<Vec<ApiKey>> {
        let rows: Vec<KeyRow> = sqlx::query_as(
            "SELECT k.id, k.name, m.id, COALESCE(u.name, m.name), 'write' = ANY(k.scopes), k.created_at, k.expires_at,
                    k.last_used_at
             FROM api_keys k JOIN workspace_members m ON m.id = k.member_id LEFT JOIN users u ON u.id = m.user_id
             WHERE k.workspace_id = $1 AND k.revoked_at IS NULL AND ($2::uuid IS NULL OR k.member_id = $2)
             ORDER BY k.id DESC",
        )
        .bind(workspace.0)
        .bind(of.map(|member| member.0))
        .fetch_all(&self.0)
        .await
        .map_err(error)?;
        let key = |(id, name, member, owner, writes, created_at, expires_at, last_used_at): KeyRow| ApiKey {
            id: ApiKeyId(id),
            name,
            member: MemberId(member),
            owner,
            writes,
            created_at,
            expires_at,
            last_used_at,
        };
        Ok(rows.into_iter().map(key).collect())
    }

    async fn add_key(&self, workspace: WorkspaceId, by: MemberId, key: &NewApiKey) -> Result<ApiKeyId> {
        let mut tx = self.0.begin().await.map_err(error)?;
        let id = insert(&mut tx, workspace, by, by, key).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn revoke_key(&self, workspace: WorkspaceId, by: MemberId, key: ApiKeyId) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
        let (name, member): (String, Uuid) = sqlx::query_as(
            "UPDATE api_keys SET revoked_at = now() WHERE workspace_id = $1 AND id = $2 AND revoked_at IS NULL
             RETURNING name, member_id",
        )
        .bind(workspace.0)
        .bind(key.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "name": name, "member": member });
        log::event(&mut tx, workspace, by, "api_key.revoked", ("api_key", key.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn key_bearer(&self, token_hash: &str) -> Result<Option<KeyBearer>> {
        // Once a minute at most, so that reading does not write each time.
        let row: Option<BearerRow> = sqlx::query_as(
            "WITH k AS (
                 SELECT k.id, k.workspace_id, k.scopes, m.id AS member_id, m.user_id, m.name
                 FROM api_keys k JOIN workspace_members m ON m.id = k.member_id
                 WHERE k.token_hash = $1 AND k.revoked_at IS NULL AND (k.expires_at IS NULL OR k.expires_at > now())
                   AND m.deactivated_at IS NULL),
             used AS (
                 UPDATE api_keys a SET last_used_at = now() FROM k
                 WHERE a.id = k.id AND (a.last_used_at IS NULL OR a.last_used_at < now() - interval '1 minute'))
             SELECT k.member_id, coalesce(u.name, k.name), u.id, u.email, u.current_workspace_id, u.is_admin,
                    u.avatar_key, u.email_notifications, u.language, k.workspace_id, k.scopes, NULL
             FROM k LEFT JOIN users u ON u.id = k.user_id",
        )
        .bind(token_hash)
        .fetch_optional(&self.0)
        .await
        .map_err(error)?;
        // Whatever its row says: a key lives in files for months, and only reads or writes (ADR-0009).
        Ok(row.map(bearer).map(|key| KeyBearer { scopes: Scopes::key(key.scopes.write), ..key }))
    }
}

/// The member a key or a token acts as, with their account when they have one.
pub(crate) fn bearer(
    (member, name, user, email, current, is_admin, avatar_key, choice, language, workspace, scopes, client): BearerRow,
) -> KeyBearer {
    KeyBearer {
        member: MemberId(member),
        user: user.zip(email).map(|(id, email)| User {
            id: UserId(id),
            email,
            name: name.clone(),
            current_workspace_id: current.map(WorkspaceId),
            is_admin: is_admin.unwrap_or(false),
            avatar_key,
            email_notifications: choice.as_deref().and_then(EmailNotifications::parse).unwrap_or_default(),
            language,
        }),
        name,
        workspace: WorkspaceId(workspace),
        scopes: Scopes::of(&scopes),
        client,
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{MemberStore, StoreError};
    use sqlx::PgPool;

    use super::*;
    use crate::members::enter;
    use crate::schema_tests::{first_workspace, new_user};

    fn new(token_hash: &str, writes: bool) -> NewApiKey {
        NewApiKey { name: "CI".into(), writes, token_hash: token_hash.into(), expires_at: None }
    }

    #[sqlx::test]
    async fn a_key_works_until_it_is_revoked_or_expires(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let ann = pg.members(workspace).await.unwrap().remove(0);
        let id = pg.add_key(workspace, ann.id, &new("one", true)).await.unwrap();
        pg.add_key(workspace, ann.id, &new("two", false)).await.unwrap();
        assert!(matches!(pg.add_key(workspace, ann.id, &new("two", false)).await, Err(StoreError::Conflict(_))));

        let found = pg.key_bearer("one").await.unwrap().unwrap();
        assert_eq!(
            (found.user.map(|u| u.id), found.member, found.workspace, found.scopes.write),
            (Some(ann.user), ann.id, workspace, true)
        );
        assert!(!pg.key_bearer("two").await.unwrap().unwrap().scopes.write);
        assert!(pg.key_bearer("three").await.unwrap().is_none());
        let used = async || pg.keys(workspace, None).await.unwrap()[1].last_used_at;
        let first = used().await.unwrap();
        pg.key_bearer("one").await.unwrap();
        assert_eq!(used().await, Some(first), "written once a minute at most");

        pg.revoke_key(workspace, ann.id, id).await.unwrap();
        assert!(pg.key_bearer("one").await.unwrap().is_none());
        assert!(matches!(pg.revoke_key(workspace, ann.id, id).await, Err(StoreError::NotFound)));
        sqlx::query("UPDATE api_keys SET expires_at = now()").execute(&pg.0).await.unwrap();
        assert!(pg.key_bearer("two").await.unwrap().is_none());
        assert_eq!(pg.keys(workspace, Some(ann.id)).await.unwrap().len(), 1, "expired, still listed");
        let names: Vec<String> =
            sqlx::query_scalar("SELECT name FROM events WHERE subject_kind = 'api_key' ORDER BY id")
                .fetch_all(&pg.0)
                .await
                .unwrap();
        assert_eq!(names, ["api_key.created", "api_key.created", "api_key.revoked"]);
    }

    #[sqlx::test]
    async fn the_keys_of_someone_who_leaves_do_not_come_back_with_them(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let (ann, bob) = (pg.members(workspace).await.unwrap().remove(0), new_user(&pg, "bob@b.c").await);
        let come = async || {
            let mut tx = pg.0.begin().await.unwrap();
            enter(&mut tx, workspace, bob, "member", &[], json!({})).await.unwrap();
            tx.commit().await.unwrap();
            pg.members(workspace).await.unwrap().into_iter().find(|m| m.user == bob).unwrap().id
        };
        let member = come().await;
        pg.add_key(workspace, member, &new("bob", true)).await.unwrap();
        assert!(pg.keys(workspace, Some(ann.id)).await.unwrap().is_empty());
        assert_eq!(pg.keys(workspace, None).await.unwrap()[0].member, member);
        pg.remove(workspace, ann.id, member).await.unwrap();
        assert!(pg.key_bearer("bob").await.unwrap().is_none());
        assert_eq!(come().await, member);
        assert!(pg.key_bearer("bob").await.unwrap().is_none());
    }
}
