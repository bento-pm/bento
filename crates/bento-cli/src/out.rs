//! What goes to the terminal. Titles, comments and errors come from a server, so from anyone: they must not drive it.

use std::io::{self, IsTerminal, Write};

use serde::Serialize;

/// Private characters that stand for a style until [`render`]: whatever else controls a terminal is dropped there, in
/// one place that no text avoids.
const BOLD: char = '\u{F0001}';
const DIM: char = '\u{F0002}';
const OFF: char = '\u{F0003}';

pub fn bold(text: &str) -> String {
    format!("{BOLD}{text}{OFF}")
}

pub fn dim(text: &str) -> String {
    format!("{DIM}{text}{OFF}")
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
            BOLD | DIM | OFF => {}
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
