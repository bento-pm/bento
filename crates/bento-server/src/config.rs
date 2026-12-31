//! Instance settings: defaults, then `bento.toml`, then the environment. See bento.example.toml.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use bento_domain::{GroupRole, GroupRules, Role, WorkspaceDetails};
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
    pub retention: Retention,
    /// Made at start when their URL is free (ADR-0048).
    #[serde(default)]
    pub workspace: Vec<NamedWorkspace>,
    /// What the groups of the providers give (ADR-0047).
    #[serde(default)]
    pub provider: Vec<ProviderGroups>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedWorkspace {
    /// Its key in the URL.
    pub key: String,
    pub name: String,
}

impl NamedWorkspace {
    /// The key as typed: `[[provider.roles]]` names it to the letter.
    pub fn details(&self) -> WorkspaceDetails {
        WorkspaceDetails { url_key: self.key.clone(), ..crate::workspace::details(&self.name, "", "", Vec::new()) }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderGroups {
    /// As typed in Settings → Sign-in.
    issuer: String,
    #[serde(default = "groups_claim")]
    groups_claim: String,
    #[serde(default)]
    admin_groups: Vec<String>,
    #[serde(default)]
    roles: Vec<ProviderRole>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderRole {
    group: String,
    workspace: String,
    #[serde(deserialize_with = "given_role")]
    role: Role,
}

fn groups_claim() -> String {
    "groups".into()
}

fn given_role<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Role, D::Error> {
    let text = String::deserialize(from)?;
    Role::parse(&text)
        .filter(|role| *role != Role::Owner)
        .ok_or_else(|| serde::de::Error::custom(format!("{text} is not a role a group gives: admin, member or guest")))
}

impl From<ProviderGroups> for GroupRules {
    fn from(of: ProviderGroups) -> Self {
        let role = |r: ProviderRole| GroupRole { group: r.group, workspace: r.workspace, role: r.role };
        Self {
            issuer: of.issuer,
            claim: of.groups_claim,
            admins: of.admin_groups,
            roles: of.roles.into_iter().map(role).collect(),
        }
    }
}

/// `server.public_url`, for the pages that have no access to the settings. Set once at start.
pub static PUBLIC_URL: OnceLock<String> = OnceLock::new();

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
    /// 32 bytes in base64, that seal the secrets of webhooks. Without it there are no webhooks.
    pub instance_key: Option<String>,
    /// Private ranges webhooks may reach, such as `10.0.0.0/24` for services next to Bento (ADR-0020). Empty: none.
    /// A TOML list, or one string of ranges split by commas, as an environment variable gives it.
    #[serde(deserialize_with = "networks")]
    pub webhook_private_networks: Vec<ipnet::IpNet>,
    /// What a scraper sends as `Authorization: Bearer …` to read `/metrics`. Without it there is no `/metrics`.
    pub metrics_token: Option<String>,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            port: 8080,
            public_url: "http://localhost:8080".into(),
            assets_dir: "assets".into(),
            web_dir: "target/web".into(),
            instance_key: None,
            webhook_private_networks: Vec::new(),
            metrics_token: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Retention {
    pub change_log_days: NonZeroU16,
    pub events_days: NonZeroU16,
}

impl Default for Retention {
    fn default() -> Self {
        Self { change_log_days: days(30), events_days: days(365) }
    }
}

const fn days(n: u16) -> NonZeroU16 {
    match NonZeroU16::new(n) {
        Some(n) => n,
        None => NonZeroU16::MIN,
    }
}

/// Names from before bento.toml. The BENTO__ name wins when both are set.
const SHORT_NAMES: [(&str, &str); 3] = [
    ("DATABASE_URL", "BENTO__DATABASE__URL"),
    ("PORT", "BENTO__SERVER__PORT"),
    ("PUBLIC_URL", "BENTO__SERVER__PUBLIC_URL"),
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
        let config: Self = config::Config::builder()
            .add_source(config::File::from(file).format(config::FileFormat::Toml).required(false))
            .add_source(
                config::Environment::with_prefix("BENTO").prefix_separator("__").separator("__").source(Some(settings)),
            )
            .build()?
            .try_deserialize()?;
        // Only one would count, and it would not say which.
        let mut issuers = HashSet::new();
        if let Some(twice) = config.provider.iter().find(|p| !issuers.insert(p.issuer.as_str())) {
            let why = format!("two [[provider]] have the issuer {}", twice.issuer);
            return Err(config::ConfigError::Message(why).into());
        }
        let mut keys = HashSet::new();
        for workspace in &config.workspace {
            let wrong = match crate::workspace::check(&workspace.details(), None) {
                Ok(()) if keys.insert(&workspace.key) => continue,
                Ok(()) => "two [[workspace]] have this key.",
                Err(why) => why,
            };
            let why = format!("[[workspace]] {}: {wrong}", workspace.key);
            return Err(config::ConfigError::Message(why).into());
        }
        Ok(config)
    }
}

fn networks<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<ipnet::IpNet>, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Given {
        List(Vec<String>),
        Text(String),
    }
    let given = match Given::deserialize(from)? {
        Given::List(list) => list,
        Given::Text(text) => text.split(',').map(str::to_owned).collect(),
    };
    given
        .iter()
        .map(|range| range.trim())
        .filter(|range| !range.is_empty())
        .map(|range| {
            range.parse().map_err(|_| serde::de::Error::custom(format!("{range} is not a range such as 10.0.0.0/24")))
        })
        .collect()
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
        let c = load("", &[("DATABASE_URL", "postgres://x"), ("PUBLIC_URL", "")]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((c.database.url.as_str(), c.server.port), ("postgres://x", 8080));
        assert_eq!(c.server.public_url, "http://localhost:8080");
        assert_eq!((c.retention.change_log_days.get(), c.retention.events_days.get()), (30, 365));
    }

    #[test]
    fn the_environment_wins_over_the_file() {
        let toml = "[database]\nurl = 'file'\n[server]\nport = 1\npublic_url = 'https://file'";
        let env = [("PORT", "2"), ("BENTO__SERVER__PORT", "3"), ("PUBLIC_URL", "https://env"), ("BENTO_PORT", "9")];
        let c = load(toml, &env).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((c.database.url.as_str(), c.server.port), ("file", 3));
        assert_eq!(c.server.public_url, "https://env");
    }

    #[test]
    fn private_ranges_come_as_a_list_or_split_by_commas() {
        let file = load("[database]\nurl = 'x'\n[server]\nwebhook_private_networks = ['10.0.0.0/24']", &[]).unwrap();
        assert_eq!(file.server.webhook_private_networks, ["10.0.0.0/24".parse::<ipnet::IpNet>().unwrap()]);
        let env = [("DATABASE_URL", "x"), ("BENTO__SERVER__WEBHOOK_PRIVATE_NETWORKS", "10.0.0.0/24, fd00::/64")];
        assert_eq!(load("", &env).unwrap().server.webhook_private_networks.len(), 2);
        let wrong = [("DATABASE_URL", "x"), ("BENTO__SERVER__WEBHOOK_PRIVATE_NETWORKS", "10.0.0.0/33")];
        assert!(load("", &wrong).err().unwrap().contains("10.0.0.0/33"));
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
    fn groups_give_roles() {
        let toml = "[database]\nurl = 'x'\n[[provider]]\nissuer = 'https://id.b.c'\nadmin_groups = ['root']\n\
                    [[provider.roles]]\ngroup = 'dev'\nworkspace = 'umami'\nrole = 'member'";
        let rules: Vec<GroupRules> = load(toml, &[]).unwrap().provider.into_iter().map(Into::into).collect();
        let dev = GroupRole { group: "dev".into(), workspace: "umami".into(), role: Role::Member };
        let (issuer, claim) = ("https://id.b.c".into(), "groups".into());
        assert_eq!(rules, [GroupRules { issuer, claim, admins: vec!["root".into()], roles: vec![dev] }]);
        let twice = format!("{toml}\n[[provider]]\nissuer = 'https://id.b.c'");
        assert!(load(&twice, &[]).err().unwrap().contains("two [[provider]]"));
        for wrong in ["owner", "boss"] {
            assert!(load(&toml.replace("member", wrong), &[]).err().unwrap().contains(wrong));
        }
    }

    #[test]
    fn workspaces_are_named() {
        let toml = "[database]\nurl = 'x'\n[[workspace]]\nkey = 'umami'\nname = 'Umami team'";
        let made = load(toml, &[]).unwrap().workspace[0].details();
        assert_eq!((made.url_key.as_str(), made.name.as_str()), ("umami", "Umami team"));
        for wrong in ["Umami", "u", "settings"] {
            assert!(load(&toml.replace("'umami'", &format!("'{wrong}'")), &[]).err().unwrap().contains(wrong));
        }
        assert!(load(&toml.replace("Umami team", " "), &[]).err().unwrap().contains("Name"));
        let twice = format!("{toml}\n[[workspace]]\nkey = 'umami'\nname = 'Other'");
        assert!(load(&twice, &[]).err().unwrap().contains("two [[workspace]]"));
    }

    #[test]
    fn mistakes_are_refused() {
        let db = "[database]\nurl = 'x'\n";
        for (toml, word) in [
            ("", "database"),
            ("[sever]\nport = 1", "sever"),
            ("[server]\nprot = 1", "prot"),
            ("[retention]\nchange_log_days = 0", "change_log_days"),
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
