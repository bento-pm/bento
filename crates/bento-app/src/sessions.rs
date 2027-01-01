//! The runs of agents on an issue, on its page (#51): who runs it, where, what it does as it does it, and what it
//! made. Members of its team launch an agent, on any of its runners or on one. Its owner or an admin cancels a run;
//! they, or those they invited, answer it when it waits for them (#137, ADR-0015).

use std::collections::{BTreeSet, HashMap};

use bento_api::{AgentSession, Runner, SessionAnswer, SessionInvite, SessionLogEntry, SessionLogPage, SessionStatus};
use rune::{El, TextEdit, Tx, col, el, row};
use rune_kit::{MenuItem, MenuState};

use crate::client::{Body, Failure};
use crate::icons;
use crate::issue::moment;
use crate::state::{State, request};
use crate::theme::{MINI, MINI_MEDIUM, SECTION, TAG, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{Tone, field, label, pill, small_button};

#[derive(Default)]
pub struct Sessions {
    /// The last first.
    pub list: Vec<AgentSession>,
    /// What each run did, the oldest first, for the runs that are open on the page: its last page, and the pages
    /// before it they asked for.
    log: HashMap<String, Vec<SessionLogEntry>>,
    /// Where the steps not loaded end, per run: `None` once its first step is.
    earlier: HashMap<String, Option<String>>,
    /// The launch menu offers the machines not heard from lately too.
    pub offline: bool,
    /// Runs whose steps are shown. The last one is, until they close it.
    shown: Vec<String>,
    closed: Vec<String>,
    pub runners: Vec<Runner>,
    pub launch_menu: MenuState,
    /// The "Invite to answer" menu, per run.
    invite_menus: HashMap<String, MenuState>,
    /// What they type to a run that waits for any text, per run.
    replies: HashMap<String, TextEdit>,
    /// The instructions being written.
    pub order: Option<crate::rounds::Order>,
    /// The proofs unfolded, by the key of their line.
    pub proofs: BTreeSet<String>,
    error: Option<String>,
}

pub fn status_name(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Pending => t!("sessions.status-pending"),
        SessionStatus::Running => t!("sessions.status-running"),
        SessionStatus::Waiting => t!("sessions.status-waiting"),
        SessionStatus::Succeeded => t!("sessions.status-succeeded"),
        SessionStatus::Failed => t!("sessions.status-failed"),
        SessionStatus::Canceled => t!("sessions.status-canceled"),
    }
}

pub fn is_open(status: SessionStatus) -> bool {
    matches!(status, SessionStatus::Pending | SessionStatus::Running | SessionStatus::Waiting)
}

/// `12,345 tokens · $0.42`; nothing before a runner reports.
pub fn usage(session: &AgentSession) -> Option<String> {
    usage_of(session.input_tokens.saturating_add(session.output_tokens), session.cost_micros)
}

pub fn usage_of(tokens: i64, cost_micros: i64) -> Option<String> {
    if tokens == 0 && cost_micros == 0 {
        return None;
    }
    let digits = tokens.to_string();
    let mut grouped = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && digits.len().saturating_sub(at).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let cost = cost(cost_micros).map(|cost| format!(" · {cost}")).unwrap_or_default();
    Some(format!("{}{cost}", t!("sessions.tokens", tokens = grouped)))
}

pub fn cost(micros: i64) -> Option<String> {
    match micros {
        0 => None,
        micros if micros < 10_000 => Some(t!("sessions.under-cent").to_owned()),
        micros => Some(format!("${:.2}", micros as f64 / 1_000_000.0)),
    }
}

#[cfg(test)]
impl crate::issue::Detail {
    pub fn sessions_log(&self, session: &str) -> &[SessionLogEntry] {
        self.sessions.log.get(session).map(Vec::as_slice).unwrap_or_default()
    }
}

impl State {
    fn sessions_path(&self) -> Option<String> {
        let (workspace, issue) = (self.workspace_path()?, self.detail.issue()?);
        Some(format!("{workspace}/issues/{}/agent-sessions", issue.id))
    }

    /// The runs of the open issue, and the steps of those shown.
    pub fn load_sessions(&mut self) {
        let Some(path) = self.sessions_path() else { return };
        let asked = path.clone();
        self.get(&path, move |s, list: Result<Vec<AgentSession>, Failure>, _| {
            if s.sessions_path() != Some(asked) {
                return;
            }
            match list {
                Ok(list) => {
                    let sessions = &mut s.detail.sessions;
                    let last = list.first().map(|session| session.id.clone());
                    sessions.list = list;
                    sessions.error = None;
                    if let Some(last) =
                        last.filter(|last| !sessions.closed.contains(last) && !sessions.shown.contains(last))
                    {
                        sessions.shown.push(last);
                    }
                    for id in sessions.shown.clone() {
                        s.load_log(&id);
                    }
                    s.load_proof_files();
                }
                Err(failure) => s.detail.sessions.error = Some(failure.message),
            }
        });
    }

    /// The machines that took runs of the workspace's agents, to launch one there.
    pub fn load_runners(&mut self) {
        let Some(workspace) = self.workspace_path() else { return };
        self.get(&format!("{workspace}/runners"), move |s, runners: Result<Vec<Runner>, Failure>, _| {
            // Without them, an agent still runs on any of its runners.
            if let Ok(runners) = runners {
                s.detail.sessions.runners = runners;
            }
        });
    }

    /// The last page of what the run did, then what it does next, page after page.
    fn load_log(&mut self, session: &str) {
        let Some(path) = self.sessions_path() else { return };
        let last = self.detail.sessions.log.get(session).and_then(|log| log.last()).map(|entry| entry.id.clone());
        let after = last.map(|last| format!("?after={last}")).unwrap_or_default();
        let first = after.is_empty();
        let (id, asked) = (session.to_owned(), path.clone());
        self.get(&format!("{path}/{session}/log{after}"), move |s, page: Result<SessionLogPage, Failure>, _| {
            if s.sessions_path() != Some(asked) {
                return;
            }
            let page = match page {
                Ok(page) => page,
                Err(failure) => return s.detail.sessions.error = Some(failure.message),
            };
            let sessions = &mut s.detail.sessions;
            if first {
                sessions.earlier.insert(id.clone(), page.earlier);
            }
            let log = sessions.log.entry(id.clone()).or_default();
            let known = log.last().map(|entry| entry.id.clone()).unwrap_or_default();
            log.extend(page.entries.into_iter().filter(|entry| entry.id > known));
            if page.next.is_some() {
                s.load_log(&id);
            }
        });
    }

    /// The page before the first step loaded.
    fn load_earlier(&mut self, session: &str) {
        let Some(path) = self.sessions_path() else { return };
        let Some(Some(before)) = self.detail.sessions.earlier.get(session).cloned() else { return };
        let (id, asked) = (session.to_owned(), path.clone());
        let url = format!("{path}/{session}/log?before={before}");
        self.get(&url, move |s, page: Result<SessionLogPage, Failure>, _| {
            if s.sessions_path() != Some(asked) {
                return;
            }
            let page = match page {
                Ok(page) => page,
                Err(failure) => return s.detail.sessions.error = Some(failure.message),
            };
            let sessions = &mut s.detail.sessions;
            // Asked twice before the first answer: the second page is already there.
            if sessions.earlier.get(&id) != Some(&Some(before)) {
                return;
            }
            sessions.earlier.insert(id.clone(), page.earlier);
            let log = sessions.log.entry(id).or_default();
            let first = log.first().map(|entry| entry.id.clone());
            let older = page.entries.into_iter().filter(|entry| first.as_ref().is_none_or(|first| entry.id < *first));
            log.splice(0..0, older);
        });
    }

    fn show_steps(&mut self, session: &str, shown: bool) {
        let sessions = &mut self.detail.sessions;
        sessions.shown.retain(|id| id != session);
        sessions.closed.retain(|id| id != session);
        if shown {
            sessions.shown.push(session.to_owned());
            self.load_log(session);
        } else {
            sessions.closed.push(session.to_owned());
        }
    }

    pub fn launch_agent(&mut self, agent: String, runs_on: Vec<String>) {
        let Some(path) = self.sessions_path() else { return };
        let body = Body::json(&self.ordered(agent, runs_on));
        let asked = path.clone();
        self.change(request("POST", &path, body), move |s, list: Result<Vec<AgentSession>, Failure>, _| {
            if s.sessions_path() != Some(asked) {
                return;
            }
            match list {
                Ok(list) => {
                    s.detail.sessions.list = list;
                    s.detail.sessions.order = None;
                    s.done(t!("sessions.launched"));
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    /// The workspace they are in, and whether they own the run.
    fn as_owner(&self, session: &AgentSession) -> Option<(bool, bool)> {
        let w = self.account()?.current()?;
        Some((w.is_admin(), session.owner.as_ref() == Some(&w.member)))
    }

    /// Its owner, an admin, or one they invited answers it (ADR-0015).
    pub(crate) fn may_answer(&self, session: &AgentSession) -> bool {
        let me = self.account().and_then(|account| account.current()).map(|w| &w.member);
        self.may_invite(session) || me.is_some_and(|me| session.invited.contains(me))
    }

    /// Its owner or an admin cancels it (ADR-0015).
    pub(crate) fn may_cancel(&self, session: &AgentSession) -> bool {
        self.may_invite(session)
    }

    /// Its owner or an admin lets others answer it.
    pub(crate) fn may_invite(&self, session: &AgentSession) -> bool {
        self.as_owner(session).is_some_and(|(admin, owner)| admin || owner)
    }

    fn invite(&mut self, session: &str, member: String, on: bool) {
        let Some(path) = self.sessions_path() else { return };
        let asked = path.clone();
        let req = if on {
            request("POST", &format!("{path}/{session}/invited"), Body::json(&SessionInvite { member }))
        } else {
            request("DELETE", &format!("{path}/{session}/invited/{member}"), Body::None)
        };
        self.change(req, move |s, list: Result<Vec<AgentSession>, Failure>, _| {
            if s.sessions_path() != Some(asked) {
                return;
            }
            match list {
                Ok(list) => {
                    s.detail.sessions.list = list;
                    s.done(if on { t!("sessions.invited-on") } else { t!("sessions.invited-off") });
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn answer_session(&mut self, session: &str, answer: String) {
        let Some(path) = self.sessions_path() else { return };
        if answer.trim().is_empty() {
            return;
        }
        let asked = path.clone();
        let url = format!("{path}/{session}/answer");
        let id = session.to_owned();
        let body = Body::json(&SessionAnswer { answer });
        self.change(request("POST", &url, body), move |s, list: Result<Vec<AgentSession>, Failure>, _| {
            if s.sessions_path() != Some(asked) {
                return;
            }
            match list {
                Ok(list) => {
                    s.detail.sessions.list = list;
                    s.detail.sessions.replies.remove(&id);
                    s.done(t!("sessions.answer-sent"));
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn cancel_session(&mut self, session: &str) {
        let Some(path) = self.sessions_path() else { return };
        let asked = path.clone();
        let url = format!("{path}/{session}/cancel");
        self.change(request("POST", &url, Body::None), move |s, list: Result<Vec<AgentSession>, Failure>, _| {
            if s.sessions_path() != Some(asked) {
                return;
            }
            match list {
                Ok(list) => {
                    s.detail.sessions.list = list;
                    s.done(t!("sessions.run-canceled"));
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }
}

/// Launch: each agent of the team on any of its runners, then on each label they carry, then on each runner.
fn launcher(s: &State, t: &Theme, layer: &mut Vec<El>) -> Option<El> {
    let agents: Vec<_> = s.detail.startable(&s.issues).collect();
    if agents.is_empty() {
        return None;
    }
    let mut menu = crate::ui::menu("agent-launch")
        .label(t!("sessions.launch-an-agent"))
        .gutter(4.0)
        .min_width(240.0)
        .open_state(&s.detail.sessions.launch_menu, |s: &mut State| &mut s.detail.sessions.launch_menu);
    if s.detail.sessions.order.is_none() {
        let item = MenuItem::new(t!("rounds.write")).key("agent-launch-write");
        menu = menu.item(item.on_select_tx(|s: &mut State, tx: &mut Tx| s.write_order(None, tx))).separator();
    }
    let runners = &s.detail.sessions.runners;
    let offline = runners.iter().filter(|runner| !runner.online).count();
    for (at, agent) in agents.into_iter().enumerate() {
        if at > 0 {
            menu = menu.separator();
        }
        let id = agent.id.clone();
        let item =
            MenuItem::new(t!("sessions.on-any-runner", agent = agent.name)).key(format!("agent-launch-{}", agent.id));
        menu = menu.item(item.icon(&icons::AGENT).on_select(move |s: &mut State| s.launch_agent(id.clone(), vec![])));
        let shown: Vec<_> = runners
            .iter()
            .filter(|runner| runner.agent == agent.id && (runner.online || s.detail.sessions.offline))
            .collect();
        let labels: std::collections::BTreeSet<&String> = shown.iter().flat_map(|runner| &runner.labels).collect();
        for name in labels {
            let (id, on) = (agent.id.clone(), name.clone());
            let item = MenuItem::new(t!("sessions.on-label", agent = agent.name, label = name))
                .key(format!("agent-launch-{}-label-{name}", agent.id));
            menu = menu.item(item.on_select(move |s: &mut State| s.launch_agent(id.clone(), vec![on.clone()])));
        }
        for runner in shown {
            let (id, name) = (agent.id.clone(), runner.name.clone());
            let words = if runner.online {
                t!("sessions.on-runner", agent = agent.name, runner = runner.name)
            } else {
                t!("sessions.on-runner-offline", agent = agent.name, runner = runner.name)
            };
            let item = MenuItem::new(words).key(format!("agent-launch-{}-{}", agent.id, runner.name));
            menu = menu.item(item.on_select(move |s: &mut State| s.launch_agent(id.clone(), vec![name.clone()])));
        }
    }
    if offline > 0 {
        let (name, on) = if s.detail.sessions.offline {
            (t!("sessions.hide-offline").to_owned(), false)
        } else {
            (t!("sessions.show-offline", offline = offline), true)
        };
        let item = MenuItem::new(name).key("agent-launch-offline");
        menu = menu.separator().item(item.on_select(move |s: &mut State| {
            s.detail.sessions.offline = on;
            // The list changes in place: the menu stays open.
            s.detail.sessions.launch_menu.open();
        }));
    }
    Some(
        menu.trigger(small_button(t, t!("sessions.launch"), Tone::Secondary).key("agent-launch-button"))
            .build(&t.kit, layer),
    )
}

/// Where a run is, as a dot and a word in the color of its state: the only colors of the page besides the plum.
fn status(t: &Theme, status: SessionStatus) -> El {
    let ink = match status {
        SessionStatus::Pending | SessionStatus::Canceled => t.text_secondary,
        SessionStatus::Running => t.info,
        SessionStatus::Waiting => t.warning,
        SessionStatus::Succeeded => t.success_text,
        SessionStatus::Failed => t.danger_text,
    };
    row().h(20.0).gap(6.0).center_y().child(el().size(6.0, 6.0).radius(3.0).fill(ink).a11y_hidden()).child(label(
        status_name(status),
        MINI_MEDIUM,
        ink,
    ))
}

fn step(t: &Theme, entry: &SessionLogEntry) -> El {
    let what = match (entry.kind.as_str(), &entry.text, &entry.tool) {
        ("status", Some(status), _) => {
            let status = serde_json::from_value(serde_json::Value::String(status.clone()));
            status.map_or_else(|_| t!("sessions.moved").to_owned(), |status| format!("→ {}", status_name(status)))
        }
        (_, Some(text), Some(tool)) => format!("{tool}: {text}"),
        (_, None, Some(tool)) => tool.clone(),
        (_, Some(text), None) => text.clone(),
        (kind, None, None) => kind.to_owned(),
    };
    let tone = if entry.kind == "error" { t.danger_text } else { t.text };
    row()
        .key(format!("agent-step-{}", entry.id))
        .gap(8.0)
        .items_start()
        .role("listitem")
        // A log: the hour in the mono face, at the left, where the eye runs down it.
        .child(label(entry.at.get(11..19).unwrap_or_default().to_owned(), TAG, t.text_tertiary).w(64.0))
        .child(label(what, MINI, tone).wrap().grow(1.0).min_w(0.0))
}

fn card(s: &State, t: &Theme, session: &AgentSession, editable: bool, layer: &mut Vec<El>) -> El {
    let sessions = &s.detail.sessions;
    let agent = s.issues.person_name(Some(&session.agent));
    let mut head = row()
        .gap(8.0)
        .flex_wrap()
        .center_y()
        .child(rune::icon(&icons::AGENT, 16.0).color(t.text_secondary).a11y_hidden())
        .child(label(agent, UI_MEDIUM, t.text))
        .child(status(t, session.status).key(format!("agent-status-{}", session.id)))
        .children(crate::rounds::round(&sessions.list, session).map(|round| pill(t, &round)));
    let place = match (&session.runner, session.runs_on.as_slice()) {
        (Some(runner), _) => t!("sessions.place-runner", runner = runner, moment = moment(&session.created_at)),
        (None, []) => moment(&session.created_at),
        (None, labels) => t!("sessions.place-labels", labels = labels.join(", "), moment = moment(&session.created_at)),
    };
    head = head.child(label(place, MINI, t.text_secondary).truncate().grow(1.0).min_w(210.0));
    if let Some(url) = session.external_url.clone() {
        let open = small_button(t, t!("sessions.open"), Tone::Secondary).key(format!("agent-open-{}", session.id));
        head = head.child(open.on_press(move |s: &mut State, tx: &mut Tx| {
            if tx.open_url(&url).is_err() {
                s.fail(t!("sessions.open-failed"));
            }
        }));
    }
    head = head.children(crate::actions::on_session(s, t, &session.id));
    if s.may_cancel(session) && is_open(session.status) {
        let id = session.id.clone();
        let cancel = small_button(t, t!("common.cancel"), Tone::Secondary).key(format!("agent-cancel-{}", session.id));
        head = head.child(cancel.on_press(move |s: &mut State, _: &mut Tx| s.cancel_session(&id)));
    }
    if editable {
        head = head.children(crate::rounds::follow_button(s, t, session));
    }
    let shown = sessions.shown.contains(&session.id);
    let id = session.id.clone();
    let toggle = small_button(t, if shown { t!("sessions.hide-steps") } else { t!("sessions.steps") }, Tone::Secondary)
        .key(format!("agent-steps-{}", session.id));
    head = head.child(toggle.on_press(move |s: &mut State, _: &mut Tx| s.show_steps(&id, !shown)));

    let mut card = col()
        .key(format!("agent-session-{}", session.id))
        .gap(8.0)
        .px(12.0)
        .py(12.0)
        .radius(radius::FLOATING)
        .fill(t.sub)
        .role("listitem")
        .child(head);
    let order = sessions.order.as_ref().filter(|order| editable && order.follows.as_ref() == Some(&session.id));
    card = card.children(order.map(|order| crate::rounds::form(s, t, order, None)));
    card = card.children(crate::rounds::told(s, t, session));
    if session.status == SessionStatus::Waiting {
        card = card.child(waiting(s, t, session, layer));
    }
    if let Some(summary) = &session.summary {
        card = card.child(label(summary.clone(), UI, t.text).wrap());
    }
    card = card.children(crate::evidence::view(s, t, session));
    card = card.children(crate::decisions::view(s, t, &session.id, 3, std::iter::once(session)));
    let made: Vec<String> = [session.branch.as_ref().map(|b| t!("sessions.branch", branch = b)), usage(session)]
        .into_iter()
        .flatten()
        .collect();
    if !made.is_empty() {
        card = card.child(label(made.join(" · "), MINI, t.text_secondary));
    }
    // What a forge integration tied to the run: its merge request and the CI of its last push.
    let code: Vec<El> = s
        .detail
        .code
        .code()
        .filter(|link| link.session.as_deref() == Some(session.id.as_str()))
        .enumerate()
        .map(|(n, link)| crate::code::line(s, t, link, format!("agent-code-{}-{n}", session.id)))
        .collect();
    let has_code = !code.is_empty();
    card = card.children(code);
    // What it published elsewhere, such as a page on Vitrine.
    let pages = crate::pages::pages(s)
        .filter(|link| link.session.as_deref() == Some(session.id.as_str()))
        .enumerate()
        .map(|(n, link)| crate::pages::card(s, t, link, format!("agent-page-{}-{n}", session.id)));
    card = card.children(pages);
    if let Some(url) = session.pull_request.clone().filter(|_| !has_code) {
        let open =
            small_button(t, t!("sessions.pull-request"), Tone::Secondary).key(format!("agent-pr-{}", session.id));
        card = card.child(row().child(open.on_press(move |s: &mut State, tx: &mut Tx| {
            if tx.open_url(&url).is_err() {
                s.fail(t!("sessions.pull-request-failed"));
            }
        })));
    }
    if shown {
        let log = sessions.log.get(&session.id).map(Vec::as_slice).unwrap_or_default();
        // A runner may say twice where it is: once is enough.
        let moves =
            |a: &SessionLogEntry, b: &SessionLogEntry| a.kind == "status" && b.kind == "status" && a.text == b.text;
        let kept: Vec<&SessionLogEntry> = log
            .iter()
            .enumerate()
            .filter(|(at, entry)| {
                at.checked_sub(1).and_then(|before| log.get(before)).is_none_or(|before| !moves(before, entry))
            })
            .map(|(_, entry)| entry)
            .collect();
        let lines = kept.iter().map(|entry| step(t, entry));
        let mut steps =
            col().key(format!("agent-log-{}", session.id)).gap(4.0).role("list").label(t!("sessions.steps"));
        if sessions.earlier.get(&session.id).is_some_and(Option::is_some) {
            let id = session.id.clone();
            let more = small_button(t, t!("sessions.earlier-steps"), Tone::Secondary)
                .key(format!("agent-earlier-{}", session.id));
            steps = steps.child(row().child(more.on_press(move |s: &mut State, _: &mut Tx| s.load_earlier(&id))));
        }
        let steps = if log.is_empty() {
            steps.child(label(t!("sessions.nothing-yet"), MINI, t.text_secondary))
        } else {
            steps.children(lines)
        };
        card = card.child(steps);
    }
    card
}

/// What a waiting run waits for, and the answer: its choices, or a field; once answered, the answer until the agent
/// takes it up. Its owner and the admins see who else may answer, and invite more.
fn waiting(s: &State, t: &Theme, session: &AgentSession, layer: &mut Vec<El>) -> El {
    let what = session.waiting_for.as_deref().unwrap_or(t!("sessions.an-answer"));
    let part = col().gap(8.0).child(label(t!("sessions.waiting-for", what = what), UI, t.text).wrap());
    if let Some(answer) = &session.answer {
        let sent = t!("sessions.answered", answer = answer);
        return part.child(label(sent, MINI, t.text_secondary).key(format!("agent-answered-{}", session.id)).wrap());
    }
    let part = if s.may_answer(session) { part.child(answers(s, t, session)) } else { part };
    if s.may_invite(session) { part.child(invited(s, t, session, layer)) } else { part }
}

fn answers(s: &State, t: &Theme, session: &AgentSession) -> El {
    if session.choices.is_empty() {
        let id = session.id.clone();
        let typed = s.detail.sessions.replies.get(&session.id).cloned().unwrap_or_default();
        let reply = field(t, &format!("agent-reply-{}", session.id), t!("sessions.answer-the-agent"), &typed)
            .placeholder(t!("sessions.your-answer"), t.text_tertiary)
            .grow(1.0)
            .min_w(0.0)
            .on_edit(move |s: &mut State| s.detail.sessions.replies.entry(id.clone()).or_default());
        let id = session.id.clone();
        let reply = reply.on_submit(move |s: &mut State, _: &mut Tx| s.send_reply(&id));
        let id = session.id.clone();
        let send = small_button(t, t!("sessions.send"), Tone::Primary).key(format!("agent-send-{}", session.id));
        return row()
            .gap(8.0)
            .center_y()
            .child(reply)
            .child(send.on_press(move |s: &mut State, _: &mut Tx| s.send_reply(&id)));
    }
    let mut choices = row().gap(8.0).flex_wrap().role("group").label(t!("sessions.answers"));
    for (at, choice) in session.choices.iter().enumerate() {
        let (id, answer) = (session.id.clone(), choice.clone());
        let tone = if at == 0 { Tone::Primary } else { Tone::Secondary };
        let pick = small_button(t, choice, tone).key(format!("agent-choice-{}-{at}", session.id));
        choices = choices.child(pick.on_press(move |s: &mut State, _: &mut Tx| s.answer_session(&id, answer.clone())));
    }
    choices
}

/// Who else may answer, each to take off, and the members of the team to invite.
fn invited(s: &State, t: &Theme, session: &AgentSession, layer: &mut Vec<El>) -> El {
    let mut line = row().gap(8.0).flex_wrap().center_y().role("group").label(t!("sessions.invited-to-answer"));
    if !session.invited.is_empty() {
        line = line.child(label(t!("sessions.invited-to-answer-colon"), MINI, t.text_secondary));
    }
    for member in &session.invited {
        let name = s.issues.person_name(Some(member));
        let (id, gone) = (session.id.clone(), member.clone());
        let chip = small_button(t, &format!("{name} ×"), Tone::Secondary)
            .key(format!("agent-uninvite-{}-{member}", session.id))
            .label(t!("sessions.stop-letting", name = name));
        line = line.child(chip.on_press(move |s: &mut State, _: &mut Tx| s.invite(&id, gone.clone(), false)));
    }
    let candidates: Vec<_> = s
        .detail
        .persons()
        .filter(|p| session.owner.as_ref() != Some(&p.id) && !session.invited.contains(&p.id))
        .collect();
    if candidates.is_empty() {
        return line;
    }
    let id = session.id.clone();
    let open = s.detail.sessions.invite_menus.get(&session.id).cloned().unwrap_or_default();
    let mut menu = crate::ui::menu(format!("agent-invite-{}", session.id))
        .label(t!("sessions.invite-to-answer"))
        .gutter(4.0)
        .min_width(200.0)
        .open_state(&open, move |s: &mut State| s.detail.sessions.invite_menus.entry(id.clone()).or_default());
    for person in candidates {
        let (id, member) = (session.id.clone(), person.id.clone());
        let item = MenuItem::new(person.name.clone()).key(format!("agent-invite-{}-{}", session.id, person.id));
        menu = menu.item(item.on_select(move |s: &mut State| s.invite(&id, member.clone(), true)));
    }
    let trigger = small_button(t, t!("sessions.invite-to-answer"), Tone::Secondary)
        .key(format!("agent-invite-button-{}", session.id));
    line.child(menu.trigger(trigger).build(&t.kit, layer))
}

impl State {
    fn send_reply(&mut self, session: &str) {
        let typed = self.detail.sessions.replies.get(session).map(|r| r.text.clone()).unwrap_or_default();
        self.answer_session(session, typed);
    }
}

/// The section of the page; nothing when no agent ran here and none may.
pub fn view(s: &State, t: &Theme, editable: bool, layer: &mut Vec<El>) -> Option<El> {
    let sessions = &s.detail.sessions;
    let launcher = editable.then(|| launcher(s, t, layer)).flatten();
    if sessions.list.is_empty() && launcher.is_none() {
        return None;
    }
    // While instructions are written, the menu that takes them is at the end of the field.
    let order = sessions.order.as_ref().filter(|order| order.follows.is_none() && launcher.is_some());
    let (above, within) = if order.is_some() { (None, launcher) } else { (launcher, None) };
    let heading = row()
        .gap(8.0)
        .center_y()
        .child(label(t!("sessions.agents"), SECTION, t.title).role("heading").level(2).grow(1.0))
        .children(above);
    let mut section = col().key("agent-sessions").mt(24.0).gap(12.0).child(heading);
    section = section.children(order.map(|order| crate::rounds::form(s, t, order, within)));
    if let Some(error) = &sessions.error {
        section = section.child(label(error.clone(), UI, t.danger_text).wrap().role("alert"));
    }
    if sessions.list.is_empty() {
        let none = label(t!("sessions.none"), UI, t.text_secondary);
        return Some(section.child(none.wrap()));
    }
    let list = col().gap(8.0).role("list").label(t!("sessions.agent-runs"));
    let mut cards = Vec::new();
    for thread in crate::rounds::threads(&sessions.list) {
        if thread.len() > 1 {
            cards.push(crate::rounds::total(t, &thread).role("listitem"));
        }
        cards.extend(thread.into_iter().map(|session| card(s, t, session, editable, layer)));
    }
    Some(section.child(list.children(cards)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(input: i64, output: i64, cost: i64) -> AgentSession {
        AgentSession {
            id: "s1".into(),
            issue: "i1".into(),
            agent: "a1".into(),
            started_by: Some("m1".into()),
            owner: Some("m1".into()),
            invited: vec![],
            suggest: false,
            status: SessionStatus::Running,
            runs_on: vec![],
            instructions: None,
            from_branch: None,
            follows: None,
            runner: None,
            external_url: None,
            input_tokens: input,
            output_tokens: output,
            cost_micros: cost,
            summary: None,
            branch: None,
            pull_request: None,
            waiting_for: None,
            choices: vec![],
            answer: None,
            lease_until: None,
            created_at: "2026-12-23T10:00:00.000Z".into(),
            updated_at: "2026-12-23T10:00:00.000Z".into(),
            ended_at: None,
            evidence: vec![],
            decisions: vec![],
        }
    }

    #[test]
    fn usage_reads_as_tokens_and_dollars() {
        assert_eq!(usage(&session(0, 0, 0)), None);
        assert_eq!(usage(&session(1000, 234, 0)).as_deref(), Some("1,234 tokens"));
        assert_eq!(usage(&session(120, 3, 420_000)).as_deref(), Some("123 tokens · $0.42"));
        assert_eq!(usage(&session(1_234_000, 567, 5)).as_deref(), Some("1,234,567 tokens · under $0.01"));
    }
}
