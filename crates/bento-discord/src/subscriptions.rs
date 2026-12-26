//! Which team goes to which channel: set from Discord (`/bento subscribe`), kept in a file of its own, not in Bento.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

/// Team id → channel id, written to `file` at each change.
pub struct Subscriptions {
    file: PathBuf,
    teams: Mutex<HashMap<String, String>>,
}

impl Subscriptions {
    /// An absent file is no subscription yet.
    pub fn load(file: PathBuf) -> std::io::Result<Self> {
        let teams = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
            Err(e) => return Err(e),
        };
        Ok(Self { file, teams: Mutex::new(teams) })
    }

    pub fn channel(&self, team: &str) -> Option<String> {
        self.teams.lock().unwrap_or_else(PoisonError::into_inner).get(team).cloned()
    }

    /// The team that goes to `channel`, if one does.
    pub fn team(&self, channel: &str) -> Option<String> {
        let teams = self.teams.lock().unwrap_or_else(PoisonError::into_inner);
        teams.iter().find(|(_, to)| *to == channel).map(|(team, _)| team.clone())
    }

    /// A team goes to one channel: this one, from now on.
    pub fn set(&self, team: &str, channel: &str) -> std::io::Result<()> {
        self.change(|teams| {
            teams.insert(team.to_owned(), channel.to_owned());
        })
    }

    /// How many teams no longer go to `channel`.
    pub fn remove_channel(&self, channel: &str) -> std::io::Result<usize> {
        let mut removed = 0;
        self.change(|teams| {
            let before = teams.len();
            teams.retain(|_, to| to != channel);
            removed = before.saturating_sub(teams.len());
        })?;
        Ok(removed)
    }

    /// Changes them, then writes them whole.
    fn change(&self, change: impl FnOnce(&mut HashMap<String, String>)) -> std::io::Result<()> {
        let mut teams = self.teams.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = teams.clone();
        change(&mut changed);
        write_whole(&self.file, &changed)?;
        *teams = changed;
        Ok(())
    }
}

/// To a file beside, then over the old one: never half written. Readable by this user only, as it may hold tokens.
pub fn write_whole(file: &std::path::Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let written = file.with_extension("json.new");
    let mut out = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&written)?;
    out.write_all(&serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?)?;
    out.sync_all()?;
    std::fs::rename(&written, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("subscriptions.json");
        let subscriptions = Subscriptions::load(file.clone()).unwrap();
        subscriptions.set("eng", "1").unwrap();
        subscriptions.set("ops", "1").unwrap();
        subscriptions.set("eng", "2").unwrap();
        assert_eq!(Subscriptions::load(file.clone()).unwrap().channel("eng").as_deref(), Some("2"), "one channel");
        assert_eq!(subscriptions.remove_channel("1").unwrap(), 1);
        let again = Subscriptions::load(file).unwrap();
        assert_eq!((again.channel("ops"), again.channel("eng").as_deref()), (None, Some("2")));
    }

    #[test]
    fn a_broken_file_stops_it_rather_than_forgetting_them() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("subscriptions.json");
        std::fs::write(&file, "not json").unwrap();
        assert!(Subscriptions::load(file).is_err());
    }
}
