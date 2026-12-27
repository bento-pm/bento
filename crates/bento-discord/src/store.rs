//! What `bento-discord` keeps (#277, ADR-0033): in a schema of its own in Bento's PostgreSQL database, which it never
//! reads anything else from. The members' tokens are sealed with a key of its own.

use std::sync::Arc;

use async_trait::async_trait;
use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sqlx::Connection;
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};

use crate::link::{Linked, Registered, Tokens};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
    #[error("the database: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("database.key must be 32 bytes in base64, such as the output of `openssl rand -base64 32`")]
    BadKey,
    #[error("database.schema must be lowercase letters, digits and underscores, starting with a letter")]
    BadSchema,
    #[error("tokens sealed with another database.key")]
    Sealed,
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[async_trait]
pub trait Store: Send + Sync {
    /// The channel a team goes to.
    async fn channel(&self, team: &str) -> Result<Option<String>>;
    /// The team that goes to `channel`, if one does.
    async fn team(&self, channel: &str) -> Result<Option<String>>;
    /// A team goes to one channel: this one, from now on.
    async fn subscribe(&self, team: &str, channel: &str) -> Result<()>;
    /// How many teams no longer go to `channel`.
    async fn unsubscribe(&self, channel: &str) -> Result<u64>;
    async fn client(&self) -> Result<Option<Registered>>;
    async fn set_client(&self, client: &Registered) -> Result<()>;
    /// By Discord user id.
    async fn member(&self, user: &str) -> Result<Option<Linked>>;
    async fn link(&self, user: &str, linked: &Linked) -> Result<()>;
    /// Whether they were linked.
    async fn unlink(&self, user: &str) -> Result<bool>;
}

/// AES-256-GCM, as Bento seals its own secrets: a random nonce, then the sealed bytes and their tag.
#[derive(Clone)]
struct Seal(Arc<LessSafeKey>);

impl Seal {
    fn new(base64: &str) -> Result<Self> {
        let bytes = STANDARD.decode(base64.trim()).map_err(|_| StoreError::BadKey)?;
        let key = UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| StoreError::BadKey)?;
        Ok(Self(Arc::new(LessSafeKey::new(key))))
    }

    fn seal(&self, clear: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).map_err(|_| StoreError::Sealed)?;
        let mut sealed = clear.to_vec();
        let nonce_once = Nonce::assume_unique_for_key(nonce);
        self.0.seal_in_place_append_tag(nonce_once, Aad::empty(), &mut sealed).map_err(|_| StoreError::Sealed)?;
        Ok([nonce.as_slice(), &sealed].concat())
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        let (nonce, rest) = sealed.split_at_checked(NONCE_LEN).ok_or(StoreError::Sealed)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| StoreError::Sealed)?;
        let mut rest = rest.to_vec();
        Ok(self.0.open_in_place(nonce, Aad::empty(), &mut rest).map_err(|_| StoreError::Sealed)?.to_vec())
    }
}

pub struct Postgres {
    pool: PgPool,
    seal: Seal,
}

impl Postgres {
    /// Makes `schema` if it is missing (a role of its own may have been given one made for it), and its tables there.
    pub async fn connect(options: PgConnectOptions, schema: &str, key: &str) -> Result<Self> {
        let seal = Seal::new(key)?;
        let mut letters = schema.bytes();
        let named = letters.next().is_some_and(|b| b.is_ascii_lowercase())
            && letters.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !named || schema.len() > 63 {
            return Err(StoreError::BadSchema);
        }
        let mut connection = sqlx::PgConnection::connect_with(&options).await?;
        let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = $1)")
            .bind(schema)
            .fetch_one(&mut connection)
            .await?;
        if !exists {
            // The name was checked above: it cannot be a bound parameter.
            sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}"))).execute(&mut connection).await?;
        }
        connection.close().await?;
        let options = options.options([("search_path", schema)]);
        let pool = PgPoolOptions::new().max_connections(4).connect_with(options).await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool, seal })
    }
}

#[async_trait]
impl Store for Postgres {
    async fn channel(&self, team: &str) -> Result<Option<String>> {
        let query = sqlx::query_scalar("SELECT channel FROM subscriptions WHERE team = $1").bind(team);
        Ok(query.fetch_optional(&self.pool).await?)
    }

    async fn team(&self, channel: &str) -> Result<Option<String>> {
        let query = sqlx::query_scalar("SELECT team FROM subscriptions WHERE channel = $1 ORDER BY team LIMIT 1");
        Ok(query.bind(channel).fetch_optional(&self.pool).await?)
    }

    async fn subscribe(&self, team: &str, channel: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO subscriptions (team, channel) VALUES ($1, $2)
             ON CONFLICT (team) DO UPDATE SET channel = excluded.channel",
        )
        .bind(team)
        .bind(channel)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn unsubscribe(&self, channel: &str) -> Result<u64> {
        let done =
            sqlx::query("DELETE FROM subscriptions WHERE channel = $1").bind(channel).execute(&self.pool).await?;
        Ok(done.rows_affected())
    }

    async fn client(&self) -> Result<Option<Registered>> {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT client_id, redirect_uri FROM client").fetch_optional(&self.pool).await?;
        Ok(row.map(|(client_id, redirect_uri)| Registered { client_id, redirect_uri }))
    }

    async fn set_client(&self, client: &Registered) -> Result<()> {
        sqlx::query(
            "INSERT INTO client (one, client_id, redirect_uri) VALUES (true, $1, $2)
             ON CONFLICT (one) DO UPDATE SET client_id = excluded.client_id, redirect_uri = excluded.redirect_uri",
        )
        .bind(&client.client_id)
        .bind(&client.redirect_uri)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn member(&self, user: &str) -> Result<Option<Linked>> {
        let row: Option<(String, Vec<u8>)> = sqlx::query_as("SELECT name, tokens FROM members WHERE discord_user = $1")
            .bind(user)
            .fetch_optional(&self.pool)
            .await?;
        let Some((name, sealed)) = row else { return Ok(None) };
        let tokens: Tokens = serde_json::from_slice(&self.seal.open(&sealed)?).map_err(|_| StoreError::Sealed)?;
        Ok(Some(Linked { name, tokens }))
    }

    async fn link(&self, user: &str, linked: &Linked) -> Result<()> {
        let clear = serde_json::to_vec(&linked.tokens).map_err(|_| StoreError::Sealed)?;
        sqlx::query(
            "INSERT INTO members (discord_user, name, tokens) VALUES ($1, $2, $3)
             ON CONFLICT (discord_user) DO UPDATE SET name = excluded.name, tokens = excluded.tokens",
        )
        .bind(user)
        .bind(&linked.name)
        .bind(self.seal.seal(&clear)?)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn unlink(&self, user: &str) -> Result<bool> {
        let done = sqlx::query("DELETE FROM members WHERE discord_user = $1").bind(user).execute(&self.pool).await?;
        Ok(done.rows_affected() > 0)
    }
}

#[cfg(test)]
pub mod memory {
    use super::*;

    /// For the tests: the same, in memory.
    #[derive(Default)]
    pub struct Memory {
        teams: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
        client: std::sync::Mutex<Option<Registered>>,
        members: std::sync::Mutex<std::collections::HashMap<String, Linked>>,
    }

    #[async_trait]
    impl Store for Memory {
        async fn channel(&self, team: &str) -> Result<Option<String>> {
            Ok(self.teams.lock().unwrap().get(team).cloned())
        }
        async fn team(&self, channel: &str) -> Result<Option<String>> {
            Ok(self.teams.lock().unwrap().iter().find(|(_, to)| *to == channel).map(|(team, _)| team.clone()))
        }
        async fn subscribe(&self, team: &str, channel: &str) -> Result<()> {
            self.teams.lock().unwrap().insert(team.to_owned(), channel.to_owned());
            Ok(())
        }
        async fn unsubscribe(&self, channel: &str) -> Result<u64> {
            let mut teams = self.teams.lock().unwrap();
            let before = teams.len();
            teams.retain(|_, to| to != channel);
            Ok(u64::try_from(before.saturating_sub(teams.len())).unwrap_or_default())
        }
        async fn client(&self) -> Result<Option<Registered>> {
            Ok(self.client.lock().unwrap().clone())
        }
        async fn set_client(&self, client: &Registered) -> Result<()> {
            *self.client.lock().unwrap() = Some(client.clone());
            Ok(())
        }
        async fn member(&self, user: &str) -> Result<Option<Linked>> {
            Ok(self.members.lock().unwrap().get(user).cloned())
        }
        async fn link(&self, user: &str, linked: &Linked) -> Result<()> {
            self.members.lock().unwrap().insert(user.to_owned(), linked.clone());
            Ok(())
        }
        async fn unlink(&self, user: &str) -> Result<bool> {
            Ok(self.members.lock().unwrap().remove(user).is_some())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

    fn linked(refresh: &str) -> Linked {
        Linked { name: "Ada".into(), tokens: Tokens { access: "a".into(), refresh: refresh.into(), expires_at: 1 } }
    }

    #[test]
    fn a_seal_opens_with_its_key_only() {
        let seal = Seal::new(KEY).unwrap();
        let sealed = seal.seal(b"bento_rt_1").unwrap();
        assert!(!sealed.windows(10).any(|w| w == b"bento_rt_1"), "not in clear");
        assert_eq!(seal.open(&sealed).unwrap(), b"bento_rt_1");
        let other = Seal::new("AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=").unwrap();
        assert!(other.open(&sealed).is_err());
        assert!(Seal::new("c2hvcnQ=").is_err(), "32 bytes");
    }

    #[sqlx::test(migrations = false)]
    async fn kept_in_a_schema_of_its_own(_: PgPoolOptions, options: PgConnectOptions) {
        assert!(matches!(Postgres::connect(options.clone(), "Discord;", KEY).await, Err(StoreError::BadSchema)));
        let store = Postgres::connect(options.clone(), "discord", KEY).await.unwrap();
        store.subscribe("eng", "1").await.unwrap();
        store.subscribe("ops", "1").await.unwrap();
        store.subscribe("eng", "2").await.unwrap();
        assert_eq!(store.channel("eng").await.unwrap().as_deref(), Some("2"), "one channel a team");
        assert_eq!(store.unsubscribe("1").await.unwrap(), 1);
        assert_eq!((store.team("1").await.unwrap(), store.team("2").await.unwrap().as_deref()), (None, Some("eng")));

        assert_eq!(store.client().await.unwrap(), None);
        let client = Registered { client_id: "c".into(), redirect_uri: "https://b/discord/oauth/callback".into() };
        store.set_client(&client).await.unwrap();
        store.set_client(&Registered { client_id: "d".into(), ..client }).await.unwrap();
        assert_eq!(store.client().await.unwrap().map(|c| c.client_id).as_deref(), Some("d"), "one client");

        store.link("42", &linked("bento_rt_1")).await.unwrap();
        store.link("42", &linked("bento_rt_2")).await.unwrap();
        assert_eq!(store.member("42").await.unwrap().map(|l| l.tokens.refresh).as_deref(), Some("bento_rt_2"));
        let sealed: Vec<u8> = sqlx::query_scalar("SELECT tokens FROM members").fetch_one(&store.pool).await.unwrap();
        assert!(!sealed.windows(10).any(|w| w == b"bento_rt_2"), "sealed");
        assert!((store.unlink("42").await.unwrap(), store.unlink("42").await.unwrap()) == (true, false));

        // Its tables are in its schema only, and a second start finds them.
        let mut bento = sqlx::PgConnection::connect_with(&options).await.unwrap();
        let public: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_tables WHERE schemaname = 'public'")
            .fetch_one(&mut bento)
            .await
            .unwrap();
        assert_eq!(public, 0);
        let again = Postgres::connect(options, "discord", KEY).await.unwrap();
        assert_eq!(again.channel("eng").await.unwrap().as_deref(), Some("2"));
    }
}
