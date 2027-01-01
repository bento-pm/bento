//! Keeps what the client knows up to date with what others do: the changes the server sends, what to do
//! with them, and the connection that carries them.

use std::time::Duration;

use bento_api::{Account, Change, LiveMessage, Team};
use rune::Tx;

use crate::client::{Failure, Heard};
use crate::documents::Told;
use crate::route::Route;
use crate::state::State;

/// The longest wait before trying again, in seconds.
const WAIT_MAX: u64 = 60;

#[derive(Default)]
pub struct Live {
    /// What is known holds every change up to this one. `None`: ask the server where it is.
    last: Option<i64>,
    /// Changes are coming: what is known is up to date.
    pub on: bool,
    /// Failures in a row.
    failures: u32,
    wait: Option<Duration>,
    /// When to try again, on the clock of `poll`.
    due: Option<f64>,
    /// Goes up with each connection: what an older one still says is ignored.
    turn: u64,
    /// What was told about documents, for `hear_documents`.
    pub documents: Vec<Told>,
    /// It is heard in the next frame.
    pub in_frame: bool,
}

impl State {
    /// Follows the current workspace from `last`, or stops.
    pub fn follow(&mut self, last: Option<i64>) {
        // They are in the workspace that was left.
        self.documents.clear();
        self.live = Live { last, turn: self.live.turn, ..Live::default() };
        self.connect();
    }

    fn connect(&mut self) {
        self.live.turn = self.live.turn.wrapping_add(1);
        let turn = self.live.turn;
        let Some(workspace) = self.workspace_path() else { return self.client.hang_up() };
        let after = self.live.last.map(|last| format!("?after={last}")).unwrap_or_default();
        self.client.listen(format!("{workspace}/live{after}"), move |s, heard, tx| {
            if s.live.turn != turn {
                return;
            }
            match heard {
                Heard::Opened => {
                    (s.live.on, s.live.failures) = (true, 0);
                    s.open_documents();
                }
                Heard::Message(text) => s.hear(&text, tx),
                Heard::Closed => s.lost(),
            }
        });
    }

    fn lost(&mut self) {
        let wait = 2u64.saturating_pow(self.live.failures).min(WAIT_MAX);
        self.live.failures = self.live.failures.saturating_add(1);
        self.live.on = false;
        self.lose_documents();
        self.live.wait = Some(Duration::from_secs(wait));
    }

    /// Tries again when it is time. `now` is in seconds.
    pub fn reconnect(&mut self, now: f64, tx: &mut Tx) {
        if let Some(wait) = self.live.wait.take() {
            self.live.due = Some(now + wait.as_secs_f64());
        }
        let Some(due) = self.live.due else { return };
        if due > now {
            return tx.wake_after(Duration::from_secs_f64(due - now));
        }
        self.live.due = None;
        let turn = self.live.turn;
        // A browser does not say why a connection is refused: the session may be over.
        self.get("/api/v1/me", move |s, account: Result<Account, Failure>, tx| {
            let (true, Some(current)) = (s.live.turn == turn, s.workspace_id()) else { return };
            match account {
                Ok(account) if account.workspaces.iter().any(|w| w.id == current) => s.connect(),
                // They are no longer in this workspace.
                Ok(account) => {
                    s.set_account(account);
                    s.show(Route::Issues, tx);
                }
                Err(failure) if failure.status == 401 => s.sign_out(tx),
                Err(_) => s.lost(),
            }
        });
    }

    fn hear(&mut self, text: &str, tx: &mut Tx) {
        match serde_json::from_str(text) {
            Ok(LiveMessage::Reload { last }) => {
                self.live.last = Some(last);
                self.issues.forget();
                self.load_teams();
                self.load_inbox();
                self.load_attention();
            }
            Ok(LiveMessage::Changes { last, changes }) => {
                self.live.last = Some(last);
                self.take(changes, tx);
            }
            Ok(LiveMessage::Document { issue, update, has }) => {
                self.live.documents.push(Told::Document(issue, update, has));
            }
            Ok(LiveMessage::Edits { issue, updates }) => self.live.documents.push(Told::Edits(issue, updates)),
            Ok(LiveMessage::DocumentClosed { issue }) => self.live.documents.push(Told::Closed(issue)),
            Ok(LiveMessage::Here { issue, person }) => self.live.documents.push(Told::Here(issue, person)),
            Ok(LiveMessage::Gone { issue, connection }) => {
                self.live.documents.push(Told::Gone(issue, connection));
            }
            // The server is newer than this client. Loading everything again still works.
            Err(e) => {
                eprintln!("a change is not understood: {e}");
                self.client.hang_up();
                self.live.last = None;
                self.lost();
            }
        }
    }

    fn take(&mut self, changes: Vec<Change>, tx: &mut Tx) {
        let (mut open_changed, mut open_gone, mut teams) = (false, false, Vec::new());
        let mut links_changed = false;
        let mut sessions_changed = false;
        let mut projects = false;
        let mut attention = false;
        let mut cycles: Vec<String> = Vec::new();
        for change in changes {
            match change {
                Change::Issue(issue) => {
                    // Its project, before or now, counts it.
                    projects |= issue.project.is_some()
                        || self.issues.read(&issue.id).is_some_and(|known| known.project.is_some());
                    // Its cycle, before or now, counts it.
                    let before = self.issues.read(&issue.id).map(|known| (known.team.clone(), known.cycle.is_some()));
                    if issue.cycle.is_some() {
                        cycles.push(issue.team.clone());
                    }
                    if let Some((team, true)) = before {
                        cycles.push(team);
                    }
                    open_changed |= self.detail.issue().is_some_and(|open| {
                        let open = bento_api::Issue { description: None, description_version: None, ..open.clone() };
                        // Not what this page has just saved itself.
                        open.id == issue.id && open != *issue
                    });
                    // A sub-issue, or one of those shown, changed.
                    links_changed |= self.detail.issue().is_some_and(|open| {
                        // The open issue reads its links again with itself.
                        open.id != issue.id
                            && (issue.parent.as_ref() == Some(&open.id) || self.detail.links.shows(&issue.id))
                    });
                    // Closed, or given to them: a run that failed no longer matters, or a merge request is theirs.
                    let me = self.account().and_then(|account| account.current()).map(|w| &w.member);
                    attention |=
                        self.attention.holds(&issue.id) || (issue.assignee.is_some() && issue.assignee.as_ref() == me);
                    self.issues.put(*issue);
                }
                Change::IssueGone { id } => {
                    open_gone |= self.detail.issue().is_some_and(|open| open.id == id);
                    self.issues.remove(&id);
                }
                Change::Comment(comment) => self.hear_comment(*comment),
                Change::Labels => self.load_labels(),
                Change::Views => self.load_views(),
                Change::Projects => {
                    projects = true;
                    if self.initiatives.open.is_some() {
                        self.initiatives_changed();
                    }
                }
                Change::Initiatives => self.initiatives_changed(),
                Change::Docs => self.docs_changed(),
                Change::Cycles { team } => cycles.push(team),
                Change::States { team } => self.states_changed(team),
                Change::Inbox => self.load_inbox(),
                Change::Attention => attention = true,
                Change::AgentSessions { issue } => {
                    sessions_changed |= self.detail.issue().is_some_and(|open| open.id == issue);
                }
                Change::Links { issue } => {
                    if self.detail.issue().is_some_and(|open| open.id == issue) {
                        self.load_code();
                        if let Route::Review { .. } = self.route {
                            self.load_reviews();
                        }
                        // A push may leave a proof behind.
                        sessions_changed |= self.detail.sessions.list.iter().any(|run| !run.evidence.is_empty());
                    }
                }
                Change::Suggestion { issue } => {
                    if self.detail.issue().is_some_and(|open| open.id == issue) {
                        self.load_suggestion();
                    }
                }
                Change::Team(team) => {
                    teams.push(team.id.clone());
                    self.put_team(team);
                }
            }
        }
        self.refresh_issues();
        cycles.sort();
        cycles.dedup();
        for team in cycles {
            self.hear_cycles(&team);
        }
        if attention {
            self.load_attention();
        }
        if projects {
            self.hear_projects();
        }
        if open_gone {
            self.show(Route::NotFound, tx);
        } else if open_changed {
            self.refresh_issue();
        }
        if links_changed && !open_gone {
            self.load_links();
        }
        if sessions_changed && !open_gone {
            self.load_sessions();
            self.load_issue_actions();
        }
        if !teams.is_empty() {
            self.refresh_people(&teams);
        }
    }

    fn put_team(&mut self, team: Team) {
        let Some(list) = &mut self.teams.list else { return };
        list.retain(|known| known.id != team.id);
        list.push(team);
        // As the server orders them.
        list.sort_by_key(|team| (team.name.to_lowercase(), team.key.clone()));
    }
}
