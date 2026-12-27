//! `bt watch`: what needs them and what runs, in one screen that follows. It is a board: whatever takes more room is
//! another command, which it opens.

use std::collections::HashSet;
use std::io::{self, BufRead, IsTerminal, Write};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use bento_sdk::types::{AttentionKind, AttentionPage, SessionWithIssue};
use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{
    Clear, ClearType, DisableLineWrap, EnableLineWrap, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode, size,
};
use crossterm::{execute, queue};

use crate::agents::{Names, session_row};
use crate::out::{self, bold, dim, fit, one, tell};
use crate::{Bt, Stop, Which, live, login, waiting_rows};

/// Between two looks: when the live connection says that something changed, when it is there, and without it.
const SOON: Duration = Duration::from_secs(1);
const SELDOM: Duration = Duration::from_secs(60);
const OFTEN: Duration = Duration::from_secs(5);
/// Between two tries to connect.
const RETRY: Duration = Duration::from_secs(30);
const KEYS: &str = "a answer  r review  s stop  Enter open  q quit";

/// The terminal, given back as it was whatever happens.
struct Screen;

impl Screen {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let screen = Self;
        execute!(io::stdout(), EnterAlternateScreen, Hide, DisableLineWrap)?;
        Ok(screen)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        drop(execute!(io::stdout(), EnableLineWrap, Show, LeaveAlternateScreen));
        drop(disable_raw_mode());
    }
}

fn failed(e: io::Error) -> Stop {
    Stop::Refused(format!("Cannot draw in this terminal: {e}"))
}

#[derive(Default)]
struct Board {
    place: String,
    waits: AttentionPage,
    runs: Vec<SessionWithIssue>,
    names: Names,
    /// The row chosen, among those that wait then those that run.
    at: usize,
    live: bool,
    /// Said at the bottom, in place of the keys.
    said: Option<String>,
}

impl Board {
    /// The issue of the row chosen.
    fn issue(&self) -> Option<&str> {
        let waits = self.waits.items.iter().map(|item| item.issue.identifier.as_str());
        waits.chain(self.runs.iter().map(|run| run.issue.identifier.as_str())).nth(self.at)
    }

    fn count(&self) -> usize {
        self.waits.items.len().saturating_add(self.runs.len())
    }

    /// Exactly `height` lines, of `width` columns at most.
    fn lines(&self, width: usize, height: usize) -> Vec<String> {
        let mut lines = Vec::new();
        let mut chosen = 0;
        let mut row = 0_usize;
        let mut section = |name: &str, count: usize, none: &str, rows: Vec<Vec<String>>| {
            lines.push(bold(&format!("{name} ({count})")));
            if rows.is_empty() {
                lines.push(format!("  {none}"));
            }
            for text in out::table(&rows).lines() {
                let here = row == self.at;
                if here {
                    chosen = lines.len();
                }
                lines.push(format!("{} {text}", if here { ">" } else { " " }));
                row = row.saturating_add(1);
            }
        };
        section("Needs you", self.waits.count, "Nothing.", waiting_rows(&self.waits));
        let runs = self.runs.iter().map(|run| session_row(run, &self.names)).collect();
        section("Running", self.runs.len(), "No session is open.", runs);

        // The first and the last lines stay: the rows move between them.
        let room = height.saturating_sub(2);
        let skipped = chosen.saturating_add(1).saturating_sub(room);
        let how = if self.live { "live" } else { "every 5 s" };
        let mut all = vec![format!("{} · {how}", bold(&one(&self.place)))];
        all.extend(lines.into_iter().skip(skipped).take(room));
        all.resize(height.saturating_sub(1), String::new());
        all.push(self.said.clone().unwrap_or_else(|| dim(KEYS)));
        all.iter().map(|line| fit(line, width)).collect()
    }

    fn draw(&self) -> io::Result<()> {
        let (width, height) = size()?;
        let text = out::screen(&self.lines(width.into(), height.into()));
        let mut to = io::stdout().lock();
        queue!(to, MoveTo(0, 0))?;
        // Without the last line break, which would scroll.
        to.write_all(text.trim_end_matches("\r\n").as_bytes())?;
        queue!(to, Clear(ClearType::FromCursorDown))?;
        to.flush()
    }
}

/// What needs an answer, to ring for what is new.
fn asking(page: &AttentionPage) -> HashSet<String> {
    page.items.iter().filter(|item| item.kind == AttentionKind::Answer).map(|item| item.id.clone()).collect()
}

/// Leaves them the time to read what a command said.
fn pause() {
    tell(&dim("Enter to go back"));
    drop(io::stdin().lock().read_line(&mut String::new()));
}

impl Bt {
    async fn look_at(&mut self, board: &mut Board) -> Result<(), Stop> {
        self.renew().await?;
        let waits = self.api.read_attention(&self.ws, None).await?;
        let runs = self.api.read_seen_sessions(&self.ws, None, None, None, None).await?;
        if runs.iter().any(|run| !board.names.contains_key(&run.session.agent)) {
            board.names = self.agent_names().await?;
        }
        (board.waits, board.runs) = (waits, runs);
        board.at = board.at.min(board.count().saturating_sub(1));
        Ok(())
    }

    pub async fn watch(&mut self, quiet: bool) -> Result<(), Stop> {
        if self.json || !io::stdout().is_terminal() || !io::stdin().is_terminal() {
            return Err(Stop::Usage("bt watch needs a terminal: a script has bt sessions --json.".into()));
        }
        let mut board = Board { place: self.profile.name.clone(), ..Board::default() };
        self.look_at(&mut board).await?;
        let mut asked = asking(&board.waits);
        let mut screen = Some(Screen::enter().map_err(failed)?);
        let mut line = live::listen(&self.server, &self.ws, &self.secret.token);
        let (mut looked, mut tried) = (Instant::now(), Instant::now());
        let (mut stale, mut dirty) = (false, true);
        let mut stopping: Option<String> = None;
        loop {
            loop {
                match line.try_recv() {
                    Ok(()) => {
                        dirty |= !board.live;
                        (stale, board.live) = (true, true);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        dirty |= board.live;
                        board.live = false;
                        if tried.elapsed() >= RETRY {
                            tried = Instant::now();
                            line = live::listen(&self.server, &self.ws, &self.secret.token);
                        }
                        break;
                    }
                }
            }
            let turn = if stale {
                SOON
            } else if board.live {
                SELDOM
            } else {
                OFTEN
            };
            if looked.elapsed() >= turn {
                match self.look_at(&mut board).await {
                    Ok(()) => board.said = None,
                    Err(Stop::Offline(why)) => board.said = Some(format!("{}. Trying again…", one(&why))),
                    Err(other) => return Err(other),
                }
                (looked, stale, dirty) = (Instant::now(), false, true);
                let now = asking(&board.waits);
                if !quiet && !now.is_subset(&asked) {
                    drop(io::stdout().write_all(b"\x07"));
                }
                asked = now;
            }
            if dirty {
                board.draw().map_err(failed)?;
                dirty = false;
            }
            if !event::poll(Duration::from_millis(200)).map_err(failed)? {
                continue;
            }
            dirty = true;
            let Event::Key(key) = event::read().map_err(failed)? else { continue };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            if let Some(issue) = stopping.take() {
                board.said = None;
                if key.code == KeyCode::Char('y') {
                    drop(screen.take());
                    self.aside(self.halt(Some(&issue)).await);
                    screen = Some(Screen::enter().map_err(failed)?);
                    stale = true;
                }
                continue;
            }
            let issue = board.issue().map(str::to_owned);
            match (key.code, issue) {
                (KeyCode::Char('c'), _) if key.modifiers.contains(KeyModifiers::CONTROL) => return Ok(()),
                (KeyCode::Char('q') | KeyCode::Esc, _) => return Ok(()),
                (KeyCode::Down | KeyCode::Char('j'), _) => {
                    board.at = board.at.saturating_add(1).min(board.count().saturating_sub(1));
                }
                (KeyCode::Up | KeyCode::Char('k'), _) => board.at = board.at.saturating_sub(1),
                (KeyCode::Char('s'), Some(issue)) => {
                    board.said = Some(format!("Stop the session of {issue}? y to stop it, any other key to leave it"));
                    stopping = Some(issue);
                }
                (KeyCode::Enter, Some(issue)) => match self.issue(Some(&issue)).await {
                    Ok(found) => match self.link(&found).await {
                        Ok(link) => {
                            login::open(&link);
                            board.said = Some(link);
                        }
                        Err(e) => board.said = Some(e.words()),
                    },
                    Err(e) => board.said = Some(e.words()),
                },
                (KeyCode::Char(key @ ('a' | 'r')), Some(issue)) => {
                    drop(screen.take());
                    let done = if key == 'a' {
                        self.reply(Some(&issue), None).await
                    } else {
                        self.review(&Which { issue: Some(issue), url: None }, false).await
                    };
                    self.aside(done);
                    screen = Some(Screen::enter().map_err(failed)?);
                    stale = true;
                }
                _ => {}
            }
        }
    }

    /// After a command run beside the board.
    fn aside(&self, done: Result<(), Stop>) {
        if let Err(e) = done {
            tell(&format!("bt: {}", e.words()));
        }
        pause();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(count: usize) -> Board {
        let run = |n: usize| {
            serde_json::from_value(serde_json::json!({
                "session": { "id": n.to_string(), "issue": "i", "agent": "a", "started_by": null, "owner": null,
                    "invited": [], "suggest": false, "status": "running", "runs_on": [], "runner": null,
                    "external_url": null, "input_tokens": 0, "output_tokens": 0, "cost_micros": 420_000,
                    "summary": null, "branch": null, "pull_request": null, "waiting_for": null, "lease_until": null,
                    "created_at": "", "updated_at": "", "ended_at": null },
                "issue": { "id": "i", "identifier": format!("ENG-{n}"), "team": "t", "title": "A long title ".repeat(12),
                    "description": null, "description_version": null, "state": "s", "priority": "none", "estimate": null,
                    "due_date": null, "creator": null, "assignee": null, "created_at": "", "updated_at": "",
                    "started_at": null, "completed_at": null, "canceled_at": null, "trashed_at": null },
            }))
            .unwrap()
        };
        let names = Names::from([("a".into(), "Fixer".into())]);
        Board { place: "b.example/acme".into(), runs: (1..=count).map(run).collect(), names, ..Board::default() }
    }

    fn plain(lines: &[String]) -> Vec<String> {
        lines.iter().map(|line| line.chars().filter(|c| u32::from(*c) < 0xF_0000).collect()).collect()
    }

    #[test]
    fn the_board_fits_its_terminal_and_keeps_the_chosen_row_in_sight() {
        for (width, height) in [(80, 24), (40, 6), (5, 2)] {
            for at in [0, 29] {
                let lines = plain(&Board { at, ..board(30) }.lines(width, height));
                assert_eq!(lines.len(), height);
                assert!(lines.iter().all(|line| line.chars().count() <= width), "{lines:?}");
            }
        }
        let lines = plain(&Board { at: 29, ..board(30) }.lines(80, 24));
        assert!(lines[22].starts_with("> ENG-30  running  Fixer  $0.42"), "{lines:?}");
        assert_eq!((lines[0].as_str(), lines[23].as_str()), ("b.example/acme · every 5 s", KEYS));
        assert_eq!(Board { at: 29, ..board(30) }.issue(), Some("ENG-30"));
        assert_eq!(board(0).issue(), None);
    }
}
