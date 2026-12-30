//! The extensions an admin added to a workspace (#284).

use async_trait::async_trait;
use bento_domain::ports::{ExtensionStore, Result};
use bento_domain::{Extension, ExtensionId, Manifest, MemberId, Scopes, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Postgres, error, log};

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    workspace_id: Uuid,
    client_id: String,
    name: String,
    site: String,
    version: String,
    actions: Value,
    asked: Vec<String>,
    scopes: Vec<String>,
    read_at: DateTime<Utc>,
    problem: Option<String>,
}

fn extension(row: Row) -> Extension {
    Extension {
        id: ExtensionId(row.id),
        workspace: WorkspaceId(row.workspace_id),
        manifest: Manifest {
            client_id: row.client_id,
            name: row.name,
            site: row.site,
            version: row.version,
            scopes: Scopes::of(&row.asked),
            actions: row.actions,
        },
        approved: Scopes::of(&row.scopes),
        read_at: row.read_at,
        problem: row.problem,
    }
}

fn payload(manifest: &Manifest, approved: Scopes) -> Value {
    json!({
        "url": manifest.client_id, "name": manifest.name, "version": manifest.version,
        "asked": manifest.scopes.names(), "scopes": approved.names(),
    })
}

#[async_trait]
impl ExtensionStore for Postgres {
    async fn extensions(&self, workspace: WorkspaceId) -> Result<Vec<Extension>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<Row> = sqlx::query_as("SELECT * FROM extensions WHERE workspace_id = $1 ORDER BY name, id")
            .bind(workspace.0)
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?;
        Ok(rows.into_iter().map(extension).collect())
    }

    async fn add_extension(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        manifest: &Manifest,
        approved: Scopes,
    ) -> Result<ExtensionId> {
        let mut tx = self.tenant(workspace).await?;
        let id = ExtensionId::new();
        sqlx::query(
            "INSERT INTO extensions (id, workspace_id, client_id, name, site, version, actions, asked, scopes)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(&manifest.client_id)
        .bind(&manifest.name)
        .bind(&manifest.site)
        .bind(&manifest.version)
        .bind(&manifest.actions)
        .bind(manifest.scopes.names())
        .bind(approved.names())
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let what = payload(manifest, approved);
        log::event(&mut tx, workspace, by, "extension.added", ("extension", id.0), &what).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn reread_extension(
        &self,
        workspace: WorkspaceId,
        by: Option<MemberId>,
        id: ExtensionId,
        read: std::result::Result<&Manifest, &str>,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let was: Row = sqlx::query_as("SELECT * FROM extensions WHERE workspace_id = $1 AND id = $2 FOR UPDATE")
            .bind(workspace.0)
            .bind(id.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
        let manifest = match read {
            Ok(manifest) => manifest,
            Err(why) => {
                sqlx::query("UPDATE extensions SET problem = $2 WHERE id = $1")
                    .bind(id.0)
                    .bind(why)
                    .execute(&mut *tx)
                    .await
                    .map_err(error)?;
                return tx.commit().await.map_err(error);
            }
        };
        let was = extension(was);
        let approved = was.approved.both(manifest.scopes);
        sqlx::query(
            "UPDATE extensions SET name = $2, site = $3, version = $4, actions = $5, asked = $6, scopes = $7,
                    read_at = now(), next_read_at = now() + interval '1 day', problem = NULL WHERE id = $1",
        )
        .bind(id.0)
        .bind(&manifest.name)
        .bind(&manifest.site)
        .bind(&manifest.version)
        .bind(&manifest.actions)
        .bind(manifest.scopes.names())
        .bind(approved.names())
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        if was.manifest != *manifest {
            let what = payload(manifest, approved);
            log::event(&mut tx, workspace, by, "extension.updated", ("extension", id.0), &what).await?;
        }
        tx.commit().await.map_err(error)
    }

    async fn approve_scopes(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: ExtensionId,
        scopes: Scopes,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let row: Row = sqlx::query_as(
            "UPDATE extensions
             SET scopes = ARRAY(SELECT a FROM unnest(asked) a WHERE a = ANY(scopes) OR a = ANY($3))
             WHERE workspace_id = $1 AND id = $2 RETURNING *",
        )
        .bind(workspace.0)
        .bind(id.0)
        .bind(scopes.names())
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let now = extension(row);
        let what = payload(&now.manifest, now.approved);
        log::event(&mut tx, workspace, by, "extension.approved", ("extension", id.0), &what).await?;
        tx.commit().await.map_err(error)
    }

    async fn remove_extension(&self, workspace: WorkspaceId, by: MemberId, id: ExtensionId) -> Result<()> {
        // Everywhere: a grant only ends if no other workspace is left in it.
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let (client, name): (String, String) =
            sqlx::query_as("DELETE FROM extensions WHERE workspace_id = $1 AND id = $2 RETURNING client_id, name")
                .bind(workspace.0)
                .bind(id.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        // A code someone allowed a second ago would open a grant after this.
        sqlx::query(
            "UPDATE oauth_requests SET member_ids = ARRAY(
                 SELECT unnest(member_ids) EXCEPT SELECT id FROM workspace_members WHERE workspace_id = $1)
             WHERE client_id = $2 AND member_ids IS NOT NULL",
        )
        .bind(workspace.0)
        .bind(&client)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        sqlx::query("DELETE FROM oauth_requests WHERE client_id = $1 AND member_ids = '{}'")
            .bind(&client)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let revoked = crate::oauth::leave(&mut tx, workspace, None, Some(&client)).await?;
        for grant in &revoked {
            let why = json!({ "name": name, "why": "its extension was removed" });
            log::event(&mut tx, workspace, by, "oauth_grant.revoked", ("oauth_grant", *grant), &why).await?;
        }
        let what = json!({ "url": client, "name": name, "revoked": revoked.len() });
        log::event(&mut tx, workspace, by, "extension.removed", ("extension", id.0), &what).await?;
        tx.commit().await.map_err(error)
    }

    async fn extensions_to_read(&self, limit: i64) -> Result<Vec<Extension>> {
        let rows: Vec<Row> = sqlx::query_as(
            "UPDATE extensions SET next_read_at = now() + interval '1 day'
             WHERE id IN (SELECT id FROM extensions WHERE next_read_at <= now()
                          ORDER BY next_read_at LIMIT $1 FOR UPDATE SKIP LOCKED)
             RETURNING *",
        )
        .bind(limit)
        .fetch_all(self.everywhere())
        .await
        .map_err(error)?;
        Ok(rows.into_iter().map(extension).collect())
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{MemberStore, OAuthStore, StoreError};
    use bento_domain::{Allowed, AuthRequest, NewTokens};
    use chrono::TimeDelta;
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    const URL: &str = "https://shell.example/.well-known/bento-extension.json";

    fn manifest(version: &str, scopes: &[&str]) -> Manifest {
        Manifest {
            client_id: URL.into(),
            name: "Shell".into(),
            site: "https://shell.example".into(),
            version: version.into(),
            scopes: Scopes::of(scopes),
            actions: json!([]),
        }
    }

    #[sqlx::test]
    async fn new_scopes_wait_and_a_reading_that_fails_changes_nothing(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let asks = manifest("1.0.0", &["sessions"]);
        let id = pg.add_extension(ws, admin, &asks, asks.scopes).await.unwrap();
        assert!(matches!(pg.add_extension(ws, admin, &asks, asks.scopes).await, Err(StoreError::Conflict(_))));
        let now = async || pg.extensions(ws).await.unwrap().remove(0);

        let more = manifest("1.1.0", &["sessions", "write"]);
        pg.reread_extension(ws, None, id, Ok(&more)).await.unwrap();
        assert_eq!((now().await.manifest, now().await.approved.names()), (more.clone(), vec!["sessions"]));
        pg.reread_extension(ws, None, id, Err("It cannot be read.")).await.unwrap();
        let kept = now().await;
        assert_eq!((kept.manifest, kept.problem.as_deref()), (more.clone(), Some("It cannot be read.")));

        pg.approve_scopes(ws, admin, id, Scopes::of(&["write", "review"])).await.unwrap();
        assert_eq!(now().await.approved.names(), ["read", "write", "sessions"], "never what it does not ask for");
        pg.reread_extension(ws, None, id, Ok(&asks)).await.unwrap();
        pg.reread_extension(ws, None, id, Ok(&more)).await.unwrap();
        assert_eq!(now().await.approved.names(), ["sessions"], "asked for again, approved again");
        pg.reread_extension(ws, None, id, Ok(&more)).await.unwrap();
        let updated: i64 = sqlx::query_scalar("SELECT count(*) FROM events WHERE name = 'extension.updated'")
            .fetch_one(&pg.0)
            .await
            .unwrap();
        assert_eq!(updated, 3, "only when it changed");

        let nowhere = WorkspaceId::new();
        assert!(matches!(pg.remove_extension(nowhere, admin, id).await, Err(StoreError::NotFound)));
        assert!(matches!(pg.approve_scopes(nowhere, admin, id, asks.scopes).await, Err(StoreError::NotFound)));
        assert!(matches!(pg.reread_extension(nowhere, None, id, Ok(&asks)).await, Err(StoreError::NotFound)));
    }

    #[sqlx::test]
    async fn it_is_read_once_a_day_by_one_server(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let asks = manifest("1.0.0", &[]);
        let id = pg.add_extension(ws, admin, &asks, asks.scopes).await.unwrap();
        assert!(pg.extensions_to_read(10).await.unwrap().is_empty(), "just read");
        sqlx::query("UPDATE extensions SET next_read_at = now()").execute(&pg.0).await.unwrap();
        let (a, b) = tokio::join!(pg.extensions_to_read(10), pg.extensions_to_read(10));
        let taken: Vec<_> = a.unwrap().into_iter().chain(b.unwrap()).map(|e| e.id).collect();
        assert_eq!(taken, [id]);
        assert!(pg.extensions_to_read(10).await.unwrap().is_empty());
    }

    #[sqlx::test]
    async fn removed_its_grants_stop_and_those_of_others_stay(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let asks = manifest("1.0.0", &["sessions"]);
        let id = pg.add_extension(ws, admin, &asks, asks.scopes).await.unwrap();
        let soon = Utc::now().checked_add_signed(TimeDelta::hours(1)).unwrap();
        let allowed = |client: &str| Allowed {
            request: AuthRequest {
                client_id: client.into(),
                client_name: "Shell".into(),
                client_site: None,
                redirect_uri: "https://shell.example/cb".into(),
                challenge: "c".into(),
                state: None,
                scopes: asks.scopes,
            },
            members: vec![admin],
            scopes: asks.scopes,
        };
        for (client, token) in [(URL, "its"), ("https://other.example/c.json", "other")] {
            let tokens = NewTokens {
                access_hash: token.into(),
                access_expires_at: soon,
                refresh_hash: format!("{token}-refresh"),
                refresh_expires_at: soon,
            };
            pg.open_grant(&allowed(client), &tokens).await.unwrap();
        }
        pg.ask("asked", &allowed(URL).request, soon).await.unwrap();
        pg.allow("asked", "code", &allowed(URL), soon).await.unwrap();

        pg.remove_extension(ws, admin, id).await.unwrap();
        assert!(pg.token_bearer("its").await.unwrap().is_none());
        assert!(pg.token_bearer("other").await.unwrap().is_some());
        assert!(pg.take_code("code").await.unwrap().is_none(), "a code on its way opens nothing");
        assert!(pg.extensions(ws).await.unwrap().is_empty());
    }

    #[sqlx::test]
    async fn removed_from_one_workspace_a_grant_goes_on_in_the_others(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0);
        let (two, there): (Uuid, Uuid) = sqlx::query_as(
            "WITH w AS (INSERT INTO workspaces (name, url_key) VALUES ('Two', 'two') RETURNING id)
             INSERT INTO workspace_members (workspace_id, user_id, role) SELECT id, $1, 'owner' FROM w
             RETURNING workspace_id, id",
        )
        .bind(admin.user.0)
        .fetch_one(&pg.0)
        .await
        .unwrap();
        let asks = manifest("1.0.0", &["read"]);
        let id = pg.add_extension(ws, admin.id, &asks, asks.scopes).await.unwrap();
        let soon = Utc::now().checked_add_signed(TimeDelta::hours(1)).unwrap();
        let allowed = Allowed {
            request: AuthRequest {
                client_id: URL.into(),
                client_name: "Shell".into(),
                client_site: None,
                redirect_uri: "https://shell.example/cb".into(),
                challenge: "c".into(),
                state: None,
                scopes: asks.scopes,
            },
            members: vec![admin.id, MemberId(there)],
            scopes: asks.scopes,
        };
        let tokens = NewTokens {
            access_hash: "a".into(),
            access_expires_at: soon,
            refresh_hash: "r".into(),
            refresh_expires_at: soon,
        };
        pg.open_grant(&allowed, &tokens).await.unwrap();
        pg.ask("asked", &allowed.request, soon).await.unwrap();
        pg.allow("asked", "code", &allowed, soon).await.unwrap();

        pg.remove_extension(ws, admin.id, id).await.unwrap();
        let left = pg.token_bearer("a").await.unwrap().unwrap().members;
        assert_eq!(left, [(WorkspaceId(two), MemberId(there))]);
        assert_eq!(pg.take_code("code").await.unwrap().unwrap().members, [MemberId(there)]);
    }
}
