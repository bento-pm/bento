use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ipnet::IpNet;
use serde::{Deserialize, Deserializer};
use url::Url;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "listen")]
    pub listen: String,
    /// Bento's own address, which sends `/shell` here (ADR-0032).
    pub public_url: Url,
    pub web_dir: PathBuf,
    pub images_dir: PathBuf,
    /// What the guests may reach although it is private, or at Bento's own address: an internal forge.
    #[serde(default, deserialize_with = "networks")]
    pub private_networks: Vec<IpNet>,
    /// What `/metrics` asks for. None: there is no `/metrics`.
    #[serde(default)]
    pub metrics_token: Option<String>,
}

/// `10.0.0.7/32, 10.1.0.0/24`.
fn networks<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<IpNet>, D::Error> {
    let ranges = String::deserialize(from)?;
    let ranges = ranges.split(',').map(str::trim).filter(|range| !range.is_empty());
    ranges
        .map(|range| {
            range.parse().map_err(|_| serde::de::Error::custom(format!("{range} is not a range such as 10.0.0.0/24")))
        })
        .collect()
}

fn listen() -> String {
    "0.0.0.0:8093".into()
}

impl Config {
    /// `file` may be missing when the variables set everything.
    pub fn load(file: &Path, env: HashMap<String, String>) -> Result<Self, config::ConfigError> {
        let env = config::Environment::with_prefix("BENTO_SHELL")
            .prefix_separator("__")
            .separator("__")
            .source(Some(env.into_iter().filter(|(_, value)| !value.is_empty()).collect()));
        config::Config::builder()
            .add_source(config::File::from(file).format(config::FileFormat::Toml).required(false))
            .add_source(env)
            .build()?
            .try_deserialize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_reads_and_variables_win() {
        let example = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/bento-shell.example.toml"));
        let env = [
            ("BENTO_SHELL__PUBLIC_URL", "https://b.example"),
            ("BENTO_SHELL__PRIVATE_NETWORKS", "10.0.0.7/32, fd00::/64"),
            ("BENTO_SHELL__LISTEN", ""),
            ("BENTO_URL", "no"),
        ];
        let config = Config::load(example, env.map(|(k, v)| (k.into(), v.into())).into()).unwrap();
        assert_eq!((config.listen.as_str(), config.public_url.as_str()), ("0.0.0.0:8093", "https://b.example/"));
        assert_eq!(config.private_networks.len(), 2);
        let wrong = [("BENTO_SHELL__PRIVATE_NETWORKS", "10.0.0.7")].map(|(k, v)| (k.into(), v.into()));
        assert!(Config::load(example, wrong.into()).is_err());
        assert!(Config::load(Path::new("/nonexistent"), HashMap::new()).is_err(), "public_url has no default");
    }
}
