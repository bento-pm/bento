//! What `bento-git` connects: one Bento server, as one API key, and repositories on forges.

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
    #[error("{0}: GitLab merges as its project is set to, or squashes: merge_method is merge or squash there")]
    Rebase(String),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where forges send their webhooks.
    #[serde(default = "listen")]
    pub listen: String,
    /// Its own address, where Bento reads its manifest. None: it has none.
    #[serde(default)]
    pub public_url: Option<String>,
    /// How often every open merge request is read again, in seconds: what a missed webhook dropped comes back.
    #[serde(default = "reconcile_seconds")]
    pub reconcile_seconds: u64,
    pub bento: Bento,
    /// Where it keeps where each pass left off; without it, the first pass after a start reads everything again.
    #[serde(default)]
    pub database: Option<Database>,
    #[serde(default, rename = "repository")]
    pub repositories: Vec<Repository>,
}

/// A schema of its own in Bento's database (ADR-0033).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Database {
    /// Such as `postgres://bento_git:…@db:5432/bento`: Bento's database, best as a role of its own.
    pub url: Secret,
    #[serde(default = "schema")]
    pub schema: String,
}

fn schema() -> String {
    "git".into()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bento {
    pub url: String,
    /// The key `bento-git` acts as: an agent of the workspace, member of the teams whose issues it links (ADR-0009).
    pub api_key: Secret,
    /// The secret of the Bento webhook that sends `bento-git` the changes made in Bento, for two-way sync. Without it,
    /// those reach the forges at the next pass.
    #[serde(default)]
    pub webhook_secret: Option<Secret>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForgeKind {
    Forgejo,
    Github,
    Gitlab,
}

/// How a merge request goes into its target branch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    #[default]
    Merge,
    Squash,
    Rebase,
}

impl Method {
    /// As GitHub and Forgejo call it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repository {
    pub forge: ForgeKind,
    /// The forge's address, such as `https://codeberg.org`.
    pub url: String,
    /// `owner/name`.
    pub name: String,
    pub token: Secret,
    /// What the forge signs its webhooks with.
    pub webhook_secret: Secret,
    /// Merge what people ask for in Bento, once approved (#309). The token must then write there.
    #[serde(default)]
    pub merge: bool,
    #[serde(default)]
    pub merge_method: Method,
    /// Keep the repository's issues and a project's in sync, both ways (#190).
    #[serde(default)]
    pub issues: Option<IssueSync>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueSync {
    /// The key of the team the issues are made in, such as `ENG`.
    pub team: String,
    /// The name (or id) of the project.
    pub project: String,
    /// Whether the first pass imports closed issues too.
    #[serde(default)]
    pub import_closed: bool,
    /// Forge logins and the email of the member each is, so that assignees follow.
    #[serde(default)]
    pub members: std::collections::BTreeMap<String, String>,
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
    "0.0.0.0:8090".into()
}

fn reconcile_seconds() -> u64 {
    300
}

impl Config {
    pub fn load(file: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(file).map_err(|e| ConfigError::Read(file.display().to_string(), e))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let config: Self = toml::from_str(text)?;
        let rebased = |repo: &&Repository| repo.forge == ForgeKind::Gitlab && repo.merge_method == Method::Rebase;
        match config.repositories.iter().find(rebased) {
            Some(repo) => Err(ConfigError::Rebase(repo.name.clone())),
            None => Ok(config),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_come_from_the_environment_files_or_the_text() {
        let dir = std::env::temp_dir().join(format!("bento-git-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let token = dir.join("token");
        std::fs::write(&token, "forge-token\n").unwrap();
        let text = format!(
            r#"
            [bento]
            url = "http://bento:8080"
            api_key = "bento_key"

            [[repository]]
            forge = "forgejo"
            url = "https://git.example.org"
            name = "acme/billing"
            token = "file:{}"
            webhook_secret = "env:PATH"

            [repository.issues]
            team = "ENG"
            project = "Billing"
            members = {{ ann = "ann@example.com" }}
            "#,
            token.display()
        );
        let config = Config::parse(&text).unwrap();
        assert_eq!((config.listen.as_str(), config.reconcile_seconds), ("0.0.0.0:8090", 300));
        let repo = &config.repositories[0];
        assert_eq!((repo.token.expose(), repo.forge), ("forge-token", ForgeKind::Forgejo));
        assert_eq!((repo.merge, repo.merge_method), (false, Method::Merge), "nothing is merged unless it is said");
        let rebase =
            text.replace("[repository.issues]", "merge = true\nmerge_method = \"rebase\"\n[repository.issues]");
        assert_eq!(Config::parse(&rebase).unwrap().repositories[0].merge_method, Method::Rebase);
        assert!(matches!(Config::parse(&rebase.replace("forgejo", "gitlab")), Err(ConfigError::Rebase(_))));
        assert!(!repo.webhook_secret.expose().is_empty());
        let issues = repo.issues.as_ref().unwrap();
        assert_eq!(
            (issues.team.as_str(), issues.import_closed, issues.members["ann"].as_str()),
            ("ENG", false, "ann@example.com")
        );
        assert!(config.bento.webhook_secret.is_none());
        assert_eq!(format!("{:?}", config.bento.api_key), "Secret(…)", "never in a log");
        let missing = text.replace("env:PATH", "env:BENTO_GIT_NOT_SET");
        assert!(Config::parse(&missing).unwrap_err().to_string().contains("BENTO_GIT_NOT_SET"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
