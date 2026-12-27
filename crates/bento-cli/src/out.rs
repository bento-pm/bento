//! What goes to the terminal. Titles, comments and errors come from a server, so from anyone: they must not drive it.

use std::io::{self, IsTerminal, Write};
use std::process::{Command, Stdio};

use serde::Serialize;

/// Private characters that stand for a style until [`render`]: whatever else controls a terminal is dropped there, in
/// one place that no text avoids.
const BOLD: char = '\u{F0001}';
const DIM: char = '\u{F0002}';
const OFF: char = '\u{F0003}';
const GREEN: char = '\u{F0004}';
const RED: char = '\u{F0005}';

pub fn bold(text: &str) -> String {
    format!("{BOLD}{text}{OFF}")
}

pub fn dim(text: &str) -> String {
    format!("{DIM}{text}{OFF}")
}

/// A diff, its lines colored by the sign they start with, which says as much alone.
pub fn diff(hunks: &str) -> String {
    let color = |line: &str| match line.chars().next() {
        Some('+') => format!("{GREEN}{line}{OFF}\n"),
        Some('-') => format!("{RED}{line}{OFF}\n"),
        Some('@') => format!("{DIM}{line}{OFF}\n"),
        _ => format!("{line}\n"),
    };
    hunks.lines().map(color).collect()
}

/// On one line, whatever it was: it cannot pass for the next row.
pub fn one(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Reorders what is around it on the screen, so that a text reads as another.
fn reorders(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

fn render(text: &str, styled: bool) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            BOLD if styled => shown.push_str("\x1b[1m"),
            DIM if styled => shown.push_str("\x1b[2m"),
            OFF if styled => shown.push_str("\x1b[0m"),
            GREEN if styled => shown.push_str("\x1b[32m"),
            RED if styled => shown.push_str("\x1b[31m"),
            BOLD | DIM | OFF | GREEN | RED => {}
            '\n' | '\t' => shown.push(c),
            c if c.is_control() || reorders(c) => {}
            c => shown.push(c),
        }
    }
    shown
}

fn styled(terminal: bool) -> bool {
    terminal && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

/// To standard output. Whoever reads it may stop before the end, as `head` does.
pub fn say(text: &str) {
    let mut out = io::stdout().lock();
    let text = render(text, styled(out.is_terminal()));
    drop(writeln!(out, "{}", text.trim_end()));
}

/// A long text, in the person's own pager when they are there to read it: `$BENTO_PAGER`, then the one git uses.
pub fn page(text: &str) {
    if !io::stdout().is_terminal() {
        return say(text);
    }
    let set = std::env::var("BENTO_PAGER").ok().filter(|v| !v.trim().is_empty());
    let git = || {
        let said = Command::new("git").args(["var", "GIT_PAGER"]).output().ok().filter(|said| said.status.success())?;
        Some(String::from_utf8_lossy(&said.stdout).trim().to_owned()).filter(|v| !v.is_empty())
    };
    let pager = set.or_else(git).unwrap_or_else(|| "less".into());
    let (shell, option) = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
    let mut command = Command::new(shell);
    command.args([option, &pager]).stdin(Stdio::piped());
    if std::env::var_os("LESS").is_none() {
        // As git does: leave at once when it fits, keep the colors, leave the text on the screen.
        command.env("LESS", "FRX");
    }
    let Ok(mut reader) = command.spawn() else { return say(text) };
    if let Some(mut to) = reader.stdin.take() {
        // They may leave before the end.
        drop(to.write_all(render(text, styled(true)).as_bytes()));
    }
    if !reader.wait().is_ok_and(|ended| ended.success()) {
        tell(&dim(&format!("The pager did not end well: {pager}")));
    }
}

/// As much as fits in `width` columns, styles apart.
pub fn fit(text: &str, width: usize) -> String {
    let mut left = width;
    let mut kept = String::new();
    for c in text.chars() {
        if matches!(c, BOLD | DIM | OFF | GREEN | RED) {
            kept.push(c);
        } else if left > 0 {
            left = left.saturating_sub(1);
            kept.push(c);
        }
    }
    kept
}

/// A whole screen, for a terminal in raw mode.
pub fn screen(lines: &[String]) -> String {
    lines.iter().map(|line| format!("{}\x1b[K\r\n", render(line, styled(true)))).collect()
}

/// To standard error: what is not the answer.
pub fn tell(text: &str) {
    let mut err = io::stderr().lock();
    let text = render(text, styled(err.is_terminal()));
    drop(writeln!(err, "{}", text.trim_end()));
}

/// The answer as JSON. serde leaves the control characters above ASCII as they are, and some terminals obey them.
pub fn json(value: &impl Serialize) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    let mut safe = String::with_capacity(text.len());
    for c in text.chars() {
        // `pretty` breaks lines between the values, never within one.
        if c != '\n' && (c.is_control() || reorders(c)) {
            safe.push_str(&format!("\\u{:04x}", u32::from(c)));
        } else {
            safe.push(c);
        }
    }
    safe
}

/// Rows under each other: every column but the last as wide as its widest.
pub fn table(rows: &[Vec<String>]) -> String {
    let width = |column: usize| rows.iter().filter_map(|row| row.get(column)).map(|t| t.chars().count()).max();
    let mut text = String::new();
    for row in rows {
        for (at, cell) in row.iter().enumerate() {
            text.push_str(cell);
            if at.saturating_add(1) < row.len() {
                let missing = width(at).unwrap_or_default().saturating_sub(cell.chars().count());
                text.push_str(&" ".repeat(missing.saturating_add(2)));
            }
        }
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_from_the_server_cannot_drive_the_terminal() {
        let title = "Fix\x1b]0;owned\x07 \u{9b}2J\r\u{202e}it\x7f";
        assert_eq!(render(&one(title), true), "Fix]0;owned 2J it");
        assert_eq!(render(&bold("a"), true), "\x1b[1ma\x1b[0m");
        assert_eq!(render(&bold("a"), false), "a");
        let sent = json(&serde_json::json!({ "title": title }));
        assert!(!sent.chars().any(|c| c != '\n' && (c.is_control() || reorders(c))), "{sent}");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&sent).unwrap()["title"], title);
    }

    #[test]
    fn columns_line_up() {
        let rows = [vec!["ENG-1".into(), "Todo".into(), "A".into()], vec!["ENG-12".into(), "À".into(), "B".into()]];
        assert_eq!(table(&rows), "ENG-1   Todo  A\nENG-12  À     B\n");
    }
}
