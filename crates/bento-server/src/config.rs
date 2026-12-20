//! Instance settings: defaults, then `bento.toml`, then the environment. See bento.example.toml.

use std::collections::HashMap;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};

use bento_domain::{Slug, TeamKey};
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0}")]
    Invalid(#[from] config::ConfigError),
    #[error("cannot read the file named by {variable}: {source}")]
    Secret { variable: String, source: std::io::Error },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub database: Database,
    #[serde(default)]
    pub server: Server,
    #[serde(default)]
    pub storage: Storage,
    #[serde(default)]
    pub sessions: Sessions,
    #[serde(default)]
    #[expect(dead_code, reason = "read by sign-up, which does not exist yet")]
    pub signup: Signup,
    #[serde(default)]
    #[expect(dead_code, reason = "read by workspace creation, which does not exist yet")]
    pub workspaces: Workspaces,
    #[serde(default)]
    #[expect(dead_code, reason = "read by attachment upload, which does not exist yet")]
    pub uploads: Uploads,
    #[serde(default)]
    pub retention: Retention,
    #[serde(default)]
    pub bootstrap: Bootstrap,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Database {
    pub url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Server {
    pub port: u16,
    pub public_url: String,
    pub assets_dir: PathBuf,
    /// The Rune client compiled by `task app:web`.
    pub web_dir: PathBuf,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            port: 8080,
            public_url: "http://localhost:8080".into(),
            assets_dir: "assets".into(),
            web_dir: "target/web".into(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "lowercase")]
pub enum Storage {
    Disk { path: PathBuf },
    S3 { bucket: String, region: String, endpoint: Option<String>, access_key_id: String, secret_access_key: String },
}

impl Default for Storage {
    fn default() -> Self {
        Self::Disk { path: "data/blobs".into() }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Sessions {
    pub days: NonZeroU16,
}

impl Default for Sessions {
    fn default() -> Self {
        Self { days: days(30) }
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Signup {
    pub open: bool,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Workspaces {
    pub created_by: WorkspaceCreators,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceCreators {
    #[default]
    Admins,
    Everyone,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Uploads {
    pub max_mib: u16,
}

impl Default for Uploads {
    fn default() -> Self {
        Self { max_mib: 25 }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Retention {
    pub change_log_days: NonZeroU16,
    /// `None` keeps events forever.
    pub events_days: Option<NonZeroU16>,
}

impl Default for Retention {
    fn default() -> Self {
        Self { change_log_days: days(30), events_days: None }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Bootstrap {
    pub admin_email: String,
    pub admin_password: Option<String>,
    #[serde(deserialize_with = "checked")]
    pub workspace_slug: Slug,
    pub workspace_name: String,
    #[serde(deserialize_with = "checked")]
    pub team_key: TeamKey,
    pub team_name: String,
}

impl Default for Bootstrap {
    #[expect(clippy::expect_used, reason = "literals, read by test `defaults`")]
    fn default() -> Self {
        Self {
            admin_email: "admin@bento.local".into(),
            admin_password: None,
            workspace_slug: Slug::try_from("bento".to_string()).expect("valid slug"),
            workspace_name: "Bento".into(),
            team_key: TeamKey::try_from("CORE".to_string()).expect("valid key"),
            team_name: "Core".into(),
        }
    }
}

const fn days(n: u16) -> NonZeroU16 {
    match NonZeroU16::new(n) {
        Some(n) => n,
        None => NonZeroU16::MIN,
    }
}

fn checked<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: TryFrom<String, Error = bento_domain::InvalidName>,
{
    T::try_from(String::deserialize(d)?).map_err(serde::de::Error::custom)
}

/// Names from before bento.toml. The BENTO__ name wins when both are set.
const SHORT_NAMES: [(&str, &str); 5] = [
    ("DATABASE_URL", "BENTO__DATABASE__URL"),
    ("PORT", "BENTO__SERVER__PORT"),
    ("PUBLIC_URL", "BENTO__SERVER__PUBLIC_URL"),
    ("ADMIN_EMAIL", "BENTO__BOOTSTRAP__ADMIN_EMAIL"),
    ("ADMIN_PASSWORD", "BENTO__BOOTSTRAP__ADMIN_PASSWORD"),
];

impl Config {
    /// `file` may be missing. An empty variable counts as unset.
    pub fn load(file: &Path, env: HashMap<String, String>) -> Result<Self, ConfigError> {
        let mut settings = HashMap::new();
        for (name, value) in env.into_iter().filter(|(_, value)| !value.is_empty()) {
            let (name, value) = match name.strip_suffix("_FILE") {
                Some(target) if is_ours(target) => {
                    let text = std::fs::read_to_string(&value)
                        .map_err(|source| ConfigError::Secret { variable: name.clone(), source })?;
                    (target.to_string(), text.trim_end_matches(['\r', '\n']).to_string())
                }
                _ => (name, value),
            };
            if is_ours(&name) {
                settings.insert(name, value);
            }
        }
        for (short, full) in SHORT_NAMES {
            if let Some(value) = settings.remove(short) {
                settings.entry(full.to_string()).or_insert(value);
            }
        }
        Ok(config::Config::builder()
            .add_source(config::File::from(file).format(config::FileFormat::Toml).required(false))
            .add_source(
                config::Environment::with_prefix("BENTO").prefix_separator("__").separator("__").source(Some(settings)),
            )
            .build()?
            .try_deserialize()?)
    }
}

fn is_ours(name: &str) -> bool {
    name.starts_with("BENTO__") || SHORT_NAMES.iter().any(|(short, _)| *short == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(toml: &str, env: &[(&str, &str)]) -> Result<Config, String> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bento.toml");
        std::fs::write(&file, toml).unwrap();
        let env = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Config::load(&file, env).map_err(|e| e.to_string())
    }

    #[test]
    fn defaults() {
        let c = load("", &[("DATABASE_URL", "postgres://x"), ("ADMIN_PASSWORD", "")]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((c.database.url.as_str(), c.server.port), ("postgres://x", 8080));
        assert_eq!((c.sessions.days.get(), c.retention.change_log_days.get()), (30, 30));
        assert_eq!((c.bootstrap.workspace_slug.as_str(), c.bootstrap.team_key.as_str()), ("bento", "CORE"));
        assert!(c.bootstrap.admin_password.is_none() && c.retention.events_days.is_none());
        assert!(matches!(c.storage, Storage::Disk { .. }));
    }

    #[test]
    fn the_environment_wins_over_the_file() {
        let toml = "[database]\nurl = 'file'\n[server]\nport = 1\n[storage]\nkind = 'disk'\npath = '/srv'";
        let env = [("PORT", "2"), ("BENTO__SERVER__PORT", "3"), ("ADMIN_PASSWORD", "0123"), ("BENTO_PORT", "9")];
        let c = load(toml, &env).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((c.database.url.as_str(), c.server.port), ("file", 3));
        assert_eq!(c.bootstrap.admin_password.as_deref(), Some("0123"), "a password of digits stays text");
        assert!(matches!(c.storage, Storage::Disk { path } if path == Path::new("/srv")));
    }

    #[test]
    fn secrets_come_from_files() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("url");
        std::fs::write(&secret, "postgres://secret\n").unwrap();
        let c = load("", &[("DATABASE_URL_FILE", secret.to_str().unwrap())]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(c.database.url, "postgres://secret");
        let missing = load("", &[("DATABASE_URL_FILE", "/nowhere")]).err().unwrap();
        assert!(missing.contains("DATABASE_URL_FILE"), "{missing}");
    }

    #[test]
    fn mistakes_are_refused() {
        let db = "[database]\nurl = 'x'\n";
        for (toml, word) in [
            ("", "database"),
            ("[sever]\nport = 1", "sever"),
            ("[server]\nprot = 1", "prot"),
            ("[bootstrap]\nteam_key = 'eng'", "team key"),
            ("[sessions]\ndays = 0", "days"),
            ("[storage]\nkind = 's3'", "bucket"),
        ] {
            let toml = if toml.is_empty() { String::new() } else { format!("{db}{toml}") };
            let error = load(&toml, &[]).err().unwrap();
            assert!(error.contains(word), "{toml}: {error}");
        }
    }

    #[test]
    fn the_example_file_is_valid() {
        let example = include_str!("../../../bento.example.toml");
        load(example, &[]).unwrap_or_else(|e| panic!("{e}"));
        let all = example.lines().map(|l| l.strip_prefix("#: ").unwrap_or(l)).collect::<Vec<_>>().join("\n");
        load(&all, &[]).unwrap_or_else(|e| panic!("with the optional lines: {e}"));
    }
}
