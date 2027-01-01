//! From an empty workspace to a first agent at work (#320), for its admins: four steps, each ticked by what the server
//! saw happen. Drawn from `admin`'s code: only admins download it.

use std::time::Duration;

use bento_api::{
    Account, AgentDetails, AgentKey, FirstAgent, FirstSteps, Issue, LaunchMode, NewIssue, OnOwnerLeave, RunnerCreated,
    RunnerDetails, Team, rules,
};
use rune::{Autofill, Color, El, ScrollSpec, TextEdit, Tx, col, el, row};
use rune_kit::SelectOption;

use crate::client::{Body, Failure};
use crate::route::Route;
use crate::settings::Page;
use crate::state::{State, request};
use crate::theme::{CODE, MINI_MEDIUM, TITLE, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{Tone, button, field, label, link, locked_field, notice, select_look, small_button};

/// Seconds between two looks, while the page is open and something is left: a machine that calls is no change of the
/// workspace, so nothing announces it.
const CHECK_EVERY: f64 = 5.0;
pub const WIKI: &str = "https://github.com/bento-pm/bento/wiki/";

/// What runs the agent on the machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum With {
    #[default]
    Hooked,
    Caffeine,
    Own,
    /// Nothing: a connector, or another program, acts with its key. Not among the first steps.
    Key,
}

impl With {
    pub const ALL: [(&str, Self); 3] = [("hooked", Self::Hooked), ("caffeine", Self::Caffeine), ("own", Self::Own)];

    pub fn guide(self) -> &'static str {
        match self {
            Self::Hooked => "Hooked",
            Self::Caffeine => "Caffeine",
            Self::Own => "Agents#runners",
            Self::Key => "Agents",
        }
    }
}

#[derive(Default)]
pub struct Steps {
    /// `None` until the server answers.
    got: Option<FirstSteps>,
    check_at: Option<f64>,
    agent: TextEdit,
    /// Id of the team picked. `None`: the first of theirs.
    team: Option<String>,
    /// The key of the agent just made: the server gives it only once.
    agent_key: Option<String>,
    with: With,
    machine: TextEdit,
    /// The key of the machine just registered.
    machine_key: Option<String>,
}

fn done(got: &FirstSteps) -> [bool; 4] {
    [
        got.agent.as_ref().is_some_and(|agent| agent.team.is_some()),
        got.runner.as_ref().is_some_and(|runner| runner.seen),
        got.issue.is_some(),
        got.approved,
    ]
}

impl State {
    /// On their page, and in place of an empty list of their issues.
    pub fn shows_first_steps(&self) -> bool {
        match self.route {
            Route::FirstSteps => true,
            Route::Issues => {
                self.account().and_then(Account::current).is_some_and(|workspace| workspace.first_steps)
                    && self.teams.list.is_some()
                    && self.teams.error.is_none()
                    && self.issues.error.is_none()
                    && self.issues.is_empty()
                    && !self.issues.waiting()
            }
            _ => false,
        }
    }

    fn first_steps_path(&self) -> Option<String> {
        Some(format!("{}/first-steps", self.workspace_path()?))
    }

    /// Looks at what happened, at once then again while the steps show. `now` is in seconds.
    pub fn check_first_steps(&mut self, now: f64, tx: &mut Tx) {
        if !self.shows_first_steps() {
            // Looked at again as soon as they are back.
            self.steps.check_at = self.steps.check_at.filter(|at| at.is_infinite());
            return;
        }
        if self.steps.got.as_ref().is_some_and(|got| done(got) == [true; 4]) {
            return;
        }
        let due = self.steps.check_at.unwrap_or(now);
        if due > now {
            if due.is_finite() {
                tx.wake_after(Duration::from_secs_f64(due - now));
            }
            return;
        }
        // Not again until it answers.
        self.steps.check_at = Some(f64::INFINITY);
        let Some(path) = self.first_steps_path() else { return };
        self.get(&path.clone(), move |s, got: Result<FirstSteps, Failure>, _| {
            if s.first_steps_path() != Some(path) {
                return;
            }
            s.steps.check_at = Some(now + CHECK_EVERY);
            match got {
                Ok(got) => {
                    // What was said of a step goes with it.
                    if s.steps.got.as_ref().is_some_and(|was| done(was) != done(&got)) {
                        s.notice = None;
                    }
                    s.steps.got = Some(got);
                }
                Err(failure) if s.steps.got.is_none() && s.notice.is_none() => s.fail(failure.message),
                Err(_) => {}
            }
        });
    }

    fn step_team(&self) -> Option<&Team> {
        let picked = self.own_teams().find(|team| self.steps.team.as_ref() == Some(&team.id));
        picked.or_else(|| self.own_teams().next())
    }

    /// Makes the agent, then puts it in the team. When only the second failed, it is tried again alone.
    fn make_first_agent(&mut self, _: &mut Tx) {
        let Some(path) = self.workspace_path() else { return };
        if let Some(agent) = self.steps.got.as_ref().and_then(|got| got.agent.as_ref()) {
            let id = agent.id.clone();
            return self.join_first_agent(&id);
        }
        let name = self.steps.agent.text.trim().to_owned();
        if !rules::valid_name(&name) {
            return self.fail(rules::NAME_INVALID);
        }
        let details = AgentDetails {
            name,
            mode: LaunchMode::Interactive,
            settings: serde_json::Map::new(),
            on_owner_leave: OnOwnerLeave::Transfer,
        };
        let then = |s: &mut State, made: Result<AgentKey, Failure>, _: &mut Tx| match made {
            Ok(AgentKey { agent, token }) => {
                s.steps.agent_key = Some(token);
                if let Some(got) = &mut s.steps.got {
                    got.agent = Some(FirstAgent { id: agent.id.clone(), name: agent.name, team: None });
                }
                s.join_first_agent(&agent.id);
            }
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("POST", &format!("{path}/agents"), Body::json(&details)), then);
    }

    fn join_first_agent(&mut self, agent: &str) {
        let (Some(path), Some(team)) = (self.workspace_path(), self.step_team().map(|team| team.id.clone())) else {
            return;
        };
        let path = format!("{path}/teams/{team}/members/{agent}");
        let then = move |s: &mut State, joined: Result<Vec<Team>, Failure>, tx: &mut Tx| match joined {
            Ok(_) => {
                if let Some(agent) = s.steps.got.as_mut().and_then(|got| got.agent.as_mut()) {
                    agent.team = Some(team);
                }
                s.notice = None;
                tx.focus_when_shown("steps-with", false);
            }
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("PUT", &path, Body::None), then);
    }

    fn register_first_machine(&mut self, _: &mut Tx) {
        let agent = self.steps.got.as_ref().and_then(|got| got.agent.as_ref()).map(|agent| agent.id.clone());
        let (Some(path), Some(agent)) = (self.workspace_path(), agent) else { return };
        let name = self.steps.machine.text.trim().to_owned();
        if !rules::valid_runner_label(&name) {
            return self.fail(t!("steps.machine-invalid"));
        }
        let details = RunnerDetails { name, labels: Vec::new(), agents: vec![agent] };
        let then = |s: &mut State, made: Result<RunnerCreated, Failure>, tx: &mut Tx| match made {
            Ok(made) => {
                s.steps.machine_key = Some(made.token);
                s.notice = None;
                tx.focus_when_shown("steps-copy", true);
            }
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("POST", &format!("{path}/registered-runners"), Body::json(&details)), then);
    }

    fn send_first_issue(&mut self, _: &mut Tx) {
        let agent = self.steps.got.as_ref().and_then(|got| got.agent.as_ref());
        let Some((agent, team)) = agent.and_then(|agent| Some((agent.id.clone(), agent.team.clone()?))) else { return };
        let Some(path) = self.workspace_path() else { return };
        let issue = NewIssue {
            title: t!("steps.issue-title").to_owned(),
            description: t!("steps.issue-text").to_owned(),
            criteria: criteria().map(str::to_owned).to_vec(),
            assignee: Some(agent),
            ..NewIssue::default()
        };
        let then = |s: &mut State, made: Result<Issue, Failure>, tx: &mut Tx| match made {
            Ok(issue) => {
                if let Some(got) = &mut s.steps.got {
                    got.issue = Some(issue.identifier);
                }
                s.notice = None;
                tx.focus_when_shown("steps-open-issue", true);
            }
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("POST", &format!("{path}/teams/{team}/issues"), Body::json(&issue)), then);
    }

    fn end_first_steps(&mut self, _: &mut Tx) {
        let Some(path) = self.first_steps_path() else { return };
        let then = |s: &mut State, saved: Result<Account, Failure>, tx: &mut Tx| match saved {
            Ok(account) => {
                s.set_account(account);
                s.show(Route::Issues, tx);
            }
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("DELETE", &path, Body::None), then);
    }
}

pub fn criteria() -> [&'static str; 3] {
    [t!("steps.issue-criterion-1"), t!("steps.issue-criterion-2"), t!("steps.issue-criterion-3")]
}

/// How the runner of caffeine gets the key, which its service reads from there only, and starts.
const CAFFEINE_START: &str = "\
# macOS: it asks for the key, and keeps it in the keychain
caffeine secret set BENTO_AGENT
# Linux: instead, write BENTO_AGENT=<the key> in ~/.caffeine/runner.env, then
# chmod 600 ~/.caffeine/runner.env

caffeine-runner check
caffeine-runner install";

/// Where a machine's settings go, ready to paste. The key of the agent is not in caffeine's: it reads a variable.
pub fn settings_of(with: With, url: &str, key: &str) -> String {
    match with {
        With::Hooked | With::Key => String::new(),
        With::Caffeine => format!("bento: {url}\nagents:\n  - key_env: BENTO_AGENT\n    pipeline: fix"),
        With::Own => format!("export BENTO_URL='{url}'\nexport BENTO_RUNNER_KEY='{key}'"),
    }
}

pub fn named(t: &Theme, name: &str, field: El) -> El {
    col().gap(4.0).child(label(name, MINI_MEDIUM, t.text_secondary).a11y_hidden()).child(field)
}

fn copy_button(t: &Theme, key: &str, name: &str, text: String) -> El {
    small_button(t, name, Tone::Secondary).key(key.to_owned()).on_press(move |s: &mut State, tx: &mut Tx| {
        tx.copy(text.clone());
        s.done(t!("steps.copied"));
    })
}

/// A value to paste elsewhere, with its name and its button.
pub fn to_copy(t: &Theme, key: &str, name: &str, value: &str) -> El {
    let copy = copy_button(t, key, t!("steps.copy"), value.to_owned()).label(t!("steps.copy-of", name = name));
    let value = locked_field(t, &format!("{key}-value"), name, value).grow(1.0).min_w(0.0);
    col()
        .w_full()
        .gap(4.0)
        .child(label(name, MINI_MEDIUM, t.text_secondary))
        .child(row().w_full().gap(8.0).center_y().child(value).child(copy))
}

pub fn block(t: &Theme, name: &str, text: &str) -> El {
    col()
        .w_full()
        .gap(8.0)
        .child(label(name, MINI_MEDIUM, t.text_secondary))
        .child(
            col()
                .w_full()
                .px(12.0)
                .py(8.0)
                .radius(radius::CONTROL)
                .fill(t.sub)
                .key(format!("steps-block-{name}"))
                // A long one scrolls: what comes after it stays in sight.
                .max_h(200.0)
                .scroll(rune::ScrollSpec { stick_bottom: false })
                .child(label(text, CODE, t.text).wrap().selectable(true)),
        )
        .child(row().child(copy_button(t, &format!("steps-copy-{name}"), t!("steps.copy"), text.to_owned())))
}

/// One step of a list. `mark`: what its round says, its fill and its ink. `said`: how it goes, read aloud.
pub fn step_card(
    t: &Theme,
    at: usize,
    (mark, fill, ink): (String, Color, Color),
    title: &str,
    said: &str,
    strong: bool,
    body: Option<El>,
) -> El {
    let number = at.saturating_add(1).to_string();
    let mark = el().size(20.0, 20.0).radius(10.0).center().fill(fill).child(label(mark, MINI_MEDIUM, ink));
    let name = label(title, UI_MEDIUM, if strong { t.text } else { t.text_secondary });
    col()
        .key(format!("step-{number}"))
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .radius(radius::CARD)
        .fill(t.sub)
        .role("listitem")
        .label(format!("{number}. {title}, {said}"))
        .child(row().gap(12.0).center_y().child(mark.a11y_hidden()).child(name))
        .children(body)
}

impl Page<'_> {
    pub fn first_steps(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let title = label(t!("route.first-steps"), TITLE, t.title).role("heading").level(1);
        let mut page = col().w_full().max_w(640.0).gap(16.0).child(title);
        page = match &s.steps.got {
            None => page.child(label(t!("common.loading"), UI, t.text_secondary).role("status")),
            Some(got) => {
                let done = done(got);
                let all = done == [true; 4];
                let intro = if all { t!("steps.all-done") } else { t!("steps.intro") };
                let now = done.iter().position(|done| !done);
                let steps = (0..4).map(|at| self.step(at, done.get(at) == Some(&true), now == Some(at), got));
                let steps: Vec<El> = steps.collect();
                let end = if all { t!("common.done") } else { t!("steps.dismiss") };
                let tone = if all { Tone::Primary } else { Tone::Ghost };
                let end = button(t, end, tone, !s.busy).key("steps-end").on_press(State::end_first_steps);
                page.child(label(intro, UI, t.text_secondary).wrap().role("status"))
                    .child(col().w_full().gap(8.0).role("list").label(t!("route.first-steps")).children(steps))
                    .child(row().child(end))
            }
        };
        let page = match &s.notice {
            Some(message) => page.child(notice(t, message)),
            None => page,
        };
        col()
            .key("first-steps")
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .px(16.0)
            .py(32.0)
            .items_center()
            .scroll(ScrollSpec { stick_bottom: false })
            .child(page)
    }

    fn step(&mut self, at: usize, done: bool, now: bool, got: &FirstSteps) -> El {
        let t = self.t;
        let (title, body) = match at {
            0 => (t!("steps.agent"), now.then(|| self.agent_step(got))),
            1 => (t!("steps.machine"), now.then(|| self.machine_step(got))),
            2 => (t!("steps.issue"), now.then(|| self.issue_step(got))),
            _ => (t!("steps.review"), now.then(|| self.review_step(got))),
        };
        let mark = if done {
            ("✓".to_owned(), t.primary, t.primary_text)
        } else {
            (at.saturating_add(1).to_string(), t.tertiary_selected, t.text_secondary)
        };
        let said = if done { t!("steps.done") } else { t!("steps.to-do") };
        step_card(t, at, mark, title, said, done || now, body)
    }

    fn act(&self, key: &str, name: &str, act: fn(&mut State, &mut Tx)) -> El {
        let button = button(self.t, name, Tone::Primary, !self.s.busy).key(key.to_owned());
        row().child(if self.s.busy { button } else { button.on_press(act) })
    }

    fn agent_step(&mut self, got: &FirstSteps) -> El {
        let (s, t) = (self.s, self.t);
        let mut body = col().w_full().gap(12.0).child(label(t!("steps.agent-help"), UI, t.text_secondary).wrap());
        body = body.child(match &got.agent {
            Some(agent) => label(t!("steps.agent-alone", name = agent.name), UI, t.text).wrap(),
            None => named(
                t,
                t!("steps.agent-name"),
                field(t, "steps-agent", t!("steps.agent-name"), &s.steps.agent)
                    .w(self.control_width())
                    .max_len(64)
                    .required(true)
                    .autofill(Autofill::Off)
                    .on_edit(|s: &mut State| &mut s.steps.agent)
                    .on_submit(State::make_first_agent),
            ),
        });
        let teams: Vec<SelectOption> =
            s.own_teams().map(|team| SelectOption::new(team.id.clone(), team.name.clone())).collect();
        let Some(team) = s.step_team() else {
            return body.child(label(t!("steps.no-team"), UI, t.danger_text).wrap().role("alert"));
        };
        if teams.len() > 1 {
            let pick = self
                .select("steps-team", t!("common.team"), &teams, &team.id, s.busy)
                .on_choose(|s: &mut State, id, _: &mut Tx| s.steps.team = Some(id.to_owned()))
                .build(&t.kit, self.layer);
            body = body.child(select_look(t, pick));
        }
        let name =
            if got.agent.is_some() { t!("steps.agent-join", team = team.name) } else { t!("steps.agent-make").into() };
        body.child(self.act("steps-make-agent", &name, State::make_first_agent))
    }

    fn machine_step(&mut self, got: &FirstSteps) -> El {
        let (s, t) = (self.s, self.t);
        let with = s.steps.with;
        let names = [t!("steps.with-hooked"), t!("steps.with-caffeine"), t!("steps.with-own")];
        let options: Vec<SelectOption> =
            With::ALL.iter().zip(names).map(|((id, _), name)| SelectOption::new(*id, name)).collect();
        let current = With::ALL.iter().find(|(_, one)| *one == with).map_or("hooked", |(id, _)| *id);
        let pick = self
            .select("steps-with", t!("steps.with"), &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.steps.with = With::ALL.iter().find(|(one, _)| *one == id).map(|(_, with)| *with).unwrap_or_default();
            })
            .build(&t.kit, self.layer);
        let guide = format!("{WIKI}{}", with.guide());
        let guide = small_button(t, t!("steps.guide"), Tone::Ghost).key("steps-guide").role("link").on_press(
            move |s: &mut State, tx: &mut Tx| {
                if tx.open_url(&guide).is_err() {
                    s.fail(t!("prose.link-unopenable", url = guide));
                }
            },
        );
        let mut body = col()
            .w_full()
            .gap(12.0)
            .child(label(t!("steps.machine-help"), UI, t.text_secondary).wrap())
            .child(row().gap(8.0).center_y().child(select_look(t, pick)).child(guide));
        let help = |words: &str| label(words, UI, t.text).wrap();
        let waiting = label(t!("steps.waiting"), UI, t.text_secondary).wrap().role("status");
        if with == With::Caffeine {
            let settings = settings_of(with, &got.url, "");
            body = body.child(help(t!("steps.caffeine-help"))).child(block(t, "~/.caffeine/runner.yaml", &settings));
            body = body.child(match &s.steps.agent_key {
                Some(key) => to_copy(t, "steps-copy-agent-key", "BENTO_AGENT", key),
                None => {
                    link(small_button(t, t!("steps.new-agent-key"), Tone::Ghost).key("steps-agents"), Route::Agents)
                }
            });
            return body.child(block(t, t!("steps.caffeine-shell"), CAFFEINE_START)).child(waiting);
        }
        let Some(key) = &s.steps.machine_key else {
            if let Some(runner) = &got.runner {
                body = body.child(help(&t!("steps.machine-lost", name = runner.name))).child(row().child(link(
                    small_button(t, t!("settings.runners"), Tone::Ghost).key("steps-runners"),
                    Route::Runners,
                )));
            }
            let name = field(t, "steps-machine", t!("steps.machine-name"), &s.steps.machine)
                .w(self.control_width())
                .max_len(64)
                .required(true)
                .autofill(Autofill::Off)
                .on_edit(|s: &mut State| &mut s.steps.machine)
                .on_submit(State::register_first_machine);
            return body.child(named(t, t!("steps.machine-name"), name)).child(self.act(
                "steps-register",
                t!("steps.machine-register"),
                State::register_first_machine,
            ));
        };
        body = if with == With::Hooked {
            body.child(help(t!("steps.hooked-1")))
                .child(to_copy(t, "steps-copy-extension", t!("steps.hooked-extension"), HOOKED))
                .child(help(t!("steps.hooked-2")))
                .child(to_copy(t, "steps-copy-url", "Bento URL", &got.url))
                .child(help(t!("steps.hooked-3")))
                .child(to_copy(t, "steps-copy", t!("steps.machine-key"), key))
        } else {
            body.child(help(t!("steps.own-help"))).child(block(
                t,
                t!("steps.own-shell"),
                &settings_of(with, &got.url, key),
            ))
        };
        body.child(label(t!("steps.key-once"), UI, t.text_secondary).wrap()).child(waiting)
    }

    fn issue_step(&self, got: &FirstSteps) -> El {
        let t = self.t;
        let agent = got.agent.as_ref().map_or("", |agent| agent.name.as_str());
        let mut issue = col()
            .w_full()
            .px(12.0)
            .py(12.0)
            .gap(4.0)
            .radius(radius::CONTROL)
            .fill(t.sub)
            .child(label(t!("steps.issue-title"), UI_MEDIUM, t.text).wrap())
            .child(label(t!("steps.issue-text"), UI, t.text_secondary).wrap());
        for line in criteria() {
            issue = issue.child(label(format!("• {line}"), UI, t.text).wrap());
        }
        col()
            .w_full()
            .gap(12.0)
            .child(label(t!("steps.issue-help"), UI, t.text_secondary).wrap())
            .child(issue)
            .child(self.act("steps-send", &t!("steps.issue-send", name = agent), State::send_first_issue))
    }

    fn review_step(&self, got: &FirstSteps) -> El {
        let t = self.t;
        let body = col().w_full().gap(12.0).child(label(t!("steps.review-help"), UI, t.text_secondary).wrap());
        let (Some(issue), Some(workspace)) = (&got.issue, self.account.current()) else { return body };
        let to = Route::Issue { workspace: workspace.url_key.clone(), identifier: issue.clone() };
        let open = button(t, &t!("steps.review-open", issue = issue), Tone::Primary, true).key("steps-open-issue");
        body.child(row().child(link(open, to)))
    }
}

pub const HOOKED: &str = "https://github.com/batleforc/hooked-ext-bento";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_pasted_says_where_bento_is_and_caffeine_reads_its_key_elsewhere() {
        let own = settings_of(With::Own, "https://b.example", "bento_run_1");
        assert_eq!(own, "export BENTO_URL='https://b.example'\nexport BENTO_RUNNER_KEY='bento_run_1'");
        let caffeine = settings_of(With::Caffeine, "https://b.example", "bento_1");
        assert!(caffeine.starts_with("bento: https://b.example\n") && !caffeine.contains("bento_1"));
    }
}
