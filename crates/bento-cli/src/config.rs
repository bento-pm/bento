//! The workspaces `bt` is signed in to, and their tokens (ADR-0036).

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use bento_sdk::types::ReviewNote;
use keyring_core::{Entry, Error::NoEntry};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{Stop, login};

const SERVICE: &str = "bento-bt";

/// One workspace of one server: a token opens no other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// `bento.example.com/acme`, as it was when they signed in.
    pub name: String,
    pub server: String,
    /// Id of the workspace.
    pub workspace: String,
    pub in_keychain: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Config {
    pub current: Option<String>,
    pub profiles: Vec<Profile>,
    /// What `bt take --with` starts when it does not say, such as `claude`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with: Option<String>,
}

/// An API key, or the tokens of an OAuth grant.
#[derive(Clone, Serialize, Deserialize)]
pub struct Secret {
    pub token: String,
    pub refresh: Option<Refresh>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Refresh {
    pub token: String,
    pub client_id: String,
    /// When `Secret::token` ends, in seconds since 1970.
    pub ends: u64,
}

impl Secret {
    pub fn works(&self) -> bool {
        // A minute ahead: the request takes some time, and the clocks differ.
        self.refresh.as_ref().is_none_or(|refresh| refresh.ends > now().saturating_add(60))
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_secs()).unwrap_or_default()
}

fn folder() -> Result<PathBuf, Stop> {
    let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = set("XDG_CONFIG_HOME")
        .or_else(|| set("APPDATA").filter(|_| cfg!(windows)))
        .or_else(|| set("HOME").map(|home| home.join(".config")));
    Ok(base.ok_or_else(|| Stop::Refused("There is no home folder to keep the configuration in.".into()))?.join("bt"))
}

fn failed(path: &Path) -> impl Fn(io::Error) -> Stop {
    let path = path.display().to_string();
    move |e| Stop::Refused(format!("{path}: {e}"))
}

fn read_file<T: DeserializeOwned + Default>(name: &str) -> Result<T, Stop> {
    let path = folder()?.join(name);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| Stop::Refused(format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(failed(&path)(e)),
    }
}

/// Only its owner reads it, from its first byte, and it is replaced whole or not at all.
fn write_file(name: &str, value: &impl Serialize) -> Result<(), Stop> {
    let path = folder()?.join(name);
    let next = path.with_extension("new");
    let text = serde_json::to_vec_pretty(value).map_err(|e| Stop::Refused(e.to_string()))?;
    let write = || {
        if let Err(e) = fs::remove_file(&next)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
        let mut file = private(&next)?;
        file.write_all(&text)?;
        file.sync_all()?;
        fs::rename(&next, &path)
    };
    write().map_err(failed(&path))
}

/// A new file that only its owner reads.
pub fn private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Held until dropped: a refresh token works once, and using it twice revokes the grant.
fn lock() -> Result<File, Stop> {
    let folder = folder()?;
    fs::create_dir_all(&folder).map_err(failed(&folder))?;
    let path = folder.join("lock");
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(failed(&path))?;
    file.lock().map_err(failed(&path))?;
    Ok(file)
}

/// What `bt review` last showed of a merge request: an approval is of this commit.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Shown {
    pub head: String,
    /// When, in seconds since 1970.
    pub at: u64,
    /// The files of its diff, with a hash of each, to tell what a push changes.
    pub files: BTreeMap<String, String>,
    /// What they wrote on it and did not send yet.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub notes: Vec<ReviewNote>,
}

type AllShown = BTreeMap<String, Shown>;
const SHOWN: &str = "shown.json";
const SHOWN_SECONDS: u64 = 60 * 24 * 3600;

pub fn shown(of: &str) -> Result<Option<Shown>, Stop> {
    Ok(read_file::<AllShown>(SHOWN)?.remove(of))
}

pub fn show(of: &str, shown: Shown) -> Result<(), Stop> {
    let _held = lock()?;
    let mut all: AllShown = read_file(SHOWN)?;
    all.retain(|_, old| old.at.saturating_add(SHOWN_SECONDS) > now());
    all.insert(of.to_owned(), shown);
    write_file(SHOWN, &all)
}

type Tokens = BTreeMap<String, Secret>;
const TOKENS: &str = "tokens.json";

fn keychain(name: &str) -> keyring_core::Result<Entry> {
    if keyring_core::get_default_store().is_none() {
        #[cfg(target_os = "macos")]
        let store = apple_native_keyring_store::keychain::Store::new()?;
        #[cfg(windows)]
        let store = windows_native_keyring_store::Store::new()?;
        #[cfg(all(unix, not(target_os = "macos")))]
        let store = zbus_secret_service_keyring_store::Store::new()?;
        keyring_core::set_default_store(store);
    }
    Entry::new(SERVICE, name)
}

fn read_secret(profile: &Profile) -> Result<Secret, Stop> {
    let gone = || Stop::SignedOut(format!("The token of {} is gone.", profile.name));
    if !profile.in_keychain {
        return read_file::<Tokens>(TOKENS)?.remove(&profile.name).ok_or_else(gone);
    }
    match keychain(&profile.name).and_then(|entry| entry.get_password()) {
        Ok(text) => serde_json::from_str(&text).map_err(|_| gone()),
        Err(NoEntry) => Err(gone()),
        Err(e) => Err(Stop::Refused(format!("The system's keychain does not answer: {e}"))),
    }
}

fn write_secret(profile: &Profile, secret: &Secret) -> Result<(), Stop> {
    if profile.in_keychain {
        let text = serde_json::to_string(secret).map_err(|e| Stop::Refused(e.to_string()))?;
        return keychain(&profile.name)
            .and_then(|entry| entry.set_password(&text))
            .map_err(|e| Stop::Refused(format!("The system's keychain does not answer: {e}")));
    }
    let mut all: Tokens = read_file(TOKENS)?;
    all.insert(profile.name.clone(), secret.clone());
    write_file(TOKENS, &all)
}

fn drop_secret(profile: &Profile) -> Result<(), Stop> {
    if profile.in_keychain {
        return match keychain(&profile.name).and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(NoEntry) => Ok(()),
            Err(e) => Err(Stop::Refused(format!("The system's keychain does not answer: {e}"))),
        };
    }
    let mut all: Tokens = read_file(TOKENS)?;
    all.remove(&profile.name);
    write_file(TOKENS, &all)
}

/// Keeps a workspace, which becomes the current one. Says where its token is.
pub fn keep(mut profile: Profile, secret: &Secret) -> Result<String, Stop> {
    let _held = lock()?;
    let mut config: Config = read_file("config.json")?;
    profile.in_keychain = true;
    let place = match write_secret(&profile, secret) {
        Ok(()) => "the system's keychain".to_owned(),
        Err(why) => {
            profile.in_keychain = false;
            write_secret(&profile, secret)?;
            let path = folder()?.join(TOKENS);
            let why = if let Stop::Refused(why) = why { why } else { String::new() };
            format!("{}, which only you can read. {why}", path.display())
        }
    };
    // Signed in again, and its token has moved: the old one stays nowhere.
    if let Some(old) = config.profiles.iter().find(|p| p.name == profile.name && p.in_keychain != profile.in_keychain) {
        drop_secret(old)?;
    }
    config.current = Some(profile.name.clone());
    config.profiles.retain(|other| other.name != profile.name);
    config.profiles.push(profile);
    config.profiles.sort_by(|a, b| a.name.cmp(&b.name));
    write_file("config.json", &config)?;
    Ok(place)
}

pub fn read() -> Result<Config, Stop> {
    read_file("config.json")
}

/// Makes it the current one.
pub fn choose(wanted: &str) -> Result<Profile, Stop> {
    let _held = lock()?;
    let mut config: Config = read()?;
    let profile = config.find(Some(wanted))?.clone();
    config.current = Some(profile.name.clone());
    write_file("config.json", &config)?;
    Ok(profile)
}

/// Forgets it and its token.
pub fn forget(wanted: Option<&str>) -> Result<Profile, Stop> {
    let _held = lock()?;
    let mut config: Config = read()?;
    let profile = config.find(wanted)?.clone();
    drop_secret(&profile)?;
    config.profiles.retain(|other| other.name != profile.name);
    if config.current.as_ref() == Some(&profile.name) {
        config.current = None;
    }
    write_file("config.json", &config)?;
    Ok(profile)
}

impl Config {
    /// By its whole name, or by its workspace when no other server has one of that name.
    pub fn find(&self, wanted: Option<&str>) -> Result<&Profile, Stop> {
        if self.profiles.is_empty() {
            return Err(Stop::SignedOut("You are not signed in.".into()));
        }
        let names = || self.profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ");
        let Some(wanted) = wanted.or(self.current.as_deref()) else {
            return Err(Stop::Usage(format!("Say which workspace, with `bt use`: {}.", names())));
        };
        if let Some(found) = self.profiles.iter().find(|p| p.name == wanted) {
            return Ok(found);
        }
        let mut short = self.profiles.iter().filter(|p| p.name.rsplit('/').next() == Some(wanted));
        match (short.next(), short.next()) {
            (Some(found), None) => Ok(found),
            _ => Err(Stop::Usage(format!("Not one workspace you are signed in to: {wanted}. There are {}.", names()))),
        }
    }
}

/// A token that works, traded for a new one when it is over.
pub async fn secret(profile: &Profile) -> Result<Secret, Stop> {
    let secret = read_secret(profile)?;
    if secret.works() {
        return Ok(secret);
    }
    let held = tokio::task::spawn_blocking(lock).await.map_err(|e| Stop::Refused(e.to_string()))??;
    // Another `bt` may have done it while this one waited.
    let secret = read_secret(profile)?;
    let Some(refresh) = secret.refresh.as_ref().filter(|_| !secret.works()) else { return Ok(secret) };
    let next = login::refresh(&profile.server, refresh).await?;
    write_secret(profile, &next)?;
    drop(held);
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(name: &str) -> Profile {
        Profile { name: name.into(), server: String::new(), workspace: String::new(), in_keychain: false }
    }

    #[test]
    fn a_workspace_is_found_by_its_short_name_only_when_there_is_one() {
        let mut config = Config {
            current: None,
            profiles: vec![at("a.example/acme"), at("b.example/acme"), at("b.example/lab")],
            with: None,
        };
        assert!(matches!(config.find(None), Err(Stop::Usage(_))), "none chosen");
        assert_eq!(config.find(Some("lab")).unwrap().name, "b.example/lab");
        assert!(matches!(config.find(Some("acme")), Err(Stop::Usage(_))), "on two servers");
        assert_eq!(config.find(Some("a.example/acme")).unwrap().name, "a.example/acme");
        config.current = Some("b.example/acme".into());
        assert_eq!(config.find(None).unwrap().name, "b.example/acme");
        assert!(matches!(Config::default().find(None), Err(Stop::SignedOut(_))));
    }

    #[test]
    fn a_key_always_works_and_a_token_until_a_minute_before_its_end() {
        let with = |ends| Secret {
            token: "t".into(),
            refresh: Some(Refresh { token: "r".into(), client_id: "c".into(), ends }),
        };
        assert!(Secret { token: "bento_k".into(), refresh: None }.works());
        assert!(with(now().saturating_add(3600)).works());
        assert!(!with(now().saturating_add(30)).works());
    }

    #[cfg(unix)]
    #[test]
    fn a_private_file_is_its_owners_and_never_one_already_there() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x");
        let made = private(&path).unwrap();
        assert_eq!(made.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert!(private(&path).is_err());
    }
}
