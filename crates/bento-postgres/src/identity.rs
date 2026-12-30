use async_trait::async_trait;
use bento_domain::ports::{IdentityStore, Result, StoreError};
use bento_domain::{
    ExternalIdentity, IdentityProvider, IdentityProviderDetails, IdentityProviderId, UserId, WorkspaceId,
};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, error, log, members};

/// Written when a provider changes: never its secret, only whether there is a new one.
async fn told(
    tx: &mut PgConnection,
    by: UserId,
    name: &str,
    id: IdentityProviderId,
    details: &IdentityProviderDetails,
) -> Result<()> {
    let payload = json!({
        "by": by.0,
        "name": details.name,
        "issuer": details.issuer,
        "link_by_email": details.link_by_email,
        "create_accounts": details.create_accounts,
        "workspace": details.workspace.map(|id| id.0),
        "role": details.role.as_str(),
        "password_off": details.password_off,
    });
    log::event(tx, None::<WorkspaceId>, None, name, ("identity_provider", id.0), &payload).await
}

/// Before a provider's word links this account: if nobody proved its email yet, whoever made it may not be the one the
/// provider knows, so every way in they left is closed. An instance admin is made by who runs the server, and keeps theirs.
async fn shut_out(tx: &mut PgConnection, user: Uuid) -> Result<()> {
    let unproven = sqlx::query(
        "UPDATE users SET password_hash = NULL, email_confirmed = TRUE WHERE id = $1 AND NOT email_confirmed AND NOT is_admin",
    )
    .bind(user)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if unproven.rows_affected() == 0 {
        return Ok(());
    }
    for close in [
        "DELETE FROM sessions WHERE user_id = $1",
        "UPDATE api_keys SET revoked_at = now()
         WHERE revoked_at IS NULL AND member_id IN (SELECT id FROM workspace_members WHERE user_id = $1)",
        "DELETE FROM oauth_requests
         WHERE member_ids && ARRAY(SELECT id FROM workspace_members WHERE user_id = $1)",
        "UPDATE oauth_grants SET revoked_at = now()
         WHERE revoked_at IS NULL AND id IN (SELECT o.grant_id FROM oauth_grant_members o
                                             JOIN workspace_members m ON m.id = o.member_id WHERE m.user_id = $1)",
    ] {
        sqlx::query(close).bind(user).execute(&mut *tx).await.map_err(error)?;
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct ProviderRow {
    id: Uuid,
    name: String,
    issuer: String,
    client_id: String,
    client_secret: String,
    link_by_email: bool,
    create_accounts: bool,
    workspace_id: Option<Uuid>,
    workspace_name: Option<String>,
    role: String,
    password_off: bool,
}

#[async_trait]
impl IdentityStore for Postgres {
    async fn providers(&self) -> Result<Vec<IdentityProvider>> {
        let rows: Vec<ProviderRow> = sqlx::query_as(
            "SELECT p.id, p.name, issuer, client_id, client_secret, link_by_email, create_accounts, workspace_id,
                    w.name AS workspace_name, role, password_off
             FROM identity_providers p LEFT JOIN workspaces w ON w.id = p.workspace_id
             ORDER BY p.created_at, p.id",
        )
        .fetch_all(self.everywhere())
        .await
        .map_err(error)?;
        rows.into_iter()
            .map(|row| {
                Ok(IdentityProvider {
                    id: IdentityProviderId(row.id),
                    workspace_name: row.workspace_name,
                    details: IdentityProviderDetails {
                        name: row.name,
                        issuer: row.issuer,
                        client_id: row.client_id,
                        client_secret: row.client_secret,
                        link_by_email: row.link_by_email,
                        create_accounts: row.create_accounts,
                        workspace: row.workspace_id.map(WorkspaceId),
                        role: members::role(&row.role)?,
                        password_off: row.password_off,
                    },
                })
            })
            .collect()
    }

    async fn add_provider(&self, by: UserId, details: &IdentityProviderDetails) -> Result<IdentityProviderId> {
        let id = IdentityProviderId::new();
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        sqlx::query(
            "INSERT INTO identity_providers (id, name, issuer, client_id, client_secret, link_by_email,
                                             create_accounts, workspace_id, role, password_off)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(id.0)
        .bind(&details.name)
        .bind(&details.issuer)
        .bind(&details.client_id)
        .bind(&details.client_secret)
        .bind(details.link_by_email)
        .bind(details.create_accounts)
        .bind(details.workspace.map(|id| id.0))
        .bind(details.role.as_str())
        .bind(details.password_off)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        told(&mut tx, by, "identity_provider.created", id, details).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn change_provider(
        &self,
        by: UserId,
        id: IdentityProviderId,
        details: &IdentityProviderDetails,
    ) -> Result<()> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let changed = sqlx::query(
            "UPDATE identity_providers
             SET name = $2, issuer = $3, client_id = $4, client_secret = $5, link_by_email = $6, create_accounts = $7,
                 workspace_id = $8, role = $9, password_off = $10
             WHERE id = $1",
        )
        .bind(id.0)
        .bind(&details.name)
        .bind(&details.issuer)
        .bind(&details.client_id)
        .bind(&details.client_secret)
        .bind(details.link_by_email)
        .bind(details.create_accounts)
        .bind(details.workspace.map(|id| id.0))
        .bind(details.role.as_str())
        .bind(details.password_off)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        if changed.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        told(&mut tx, by, "identity_provider.changed", id, details).await?;
        tx.commit().await.map_err(error)
    }

    async fn remove_provider(&self, by: UserId, id: IdentityProviderId) -> Result<()> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let (name, issuer): (String, String) =
            sqlx::query_as("DELETE FROM identity_providers WHERE id = $1 RETURNING name, issuer")
                .bind(id.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        let payload = json!({ "by": by.0, "name": name, "issuer": issuer });
        let subject = ("identity_provider", id.0);
        log::event(&mut tx, None::<WorkspaceId>, None, "identity_provider.deleted", subject, &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn sign_in_with(&self, provider: IdentityProviderId, who: &ExternalIdentity) -> Result<UserId> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let (issuer, link, create, workspace, role): (String, bool, bool, Option<Uuid>, String) = sqlx::query_as(
            "SELECT issuer, link_by_email, create_accounts, workspace_id, role FROM identity_providers WHERE id = $1",
        )
        .bind(provider.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let known: Option<Uuid> =
            sqlx::query_scalar("SELECT user_id FROM linked_identities WHERE issuer = $1 AND subject = $2")
                .bind(&issuer)
                .bind(&who.subject)
                .fetch_optional(&mut *tx)
                .await
                .map_err(error)?;
        let payload = json!({ "provider": provider.0, "issuer": issuer });
        let user = match known {
            Some(user) => user,
            None => {
                let email = who.email.as_ref().ok_or_else(|| StoreError::Invalid("email".into()))?;
                let theirs: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
                    .bind(email)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(error)?;
                let user: Uuid = match theirs {
                    Some(user) if link => {
                        shut_out(&mut tx, user).await?;
                        user
                    }
                    Some(_) => return Err(StoreError::Conflict("email".into())),
                    None if create => sqlx::query_scalar(
                        "INSERT INTO users (email, name, email_confirmed) VALUES ($1, $2, TRUE) RETURNING id",
                    )
                    .bind(email)
                    .bind(&who.name)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(error)?,
                    None => return Err(StoreError::NotFound),
                };
                sqlx::query("INSERT INTO linked_identities (issuer, subject, user_id) VALUES ($1, $2, $3)")
                    .bind(&issuer)
                    .bind(&who.subject)
                    .bind(user)
                    .execute(&mut *tx)
                    .await
                    .map_err(error)?;
                let name = if theirs.is_some() { "account.linked" } else { "account.created" };
                log::event(&mut tx, None::<WorkspaceId>, None, name, ("user", user), &payload).await?;
                if let (None, Some(workspace)) = (theirs, workspace.map(WorkspaceId)) {
                    members::lock(&mut tx, workspace).await?;
                    let joined = json!({ "role": role, "identity_provider": provider.0 });
                    members::enter(&mut tx, workspace, UserId(user), &role, &[], joined).await?;
                }
                user
            }
        };
        log::event(&mut tx, None::<WorkspaceId>, None, "account.signed_in", ("user", user), &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(UserId(user))
    }

    async fn keep_code(&self, code_hash: &str, user: UserId, challenge: &str) -> Result<()> {
        sqlx::query("DELETE FROM sign_in_codes WHERE expires_at < now()")
            .execute(self.everywhere())
            .await
            .map_err(error)?;
        sqlx::query(
            "INSERT INTO sign_in_codes (code_hash, user_id, challenge, expires_at) \
             VALUES ($1, $2, $3, now() + interval '1 minute')",
        )
        .bind(code_hash)
        .bind(user.0)
        .bind(challenge)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        Ok(())
    }

    async fn take_code(&self, code_hash: &str, challenge: &str) -> Result<UserId> {
        let taken: Option<(Uuid, bool)> = sqlx::query_as(
            "DELETE FROM sign_in_codes WHERE code_hash = $1 RETURNING user_id, challenge = $2 AND expires_at > now()",
        )
        .bind(code_hash)
        .bind(challenge)
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        taken.filter(|(_, good)| *good).map(|(user, _)| UserId(user)).ok_or(StoreError::NotFound)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{AccountStore, ApiKeyStore, MemberStore, WorkspaceStore};
    use bento_domain::{NewApiKey, NewInvitation, Role};
    use chrono::{TimeDelta, Utc};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::{first_workspace, new_user};

    fn details() -> IdentityProviderDetails {
        IdentityProviderDetails {
            name: "Keycloak".into(),
            issuer: "https://id.b.c".into(),
            client_id: "bento".into(),
            client_secret: "hush".into(),
            link_by_email: false,
            create_accounts: false,
            workspace: None,
            role: Role::Member,
            password_off: false,
        }
    }

    fn who(subject: &str, email: Option<&str>) -> ExternalIdentity {
        ExternalIdentity { subject: subject.into(), email: email.map(Into::into), name: "Ann".into() }
    }

    async fn events(pg: &Postgres) -> Vec<String> {
        sqlx::query_scalar("SELECT name FROM events WHERE workspace_id IS NULL ORDER BY id")
            .fetch_all(&pg.0)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn an_email_opens_an_account_only_when_allowed(pool: PgPool) {
        let pg = Postgres(pool);
        let ann = new_user(&pg, "ann@b.c").await;
        let id = pg.add_provider(ann, &details()).await.unwrap();
        let first = who("1", Some("ann@b.c"));
        assert!(matches!(pg.sign_in_with(id, &first).await, Err(StoreError::Conflict(_))));
        assert!(matches!(pg.sign_in_with(id, &who("2", Some("new@b.c"))).await, Err(StoreError::NotFound)));

        let linking = IdentityProviderDetails { link_by_email: true, ..details() };
        pg.change_provider(ann, id, &linking).await.unwrap();
        assert!(matches!(pg.sign_in_with(id, &who("1", None)).await, Err(StoreError::Invalid(_))), "not verified");
        assert_eq!(pg.sign_in_with(id, &first).await.unwrap(), ann);
        // From here the subject decides, whatever the email becomes and whatever the settings are.
        pg.change_provider(ann, id, &details()).await.unwrap();
        assert_eq!(pg.sign_in_with(id, &who("1", None)).await.unwrap(), ann);
        // Their email given to someone else at the provider opens nothing.
        pg.change_provider(ann, id, &linking).await.unwrap();
        assert!(matches!(pg.sign_in_with(id, &who("3", Some("ann@b.c"))).await, Err(StoreError::Conflict(_))));
        // Refused sign-ins left nothing behind.
        let names = events(&pg).await;
        assert_eq!(names.iter().filter(|n| *n == "account.signed_in").count(), 2, "{names:?}");
        assert_eq!(names.iter().filter(|n| *n == "account.linked").count(), 1, "{names:?}");

        // Another issuer does not know them, even with the same subject.
        let other = IdentityProviderDetails { issuer: "https://else.b.c".into(), ..details() };
        let other = pg.add_provider(ann, &other).await.unwrap();
        assert!(matches!(pg.sign_in_with(other, &who("1", None)).await, Err(StoreError::Invalid(_))));
        // The link outlives the provider.
        pg.remove_provider(ann, id).await.unwrap();
        assert!(matches!(pg.remove_provider(ann, id).await, Err(StoreError::NotFound)));
        let back = pg.add_provider(ann, &details()).await.unwrap();
        assert_eq!(pg.sign_in_with(back, &who("1", None)).await.unwrap(), ann);
    }

    /// Who invites is given the link, and may make the account of anyone with it.
    #[sqlx::test]
    async fn linking_an_account_nobody_proved_theirs_shuts_out_who_made_it(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.credentials("a@b.c").await.unwrap().unwrap().user;
        let by = pg.of(admin).await.unwrap()[0].member;
        let linking = IdentityProviderDetails { link_by_email: true, ..details() };
        let id = pg.add_provider(admin, &linking).await.unwrap();
        let soon = Utc::now().checked_add_signed(TimeDelta::days(1)).unwrap();
        let invitation = NewInvitation {
            email: "ceo@b.c".into(),
            role: Role::Member,
            teams: Vec::new(),
            token_hash: "invited".into(),
            expires_at: soon,
        };
        pg.invite(ws, by, &invitation).await.unwrap();
        let made = pg.sign_up("invited", "Ceo", "chosen by who invited").await.unwrap();
        pg.open_session("squat", made, soon).await.unwrap();
        let member = pg.of(made).await.unwrap()[0].member;
        let key = NewApiKey { name: "CI".into(), writes: true, token_hash: "key".into(), expires_at: None };
        pg.add_key(ws, member, &key).await.unwrap();
        sqlx::query(
            "WITH g AS (INSERT INTO oauth_grants (id, client_id, client_name, scopes)
                        VALUES (gen_random_uuid(), 'c', 'C', '{read}') RETURNING id)
             INSERT INTO oauth_grant_members (grant_id, workspace_id, member_id) SELECT id, $1, $2 FROM g",
        )
        .bind(ws.0)
        .bind(member.0)
        .execute(&pg.0)
        .await
        .unwrap();

        assert_eq!(pg.sign_in_with(id, &who("1", Some("ceo@b.c"))).await.unwrap(), made);
        assert!(pg.credentials("ceo@b.c").await.unwrap().is_none(), "the password is gone");
        assert!(pg.session_user("squat").await.unwrap().is_none(), "and the session");
        for left in ["api_keys", "oauth_grants"] {
            let left = format!("SELECT count(*) FROM {left} WHERE revoked_at IS NULL");
            let left: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(left)).fetch_one(&pg.0).await.unwrap();
            assert_eq!(left, 0);
        }

        // One whose email is known to be theirs keeps everything.
        pg.open_session("mine", admin, soon).await.unwrap();
        assert_eq!(pg.sign_in_with(id, &who("2", Some("a@b.c"))).await.unwrap(), admin);
        assert!(pg.session_user("mine").await.unwrap().is_some() && pg.credentials("a@b.c").await.unwrap().is_some());
    }

    #[sqlx::test]
    async fn a_new_account_joins_the_workspace_of_the_provider(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.credentials("a@b.c").await.unwrap().unwrap().user;
        let creating = IdentityProviderDetails { create_accounts: true, workspace: Some(ws), ..details() };
        let id = pg.add_provider(admin, &creating).await.unwrap();
        assert_eq!(pg.providers().await.unwrap()[0].details, creating);
        assert!(pg.providers().await.unwrap()[0].workspace_name.is_some());
        let user = pg.sign_in_with(id, &who("1", Some("new@b.c"))).await.unwrap();
        let list = pg.of(user).await.unwrap();
        assert_eq!((list.len(), list[0].id, list[0].role), (1, ws, Role::Member));
        let teams: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM team_members t JOIN workspace_members m ON m.id = t.member_id WHERE m.user_id = $1",
        )
        .bind(user.0)
        .fetch_one(&pg.0)
        .await
        .unwrap();
        assert_eq!(teams, 1, "the open team");
        assert!(pg.credentials("new@b.c").await.unwrap().is_none(), "no password");
        // Signing in again does not put them back in a workspace they were taken out of.
        pg.remove(ws, pg.of(admin).await.unwrap()[0].member, list[0].member).await.unwrap();
        assert_eq!(pg.sign_in_with(id, &who("1", Some("new@b.c"))).await.unwrap(), user);
        assert!(pg.of(user).await.unwrap().is_empty());
        assert!(events(&pg).await.contains(&"account.created".to_owned()));
    }

    #[sqlx::test]
    async fn a_provider_turns_off_the_passwords_of_its_accounts(pool: PgPool) {
        let pg = Postgres(pool);
        first_workspace(&pg).await;
        let admin = pg.credentials("a@b.c").await.unwrap().unwrap().user;
        let [ann, _bob] = [new_user(&pg, "ann@b.c").await, new_user(&pg, "bob@b.c").await];
        let strict = IdentityProviderDetails { link_by_email: true, password_off: true, ..details() };
        let id = pg.add_provider(admin, &strict).await.unwrap();
        assert!(pg.credentials("ann@b.c").await.unwrap().is_some(), "not linked yet");
        pg.sign_in_with(id, &who("1", Some("ann@b.c"))).await.unwrap();
        pg.sign_in_with(id, &who("2", Some("a@b.c"))).await.unwrap();
        assert!(pg.credentials("ann@b.c").await.unwrap().is_none());
        assert_eq!(pg.ask_reset("ann@b.c", "link").await.unwrap(), None, "no password to reset either");
        assert!(pg.credentials("bob@b.c").await.unwrap().is_some());
        sqlx::query("UPDATE users SET is_admin = (id = $1)").bind(admin.0).execute(&pg.0).await.unwrap();
        assert!(pg.credentials("a@b.c").await.unwrap().is_some(), "an instance admin keeps a way in");
        pg.remove_provider(admin, id).await.unwrap();
        assert_eq!(pg.credentials("ann@b.c").await.unwrap().unwrap().user, ann);
    }

    #[sqlx::test]
    async fn a_code_works_once_for_who_has_its_secret_and_not_for_long(pool: PgPool) {
        let pg = Postgres(pool);
        let ann = new_user(&pg, "ann@b.c").await;
        pg.keep_code("one", ann, "hers").await.unwrap();
        assert_eq!(pg.take_code("one", "hers").await.unwrap(), ann);
        assert!(matches!(pg.take_code("one", "hers").await, Err(StoreError::NotFound)), "used");
        pg.keep_code("two", ann, "hers").await.unwrap();
        assert!(matches!(pg.take_code("two", "other").await, Err(StoreError::NotFound)));
        assert!(matches!(pg.take_code("two", "hers").await, Err(StoreError::NotFound)), "one try");
        for code in ["old", "older"] {
            pg.keep_code(code, ann, "hers").await.unwrap();
        }
        sqlx::query("UPDATE sign_in_codes SET expires_at = now() - interval '1 second'").execute(&pg.0).await.unwrap();
        assert!(matches!(pg.take_code("old", "hers").await, Err(StoreError::NotFound)));
        pg.keep_code("new", ann, "hers").await.unwrap();
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sign_in_codes").fetch_one(&pg.0).await.unwrap();
        assert_eq!(left, 1, "the old ones do not pile up");
    }
}
