//! What `bento-discord` connects: one Bento server, as one API key, and one Discord application.

use std::path::Path;

use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {0}: {1}")]
    Read(String, std::io::Error),
    #[error("{0}")]
    Parse(#[from] config::ConfigError),
    #[error("{0} is not set")]
    Missing(String),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where Discord sends its interactions, and Bento its webhook.
    #[serde(default = "listen")]
    pub listen: String,
    /// Where Bento's consent page sends a member back, such as `https://discord-bot.example.com`. None: no linking.
    #[serde(default)]
    pub public_url: Option<String>,
    /// Who has not linked their account cannot file, show or search: nothing is done as the agent for them.
    #[serde(default)]
    pub require_link: bool,
    pub bento: Bento,
    pub discord: Discord,
    pub database: Database,
}

/// Where it keeps what it must remember: a schema of its own in Bento's database (ADR-0033).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Database {
    /// Such as `postgres://bento_discord:…@db:5432/bento`: Bento's database, best as a role of its own.
    pub url: Secret,
    #[serde(default = "schema")]
    pub schema: String,
    /// 32 bytes in base64, which the members' tokens are sealed with.
    pub key: Secret,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bento {
    pub url: String,
    /// The key it acts as: an agent of the workspace (ADR-0009).
    pub api_key: Secret,
    /// What the Bento webhook that sends it the events is signed with.
    pub webhook_secret: Secret,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Discord {
    pub application_id: String,
    /// Hex, from the developer portal: it checks that an interaction comes from Discord.
    pub public_key: Secret,
    /// What it writes in Discord with.
    pub bot_token: Secret,
    /// Discord's REST API: another only to test against a stub.
    #[serde(default = "api_url")]
    pub api_url: String,
    /// The servers its commands are registered in.
    #[serde(default, deserialize_with = "list")]
    pub guilds: Vec<String>,
}

/// A secret, never in a log: `env:NAME` reads the environment, `file:/path` a file (a mounted secret), anything else
/// is the value itself.
#[derive(Clone, Deserialize)]
#[serde(try_from = "String")]
pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

impl TryFrom<String> for Secret {
    type Error = ConfigError;

    fn try_from(given: String) -> Result<Self, ConfigError> {
        let value = if let Some(name) = given.strip_prefix("env:") {
            std::env::var(name).map_err(|_| ConfigError::Missing(name.to_owned()))?
        } else if let Some(path) = given.strip_prefix("file:") {
            std::fs::read_to_string(path).map_err(|e| ConfigError::Read(path.to_owned(), e))?
        } else {
            given
        };
        let value = value.trim().to_owned();
        if value.is_empty() {
            return Err(ConfigError::Missing("a secret".into()));
        }
        Ok(Self(value))
    }
}

/// A list, or text such as `1234,5678` from a variable.
fn list<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Given {
        List(Vec<String>),
        Text(String),
    }
    let given = match Given::deserialize(from)? {
        Given::List(list) => list,
        Given::Text(text) => text.split(',').map(str::to_owned).collect(),
    };
    Ok(given.iter().map(|item| item.trim().to_owned()).filter(|item| !item.is_empty()).collect())
}

fn api_url() -> String {
    "https://discord.com/api/v10".into()
}

fn schema() -> String {
    "discord".into()
}

fn listen() -> String {
    "0.0.0.0:8092".into()
}

impl Config {
    /// `file` may be missing when the variables set everything.
    pub fn load(file: &Path, env: std::collections::HashMap<String, String>) -> Result<Self, ConfigError> {
        let env = config::Environment::with_prefix("BENTO_DISCORD")
            .prefix_separator("__")
            .separator("__")
            .source(Some(env.into_iter().filter(|(_, value)| !value.is_empty()).collect()));
        Ok(config::Config::builder()
            .add_source(config::File::from(file).format(config::FileFormat::Toml).required(false))
            .add_source(env)
            .build()?
            .try_deserialize()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(toml: &str, env: &[(&str, &str)]) -> Result<Config, String> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bento-discord.toml");
        std::fs::write(&file, toml).unwrap();
        let env = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Config::load(&file, env).map_err(|e| e.to_string())
    }

    #[test]
    fn the_example_reads_and_hides_its_secrets() {
        let config = load(&include_str!("../bento-discord.example.toml").replace("env:", ""), &[]).unwrap();
        assert_eq!(config.listen, "0.0.0.0:8092");
        assert_eq!(config.discord.bot_token.expose(), "DISCORD_BOT_TOKEN");
        assert_eq!(config.discord.guilds, ["1234567890123456780"], "a snowflake stays text");
        assert_eq!(format!("{:?}", config.bento.api_key), "Secret(…)", "never in a log");
        let missing =
            include_str!("../bento-discord.example.toml").replace("env:DISCORD_BOT_TOKEN", "env:DISCORD_NOT_SET");
        assert!(load(&missing, &[]).unwrap_err().contains("not set"));
    }

    #[test]
    fn variables_set_what_the_file_does_not() {
        let env = [
            ("BENTO_DISCORD__BENTO__URL", "https://bento.example.com"),
            ("BENTO_DISCORD__BENTO__API_KEY", "bento_key"),
            ("BENTO_DISCORD__BENTO__WEBHOOK_SECRET", "whsec"),
            ("BENTO_DISCORD__DISCORD__APPLICATION_ID", "1234"),
            ("BENTO_DISCORD__DISCORD__PUBLIC_KEY", "00"),
            ("BENTO_DISCORD__DISCORD__BOT_TOKEN", "token"),
            ("BENTO_DISCORD__DISCORD__GUILDS", "0123,0456"),
            ("BENTO_DISCORD__LISTEN", ""),
            ("BENTO_DISCORD__REQUIRE_LINK", "true"),
            ("BENTO_DISCORD__DATABASE__URL", "postgres://bento@db/bento"),
            ("BENTO_DISCORD__DATABASE__KEY", "key"),
            ("BENTO_SLACK__LISTEN", "not ours"),
        ];
        let config = load("", &env).unwrap();
        assert_eq!(config.discord.guilds, ["0123", "0456"], "the leading 0 kept: not read as numbers");
        let one =
            load("", &env.map(|(k, v)| (k, if k.ends_with("GUILDS") { "1234567890123456780" } else { v }))).unwrap();
        assert_eq!(one.discord.guilds, ["1234567890123456780"]);
        assert_eq!((config.listen.as_str(), config.bento.api_key.expose()), ("0.0.0.0:8092", "bento_key"));
        assert!(config.require_link, "a boolean from the text of a variable, as the chart sets it");
        assert_eq!(config.database.schema, "discord");
    }
}
