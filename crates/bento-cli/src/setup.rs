//! `bt setup claude`: Bento's MCP server in Claude Code, through its own command, and the skill that says how to use it.

use std::fs;
use std::io::{self, BufRead, IsTerminal};
use std::net::{IpAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::Duration;

use crate::out::{bold, one, say, tell};
use crate::{Stop, config};

const SKILL: &str = include_str!("../../../skills/bento/SKILL.md");

fn claude(args: &[&str]) -> Option<Output> {
    // From npm, on Windows, it is a script.
    let programs: &[&str] = if cfg!(windows) { &["claude", "claude.cmd"] } else { &["claude"] };
    programs.iter().find_map(|program| Command::new(program).args(args).output().ok())
}

fn run(args: &[&str]) -> Result<(), Stop> {
    let ran = claude(args).ok_or_else(|| Stop::Refused("Cannot run claude.".into()))?;
    if ran.status.success() {
        return Ok(());
    }
    Err(Stop::Refused(format!("claude {}: {}", args.join(" "), String::from_utf8_lossy(&ran.stderr).trim())))
}

/// The URL in what `claude mcp get` prints.
fn url_in(said: &str) -> Option<&str> {
    said.lines().find_map(|line| line.trim().strip_prefix("URL: ")).map(str::trim)
}

fn skill_path() -> Result<PathBuf, Stop> {
    let set = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from);
    let folder = set.or_else(|| Some(std::env::home_dir()?.join(".claude")));
    let folder = folder.ok_or_else(|| Stop::Refused("Cannot tell where your home folder is.".into()))?;
    Ok(folder.join("skills").join("bento").join("SKILL.md"))
}

/// Whether an address is of this machine or of a private network.
fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            // 100.64.0.0/10: shared by carriers, and by Tailscale.
            let shared = matches!(ip.octets(), [100, 64..=127, ..]);
            ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || shared
        }
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unicast_link_local() || ip.is_unique_local() || ip.is_unspecified(),
    }
}

/// Why claude.ai cannot reach the server, as far as one can tell from here.
fn hidden(server: &str) -> Option<&'static str> {
    if !server.starts_with("https://") {
        return Some("it needs HTTPS");
    }
    let url = url::Url::parse(server).ok()?;
    if url.port_or_known_default() != Some(443) {
        return Some("it needs port 443");
    }
    let mut found = (url.host_str()?.trim_matches(['[', ']']), 443).to_socket_addrs().ok()?;
    found.all(|at| is_private(at.ip())).then_some("its address is on a private network")
}

/// That Bento answers there: without a token, it says how to sign in.
async fn answers(url: &str) -> bool {
    let Ok(http) = reqwest::Client::builder().timeout(Duration::from_secs(10)).build() else { return false };
    let asked = http.post(url).send().await;
    asked.is_ok_and(|said| said.status().as_u16() == 401 && said.headers().contains_key("www-authenticate"))
}

fn agreed(yes: bool) -> Result<bool, Stop> {
    if yes {
        return Ok(true);
    }
    if !io::stdin().is_terminal() {
        return Err(Stop::Usage("Nothing was changed. To agree without a terminal: --yes".into()));
    }
    tell("Go on? [y/N]");
    let mut typed = String::new();
    io::stdin().lock().read_line(&mut typed).map_err(|e| Stop::Refused(e.to_string()))?;
    let yes = matches!(typed.trim().to_lowercase().as_str(), "y" | "yes");
    if !yes {
        tell("Nothing was changed.");
    }
    Ok(yes)
}

pub async fn set_up(profile: Option<&str>, remove: bool, yes: bool) -> Result<(), Stop> {
    let config = config::read()?;
    let server = &config.find(profile)?.server;
    let url = format!("{server}/mcp");
    let path = skill_path()?;
    let failed = |e: io::Error| Stop::Refused(format!("{}: {e}", path.display()));
    let skill = match fs::read_to_string(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        read => Some(read.map_err(failed)?),
    };
    let there = claude(&["mcp", "get", "bento"]);
    let has_claude = there.is_some();
    let known =
        there.filter(|said| said.status.success()).map(|said| String::from_utf8_lossy(&said.stdout).into_owned());
    let known = known.as_deref().map(|said| url_in(said).unwrap_or("another program").to_owned());
    let connected = known.as_ref() == Some(&url);

    if remove {
        let mine = skill.as_deref() == Some(SKILL);
        if skill.is_some() && !mine {
            tell(&format!("{} is not as this bt wrote it: it stays.", path.display()));
        }
        if !connected && !mine {
            say("Nothing to remove.");
            return Ok(());
        }
        let mut plan = "This removes:\n".to_owned();
        plan.push_str(&if connected {
            format!("  the MCP server bento, {url}, from Claude Code\n")
        } else {
            String::new()
        });
        plan.push_str(&if mine { format!("  the skill {}\n", path.display()) } else { String::new() });
        say(&plan);
        if !agreed(yes)? {
            return Ok(());
        }
        if connected {
            run(&["mcp", "remove", "--scope", "user", "bento"])?;
        }
        if mine {
            fs::remove_file(&path).map_err(failed)?;
            // Their own files in it, if any, keep it.
            drop(path.parent().map(fs::remove_dir));
        }
        say("Removed. Bento still lists Claude in Settings, Connected apps: revoke it there.");
        return Ok(());
    }

    if let Some(other) = known.as_ref().filter(|_| !connected) {
        return Err(Stop::Refused(format!(
            "Claude Code has an MCP server bento already, {}. To replace it: claude mcp remove bento, then run this again.",
            one(other)
        )));
    }
    if !answers(&url).await {
        return Err(Stop::Refused(format!("{url} does not answer as Bento does. Nothing was changed.")));
    }
    let write_skill = has_claude && skill.as_deref() != Some(SKILL);
    if has_claude && !connected || write_skill {
        let mut plan = "This adds to Claude Code, for you, in every project:\n".to_owned();
        if !connected {
            plan.push_str(&format!("  the MCP server bento, {url}\n"));
        }
        if write_skill {
            let how = if skill.is_some() { ", in place of the one there" } else { "" };
            plan.push_str(&format!("  the skill {}{how}\n", path.display()));
        }
        say(&plan);
        if !agreed(yes)? {
            return Ok(());
        }
        if !connected {
            run(&["mcp", "add", "--transport", "http", "--scope", "user", "bento", &url])?;
        }
        if write_skill {
            path.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| fs::write(&path, SKILL)).map_err(failed)?;
        }
        say(&format!(
            "Done. In Claude Code: {}, bento, Authenticate. Then ask: what needs me?\n\
             To approve and merge from there too, tick the box on the page it opens.",
            bold("/mcp")
        ));
    } else if has_claude {
        say("Claude Code is set up already: nothing was changed.");
    } else {
        say("Claude Code is not here: there is no claude command. Install it, then run this again.");
    }

    let mut text = format!("\n{}\n", bold("Claude Desktop, claude.ai and your phone"));
    if let Some(why) = hidden(server) {
        text.push_str(&format!("They connect from Anthropic's cloud, which cannot reach {server}: {why}.\n"));
    } else {
        text.push_str(&format!("In Connectors, Add custom connector, with OAuth: {url}\n"));
        text.push_str("Then paste the skill in the instructions of a project: https://github.com/bento-pm/bento/wiki/From-Anywhere\n");
    }
    text.push_str(&format!("\n{}\nIn ~/.cursor/mcp.json:\n", bold("Cursor")));
    text.push_str(&format!("{{ \"mcpServers\": {{ \"bento\": {{ \"url\": \"{url}\" }} }} }}\n"));
    say(&text);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_claude_ai_cannot_reach_is_told() {
        for server in
            ["http://b.example", "https://localhost", "https://10.0.0.4", "https://100.90.1.2", "https://[::1]"]
        {
            assert!(hidden(server).is_some(), "{server}");
        }
        assert_eq!(hidden("https://1.1.1.1:8443"), Some("it needs port 443"));
        assert_eq!(hidden("https://1.1.1.1"), None);
    }

    #[test]
    fn the_url_claude_knows_is_read() {
        let said = "bento:\n  Scope: User config\n  Type: http\n  URL: https://b.example/mcp\n\nTo remove this server, run: x\n";
        assert_eq!(url_in(said), Some("https://b.example/mcp"));
        assert_eq!(url_in("bento:\n  Type: stdio\n"), None);
    }
}
