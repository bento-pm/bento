//! New versions of the desktop app, from the project's GitHub releases (#54). The app offers the newest one;
//! its installer opens only once its minisign signature checks against the key built into this copy. Desktop only:
//! the browser always runs the server's own version.

use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;

use serde::Deserialize;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

/// The repository's releases, newest first.
const RELEASES: &str = "https://api.github.com/repos/bento-pm/bento/releases?per_page=20";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// The public half of the key the release workflow signs with (`cargo packager signer generate`). Set when CI
/// builds the packages; a copy built without it sends people to the release page instead.
fn key() -> Option<&'static str> {
    option_env!("BENTO_UPDATE_KEY").filter(|key| !key.trim().is_empty())
}

#[derive(Debug, Deserialize)]
pub struct Release {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Asset {
    name: String,
    browser_download_url: String,
}

/// What the sidebar offers.
#[derive(Clone, Debug)]
pub struct Update {
    pub version: String,
    /// The release on GitHub, for whoever would rather install it by hand.
    pub page: String,
    /// The package for this system, and its signature.
    package: Option<(Asset, Asset)>,
    pub step: Step,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Offered,
    Downloading,
    /// The installer is open: it finishes there.
    Opened,
    /// The AppImage was swapped in place.
    Restart,
    Failed(String),
}

/// A version's place in the order: the numbers, then a release above its betas (`1.0.0-beta.2 < 1.0.0`).
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    numbers: [u64; 3],
    release: bool,
    pre: Vec<Part>,
}

/// Semver's order for the part after `-`: numbers below words, numbers by value.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Number(u64),
    Word(String),
}

fn version(text: &str) -> Option<Version> {
    let text = text.trim().trim_start_matches('v');
    let text = text.split('+').next().unwrap_or_default();
    let (numbers, pre) = text.split_once('-').map_or((text, None), |(numbers, pre)| (numbers, Some(pre)));
    let numbers: Vec<u64> = numbers.split('.').map(str::parse).collect::<Result<_, _>>().ok()?;
    let numbers = <[u64; 3]>::try_from(numbers).ok()?;
    let release = pre.is_none();
    let parts = pre.unwrap_or_default().split('.').filter(|part| !part.is_empty());
    let pre = parts.map(|part| part.parse().map_or_else(|_| Part::Word(part.to_owned()), Part::Number)).collect();
    Some(Version { numbers, release, pre })
}

/// The newest release above `current`. Betas are offered only to those already on one.
fn newest<'a>(releases: &'a [Release], current: &str) -> Option<&'a Release> {
    let current = version(current)?;
    let wanted = |r: &&Release| !r.draft && (!r.prerelease || !current.release);
    let releases = releases.iter().filter(wanted).filter_map(|r| Some((version(&r.tag_name)?, r)));
    releases.filter(|(v, _)| *v > current).max_by(|(a, _), (b, _)| a.cmp(b)).map(|(_, r)| r)
}

/// How this system's package ends, as the release workflow names it.
fn suffix(appimage: bool) -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("_aarch64.dmg"),
        ("macos", "x86_64") => Some("_x64.dmg"),
        ("windows", "x86_64") => Some("_x64-setup.exe"),
        ("linux", "x86_64") if appimage => Some("_x86_64.AppImage"),
        ("linux", "x86_64") => Some("_amd64.deb"),
        _ => None,
    }
}

fn offer(release: &Release, suffix: Option<&str>) -> Update {
    let package = suffix.and_then(|suffix| {
        let package = release.assets.iter().find(|a| a.name.ends_with(suffix))?;
        let signature = release.assets.iter().find(|a| a.name == format!("{}.sig", package.name))?;
        Some((package.clone(), signature.clone()))
    });
    Update {
        version: release.tag_name.trim_start_matches('v').to_owned(),
        page: release.html_url.clone(),
        package,
        step: Step::Offered,
    }
}

impl Update {
    /// It can be downloaded and checked here, rather than on the release page.
    pub fn installs_here(&self) -> bool {
        self.package.is_some() && key().is_some()
    }
}

/// Checks the base64 text of a minisign signature, as cargo-packager writes it, against `key`.
fn verifier(key: &str, signature: &str) -> Result<(minisign_verify::PublicKey, minisign_verify::Signature), String> {
    use base64::Engine;
    let text = |b64: &str| {
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).map_err(|e| e.to_string())?;
        String::from_utf8(bytes).map_err(|e| e.to_string())
    };
    let key = minisign_verify::PublicKey::decode(&text(key)?).map_err(|e| format!("update key: {e}"))?;
    let signature = minisign_verify::Signature::decode(&text(signature)?).map_err(|e| format!("signature: {e}"))?;
    Ok((key, signature))
}

/// Copies `from` into `to` and checks it against the signature as it goes. Nothing is kept when it does not match.
fn checked_copy(key: &str, signature: &str, from: &mut impl std::io::Read, to: &std::path::Path) -> Result<(), String> {
    use std::io::Write;
    let (key, signature) = verifier(key, signature)?;
    let mut check = key.verify_stream(&signature).map_err(|e| format!("signature: {e}"))?;
    let copied = (|| {
        let mut file = std::fs::File::create(to)?;
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let read = from.read(&mut buffer)?;
            let Some(chunk) = buffer.get(..read).filter(|chunk| !chunk.is_empty()) else { break };
            check.update(chunk);
            file.write_all(chunk)?;
        }
        file.sync_all()
    })();
    let result = copied.map_err(|e| e.to_string()).and_then(|()| {
        check.finalize().map_err(|_| "The download does not match its signature: it was not opened.".to_owned())
    });
    if result.is_err() {
        drop(std::fs::remove_file(to));
    }
    result
}

/// GitHub sends its downloads elsewhere: unlike the one for Bento, this agent follows redirects.
static AGENT: LazyLock<Agent> = LazyLock::new(|| {
    let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build();
    Agent::config_builder().tls_config(tls).timeout_connect(Some(Duration::from_secs(15))).build().new_agent()
});

/// The AppImage this copy runs from, if it does.
fn appimage() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from)
}

/// What GitHub offers above this version. Blocks.
pub fn check() -> Result<Option<Update>, String> {
    let mut response = AGENT
        .get(RELEASES)
        .header("Accept", "application/vnd.github+json")
        .config()
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .call()
        .map_err(|e| e.to_string())?;
    let releases = response.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let releases: Vec<Release> = serde_json::from_str(&releases).map_err(|e| e.to_string())?;
    Ok(newest(&releases, CURRENT).map(|release| offer(release, suffix(appimage().is_some()))))
}

pub enum Installed {
    /// The installer to open.
    Open(PathBuf),
    /// The AppImage was replaced: the next launch runs the new version.
    Swapped,
}

/// Downloads the package and checks its signature. Blocks.
pub fn download(update: &Update) -> Result<Installed, String> {
    let (Some((package, signature)), Some(key)) = (&update.package, key()) else {
        return Err("No signed package for this system.".to_owned());
    };
    let get = |url: &str| AGENT.get(url).call().map_err(|e| e.to_string());
    let signature = get(&signature.browser_download_url)?.body_mut().read_to_string().map_err(|e| e.to_string())?;
    // Never a path from the release: only the last part of its name.
    let name = std::path::Path::new(&package.name).file_name().ok_or("The package has no name.")?;
    let swap = appimage();
    let to = match &swap {
        // Next to it, so that the rename cannot cross file systems.
        Some(current) => current.with_extension("AppImage.new"),
        None => std::env::temp_dir().join(name),
    };
    let mut response = get(&package.browser_download_url)?;
    checked_copy(key, &signature, &mut response.body_mut().as_reader(), &to)?;
    let Some(current) = swap else { return Ok(Installed::Open(to)) };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&to, current).map_err(|e| e.to_string())?;
    Ok(Installed::Swapped)
}

/// A release on offer, as the screens' tests show it.
#[cfg(test)]
pub fn offered(version: &str) -> Update {
    Update {
        version: version.to_owned(),
        page: "https://github.com/bento-pm/bento/releases".to_owned(),
        package: None,
        step: Step::Offered,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, prerelease: bool, assets: &[&str]) -> Release {
        let assets = assets
            .iter()
            .map(|name| Asset { name: (*name).to_owned(), browser_download_url: format!("https://x/{name}") });
        Release {
            tag_name: tag.to_owned(),
            html_url: format!("https://github.com/bento-pm/bento/releases/tag/{tag}"),
            draft: false,
            prerelease,
            assets: assets.collect(),
        }
    }

    #[test]
    fn versions_are_in_semver_order() {
        let order = [
            "0.1.0",
            "0.1.1",
            "0.2.0-alpha",
            "0.2.0-beta.2",
            "0.2.0-beta.10",
            "0.2.0-rc.1",
            "v0.2.0",
            "0.10.0",
            "1.0.0",
        ];
        for pair in order.windows(2) {
            let [lower, higher] = pair else { continue };
            assert!(version(lower) < version(higher), "{lower} < {higher}");
        }
        assert_eq!(version("v1.2.3+build.5"), version("1.2.3"));
        for bad in ["", "1.2", "1.2.3.4", "one.two.three", "latest"] {
            assert_eq!(version(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_newest_release_above_this_one_is_offered() {
        let releases = [
            release("v0.3.0-beta.1", true, &[]),
            release("v0.2.1", false, &[]),
            release("nightly", false, &[]),
            release("v0.2.0", false, &[]),
        ];
        assert_eq!(newest(&releases, "0.1.0").map(|r| r.tag_name.as_str()), Some("v0.2.1"));
        assert_eq!(newest(&releases, "0.2.1").map(|r| r.tag_name.as_str()), None);
        assert_eq!(newest(&releases, "0.3.0").map(|r| r.tag_name.as_str()), None);
        // Someone on a beta gets the next one.
        assert_eq!(newest(&releases, "0.2.1-beta.1").map(|r| r.tag_name.as_str()), Some("v0.3.0-beta.1"));
        let draft = Release { draft: true, ..release("v9.0.0", false, &[]) };
        assert!(newest(&[draft], "0.1.0").is_none());
    }

    #[test]
    fn the_package_for_this_system_comes_with_its_signature() {
        let names = [
            "Bento_0.2.0_aarch64.dmg",
            "Bento_0.2.0_aarch64.dmg.sig",
            "Bento_0.2.0_x64.dmg",
            "Bento_0.2.0_x64-setup.exe",
            "Bento_0.2.0_x64-setup.exe.sig",
            "SHA256SUMS",
        ];
        let update = offer(&release("v0.2.0", false, &names), Some("_aarch64.dmg"));
        assert_eq!(update.version, "0.2.0");
        let (package, signature) = update.package.unwrap();
        assert_eq!(
            (package.name.as_str(), signature.name.as_str()),
            ("Bento_0.2.0_aarch64.dmg", "Bento_0.2.0_aarch64.dmg.sig")
        );
        // Unsigned, or not built for this system: the release page only.
        assert!(offer(&release("v0.2.0", false, &names), Some("_x64.dmg")).package.is_none());
        assert!(offer(&release("v0.2.0", false, &names), None).package.is_none());
    }

    /// Made with `cargo packager signer generate`, then `cargo packager signer sign` on `PACKAGE`.
    const TEST_KEY: &str = include_str!("update/test.pub");
    const TEST_SIGNATURE: &str = include_str!("update/test.sig");
    const PACKAGE: &[u8] = b"a package\n";

    #[test]
    fn only_a_package_that_matches_its_signature_is_kept() {
        let to = std::env::temp_dir().join(format!("bento-update-{}", std::process::id()));
        checked_copy(TEST_KEY, TEST_SIGNATURE, &mut &PACKAGE[..], &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), PACKAGE);
        std::fs::remove_file(&to).unwrap();

        let changed = checked_copy(TEST_KEY, TEST_SIGNATURE, &mut &b"a package!\n"[..], &to);
        assert!(changed.unwrap_err().contains("does not match"));
        assert!(!to.exists(), "a bad download is deleted");
    }
}
