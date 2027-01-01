use async_trait::async_trait;
use bento_domain::ports::{OAuthStore, Result, StoreError};
use bento_domain::{
    Allowed, AuthRequest, KeyBearer, MemberId, NewTokens, OAuthClient, OAuthGrant, OAuthGrantId, Scopes, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::api_keys::{BearerRow, bearer};
use crate::{Postgres, error, log};

type RequestRow = (String, String, Option<String>, String, String, Option<String>, Vec<String>);
type AllowedRow = (String, String, Option<String>, String, String, Option<String>, Vec<String>, Vec<Uuid>, Vec<String>);
type GrantRow = (Uuid, String, Option<String>, Vec<String>, Vec<String>, DateTime<Utc>, Option<DateTime<Utc>>);

const REQUEST: &str = "client_id, client_name, client_site, redirect_uri, challenge, state, asked";

fn request((client_id, client_name, client_site, redirect_uri, challenge, state, asked): RequestRow) -> AuthRequest {
    AuthRequest { client_id, client_name, client_site, redirect_uri, challenge, state, scopes: Scopes::of(&asked) }
}

async fn issue(tx: &mut PgConnection, grant: Uuid, tokens: &NewTokens) -> Result<()> {
    sqlx::query(
        "INSERT INTO oauth_tokens (token_hash, grant_id, kind, expires_at)
         VALUES ($1, $3, 'access', $2), ($4, $3, 'refresh', $5)",
    )
    .bind(&tokens.access_hash)
    .bind(tokens.access_expires_at)
    .bind(grant)
    .bind(&tokens.refresh_hash)
    .bind(tokens.refresh_expires_at)
    .execute(tx)
    .await
    .map_err(error)?;
    Ok(())
}

/// Written in each workspace the grant works in, by its person there or by no one: what one is told does not say there are
/// others.
async fn tell(tx: &mut PgConnection, grant: Uuid, by_them: bool, name: &str, payload: &Value) -> Result<()> {
    let members: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT workspace_id, member_id FROM oauth_grant_members WHERE grant_id = $1 ORDER BY workspace_id",
    )
    .bind(grant)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    for (workspace, member) in members {
        let by = by_them.then_some(MemberId(member));
        log::event(&mut *tx, WorkspaceId(workspace), by, name, ("oauth_grant", grant), payload).await?;
    }
    Ok(())
}

/// Takes a workspace out of the grants of a member, or of everyone's to a client: the others of a grant go on, and one
/// left with none ends. Returns those it was taken out of.
pub(crate) async fn leave(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    member: Option<MemberId>,
    client: Option<&str>,
) -> Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "WITH gone AS (
             DELETE FROM oauth_grant_members o USING oauth_grants g
             WHERE g.id = o.grant_id AND g.revoked_at IS NULL AND o.workspace_id = $1
               AND ($2::uuid IS NULL OR o.member_id = $2) AND ($3::text IS NULL OR g.client_id = $3)
             RETURNING o.grant_id),
         ended AS (
             UPDATE oauth_grants g SET revoked_at = now() FROM gone
             WHERE g.id = gone.grant_id AND NOT EXISTS (
                 SELECT 1 FROM oauth_grant_members o WHERE o.grant_id = g.id AND o.workspace_id <> $1))
         SELECT grant_id FROM gone",
    )
    .bind(workspace.0)
    .bind(member.map(|member| member.0))
    .bind(client)
    .fetch_all(tx)
    .await
    .map_err(error)
}

#[async_trait]
impl OAuthStore for Postgres {
    async fn register(&self, client: &OAuthClient) -> Result<()> {
        sqlx::query("INSERT INTO oauth_clients (id, name, site, redirect_uris) VALUES ($1, $2, $3, $4)")
            .bind(&client.id)
            .bind(&client.name)
            .bind(&client.site)
            .bind(&client.redirect_uris)
            .execute(self.everywhere())
            .await
            .map_err(error)?;
        Ok(())
    }

    async fn client(&self, id: &str) -> Result<Option<OAuthClient>> {
        let row: Option<(String, String, Option<String>, Vec<String>)> =
            sqlx::query_as("SELECT id, name, site, redirect_uris FROM oauth_clients WHERE id = $1")
                .bind(id)
                .fetch_optional(self.everywhere())
                .await
                .map_err(error)?;
        Ok(row.map(|(id, name, site, redirect_uris)| OAuthClient { id, name, site, redirect_uris }))
    }

    async fn ask(&self, token_hash: &str, asked: &AuthRequest, expires_at: DateTime<Utc>) -> Result<()> {
        sqlx::query(
            "WITH gone AS (DELETE FROM oauth_requests WHERE expires_at < now())
             INSERT INTO oauth_requests
                 (token_hash, client_id, client_name, client_site, redirect_uri, challenge, state, asked, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(token_hash)
        .bind(&asked.client_id)
        .bind(&asked.client_name)
        .bind(&asked.client_site)
        .bind(&asked.redirect_uri)
        .bind(&asked.challenge)
        .bind(&asked.state)
        .bind(asked.scopes.names())
        .bind(expires_at)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        Ok(())
    }

    async fn request(&self, token_hash: &str) -> Result<Option<AuthRequest>> {
        let row: Option<RequestRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {REQUEST} FROM oauth_requests WHERE token_hash = $1 AND expires_at > now() AND code_hash IS NULL"
        )))
        .bind(token_hash)
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        Ok(row.map(request))
    }

    async fn allow(
        &self,
        token_hash: &str,
        code_hash: &str,
        allowed: &Allowed,
        expires_at: DateTime<Utc>,
    ) -> Result<()> {
        let done = sqlx::query(
            "UPDATE oauth_requests SET code_hash = $2, member_ids = $3, scopes = $4, expires_at = $5
             WHERE token_hash = $1 AND expires_at > now() AND code_hash IS NULL",
        )
        .bind(token_hash)
        .bind(code_hash)
        .bind(allowed.members.iter().map(|member| member.0).collect::<Vec<_>>())
        .bind(allowed.scopes.names())
        .bind(expires_at)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        if done.rows_affected() == 0 { Err(StoreError::NotFound) } else { Ok(()) }
    }

    async fn deny(&self, token_hash: &str) -> Result<AuthRequest> {
        let row: Option<RequestRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "DELETE FROM oauth_requests WHERE token_hash = $1 AND expires_at > now() AND code_hash IS NULL
             RETURNING {REQUEST}"
        )))
        .bind(token_hash)
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        row.map(request).ok_or(StoreError::NotFound)
    }

    async fn take_code(&self, code_hash: &str) -> Result<Option<Allowed>> {
        let row: Option<AllowedRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "DELETE FROM oauth_requests WHERE code_hash = $1 AND expires_at > now()
             RETURNING {REQUEST}, member_ids, scopes"
        )))
        .bind(code_hash)
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        Ok(row.map(|(client_id, client_name, client_site, redirect_uri, challenge, state, asked, members, scopes)| {
            Allowed {
                request: request((client_id, client_name, client_site, redirect_uri, challenge, state, asked)),
                members: members.into_iter().map(MemberId).collect(),
                scopes: Scopes::of(&scopes),
            }
        }))
    }

    async fn open_grant(&self, allowed: &Allowed, tokens: &NewTokens) -> Result<OAuthGrantId> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let asked = &allowed.request;
        let id = OAuthGrantId::new().0;
        sqlx::query(
            "INSERT INTO oauth_grants (id, client_id, client_name, client_site, scopes) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(id)
        .bind(&asked.client_id)
        .bind(&asked.client_name)
        .bind(&asked.client_site)
        .bind(allowed.scopes.names())
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let members = sqlx::query(
            "INSERT INTO oauth_grant_members (grant_id, workspace_id, member_id)
             SELECT $1, workspace_id, id FROM workspace_members WHERE id = ANY($2) AND deactivated_at IS NULL",
        )
        .bind(id)
        .bind(allowed.members.iter().map(|member| member.0).collect::<Vec<_>>())
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        if members.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        issue(&mut tx, id, tokens).await?;
        let payload = json!({ "client": asked.client_id, "name": asked.client_name, "scopes": allowed.scopes.names() });
        tell(&mut tx, id, true, "oauth_grant.created", &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(OAuthGrantId(id))
    }

    async fn refresh(&self, client_id: &str, refresh_hash: &str, tokens: &NewTokens) -> Result<Scopes> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        // Locked: of two trades at once, the second finds it used.
        let found: Option<(Uuid, bool, Vec<String>)> = sqlx::query_as(
            "SELECT g.id, t.used_at IS NOT NULL, g.scopes
             FROM oauth_tokens t JOIN oauth_grants g ON g.id = t.grant_id
             WHERE t.token_hash = $1 AND t.kind = 'refresh' AND t.expires_at > now() AND g.client_id = $2
               AND g.revoked_at IS NULL AND EXISTS (
                   SELECT 1 FROM oauth_grant_members o JOIN workspace_members m ON m.id = o.member_id
                   WHERE o.grant_id = g.id AND m.deactivated_at IS NULL)
             FOR UPDATE OF t",
        )
        .bind(refresh_hash)
        .bind(client_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let (grant, used, scopes) = found.ok_or(StoreError::NotFound)?;
        if used {
            // Someone else has a copy of it: whoever holds the new one may be them.
            sqlx::query("UPDATE oauth_grants SET revoked_at = now() WHERE id = $1")
                .bind(grant)
                .execute(&mut *tx)
                .await
                .map_err(error)?;
            let payload = json!({ "why": "a refresh token was used twice" });
            tell(&mut tx, grant, false, "oauth_grant.revoked", &payload).await?;
            tx.commit().await.map_err(error)?;
            return Err(StoreError::Invalid("reused".into()));
        }
        sqlx::query("UPDATE oauth_tokens SET used_at = now() WHERE token_hash = $1")
            .bind(refresh_hash)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query("DELETE FROM oauth_tokens WHERE grant_id = $1 AND expires_at < now()")
            .bind(grant)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        issue(&mut tx, grant, tokens).await?;
        tx.commit().await.map_err(error)?;
        Ok(Scopes::of(&scopes))
    }

    async fn token_bearer(&self, access_hash: &str) -> Result<Option<KeyBearer>> {
        // Once a minute at most, so that reading does not write each time.
        let rows: Vec<BearerRow> = sqlx::query_as(
            "WITH g AS (
                 SELECT g.id, m.workspace_id, g.scopes, g.client_name, m.id AS member_id, m.user_id, m.name
                 FROM oauth_tokens t JOIN oauth_grants g ON g.id = t.grant_id
                 JOIN oauth_grant_members o ON o.grant_id = g.id JOIN workspace_members m ON m.id = o.member_id
                 WHERE t.token_hash = $1 AND t.kind = 'access' AND t.expires_at > now() AND g.revoked_at IS NULL
                   AND m.deactivated_at IS NULL),
             used AS (
                 UPDATE oauth_grants a SET last_used_at = now() FROM g
                 WHERE a.id = g.id AND (a.last_used_at IS NULL OR a.last_used_at < now() - interval '1 minute'))
             SELECT g.member_id, coalesce(u.name, g.name), u.id, u.email, u.current_workspace_id, u.is_admin,
                    u.avatar_key, u.email_notifications, u.language, g.workspace_id, g.scopes, g.client_name
             FROM g LEFT JOIN users u ON u.id = g.user_id ORDER BY g.workspace_id",
        )
        .bind(access_hash)
        .fetch_all(self.everywhere())
        .await
        .map_err(error)?;
        // A row per workspace, the same but for it and its member.
        Ok(rows.into_iter().map(bearer).reduce(|mut all, one| {
            all.members.extend(one.members);
            all
        }))
    }

    async fn grants(&self, workspace: WorkspaceId, member: MemberId) -> Result<Vec<OAuthGrant>> {
        // Everywhere: a grant tells the other workspaces it covers.
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let rows: Vec<GrantRow> = sqlx::query_as(
            "SELECT g.id, g.client_name, g.client_site,
                    ARRAY(SELECT w.name FROM oauth_grant_members a JOIN workspaces w ON w.id = a.workspace_id
                          WHERE a.grant_id = g.id AND a.workspace_id <> $1 ORDER BY lower(w.name), w.id),
                    g.scopes, g.created_at, g.last_used_at
             FROM oauth_grants g JOIN oauth_grant_members o ON o.grant_id = g.id
             WHERE o.workspace_id = $1 AND o.member_id = $2 AND g.revoked_at IS NULL ORDER BY g.id DESC",
        )
        .bind(workspace.0)
        .bind(member.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let grant = |(id, client_name, client_site, others, scopes, created_at, last_used_at): GrantRow| OAuthGrant {
            id: OAuthGrantId(id),
            client_name,
            client_site,
            others,
            scopes: Scopes::of(&scopes),
            created_at,
            last_used_at,
        };
        Ok(rows.into_iter().map(grant).collect())
    }

    async fn revoke_grant(&self, workspace: WorkspaceId, member: MemberId, grant: OAuthGrantId) -> Result<()> {
        // Everywhere: a grant ends in all the workspaces it covers.
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let name: String = sqlx::query_scalar(
            "UPDATE oauth_grants SET revoked_at = now()
             WHERE id = $3 AND revoked_at IS NULL AND EXISTS (
                 SELECT 1 FROM oauth_grant_members WHERE grant_id = $3 AND workspace_id = $1 AND member_id = $2)
             RETURNING client_name",
        )
        .bind(workspace.0)
        .bind(member.0)
        .bind(grant.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "name": name });
        tell(&mut tx, grant.0, true, "oauth_grant.revoked", &payload).await?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::MemberStore;
    use chrono::TimeDelta;
    use sqlx::PgPool;

    use super::*;
    use crate::members::enter;
    use crate::schema_tests::{first_workspace, new_user};

    fn asked() -> AuthRequest {
        AuthRequest {
            client_id: "https://app.example/client.json".into(),
            client_name: "App".into(),
            client_site: Some("https://app.example".into()),
            redirect_uri: "http://127.0.0.1:3000/cb".into(),
            challenge: "c".into(),
            state: Some("s".into()),
            scopes: Scopes { read: true, sessions: true, review: true, write: false },
        }
    }

    fn tokens(n: u8) -> NewTokens {
        let later = Utc::now().checked_add_signed(TimeDelta::hours(1)).unwrap();
        NewTokens {
            access_hash: format!("a{n}"),
            access_expires_at: later,
            refresh_hash: format!("r{n}"),
            refresh_expires_at: later,
        }
    }

    #[sqlx::test]
    async fn a_request_is_allowed_once_then_its_tokens_rotate(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let ann = pg.members(workspace).await.unwrap().remove(0);
        let client = OAuthClient {
            id: "c1".into(),
            name: "Cli".into(),
            site: None,
            redirect_uris: vec!["http://localhost/cb".into()],
        };
        pg.register(&client).await.unwrap();
        assert_eq!(pg.client("c1").await.unwrap(), Some(client));
        assert_eq!(pg.client("c2").await.unwrap(), None);

        let later = Utc::now().checked_add_signed(TimeDelta::minutes(10)).unwrap();
        pg.ask("q1", &asked(), later).await.unwrap();
        assert_eq!(pg.request("q1").await.unwrap(), Some(asked()));
        let allowed = Allowed { request: asked(), members: vec![ann.id], scopes: asked().scopes };
        pg.allow("q1", "code", &allowed, later).await.unwrap();
        assert_eq!(pg.request("q1").await.unwrap(), None, "answered");
        assert!(matches!(pg.allow("q1", "code2", &allowed, later).await, Err(StoreError::NotFound)));
        assert!(matches!(pg.deny("q1").await, Err(StoreError::NotFound)));
        assert_eq!(pg.take_code("code").await.unwrap(), Some(allowed.clone()));
        assert_eq!(pg.take_code("code").await.unwrap(), None, "once");

        let grant = pg.open_grant(&allowed, &tokens(1)).await.unwrap();
        let bearer = pg.token_bearer("a1").await.unwrap().unwrap();
        assert_eq!((bearer.members, bearer.scopes), (vec![(workspace, ann.id)], asked().scopes));
        assert_eq!(bearer.client.as_deref(), Some("App"));
        assert!(pg.token_bearer("r1").await.unwrap().is_none(), "a refresh token is not an access token");
        assert!(pg.grants(workspace, ann.id).await.unwrap()[0].last_used_at.is_some());

        assert!(matches!(pg.refresh("other", "r1", &tokens(2)).await, Err(StoreError::NotFound)));
        assert_eq!(pg.refresh(&asked().client_id, "r1", &tokens(2)).await.unwrap(), asked().scopes);
        assert!(pg.token_bearer("a2").await.unwrap().is_some());
        assert!(matches!(pg.refresh(&asked().client_id, "r1", &tokens(3)).await, Err(StoreError::Invalid(_))));
        assert!(pg.token_bearer("a2").await.unwrap().is_none(), "a reused refresh token revokes the grant");
        assert!(matches!(pg.refresh(&asked().client_id, "r2", &tokens(3)).await, Err(StoreError::NotFound)));
        assert!(pg.grants(workspace, ann.id).await.unwrap().is_empty());
        assert!(matches!(pg.revoke_grant(workspace, ann.id, grant).await, Err(StoreError::NotFound)));

        pg.ask("q2", &asked(), later).await.unwrap();
        assert_eq!(pg.deny("q2").await.unwrap(), asked());
        assert_eq!(pg.request("q2").await.unwrap(), None);
        pg.ask("q3", &asked(), Utc::now().checked_sub_signed(TimeDelta::minutes(1)).unwrap()).await.unwrap();
        assert_eq!(pg.request("q3").await.unwrap(), None, "too old");
    }

    #[sqlx::test]
    async fn a_grant_stops_when_revoked_or_its_member_leaves(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let (ann, bob) = (pg.members(workspace).await.unwrap().remove(0), new_user(&pg, "bob@b.c").await);
        let mut tx = pg.0.begin().await.unwrap();
        enter(&mut tx, workspace, bob, "member", &[], json!({})).await.unwrap();
        tx.commit().await.unwrap();
        let bob = pg.members(workspace).await.unwrap().into_iter().find(|m| m.user == bob).unwrap().id;
        let grant = |member| Allowed { request: asked(), members: vec![member], scopes: Scopes::key(true) };

        let anns = pg.open_grant(&grant(ann.id), &tokens(1)).await.unwrap();
        pg.open_grant(&grant(bob), &tokens(2)).await.unwrap();
        assert!(matches!(pg.revoke_grant(workspace, bob, anns).await, Err(StoreError::NotFound)), "not his");
        pg.revoke_grant(workspace, ann.id, anns).await.unwrap();
        assert!(pg.token_bearer("a1").await.unwrap().is_none());
        assert!(pg.token_bearer("a2").await.unwrap().unwrap().scopes.write);

        pg.remove(workspace, ann.id, bob).await.unwrap();
        assert!(pg.token_bearer("a2").await.unwrap().is_none());
        assert!(matches!(pg.refresh(&asked().client_id, "r2", &tokens(3)).await, Err(StoreError::NotFound)));
        let names: Vec<String> =
            sqlx::query_scalar("SELECT name FROM events WHERE subject_kind = 'oauth_grant' ORDER BY id")
                .fetch_all(&pg.0)
                .await
                .unwrap();
        assert_eq!(names, ["oauth_grant.created", "oauth_grant.created", "oauth_grant.revoked"]);
    }

    /// Two workspaces bob is in, and who he is in each.
    async fn two_workspaces(pg: &Postgres) -> [(WorkspaceId, MemberId); 2] {
        let one = first_workspace(pg).await;
        let bob = new_user(pg, "bob@b.c").await;
        let two: Uuid = sqlx::query_scalar("INSERT INTO workspaces (name, url_key) VALUES ('Two', 'two') RETURNING id")
            .fetch_one(&pg.0)
            .await
            .unwrap();
        let mut found = Vec::new();
        for workspace in [one, WorkspaceId(two)] {
            let mut tx = pg.0.begin().await.unwrap();
            enter(&mut tx, workspace, bob, "member", &[], json!({})).await.unwrap();
            tx.commit().await.unwrap();
            let member = pg.members(workspace).await.unwrap().into_iter().find(|m| m.user == bob).unwrap().id;
            found.push((workspace, member));
        }
        [found[0], found[1]]
    }

    async fn told(pg: &Postgres, name: &str) -> Vec<Uuid> {
        sqlx::query_scalar("SELECT workspace_id FROM events WHERE name = $1 ORDER BY workspace_id")
            .bind(name)
            .fetch_all(&pg.0)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn a_grant_of_several_workspaces_loses_the_one_they_leave_and_ends_in_all_when_revoked(pool: PgPool) {
        let pg = Postgres(pool);
        let [(one, in_one), (two, in_two)] = two_workspaces(&pg).await;
        let mut both = vec![one.0, two.0];
        both.sort();
        let allowed = Allowed { request: asked(), members: vec![in_one, in_two], scopes: Scopes::key(true) };
        let later = Utc::now().checked_add_signed(TimeDelta::minutes(10)).unwrap();
        pg.ask("q", &asked(), later).await.unwrap();
        pg.allow("q", "code", &allowed, later).await.unwrap();
        assert_eq!(pg.take_code("code").await.unwrap(), Some(allowed.clone()));

        let id = pg.open_grant(&allowed, &tokens(1)).await.unwrap();
        assert_eq!(told(&pg, "oauth_grant.created").await, both, "each has it in its history");
        let bearer = pg.token_bearer("a1").await.unwrap().unwrap();
        assert_eq!((bearer.member(one), bearer.member(two)), (Some(in_one), Some(in_two)));
        assert_eq!(bearer.member(WorkspaceId::new()), None);
        assert_eq!(pg.grants(one, in_one).await.unwrap()[0].others, ["Two"]);
        assert_eq!(pg.grants(two, in_two).await.unwrap()[0].id, id);
        assert!(matches!(pg.revoke_grant(one, in_two, id).await, Err(StoreError::NotFound)), "not who he is there");

        pg.refresh(&asked().client_id, "r1", &tokens(2)).await.unwrap();
        assert_eq!(pg.token_bearer("a2").await.unwrap().unwrap().members.len(), 2, "the same ones");

        let ann = pg.members(one).await.unwrap().into_iter().find(|m| m.id != in_one).unwrap().id;
        pg.remove(one, ann, in_one).await.unwrap();
        assert_eq!(pg.token_bearer("a2").await.unwrap().unwrap().members, [(two, in_two)]);
        assert!(pg.grants(two, in_two).await.unwrap()[0].others.is_empty());
        pg.refresh(&asked().client_id, "r2", &tokens(3)).await.unwrap();
        // Back in: only connecting again gives it back.
        let user = pg.members(two).await.unwrap()[0].user;
        let mut tx = pg.0.begin().await.unwrap();
        enter(&mut tx, one, user, "member", &[], json!({})).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(pg.token_bearer("a3").await.unwrap().unwrap().members, [(two, in_two)]);

        // Who left one before the code is traded gets the others.
        let back = pg.members(one).await.unwrap().into_iter().find(|m| m.user == user).unwrap().id;
        let again = Allowed { members: vec![back, in_two], ..allowed.clone() };
        let id = pg.open_grant(&again, &tokens(4)).await.unwrap();
        pg.revoke_grant(two, in_two, id).await.unwrap();
        assert!(pg.token_bearer("a4").await.unwrap().is_none(), "in both");
        assert!(matches!(pg.refresh(&asked().client_id, "r4", &tokens(5)).await, Err(StoreError::NotFound)));
        assert_eq!(told(&pg, "oauth_grant.revoked").await, both);
        pg.remove(one, ann, back).await.unwrap();
        pg.open_grant(&again, &tokens(6)).await.unwrap();
        assert_eq!(pg.token_bearer("a6").await.unwrap().unwrap().members, [(two, in_two)]);
        let gone = Allowed { members: vec![back], ..allowed };
        assert!(matches!(pg.open_grant(&gone, &tokens(7)).await, Err(StoreError::NotFound)));
    }

    #[sqlx::test(migrations = false)]
    async fn a_grant_and_a_code_from_before_keep_their_one_workspace(pool: PgPool) {
        let migrations = sqlx::migrate!();
        migrations.run_to(51, &pool).await.unwrap();
        let pg = Postgres(pool);
        let workspace = crate::schema_tests::old_workspace(&pg).await;
        // Straight on the pool: the role of a workspace only comes with a later migration.
        let ann = sqlx::query_scalar("SELECT id FROM workspace_members").fetch_one(&pg.0).await.map(MemberId).unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "INSERT INTO oauth_grants (id, workspace_id, member_id, client_id, client_name, scopes)
                 VALUES ('{id}', '{ws}', '{ann}', 'c', 'App', '{{read,write}}');
             INSERT INTO oauth_tokens (token_hash, grant_id, kind, expires_at)
                 VALUES ('a1', '{id}', 'access', now() + interval '1 hour'),
                        ('r1', '{id}', 'refresh', now() + interval '1 hour');
             INSERT INTO oauth_requests (token_hash, client_id, client_name, redirect_uri, challenge, expires_at)
                 VALUES ('open', 'c', 'App', 'http://localhost/cb', 'c', now() + interval '1 hour');
             INSERT INTO oauth_requests (token_hash, client_id, client_name, redirect_uri, challenge, expires_at,
                                         code_hash, workspace_id, member_id, scopes)
                 VALUES ('done', 'c', 'App', 'http://localhost/cb', 'c', now() + interval '1 hour',
                         'code', '{ws}', '{ann}', '{{read}}');",
            id = Uuid::now_v7(),
            ws = workspace.0,
            ann = ann.0,
        )))
        .execute(&pg.0)
        .await
        .unwrap();
        migrations.run(&pg.0).await.unwrap();

        let bearer = pg.token_bearer("a1").await.unwrap().unwrap();
        assert_eq!((bearer.members, bearer.scopes), (vec![(workspace, ann)], Scopes::key(true)));
        assert_eq!(pg.refresh("c", "r1", &tokens(2)).await.unwrap(), Scopes::key(true));
        let listed = pg.grants(workspace, ann).await.unwrap().remove(0);
        assert!(listed.others.is_empty());
        assert!(pg.request("open").await.unwrap().is_some());
        assert_eq!(pg.take_code("code").await.unwrap().unwrap().members, [ann]);
        pg.revoke_grant(workspace, ann, listed.id).await.unwrap();
        assert!(pg.token_bearer("a2").await.unwrap().is_none());
    }
}
