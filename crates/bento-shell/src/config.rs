use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "listen")]
    pub listen: String,
    /// Bento's own address, which sends `/shell` here (ADR-0032).
    pub public_url: String,
    pub web_dir: PathBuf,
    pub images_dir: PathBuf,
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
        let env = [("BENTO_SHELL__PUBLIC_URL", "https://b.example"), ("BENTO_SHELL__LISTEN", ""), ("BENTO_URL", "no")];
        let config = Config::load(example, env.map(|(k, v)| (k.into(), v.into())).into()).unwrap();
        assert_eq!((config.listen.as_str(), config.public_url.as_str()), ("0.0.0.0:8093", "https://b.example"));
        assert!(Config::load(Path::new("/nonexistent"), HashMap::new()).is_err(), "public_url has no default");
    }
}
