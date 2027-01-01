use async_trait::async_trait;
use bento_domain::ports::{IdentityStore, Result, StoreError};
use bento_domain::{
    ExternalIdentity, Granted, IdentityProvider, IdentityProviderDetails, IdentityProviderId, LinkAsks, PendingLink,
    SignedIn, UserId, WorkspaceId,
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
        "DELETE FROM two_factor WHERE user_id = $1",
        "DELETE FROM email_changes WHERE user_id = $1",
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
    log::signed_out(tx, user).await
}

/// Makes an instance admin of someone whose groups say so, and takes it back when they no longer do. One made by hand
/// stays one.
async fn follow_admin(tx: &mut PgConnection, user: Uuid, issuer: &str, admin: bool) -> Result<()> {
    let changed = sqlx::query(
        "UPDATE users SET is_admin = $3, admin_from = CASE WHEN $3 THEN $2 END
         WHERE id = $1 AND is_admin <> $3 AND ($3 OR admin_from = $2)",
    )
    .bind(user)
    .bind(issuer)
    .bind(admin)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if changed.rows_affected() == 0 {
        return Ok(());
    }
    let payload = json!({ "is_admin": admin, "issuer": issuer });
    log::event(tx, None::<WorkspaceId>, None, "account.admin_changed", ("user", user), &payload).await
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

#[derive(sqlx::FromRow)]
struct PendingRow {
    provider_id: Uuid,
    subject: String,
    email: String,
    name: String,
    asks: String,
    port: Option<i32>,
    challenge: Option<String>,
    next: Option<String>,
    groups: Vec<String>,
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

    async fn sign_in_with(
        &self,
        provider: IdentityProviderId,
        who: &ExternalIdentity,
        given: Option<LinkAsks>,
        granted: &Granted,
    ) -> Result<SignedIn> {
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
                let found: Option<(Uuid, bool, bool)> =
                    sqlx::query_as("SELECT id, is_admin, email_confirmed FROM users WHERE email = $1 FOR UPDATE")
                        .bind(email)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(error)?;
                let theirs = found.map(|(user, ..)| user);
                let asks = found.and_then(|(_, admin, confirmed)| match (admin, confirmed) {
                    (true, _) => Some(LinkAsks::Password),
                    (false, false) => Some(LinkAsks::Agreement),
                    (false, true) => None,
                });
                let user: Uuid = match theirs {
                    Some(user) if link => {
                        if let Some(asks) = asks.filter(|asks| given != Some(*asks)) {
                            return Ok(SignedIn::Asks(asks));
                        }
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
        members::follow_groups(&mut tx, UserId(user), &issuer, &granted.roles).await?;
        follow_admin(&mut tx, user, &issuer, granted.admin).await?;
        log::event(&mut tx, None::<WorkspaceId>, None, "account.signed_in", ("user", user), &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(SignedIn::As(UserId(user)))
    }

    async fn keep_link(&self, token_hash: &str, link: &PendingLink) -> Result<()> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        sqlx::query("DELETE FROM pending_links WHERE expires_at < now()").execute(&mut *tx).await.map_err(error)?;
        let (port, challenge) = link.desktop.as_ref().map(|(port, challenge)| (i32::from(*port), challenge)).unzip();
        sqlx::query(
            "INSERT INTO pending_links (token_hash, provider_id, subject, email, name, asks, port, challenge, next, groups,
                                        expires_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, now() + interval '10 minutes')",
        )
        .bind(token_hash)
        .bind(link.provider.0)
        .bind(&link.who.subject)
        .bind(&link.who.email)
        .bind(&link.who.name)
        .bind(link.asks.as_str())
        .bind(port)
        .bind(challenge)
        .bind(&link.next)
        .bind(&link.who.groups)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)
    }

    async fn pending_link(&self, token_hash: &str) -> Result<Option<PendingLink>> {
        let row: Option<PendingRow> = sqlx::query_as(
            "SELECT provider_id, subject, email, name, asks, port, challenge, next, groups
             FROM pending_links WHERE token_hash = $1 AND expires_at > now()",
        )
        .bind(token_hash)
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        row.map(|row| {
            let port = row.port.map(u16::try_from).transpose().map_err(StoreError::backend)?;
            Ok(PendingLink {
                provider: IdentityProviderId(row.provider_id),
                who: ExternalIdentity {
                    subject: row.subject,
                    email: Some(row.email),
                    name: row.name,
                    groups: row.groups,
                },
                asks: LinkAsks::parse(&row.asks).ok_or_else(|| StoreError::backend("unknown question"))?,
                desktop: port.zip(row.challenge),
                next: row.next,
            })
        })
        .transpose()
    }

    async fn drop_link(&self, token_hash: &str) -> Result<()> {
        sqlx::query("DELETE FROM pending_links WHERE token_hash = $1")
            .bind(token_hash)
            .execute(self.everywhere())
            .await
            .map(drop)
            .map_err(error)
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
    use bento_domain::{Device, NewApiKey, NewInvitation, Role};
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
        ExternalIdentity {
            subject: subject.into(),
            email: email.map(Into::into),
            name: "Ann".into(),
            groups: vec!["dev".into()],
        }
    }

    async fn given(
        pg: &Postgres,
        id: IdentityProviderId,
        who: &ExternalIdentity,
        given: impl Into<Option<LinkAsks>>,
    ) -> Result<UserId> {
        match pg.sign_in_with(id, who, given.into(), &Granted::default()).await? {
            SignedIn::As(user) => Ok(user),
            SignedIn::Asks(asks) => panic!("it asks {asks:?}"),
        }
    }

    async fn enter(pg: &Postgres, id: IdentityProviderId, who: &ExternalIdentity) -> Result<UserId> {
        given(pg, id, who, None).await
    }

    #[sqlx::test]
    async fn a_sign_in_that_asks_waits_ten_minutes(pool: PgPool) {
        let pg = Postgres(pool);
        let ann = new_user(&pg, "ann@b.c").await;
        let provider = pg.add_provider(ann, &details()).await.unwrap();
        let web = PendingLink {
            provider,
            who: who("1", Some("ann@b.c")),
            asks: LinkAsks::Agreement,
            desktop: None,
            next: Some("/inbox".into()),
        };
        let app =
            PendingLink { asks: LinkAsks::Password, desktop: Some((65535, "c".into())), next: None, ..web.clone() };
        for (token, link) in [("web", &web), ("app", &app)] {
            pg.keep_link(token, link).await.unwrap();
            assert_eq!(pg.pending_link(token).await.unwrap().as_ref(), Some(link));
        }
        pg.drop_link("web").await.unwrap();
        assert_eq!(pg.pending_link("web").await.unwrap(), None);
        sqlx::query("UPDATE pending_links SET expires_at = now()").execute(&pg.0).await.unwrap();
        assert_eq!(pg.pending_link("app").await.unwrap(), None, "too old");
        pg.keep_link("web", &web).await.unwrap();
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM pending_links").fetch_one(&pg.0).await.unwrap();
        assert_eq!(left, 1, "the old ones are removed");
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
        assert!(matches!(enter(&pg, id, &first).await, Err(StoreError::Conflict(_))));
        assert!(matches!(enter(&pg, id, &who("2", Some("new@b.c"))).await, Err(StoreError::NotFound)));

        let linking = IdentityProviderDetails { link_by_email: true, ..details() };
        pg.change_provider(ann, id, &linking).await.unwrap();
        assert!(matches!(enter(&pg, id, &who("1", None)).await, Err(StoreError::Invalid(_))), "not verified");
        assert_eq!(enter(&pg, id, &first).await.unwrap(), ann);
        // From here the subject decides, whatever the email becomes and whatever the settings are.
        pg.change_provider(ann, id, &details()).await.unwrap();
        assert_eq!(enter(&pg, id, &who("1", None)).await.unwrap(), ann);
        // Their email given to someone else at the provider opens nothing.
        pg.change_provider(ann, id, &linking).await.unwrap();
        assert!(matches!(enter(&pg, id, &who("3", Some("ann@b.c"))).await, Err(StoreError::Conflict(_))));
        // Refused sign-ins left nothing behind.
        let names = events(&pg).await;
        assert_eq!(names.iter().filter(|n| *n == "account.signed_in").count(), 2, "{names:?}");
        assert_eq!(names.iter().filter(|n| *n == "account.linked").count(), 1, "{names:?}");

        // Another issuer does not know them, even with the same subject.
        let other = IdentityProviderDetails { issuer: "https://else.b.c".into(), ..details() };
        let other = pg.add_provider(ann, &other).await.unwrap();
        assert!(matches!(enter(&pg, other, &who("1", None)).await, Err(StoreError::Invalid(_))));
        // The link outlives the provider.
        pg.remove_provider(ann, id).await.unwrap();
        assert!(matches!(pg.remove_provider(ann, id).await, Err(StoreError::NotFound)));
        let back = pg.add_provider(ann, &details()).await.unwrap();
        assert_eq!(enter(&pg, back, &who("1", None)).await.unwrap(), ann);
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
        pg.open_session("squat", made, &Device::default(), soon).await.unwrap();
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

        let nothing = Granted::default();
        let ceo = who("1", Some("ceo@b.c"));
        for wrong in [None, Some(LinkAsks::Password)] {
            assert_eq!(pg.sign_in_with(id, &ceo, wrong, &nothing).await.unwrap(), SignedIn::Asks(LinkAsks::Agreement));
        }
        assert!(pg.session_user("squat").await.unwrap().is_some(), "nothing goes before they agree");
        assert_eq!(given(&pg, id, &ceo, LinkAsks::Agreement).await.unwrap(), made);
        assert!(pg.credentials("ceo@b.c").await.unwrap().is_none(), "the password is gone");
        assert!(pg.session_user("squat").await.unwrap().is_none(), "and the session");
        for left in ["api_keys", "oauth_grants"] {
            let left = format!("SELECT count(*) FROM {left} WHERE revoked_at IS NULL");
            let left: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(left)).fetch_one(&pg.0).await.unwrap();
            assert_eq!(left, 0);
        }

        // An instance admin is asked their password, whatever the provider says, and keeps everything.
        pg.open_session("mine", admin, &Device::default(), soon).await.unwrap();
        for wrong in [None, Some(LinkAsks::Agreement)] {
            let asked = pg.sign_in_with(id, &who("2", Some("a@b.c")), wrong, &nothing).await.unwrap();
            assert_eq!(asked, SignedIn::Asks(LinkAsks::Password));
        }
        assert_eq!(given(&pg, id, &who("2", Some("a@b.c")), LinkAsks::Password).await.unwrap(), admin);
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
        let user = enter(&pg, id, &who("1", Some("new@b.c"))).await.unwrap();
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
        assert_eq!(enter(&pg, id, &who("1", Some("new@b.c"))).await.unwrap(), user);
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
        enter(&pg, id, &who("1", Some("ann@b.c"))).await.unwrap();
        given(&pg, id, &who("2", Some("a@b.c")), LinkAsks::Password).await.unwrap();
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

    #[sqlx::test]
    async fn groups_give_roles_and_take_back_only_what_they_gave(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.credentials("a@b.c").await.unwrap().unwrap().user;
        let owner = pg.of(admin).await.unwrap()[0].member;
        let key = pg.of(admin).await.unwrap()[0].url_key.clone();
        let creating = IdentityProviderDetails { create_accounts: true, ..details() };
        let id = pg.add_provider(admin, &creating).await.unwrap();
        let sign_in = async |subject: &str, role: Option<Role>, admin: bool| {
            let mut granted = Granted { admin, ..Granted::default() };
            granted.roles.extend(role.map(|role| (key.clone(), role)));
            granted.roles.insert("nowhere".into(), Role::Admin);
            let email = format!("{subject}@new.c");
            match pg.sign_in_with(id, &who(subject, Some(&email)), None, &granted).await.unwrap() {
                SignedIn::As(user) => user,
                SignedIn::Asks(asks) => panic!("it asks {asks:?}"),
            }
        };
        let role = async |user: UserId| pg.of(user).await.unwrap().first().map(|w| (w.role, w.member));
        let is_admin = async |user: UserId| -> bool {
            sqlx::query_scalar("SELECT is_admin FROM users WHERE id = $1").bind(user.0).fetch_one(&pg.0).await.unwrap()
        };

        // Only from the group: it comes, changes and goes with it.
        let ann = sign_in("ann", Some(Role::Guest), false).await;
        let (given, member) = role(ann).await.unwrap();
        assert_eq!(given, Role::Guest);
        sign_in("ann", Some(Role::Admin), true).await;
        assert_eq!((role(ann).await.unwrap().0, is_admin(ann).await), (Role::Admin, true));
        // Changed by hand, the file wins at the next sign-in.
        pg.set_role(ws, owner, member, Role::Guest).await.unwrap();
        sign_in("ann", Some(Role::Admin), false).await;
        assert_eq!((role(ann).await.unwrap().0, is_admin(ann).await), (Role::Admin, false));
        pg.set_role(ws, owner, member, Role::Guest).await.unwrap();
        sign_in("ann", None, false).await;
        assert_eq!(role(ann).await.unwrap().0, Role::Guest, "given by hand since: it stays");

        // From the group alone, all of it goes.
        let cy = sign_in("cy", Some(Role::Member), false).await;
        sign_in("cy", Some(Role::Admin), false).await;
        sign_in("cy", None, false).await;
        assert!(role(cy).await.is_none());
        sign_in("cy", Some(Role::Member), false).await;
        assert_eq!(role(cy).await.unwrap().0, Role::Member, "and comes back");

        // By hand first: raised, never lowered, and given back.
        let bob = sign_in("bob", None, false).await;
        sqlx::query("INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
            .bind(ws.0)
            .bind(bob.0)
            .execute(&pg.0)
            .await
            .unwrap();
        for (group, now) in [
            (Some(Role::Guest), Role::Member),
            (Some(Role::Admin), Role::Admin),
            (Some(Role::Guest), Role::Member),
            (Some(Role::Admin), Role::Admin),
            (None, Role::Member),
            (None, Role::Member),
        ] {
            sign_in("bob", group, false).await;
            assert_eq!(role(bob).await.unwrap().0, now, "{group:?}");
        }

        // An owner and an instance admin made by hand are no group's to change.
        pg.set_role(ws, owner, role(bob).await.unwrap().1, Role::Owner).await.unwrap();
        sqlx::query("UPDATE users SET is_admin = TRUE WHERE id = $1").bind(bob.0).execute(&pg.0).await.unwrap();
        for (group, admin) in [(Some(Role::Member), true), (None, false)] {
            sign_in("bob", group, admin).await;
            assert_eq!((role(bob).await.unwrap().0, is_admin(bob).await), (Role::Owner, true));
        }
        let names = events(&pg).await;
        assert_eq!(names.iter().filter(|n| *n == "account.admin_changed").count(), 2, "{names:?}");
    }

    #[sqlx::test]
    async fn another_provider_takes_nothing_back(pool: PgPool) {
        let pg = Postgres(pool);
        first_workspace(&pg).await;
        let admin = pg.credentials("a@b.c").await.unwrap().unwrap().user;
        let key = pg.of(admin).await.unwrap()[0].url_key.clone();
        let one =
            pg.add_provider(admin, &IdentityProviderDetails { create_accounts: true, ..details() }).await.unwrap();
        let other = IdentityProviderDetails { issuer: "https://else.b.c".into(), link_by_email: true, ..details() };
        let other = pg.add_provider(admin, &other).await.unwrap();
        let granted = Granted { admin: false, roles: [(key, Role::Member)].into() };
        let ann = who("1", Some("ann@new.c"));
        let SignedIn::As(user) = pg.sign_in_with(one, &ann, None, &granted).await.unwrap() else { panic!("asked") };
        assert_eq!(enter(&pg, other, &ann).await.unwrap(), user);
        assert_eq!(pg.of(user).await.unwrap().len(), 1);
        assert_eq!(enter(&pg, one, &ann).await.unwrap(), user);
        assert!(pg.of(user).await.unwrap().is_empty());
    }
}
