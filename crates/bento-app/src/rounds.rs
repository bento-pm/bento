//! What an agent is told to do this time, and the runs that go on from one another (#305): one thread, its rounds
//! counted from the first, with the cost of the whole.

use bento_api::{AgentSession, NewAgentSession, rules};
use rune::{El, Key, KeyEvent, TextEdit, Tx, col, row};

use crate::blocks::markdown;
use crate::drafts::{self, Place};
use crate::sessions::{is_open, usage_of};
use crate::state::State;
use crate::theme::{HAIRLINE, MINI, Theme, UI_MEDIUM, radius};
use crate::ui::{Tone, bare_field, label, small_button};

pub(crate) const FIELD: &str = "agent-instructions";

/// The instructions being written: for any agent of the launch menu, or for a round after an ended run.
#[derive(Default)]
pub struct Order {
    pub(crate) text: TextEdit,
    /// The run it goes on from.
    pub follows: Option<String>,
}

/// The runs, last first, in threads: those that go on from one another together, where the last of them is.
pub fn threads(list: &[AgentSession]) -> Vec<Vec<&AgentSession>> {
    let mut threads: Vec<(&str, Vec<&AgentSession>)> = Vec::new();
    for run in list {
        let first = chain(list, run).last().map_or(run.id.as_str(), |first| first.id.as_str());
        match threads.iter_mut().find(|(root, _)| *root == first) {
            Some((_, thread)) => thread.push(run),
            None => threads.push((first, vec![run])),
        }
    }
    threads.into_iter().map(|(_, thread)| thread).collect()
}

/// The run, the one it follows, and so on to the first.
fn chain<'a>(list: &'a [AgentSession], run: &'a AgentSession) -> impl Iterator<Item = &'a AgentSession> {
    let before = |run: &&AgentSession| {
        let id = run.follows.as_ref()?;
        list.iter().find(|earlier| &earlier.id == id)
    };
    // A run follows one that was there before it: no loop, but the server's word is not worth a frozen page.
    std::iter::successors(Some(run), before).take(list.len())
}

/// `Round 2`, for a run of a thread of several.
pub fn round(list: &[AgentSession], run: &AgentSession) -> Option<String> {
    let followed = list.iter().any(|later| later.follows.as_ref() == Some(&run.id));
    (run.follows.is_some() || followed).then(|| t!("rounds.round", number = chain(list, run).count()))
}

/// Above a thread of several: how many rounds, and what they used together.
pub fn total(t: &Theme, thread: &[&AgentSession]) -> El {
    let sum = |of: fn(&AgentSession) -> i64| thread.iter().fold(0i64, |sum, run| sum.saturating_add(of(run)));
    let used = usage_of(sum(|run| run.input_tokens.saturating_add(run.output_tokens)), sum(|run| run.cost_micros));
    let words: Vec<String> = [Some(tn!("rounds.rounds", thread.len())), used].into_iter().flatten().collect();
    label(words.join(" · "), MINI, t.text_secondary)
}

/// What this run was told, and where it started.
pub fn told(s: &State, t: &Theme, run: &AgentSession) -> Option<El> {
    if run.instructions.is_none() && run.from_branch.is_none() {
        return None;
    }
    let mut part = col().w_full().gap(4.0);
    if let Some(text) = &run.instructions {
        let key = format!("agent-told-{}", run.id);
        part = part.child(label(t!("rounds.instructions"), UI_MEDIUM, t.text)).child(markdown(s, t, &key, text));
    }
    let from = run.from_branch.as_ref().map(|branch| t!("rounds.from-branch", branch = branch));
    Some(part.children(from.map(|from| label(from, MINI, t.text_secondary).wrap())))
}

impl State {
    /// Opens the field, for the launch menu, or for a round after `follows`.
    pub fn write_order(&mut self, follows: Option<String>, tx: &mut Tx) {
        self.drop_draft(&Place::Order);
        self.detail.sessions.order = Some(Order { text: TextEdit::default(), follows });
        tx.focus_when_shown(FIELD, true);
    }

    fn drop_order(&mut self, tx: &mut Tx) {
        let back = match self.detail.sessions.order.take().and_then(|order| order.follows) {
            Some(run) => format!("agent-follow-{run}"),
            None => "agent-launch-button".to_owned(),
        };
        tx.focus_when_shown(back, true);
    }

    /// What to launch, with what is written.
    pub fn ordered(&self, agent: String, runs_on: Vec<String>) -> NewAgentSession {
        let order = self.detail.sessions.order.as_ref();
        let text = order.map(|order| order.text.text.trim().to_owned()).filter(|text| !text.is_empty());
        let follows = order.and_then(|order| order.follows.clone());
        NewAgentSession { agent, runs_on, instructions: text, branch: None, follows }
    }

    /// Goes on from the run, with the same agent on any of its runners.
    fn follow_up(&mut self) {
        let sessions = &self.detail.sessions;
        let follows = sessions.order.as_ref().and_then(|order| order.follows.as_ref());
        let Some(agent) = sessions.list.iter().find(|run| Some(&run.id) == follows).map(|run| run.agent.clone()) else {
            return;
        };
        self.launch_agent(agent, vec![]);
    }
}

/// Goes on from an ended run: its agent, when they may start it and it has no other run open.
pub fn follow_button(s: &State, t: &Theme, run: &AgentSession) -> Option<El> {
    let busy = s.detail.sessions.list.iter().any(|other| other.agent == run.agent && is_open(other.status));
    let may = s.detail.startable(&s.issues).any(|agent| agent.id == run.agent);
    if busy || !may || run.suggest || is_open(run.status) {
        return None;
    }
    let id = run.id.clone();
    let button = small_button(t, t!("rounds.follow-up"), Tone::Secondary).key(format!("agent-follow-{}", run.id));
    Some(button.on_press(move |s: &mut State, tx: &mut Tx| s.write_order(Some(id.clone()), tx)))
}

/// The field, with `launch` at its end: the launch menu, or a button for the agent of the run it follows.
pub fn form(s: &State, t: &Theme, order: &Order, launch: Option<El>) -> El {
    let field = bare_field(t, FIELD, t!("rounds.instructions"), &order.text)
        .w_full()
        .min_h(44.0)
        .max_len(rules::INSTRUCTIONS_MAX)
        .placeholder(t!("rounds.placeholder"), t.text_tertiary)
        .on_edit_opt(|s: &mut State| s.detail.sessions.order.as_mut().map(|order| &mut order.text))
        .on_input_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let escape = event.key == Key::Escape;
            if escape {
                s.drop_order(tx);
            }
            escape
        });
    let cancel = small_button(t, t!("common.cancel"), Tone::Ghost).key("agent-instructions-cancel");
    let follow = order.follows.is_some().then(|| {
        small_button(t, t!("sessions.launch"), Tone::Primary)
            .key("agent-instructions-launch")
            .on_press(|s: &mut State, _: &mut Tx| s.follow_up())
    });
    let buttons = row()
        .gap(6.0)
        .justify_end()
        .center_y()
        .children(drafts::button(s, t, Place::Order))
        .child(cancel.on_press(|s: &mut State, tx: &mut Tx| s.drop_order(tx)))
        .children(follow)
        .children(launch);
    let frame = col().key("agent-order").w_full().gap(4.0).px(12.0).pt(10.0).pb(8.0).radius(radius::FLOATING);
    let frame = frame.fill(t.card).border(HAIRLINE, t.border_solid).focus_within_ring(1.0, -1.0, t.accent);
    frame.child(field).children(drafts::panel(s, t, &Place::Order)).child(buttons)
}
