use async_trait::async_trait;
use bento_domain::ports::{AccountStore, Result, StoreError};
use bento_domain::{
    Credentials, Device, EmailNotifications, MemberId, OpenSession, SessionId, StoredImage, TeamDetails, TeamKey,
    TwoFactor, User, UserId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::{Postgres, error, log, members, teams};

type OpenRow = (Uuid, Option<String>, Option<String>, Option<DateTime<Utc>>, Option<DateTime<Utc>>, bool);
type UserRow = (Uuid, String, String, Option<Uuid>, bool, Option<String>, String, Option<String>);

/// The accounts `u` of an email that may sign in with a password: not when a provider of theirs turned passwords off.
const WITH_PASSWORD: &str = "SELECT u.id, u.name, u.password_hash, u.language FROM users u
     WHERE u.email = $1 AND u.password_hash IS NOT NULL
       AND (u.is_admin OR NOT EXISTS (
            SELECT 1 FROM linked_identities l JOIN identity_providers p ON p.issuer = l.issuer
            WHERE l.user_id = u.id AND p.password_off))";

#[async_trait]
impl AccountStore for Postgres {
    async fn has_users(&self) -> Result<bool> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)").fetch_one(self.everywhere()).await.map_err(error)
    }

    async fn create_first_admin(&self, email: &str, password_hash: &str) -> Result<()> {
        let key = TeamKey::try_from("BEN".to_owned()).map_err(StoreError::backend)?;
        let team = TeamDetails { key, name: "Bento".into(), private: false };
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let (workspace, member) = sqlx::query_as(
            "WITH w AS (INSERT INTO workspaces (name, url_key) VALUES ('Bento', 'bento') RETURNING id),
                  u AS (INSERT INTO users (email, name, password_hash, is_admin, current_workspace_id)
                        SELECT $1, 'Admin', $2, TRUE, w.id FROM w RETURNING id)
             INSERT INTO workspace_members (workspace_id, user_id, role) SELECT w.id, u.id, 'owner' FROM w, u
             RETURNING workspace_id, id",
        )
        .bind(email)
        .bind(password_hash)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        teams::insert(&mut tx, WorkspaceId(workspace), MemberId(member), &team).await?;
        tx.commit().await.map_err(error)
    }

    async fn first_admin(&self) -> Result<Option<UserId>> {
        let id: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM users WHERE is_admin ORDER BY admin_from IS NOT NULL, created_at, id LIMIT 1",
        )
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        Ok(id.map(UserId))
    }

    async fn credentials(&self, email: &str) -> Result<Option<Credentials>> {
        let row: Option<(Uuid, String, String, Option<String>)> =
            sqlx::query_as(WITH_PASSWORD).bind(email).fetch_optional(self.everywhere()).await.map_err(error)?;
        Ok(row.map(|(id, _, password_hash, _)| Credentials { user: UserId(id), password_hash }))
    }

    async fn open_session(
        &self,
        token_hash: &str,
        user: UserId,
        device: &Device,
        expires_at: DateTime<Utc>,
    ) -> Result<()> {
        sqlx::query("INSERT INTO sessions (token_hash, user_id, app, system, expires_at) VALUES ($1, $2, $3, $4, $5)")
            .bind(token_hash)
            .bind(user.0)
            .bind(&device.app)
            .bind(&device.system)
            .bind(expires_at)
            .execute(self.everywhere())
            .await
            .map_err(error)?;
        Ok(())
    }

    async fn session_user(&self, token_hash: &str) -> Result<Option<User>> {
        // Once in five minutes at most, so that reading does not write each time.
        let row: Option<UserRow> = sqlx::query_as(
            "WITH s AS (SELECT token_hash, user_id FROM sessions WHERE token_hash = $1 AND expires_at > now()),
             used AS (
                 UPDATE sessions a SET last_used_at = now() FROM s
                 WHERE a.token_hash = s.token_hash
                   AND (a.last_used_at IS NULL OR a.last_used_at < now() - interval '5 minutes'))
             SELECT u.id, u.email, u.name, u.current_workspace_id, u.is_admin, u.avatar_key, u.email_notifications,
                    u.language
             FROM s JOIN users u ON u.id = s.user_id",
        )
        .bind(token_hash)
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        Ok(row.map(|(id, email, name, workspace, is_admin, avatar_key, choice, language)| User {
            id: UserId(id),
            email,
            name,
            current_workspace_id: workspace.map(WorkspaceId),
            is_admin,
            avatar_key,
            email_notifications: EmailNotifications::parse(&choice).unwrap_or_default(),
            language,
        }))
    }

    async fn close_session(&self, token_hash: &str) -> Result<()> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let user: Option<Uuid> = sqlx::query_scalar("DELETE FROM sessions WHERE token_hash = $1 RETURNING user_id")
            .bind(token_hash)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?;
        if let Some(user) = user {
            log::signed_out(&mut tx, user).await?;
        }
        tx.commit().await.map_err(error)
    }

    async fn open_sessions(&self, user: UserId, current: &str) -> Result<Vec<OpenSession>> {
        let rows: Vec<OpenRow> = sqlx::query_as(
            "SELECT id, app, system, opened_at, last_used_at, token_hash = $2 FROM sessions
             WHERE user_id = $1 AND expires_at > now()
             ORDER BY token_hash = $2 DESC, last_used_at DESC NULLS LAST, opened_at DESC NULLS LAST, id",
        )
        .bind(user.0)
        .bind(current)
        .fetch_all(self.everywhere())
        .await
        .map_err(error)?;
        let session = |(id, app, system, opened_at, last_used_at, current): OpenRow| OpenSession {
            id: SessionId(id),
            device: Device { app, system },
            opened_at,
            last_used_at,
            current,
        };
        Ok(rows.into_iter().map(session).collect())
    }

    async fn close_open_session(&self, user: UserId, id: SessionId) -> Result<()> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let closed = sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND id = $2")
            .bind(user.0)
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        if closed.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        log::signed_out(&mut tx, user.0).await?;
        tx.commit().await.map_err(error)
    }

    async fn close_other_sessions(&self, user: UserId, current: &str) -> Result<()> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash <> $2")
            .bind(user.0)
            .bind(current)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        log::signed_out(&mut tx, user.0).await?;
        tx.commit().await.map_err(error)
    }

    async fn ask_reset(&self, email: &str, token_hash: &str) -> Result<Option<(String, Option<String>)>> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let found: Option<(Uuid, String, String, Option<String>)> =
            sqlx::query_as(WITH_PASSWORD).bind(email).fetch_optional(&mut *tx).await.map_err(error)?;
        let Some((user, name, _, language)) = found else { return Ok(None) };
        sqlx::query("DELETE FROM password_resets WHERE user_id = $1 OR expires_at < now()")
            .bind(user)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query(
            "INSERT INTO password_resets (token_hash, user_id, expires_at) VALUES ($1, $2, now() + interval '30 minutes')",
        )
        .bind(token_hash)
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)?;
        Ok(Some((name, language)))
    }

    async fn reset_email(&self, token_hash: &str) -> Result<Option<String>> {
        sqlx::query_scalar(
            "SELECT u.email FROM password_resets r JOIN users u ON u.id = r.user_id
             WHERE r.token_hash = $1 AND r.expires_at > now()",
        )
        .bind(token_hash)
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)
    }

    async fn reset_password(&self, token_hash: &str, password_hash: &str) -> Result<UserId> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let user: Option<Uuid> = sqlx::query_scalar(
            "DELETE FROM password_resets WHERE token_hash = $1 RETURNING CASE WHEN expires_at > now() THEN user_id END",
        )
        .bind(token_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?
        .flatten();
        let Some(user) = user else {
            // A used-up link is gone either way.
            tx.commit().await.map_err(error)?;
            return Err(StoreError::NotFound);
        };
        sqlx::query("UPDATE users SET password_hash = $1, email_confirmed = TRUE WHERE id = $2")
            .bind(password_hash)
            .bind(user)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query("DELETE FROM sessions WHERE user_id = $1").bind(user).execute(&mut *tx).await.map_err(error)?;
        log::signed_out(&mut tx, user).await?;
        tx.commit().await.map_err(error)?;
        Ok(UserId(user))
    }

    async fn change_password(&self, user: UserId, password_hash: &str, current: &str) -> Result<()> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
            .bind(password_hash)
            .bind(user.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        for close in ["DELETE FROM password_resets WHERE user_id = $1", "DELETE FROM email_changes WHERE user_id = $1"]
        {
            sqlx::query(close).bind(user.0).execute(&mut *tx).await.map_err(error)?;
        }
        sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash <> $2")
            .bind(user.0)
            .bind(current)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        log::signed_out(&mut tx, user.0).await?;
        tx.commit().await.map_err(error)
    }

    async fn two_factor(&self, user: UserId) -> Result<Option<TwoFactor>> {
        let row: Option<(Vec<u8>, bool, i32)> =
            sqlx::query_as("SELECT secret, enabled, cardinality(recovery_hashes) FROM two_factor WHERE user_id = $1")
                .bind(user.0)
                .fetch_optional(self.everywhere())
                .await
                .map_err(error)?;
        Ok(row.map(|(secret, enabled, left)| TwoFactor {
            secret,
            enabled,
            recovery_left: usize::try_from(left).unwrap_or_default(),
        }))
    }

    async fn start_two_factor(&self, user: UserId, secret: &[u8]) -> Result<()> {
        let kept = sqlx::query(
            "INSERT INTO two_factor (user_id, secret) VALUES ($1, $2)
             ON CONFLICT (user_id) DO UPDATE SET secret = excluded.secret WHERE NOT two_factor.enabled",
        )
        .bind(user.0)
        .bind(secret)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        if kept.rows_affected() == 0 { Err(StoreError::Conflict("two_factor".into())) } else { Ok(()) }
    }

    async fn enable_two_factor(&self, user: UserId, step: i64, recovery_hashes: &[String]) -> Result<()> {
        let on = sqlx::query(
            "UPDATE two_factor SET enabled = TRUE, last_step = $2, recovery_hashes = $3
             WHERE user_id = $1 AND NOT enabled",
        )
        .bind(user.0)
        .bind(step)
        .bind(recovery_hashes)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        if on.rows_affected() == 0 { Err(StoreError::NotFound) } else { Ok(()) }
    }

    async fn use_step(&self, user: UserId, step: i64) -> Result<bool> {
        let used =
            sqlx::query("UPDATE two_factor SET last_step = $2 WHERE user_id = $1 AND enabled AND last_step < $2")
                .bind(user.0)
                .bind(step)
                .execute(self.everywhere())
                .await
                .map_err(error)?;
        Ok(used.rows_affected() > 0)
    }

    async fn use_recovery(&self, user: UserId, hash: &str) -> Result<bool> {
        let used = sqlx::query(
            "UPDATE two_factor SET recovery_hashes = array_remove(recovery_hashes, $2)
             WHERE user_id = $1 AND enabled AND $2 = ANY(recovery_hashes)",
        )
        .bind(user.0)
        .bind(hash)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        Ok(used.rows_affected() > 0)
    }

    async fn remove_two_factor(&self, user: UserId) -> Result<()> {
        sqlx::query("DELETE FROM two_factor WHERE user_id = $1")
            .bind(user.0)
            .execute(self.everywhere())
            .await
            .map_err(error)?;
        Ok(())
    }

    async fn ask_email_change(&self, user: UserId, email: &str, token_hash: &str) -> Result<bool> {
        // Kept either way: what the person reads of it must not say who has an account.
        sqlx::query_scalar(
            "INSERT INTO email_changes (user_id, token_hash, email, expires_at)
             VALUES ($1, $2, $3, now() + interval '1 hour')
             ON CONFLICT (user_id) DO UPDATE SET token_hash = excluded.token_hash, email = excluded.email,
                 expires_at = excluded.expires_at
             RETURNING NOT EXISTS (SELECT 1 FROM users WHERE users.email = $3)",
        )
        .bind(user.0)
        .bind(token_hash)
        .bind(email)
        .fetch_one(self.everywhere())
        .await
        .map_err(error)
    }

    async fn pending_email(&self, user: UserId) -> Result<Option<String>> {
        sqlx::query_scalar("SELECT email FROM email_changes WHERE user_id = $1 AND expires_at > now()")
            .bind(user.0)
            .fetch_optional(self.everywhere())
            .await
            .map_err(error)
    }

    async fn confirm_email_change(&self, user: UserId, token_hash: &str) -> Result<()> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let email: String = sqlx::query_scalar(
            "DELETE FROM email_changes WHERE user_id = $1 AND token_hash = $2 AND expires_at > now() RETURNING email",
        )
        .bind(user.0)
        .bind(token_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?
        .ok_or(StoreError::NotFound)?;
        let changed = sqlx::query("UPDATE users SET email = $1, email_confirmed = TRUE WHERE id = $2")
            .bind(email)
            .bind(user.0)
            .execute(&mut *tx)
            .await
            .map_err(error);
        match changed {
            Ok(_) => {}
            // Taken meanwhile.
            Err(StoreError::Conflict(_)) => return Err(StoreError::NotFound),
            Err(e) => return Err(e),
        }
        // Sent to the address they leave.
        sqlx::query("DELETE FROM password_resets WHERE user_id = $1")
            .bind(user.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        tx.commit().await.map_err(error)
    }

    async fn rename(&self, user: UserId, name: &str) -> Result<()> {
        sqlx::query("UPDATE users SET name = $1 WHERE id = $2")
            .bind(name)
            .bind(user.0)
            .execute(self.everywhere())
            .await
            .map_err(error)?;
        Ok(())
    }

    async fn ask_sign_up(
        &self,
        email: &str,
        name: &str,
        token_hash: &str,
        expires_at: DateTime<Utc>,
        language: Option<&str>,
    ) -> Result<bool> {
        let kept = sqlx::query(
            "INSERT INTO sign_ups (token_hash, email, name, expires_at, language)
             SELECT $1, $2, $3, $4, $5 WHERE NOT EXISTS (SELECT 1 FROM users WHERE email = $2)
             ON CONFLICT (email) DO UPDATE SET token_hash = excluded.token_hash, name = excluded.name,
                 expires_at = excluded.expires_at, language = excluded.language",
        )
        .bind(token_hash)
        .bind(email)
        .bind(name)
        .bind(expires_at)
        .bind(language)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        Ok(kept.rows_affected() > 0)
    }

    async fn confirm_sign_up(&self, token_hash: &str, password_hash: &str) -> Result<UserId> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        let (email, name, language): (String, String, Option<String>) = sqlx::query_as(
            "DELETE FROM sign_ups WHERE token_hash = $1 AND expires_at > now()
             RETURNING email, name, language",
        )
        .bind(token_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?
        .ok_or(StoreError::NotFound)?;
        let user: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO users (email, name, password_hash, language, email_confirmed) VALUES ($1, $2, $3, $4, TRUE)
             ON CONFLICT (email) DO NOTHING RETURNING id",
        )
        .bind(&email)
        .bind(name)
        .bind(password_hash)
        .bind(language)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let user = UserId(user.ok_or(StoreError::NotFound)?);
        let domain = email.rsplit_once('@').map(|(_, domain)| domain).unwrap_or_default();
        let open: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM workspaces WHERE $1 = ANY(join_domains) ORDER BY lower(name)")
                .bind(domain)
                .fetch_all(&mut *tx)
                .await
                .map_err(error)?;
        for workspace in open {
            let workspace = WorkspaceId(workspace);
            members::lock(&mut tx, workspace).await?;
            members::enter(&mut tx, workspace, user, "member", &[], json!({ "role": "member", "domain": domain }))
                .await?;
        }
        tx.commit().await.map_err(error)?;
        Ok(user)
    }

    async fn purge_sign_ups(&self, before: DateTime<Utc>) -> Result<u64> {
        let delete = "DELETE FROM sign_ups WHERE token_hash IN
             (SELECT token_hash FROM sign_ups WHERE expires_at < $1 LIMIT $2)";
        crate::purge(self.everywhere(), delete, before).await
    }

    async fn set_email_notifications(&self, user: UserId, choice: EmailNotifications) -> Result<()> {
        sqlx::query("UPDATE users SET email_notifications = $1 WHERE id = $2")
            .bind(choice.as_str())
            .bind(user.0)
            .execute(self.everywhere())
            .await
            .map_err(error)?;
        Ok(())
    }

    async fn set_language(&self, user: UserId, language: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE users SET language = $1 WHERE id = $2")
            .bind(language)
            .bind(user.0)
            .execute(self.everywhere())
            .await
            .map_err(error)?;
        Ok(())
    }

    async fn unsubscribe(&self, token: &str) -> Result<()> {
        let done = sqlx::query("UPDATE users SET email_notifications = 'none' WHERE unsubscribe_token = $1")
            .bind(token)
            .execute(self.everywhere())
            .await
            .map_err(error)?;
        if done.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    async fn set_avatar(&self, user: UserId, image: Option<&StoredImage>) -> Result<Option<String>> {
        sqlx::query_scalar(
            "WITH old AS (SELECT avatar_key FROM users WHERE id = $3 FOR UPDATE)
             UPDATE users SET avatar_key = $1, avatar_type = $2 FROM old WHERE users.id = $3 RETURNING old.avatar_key",
        )
        .bind(image.map(|i| &i.key))
        .bind(image.map(|i| &i.content_type))
        .bind(user.0)
        .fetch_one(self.everywhere())
        .await
        .map_err(error)
    }

    async fn avatar(&self, user: UserId, viewer: UserId) -> Result<Option<StoredImage>> {
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT u.avatar_key, u.avatar_type FROM users u
             WHERE u.id = $1 AND u.avatar_key IS NOT NULL
               AND (u.id = $2 OR EXISTS (
                    SELECT 1 FROM workspace_members a JOIN workspace_members b ON a.workspace_id = b.workspace_id
                    WHERE a.user_id = $1 AND b.user_id = $2
                      AND a.deactivated_at IS NULL AND b.deactivated_at IS NULL))",
        )
        .bind(user.0)
        .bind(viewer.0)
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        Ok(row.map(|(key, content_type)| StoredImage { key, content_type }))
    }

    async fn purge_sessions(&self, before: DateTime<Utc>) -> Result<u64> {
        let delete = "DELETE FROM sessions WHERE token_hash IN
             (SELECT token_hash FROM sessions WHERE expires_at < $1 LIMIT $2)";
        crate::purge(self.everywhere(), delete, before).await
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::WorkspaceDetails;
    use bento_domain::ports::WorkspaceStore;
    use chrono::TimeDelta;
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::{first_team, first_workspace, new_user};

    #[sqlx::test]
    async fn the_first_admin_lands_in_a_workspace(pool: PgPool) {
        let pg = Postgres(pool);
        assert!(!pg.has_users().await.unwrap());
        pg.create_first_admin("a@b.c", "hash").await.unwrap();
        assert!(pg.has_users().await.unwrap());
        let found = pg.credentials("a@b.c").await.unwrap().unwrap();
        assert_eq!(found.password_hash, "hash");
        assert!(pg.credentials("x@b.c").await.unwrap().is_none());
        let list = pg.of(found.user).await.unwrap();
        assert_eq!((list.len(), list[0].url_key.as_str(), list[0].is_admin()), (1, "bento", true));

        let given = new_user(&pg, "given@b.c").await;
        let older =
            "UPDATE users SET is_admin = TRUE, admin_from = 'https://id.b.c', created_at = '2000-01-01' WHERE id = $1";
        sqlx::query(older).bind(given.0).execute(&pg.0).await.unwrap();
        assert_eq!(pg.first_admin().await.unwrap(), Some(found.user), "before one made by a group");
        sqlx::query("UPDATE users SET is_admin = FALSE WHERE id = $1").bind(found.user.0).execute(&pg.0).await.unwrap();
        assert_eq!(pg.first_admin().await.unwrap(), Some(given));
    }

    #[sqlx::test]
    async fn a_session_ends_when_closed_or_expired(pool: PgPool) {
        let pg = Postgres(pool);
        let user = new_user(&pg, "a@b.c").await;
        let at = |hours| Utc::now().checked_add_signed(TimeDelta::hours(hours)).unwrap();
        pg.open_session("live", user, &Device::default(), at(1)).await.unwrap();
        pg.open_session("old", user, &Device::default(), at(-1)).await.unwrap();
        assert_eq!(pg.session_user("live").await.unwrap().unwrap().id, user);
        assert_eq!(pg.session_user("old").await.unwrap(), None);
        pg.close_session("live").await.unwrap();
        assert_eq!(pg.session_user("live").await.unwrap(), None);
    }

    #[sqlx::test]
    async fn someone_sees_and_closes_only_their_own_sessions(pool: PgPool) {
        let pg = Postgres(pool);
        let [ann, bob] = [new_user(&pg, "ann@b.c").await, new_user(&pg, "bob@b.c").await];
        let at = |hours| Utc::now().checked_add_signed(TimeDelta::hours(hours)).unwrap();
        let phone = Device { app: Some("Safari".into()), system: Some("iPhone".into()) };
        pg.open_session("laptop", ann, &Device::default(), at(1)).await.unwrap();
        pg.open_session("phone", ann, &phone, at(1)).await.unwrap();
        pg.open_session("over", ann, &phone, at(-1)).await.unwrap();
        pg.open_session("bobs", bob, &phone, at(1)).await.unwrap();

        let list = pg.open_sessions(ann, "laptop").await.unwrap();
        assert_eq!(list.iter().map(|s| s.current).collect::<Vec<_>>(), [true, false], "the one in use, then the rest");
        assert_eq!((&list[0].device, &list[1].device), (&Device::default(), &phone));
        assert!(list.iter().all(|s| s.opened_at.is_some() && s.last_used_at.is_some()));
        let bobs = pg.open_sessions(bob, "bobs").await.unwrap();
        assert_eq!(bobs.len(), 1);

        assert!(matches!(pg.close_open_session(ann, bobs[0].id).await, Err(StoreError::NotFound)), "not hers");
        pg.close_open_session(ann, list[1].id).await.unwrap();
        assert!(matches!(pg.close_open_session(ann, list[1].id).await, Err(StoreError::NotFound)), "closed");
        assert_eq!(pg.session_user("phone").await.unwrap(), None);
        pg.open_session("tablet", ann, &phone, at(1)).await.unwrap();
        pg.close_other_sessions(ann, "laptop").await.unwrap();
        assert_eq!(pg.session_user("tablet").await.unwrap(), None);
        assert!(pg.session_user("laptop").await.unwrap().is_some(), "the one in use");
        assert!(pg.session_user("bobs").await.unwrap().is_some(), "bob stays");
    }

    #[sqlx::test]
    async fn the_last_use_is_written_once_in_a_while(pool: PgPool) {
        let pg = Postgres(pool);
        let ann = new_user(&pg, "ann@b.c").await;
        let later = Utc::now().checked_add_signed(TimeDelta::hours(1)).unwrap();
        pg.open_session("s", ann, &Device::default(), later).await.unwrap();
        let used_after = async |ago: &str| {
            let set = "UPDATE sessions SET last_used_at = now() - $1::interval RETURNING last_used_at";
            let before: Option<DateTime<Utc>> = sqlx::query_scalar(set).bind(ago).fetch_one(&pg.0).await.unwrap();
            pg.session_user("s").await.unwrap().unwrap();
            pg.open_sessions(ann, "s").await.unwrap()[0].last_used_at != before
        };
        assert!(!used_after("4 minutes").await);
        assert!(used_after("6 minutes").await);
        sqlx::query("UPDATE sessions SET last_used_at = NULL").execute(&pg.0).await.unwrap();
        pg.session_user("s").await.unwrap().unwrap();
        assert!(pg.open_sessions(ann, "s").await.unwrap()[0].last_used_at.is_some(), "one opened before the update");
    }

    /// The migrations up to the one before, a session, then the rest: what an update does.
    #[sqlx::test(migrations = false)]
    async fn the_update_signs_nobody_out(pool: PgPool) {
        let mut migrator = sqlx::migrate!();
        let all = migrator.migrations.clone();
        migrator.migrations = all.iter().filter(|m| m.version < 72).cloned().collect::<Vec<_>>().into();
        migrator.run(&pool).await.unwrap();
        let ann: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, password_hash) VALUES ('ann@b.c', 'Ann', 'x') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let old = "INSERT INTO sessions (token_hash, user_id, expires_at) VALUES ($1, $2, now() + interval '1 day')";
        for token in ["one", "two"] {
            sqlx::query(old).bind(token).bind(ann).execute(&pool).await.unwrap();
        }
        migrator.migrations = all;
        migrator.run(&pool).await.unwrap();

        let (pg, ann) = (Postgres(pool), UserId(ann));
        let list = pg.open_sessions(ann, "one").await.unwrap();
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|s| (s.opened_at, s.last_used_at, &s.device) == (None, None, &Device::default())));
        assert!(pg.session_user("one").await.unwrap().is_some() && pg.session_user("two").await.unwrap().is_some());
        pg.close_open_session(ann, list[1].id).await.unwrap();
        assert!(pg.session_user("one").await.unwrap().is_some() && pg.session_user("two").await.unwrap().is_none());
        // A server not updated yet still opens some, while the others are.
        sqlx::query(old).bind("three").bind(ann.0).execute(&pg.0).await.unwrap();
        assert!(pg.open_sessions(ann, "one").await.unwrap()[1].opened_at.is_some());
    }

    #[sqlx::test]
    async fn a_second_factor_takes_each_code_once(pool: PgPool) {
        let pg = Postgres(pool);
        let ann = new_user(&pg, "ann@b.c").await;
        assert!(pg.two_factor(ann).await.unwrap().is_none());
        assert!(matches!(pg.enable_two_factor(ann, 5, &[]).await, Err(StoreError::NotFound)));
        pg.start_two_factor(ann, b"first").await.unwrap();
        pg.start_two_factor(ann, b"second").await.unwrap();
        assert!(!pg.use_step(ann, 9).await.unwrap(), "not on yet");
        pg.enable_two_factor(ann, 5, &["a".into(), "b".into()]).await.unwrap();
        let kept = TwoFactor { secret: b"second".to_vec(), enabled: true, recovery_left: 2 };
        assert_eq!(pg.two_factor(ann).await.unwrap(), Some(kept));
        assert!(matches!(pg.start_two_factor(ann, b"third").await, Err(StoreError::Conflict(_))));
        assert!(matches!(pg.enable_two_factor(ann, 6, &[]).await, Err(StoreError::NotFound)));
        for (step, right) in [(5, false), (6, true), (6, false), (4, false)] {
            assert_eq!(pg.use_step(ann, step).await.unwrap(), right, "{step}");
        }
        for (hash, right) in [("c", false), ("a", true), ("a", false)] {
            assert_eq!(pg.use_recovery(ann, hash).await.unwrap(), right, "{hash}");
        }
        assert_eq!(pg.two_factor(ann).await.unwrap().unwrap().recovery_left, 1);
        pg.remove_two_factor(ann).await.unwrap();
        assert!(pg.two_factor(ann).await.unwrap().is_none());
    }

    #[sqlx::test]
    async fn an_email_changes_with_a_link_of_the_account_and_a_password_voids_it(pool: PgPool) {
        let pg = Postgres(pool);
        let [ann, bob] = [new_user(&pg, "ann@b.c").await, new_user(&pg, "bob@b.c").await];
        let gone = |answer| matches!(answer, Err(StoreError::NotFound));
        assert!(!pg.ask_email_change(ann, "bob@b.c", "taken").await.unwrap());
        assert!(gone(pg.confirm_email_change(ann, "taken").await), "taken");
        assert!(pg.ask_email_change(ann, "old@b.c", "old").await.unwrap());
        assert!(pg.ask_email_change(ann, "new@b.c", "link").await.unwrap());
        assert_eq!(pg.pending_email(ann).await.unwrap(), Some("new@b.c".into()));
        assert!(gone(pg.confirm_email_change(ann, "old").await), "replaced");
        assert!(gone(pg.confirm_email_change(bob, "link").await), "not theirs");
        pg.ask_reset("ann@b.c", "reset").await.unwrap();
        pg.confirm_email_change(ann, "link").await.unwrap();
        assert_eq!(pg.credentials("new@b.c").await.unwrap().unwrap().user, ann);
        assert_eq!(pg.reset_email("reset").await.unwrap(), None, "sent to the old one");
        assert!(gone(pg.confirm_email_change(ann, "link").await), "used");

        pg.ask_email_change(ann, "late@b.c", "late").await.unwrap();
        sqlx::query("UPDATE email_changes SET expires_at = now() - interval '1 second'").execute(&pg.0).await.unwrap();
        assert!(gone(pg.confirm_email_change(ann, "late").await));

        let later = Utc::now().checked_add_signed(TimeDelta::hours(1)).unwrap();
        for token in ["here", "phone"] {
            pg.open_session(token, ann, &Device::default(), later).await.unwrap();
        }
        pg.ask_email_change(ann, "next@b.c", "next").await.unwrap();
        pg.change_password(ann, "newer", "here").await.unwrap();
        assert_eq!(pg.credentials("new@b.c").await.unwrap().unwrap().password_hash, "newer");
        assert!(pg.session_user("here").await.unwrap().is_some() && pg.session_user("phone").await.unwrap().is_none());
        assert_eq!(pg.pending_email(ann).await.unwrap(), None);
    }

    #[sqlx::test]
    async fn every_server_hears_of_a_session_closed(pool: PgPool) {
        use bento_domain::Notice;
        use bento_domain::ports::ChangeLog;
        let pg = Postgres(pool);
        let ann = new_user(&pg, "ann@b.c").await;
        let later = Utc::now().checked_add_signed(TimeDelta::hours(1)).unwrap();
        let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
        let heard = move |notice| drop(tell.send(notice));
        let check = async {
            assert_eq!(told.recv().await.unwrap(), Notice::Missed, "listening");
            for how in ["sign out", "one", "others", "reset"] {
                pg.open_session("here", ann, &Device::default(), later).await.unwrap();
                match how {
                    "sign out" => pg.close_session("here").await.unwrap(),
                    "one" => {
                        let id = pg.open_sessions(ann, "here").await.unwrap()[0].id;
                        pg.close_open_session(ann, id).await.unwrap();
                    }
                    "others" => pg.close_other_sessions(ann, "elsewhere").await.unwrap(),
                    _ => {
                        pg.ask_reset("ann@b.c", "link").await.unwrap();
                        pg.reset_password("link", "new").await.unwrap();
                    }
                }
                let next = tokio::time::timeout(std::time::Duration::from_secs(5), told.recv()).await;
                assert_eq!(next.expect(how), Some(Notice::SignedOut(ann)), "{how}");
                assert_eq!(pg.session_user("here").await.unwrap(), None, "{how}");
            }
        };
        tokio::select! { ended = pg.watch(&heard) => panic!("{ended:?}"), () = check => {} }
    }

    #[sqlx::test]
    async fn a_reset_link_works_once_and_closes_every_session(pool: PgPool) {
        let pg = Postgres(pool);
        let ann = new_user(&pg, "ann@b.c").await;
        assert_eq!(pg.ask_reset("who@b.c", "nobody").await.unwrap(), None);
        assert_eq!(pg.ask_reset("ann@b.c", "first").await.unwrap(), Some(("Someone".into(), None)));
        assert_eq!(pg.ask_reset("ann@b.c", "second").await.unwrap(), Some(("Someone".into(), None)));
        assert_eq!(pg.reset_email("first").await.unwrap(), None, "the last link replaces the others");
        assert_eq!(pg.reset_email("second").await.unwrap(), Some("ann@b.c".into()));
        let later = Utc::now().checked_add_signed(TimeDelta::hours(1)).unwrap();
        pg.open_session("phone", ann, &Device::default(), later).await.unwrap();

        assert!(matches!(pg.reset_password("first", "new").await, Err(StoreError::NotFound)));
        assert_eq!(pg.reset_password("second", "new").await.unwrap(), ann);
        assert_eq!(pg.credentials("ann@b.c").await.unwrap().unwrap().password_hash, "new");
        assert_eq!(pg.session_user("phone").await.unwrap(), None, "signed out everywhere");
        assert!(matches!(pg.reset_password("second", "again").await, Err(StoreError::NotFound)), "used");

        pg.ask_reset("ann@b.c", "old").await.unwrap();
        sqlx::query("UPDATE password_resets SET expires_at = now() - interval '1 second'")
            .execute(&pg.0)
            .await
            .unwrap();
        assert_eq!(pg.reset_email("old").await.unwrap(), None);
        assert!(matches!(pg.reset_password("old", "x").await, Err(StoreError::NotFound)), "too old");
        assert_eq!(pg.credentials("ann@b.c").await.unwrap().unwrap().password_hash, "new");
    }

    #[sqlx::test]
    async fn a_photo_is_seen_by_people_of_the_same_workspace(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let owner = pg.credentials("a@b.c").await.unwrap().unwrap().user;
        let [mate, stranger] = [new_user(&pg, "mate@b.c").await, new_user(&pg, "stranger@b.c").await];
        sqlx::query("INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
            .bind(ws.0)
            .bind(mate.0)
            .execute(&pg.0)
            .await
            .unwrap();
        let details = WorkspaceDetails {
            name: "Else".into(),
            url_key: "else".into(),
            color: "red".into(),
            join_domains: Vec::new(),
        };
        WorkspaceStore::create(&pg, &details, &first_team(), stranger).await.unwrap();

        let photo = |key: &str| StoredImage { key: key.into(), content_type: "image/png".into() };
        assert_eq!(pg.set_avatar(owner, Some(&photo("1"))).await.unwrap(), None);
        assert_eq!(pg.set_avatar(owner, Some(&photo("2"))).await.unwrap(), Some("1".into()));
        assert_eq!(pg.avatar(owner, owner).await.unwrap(), Some(photo("2")));
        assert_eq!(pg.avatar(owner, mate).await.unwrap(), Some(photo("2")));
        assert_eq!(pg.avatar(owner, stranger).await.unwrap(), None);
        assert_eq!(pg.set_avatar(owner, None).await.unwrap(), Some("2".into()));
        assert_eq!(pg.avatar(owner, owner).await.unwrap(), None);
    }

    #[sqlx::test]
    async fn the_purge_takes_only_expired_sessions(pool: PgPool) {
        let pg = Postgres(pool);
        let user = new_user(&pg, "a@b.c").await;
        let at = |hours| Utc::now().checked_add_signed(TimeDelta::hours(hours)).unwrap();
        pg.open_session("live", user, &Device::default(), at(1)).await.unwrap();
        pg.open_session("old", user, &Device::default(), at(-1)).await.unwrap();
        assert_eq!(pg.purge_sessions(Utc::now()).await.unwrap(), 1);
        assert_eq!(pg.session_user("live").await.unwrap().unwrap().id, user);
        assert_eq!(pg.purge_sessions(Utc::now()).await.unwrap(), 0);
    }

    #[sqlx::test]
    async fn a_sign_up_makes_its_account_once_and_joins_the_workspaces_of_its_domain(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let open = WorkspaceDetails {
            name: "Acme".into(),
            url_key: "acme".into(),
            color: "red".into(),
            join_domains: vec!["acme.test".into()],
        };
        let owner = pg.credentials("a@b.c").await.unwrap().unwrap().user;
        let acme = WorkspaceStore::create(&pg, &open, &first_team(), owner).await.unwrap();
        let soon = Utc::now().checked_add_signed(TimeDelta::days(1)).unwrap();

        assert!(!pg.ask_sign_up("a@b.c", "Ann", "t0", soon, None).await.unwrap(), "an account has it");
        assert!(pg.ask_sign_up("bo@acme.test", "Bo", "t1", soon, None).await.unwrap());
        assert!(pg.ask_sign_up("bo@acme.test", "Bo Li", "t2", soon, Some("fr")).await.unwrap(), "asked again");
        assert!(matches!(pg.confirm_sign_up("t1", "h1").await, Err(StoreError::NotFound)), "replaced");
        let bo = pg.confirm_sign_up("t2", "h2").await.unwrap();
        assert!(matches!(pg.confirm_sign_up("t2", "h3").await, Err(StoreError::NotFound)), "once");
        let credentials = pg.credentials("bo@acme.test").await.unwrap().unwrap();
        assert_eq!((credentials.user, credentials.password_hash.as_str()), (bo, "h2"));
        let language: Option<String> =
            sqlx::query_scalar("SELECT language FROM users WHERE id = $1").bind(bo.0).fetch_one(&pg.0).await.unwrap();
        assert_eq!(language.as_deref(), Some("fr"), "the language it was asked in");
        let theirs: Vec<WorkspaceId> = pg.of(bo).await.unwrap().into_iter().map(|w| w.id).collect();
        assert_eq!(theirs, [acme], "only the workspace of their domain, not {ws:?}");

        let past = Utc::now().checked_sub_signed(TimeDelta::minutes(1)).unwrap();
        assert!(pg.ask_sign_up("cy@b.c", "Cy", "t3", past, None).await.unwrap());
        assert!(matches!(pg.confirm_sign_up("t3", "h").await, Err(StoreError::NotFound)), "too old");
        assert_eq!(pg.purge_sign_ups(Utc::now()).await.unwrap(), 1);
    }
}
