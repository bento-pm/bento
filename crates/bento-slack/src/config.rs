//! What `bento-slack` connects: one Bento server, as one API key, and one Slack channel.

use std::path::Path;

use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {0}: {1}")]
    Read(String, std::io::Error),
    #[error("{0}")]
    Parse(#[from] toml::de::Error),
    #[error("{0} is not set")]
    Missing(String),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where Bento sends its webhook, and Slack its slash command.
    #[serde(default = "listen")]
    pub listen: String,
    /// Its own address, where Bento reads its manifest. None: it has none.
    #[serde(default)]
    pub public_url: Option<String>,
    pub bento: Bento,
    pub slack: Slack,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bento {
    pub url: String,
    /// The key it acts as: an agent of the workspace, member of the teams it files issues in (ADR-0009).
    pub api_key: Secret,
    /// What the Bento webhook that sends it the events is signed with.
    pub webhook_secret: Secret,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slack {
    /// The incoming webhook of the channel the events go to.
    pub webhook_url: Secret,
    /// The signing secret of the Slack app, which signs its slash commands.
    pub signing_secret: Secret,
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

fn listen() -> String {
    "0.0.0.0:8091".into()
}

impl Config {
    pub fn load(file: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(file).map_err(|e| ConfigError::Read(file.display().to_string(), e))?;
        Ok(toml::from_str(&text)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_reads_and_hides_its_secrets() {
        let text = include_str!("../bento-slack.example.toml").replace("env:", "");
        let config: Config = toml::from_str(&text).unwrap();
        assert_eq!(config.listen, "0.0.0.0:8091");
        assert_eq!(config.slack.signing_secret.expose(), "SLACK_SIGNING_SECRET");
        assert_eq!(format!("{:?}", config.bento.api_key), "Secret(…)", "never in a log");
        let missing = include_str!("../bento-slack.example.toml").replace("env:SLACK_WEBHOOK_URL", "env:SLACK_NOT_SET");
        assert!(toml::from_str::<Config>(&missing).unwrap_err().to_string().contains("not set"));
    }
}
