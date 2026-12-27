//! The machines an admin registered to run agents (ADR-0034): their names, labels and agents, and their keys, each
//! shown once.

use std::collections::BTreeSet;

use bento_api::{Agent, RegisteredRunner, RunnerCreated, RunnerDetails, rules};
use rune::{Autofill, El, TextEdit, Tx, col, row};
use rune_kit::Switch;

use crate::client::{Body, Failure};
use crate::list::day;
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, Theme, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, field, label, locked_field, section, setting, small_button};

#[derive(Default)]
pub struct Runners {
    /// `None` until the server answers.
    list: Option<Vec<RegisteredRunner>>,
    /// The agents of the workspace, to pick from.
    agents: Vec<Agent>,
    name: TextEdit,
    labels: TextEdit,
    /// Ids of the agents picked in the form.
    picked: BTreeSet<String>,
    /// The runner the form changes. `None`: it registers a new one.
    editing: Option<String>,
    /// The one just registered, with its key: the server gives it only once.
    made: Option<RunnerCreated>,
}

/// The labels typed, between spaces or commas.
fn labels_of(text: &str) -> Vec<String> {
    text.split(|c: char| c == ',' || c.is_whitespace()).filter(|l| !l.is_empty()).map(str::to_owned).collect()
}

impl State {
    fn registered_path(&self) -> Option<String> {
        Some(format!("{}/registered-runners", self.workspace_path()?))
    }

    pub fn open_runners(&mut self) {
        self.runners = Runners::default();
        let (Some(path), Some(workspace)) = (self.registered_path(), self.workspace_path()) else { return };
        self.get(&path, |s, list: Result<Vec<RegisteredRunner>, Failure>, _| s.got_runners(list));
        self.get(&format!("{workspace}/agents"), |s, agents: Result<Vec<Agent>, Failure>, _| match agents {
            Ok(agents) => s.runners.agents = agents,
            Err(failure) => s.fail(failure.message),
        });
    }

    fn got_runners(&mut self, list: Result<Vec<RegisteredRunner>, Failure>) {
        // The key of a runner just made does not wait on another screen.
        if self.route != Route::Runners {
            return;
        }
        match list {
            Ok(list) => self.runners.list = Some(list),
            Err(failure) => self.fail(failure.message),
        }
    }

    fn edit_runner(&mut self, runner: &RegisteredRunner) {
        self.runners.name = TextEdit::new(runner.name.clone());
        self.runners.labels = TextEdit::new(runner.labels.join(", "));
        self.runners.picked = runner.agents.iter().cloned().collect();
        self.runners.editing = Some(runner.id.clone());
    }

    /// Empties the form.
    fn stop_editing_runner(&mut self) {
        let was = std::mem::take(&mut self.runners);
        self.runners = Runners { list: was.list, agents: was.agents, made: was.made, ..Runners::default() };
    }

    /// Puts a runner just saved in the list, by name.
    fn keep_runner(&mut self, runner: RegisteredRunner) {
        let list = self.runners.list.get_or_insert_default();
        list.retain(|r| r.id != runner.id);
        list.push(runner);
        list.sort_by(|a, b| a.name.cmp(&b.name));
        self.stop_editing_runner();
    }

    fn save_runner(&mut self, _: &mut Tx) {
        let Some(path) = self.registered_path() else { return };
        let form = &self.runners;
        let details = RunnerDetails {
            name: form.name.text.trim().to_owned(),
            labels: labels_of(&form.labels.text),
            agents: form.picked.iter().cloned().collect(),
        };
        if !rules::valid_runner_label(&details.name)
            || details.labels.len() > rules::RUNS_ON_MAX
            || !details.labels.iter().all(|l| rules::valid_runner_label(l))
        {
            return self.fail(t!("runners.invalid"));
        }
        if let Some(id) = &form.editing {
            let then = |s: &mut State, saved: Result<RegisteredRunner, Failure>, _: &mut Tx| match saved {
                Ok(saved) if s.route == Route::Runners => {
                    s.keep_runner(saved);
                    s.done(t!("runners.saved"));
                }
                Ok(_) => {}
                Err(failure) => s.fail(failure.message),
            };
            return self.change(request("PATCH", &format!("{path}/{id}"), Body::json(&details)), then);
        }
        let then = |s: &mut State, made: Result<RunnerCreated, Failure>, tx: &mut Tx| match made {
            Ok(made) if s.route == Route::Runners => {
                s.keep_runner(made.runner.clone());
                s.runners.made = Some(made);
                s.notice = None;
                tx.focus_when_shown("copy-runner-key", true);
            }
            Ok(_) => {}
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("POST", &path, Body::json(&details)), then);
    }

    fn remove_runner(&mut self, id: &str) {
        let Some(path) = self.registered_path() else { return };
        let gone = id.to_owned();
        let then = move |s: &mut State, left: Result<Vec<RegisteredRunner>, Failure>, _: &mut Tx| {
            let ok = left.is_ok();
            s.got_runners(left);
            if ok {
                s.runners.made.take_if(|made| made.runner.id == gone);
                if s.runners.editing.as_ref() == Some(&gone) {
                    s.stop_editing_runner();
                }
                s.done(t!("runners.removed"));
            }
        };
        self.change(request("DELETE", &format!("{path}/{id}"), Body::None), then);
    }
}

impl Page<'_> {
    pub fn runners(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let mut page = col().child(label(t!("runners.intro"), UI, t.text_secondary).wrap().mb(24.0));
        if let Some(made) = &s.runners.made {
            page = page.child(made_card(t, made));
        }
        page = page.child(self.runner_form(s.runners.made.is_none()));
        let Some(list) = &s.runners.list else {
            return page.child(label(t!("runners.loading"), UI, t.text_secondary).mt(24.0).role("status"));
        };
        if list.is_empty() {
            return page;
        }
        page.child(section(t, t!("runners.runners"), false))
            .child(card(t, list.iter().map(|runner| self.runner_row(runner))))
    }

    fn runner_form(&mut self, first: bool) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let help = t!("runners.name-help");
        let name = field(t, "runner-name", t!("common.name"), &s.runners.name)
            .w(self.control_width())
            .max_len(64)
            .required(true)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.runners.name)
            .on_submit(State::save_runner);
        let name = setting(t, t!("common.name"), help, name, narrow);

        let help = t!("runners.labels-help");
        let labels = field(t, "runner-labels", t!("common.labels"), &s.runners.labels)
            .w(self.control_width())
            .max_len(1100)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.runners.labels)
            .on_submit(State::save_runner);
        let labels = setting(t, t!("common.labels"), help, labels, narrow);

        let mut agents: Vec<El> = s
            .runners
            .agents
            .iter()
            .map(|agent| {
                let id = agent.id.clone();
                let on = Switch::new(s.runners.picked.contains(&agent.id))
                    .key(format!("runner-agent-{}", agent.id))
                    .label(t!("runners.runs-agent", name = agent.name))
                    .hide_label()
                    .on_toggle(move |s: &mut State| {
                        if !s.runners.picked.remove(&id) {
                            s.runners.picked.insert(id.clone());
                        }
                    })
                    .build(&t.kit)
                    .min_h(24.0);
                row()
                    .w_full()
                    .min_h(48.0)
                    .py(8.0)
                    .px(16.0)
                    .gap(8.0)
                    .center_y()
                    .child(label(agent.name.clone(), UI, t.text).grow(1.0).truncate())
                    .child(on)
            })
            .collect();
        if agents.is_empty() {
            agents.push(label(t!("runners.no-agent"), UI, t.text_secondary).wrap().py(12.0).px(16.0));
        }

        let editing = s.runners.editing.is_some();
        let mut buttons = actions();
        if editing {
            let cancel = button(t, t!("common.cancel"), Tone::Ghost, true)
                .key("runner-cancel")
                .on_press(|s: &mut State| s.stop_editing_runner());
            buttons = buttons.child(cancel);
        }
        let save = if editing { t!("common.save") } else { t!("runners.register") };
        col()
            .key("runner-form")
            .child(section(t, if editing { t!("runners.change") } else { t!("runners.new") }, first))
            .child(card(t, [name, labels]))
            .child(section(t, t!("runners.agents"), false))
            .child(label(t!("runners.agents-help"), UI, t.text_secondary).wrap().mb(8.0))
            .child(card(t, agents))
            .child(buttons.child(self.submit(save, State::save_runner)))
    }

    fn runner_row(&self, runner: &RegisteredRunner) -> El {
        let (t, busy) = (self.t, self.s.busy);
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(runner.name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(details(runner, &self.s.runners.agents), MINI, t.text_secondary).wrap());
        let button = |name: &str, key: &str, what: String| {
            small_button(t, name, Tone::Ghost).key(format!("{key}-{}", runner.id)).label(what).disabled(busy)
        };
        let shown = runner.clone();
        let edit = button(t!("common.edit"), "edit-runner", t!("runners.edit-of", name = runner.name))
            .on_press(move |s: &mut State| s.edit_runner(&shown));
        let id = runner.id.clone();
        let remove = button(t!("common.remove"), "remove-runner", t!("runners.remove-of", name = runner.name))
            .on_press(move |s: &mut State| s.remove_runner(&id));
        row()
            .key(format!("runner-{}", runner.id))
            .w_full()
            .min_h(60.0)
            .py(10.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(words)
            .child(edit)
            .child(remove)
    }
}

/// `Online · gpu, linux · Runs Reviewer, Fixer`.
fn details(runner: &RegisteredRunner, agents: &[Agent]) -> String {
    let seen = match runner.last_seen_at.as_deref().and_then(|at| at.get(..10)).map(day) {
        _ if runner.online => t!("runners.online").to_owned(),
        Some(on) => t!("runners.last-seen", day = on),
        None => t!("runners.never-seen").to_owned(),
    };
    let names: Vec<&str> = agents.iter().filter(|a| runner.agents.contains(&a.id)).map(|a| a.name.as_str()).collect();
    let runs = if names.is_empty() {
        t!("runners.runs-nothing").to_owned()
    } else {
        t!("runners.runs", agents = names.join(", "))
    };
    let labels = if runner.labels.is_empty() { String::new() } else { format!("{} · ", runner.labels.join(", ")) };
    format!("{seen} · {labels}{runs}")
}

fn made_card(t: &Theme, made: &RunnerCreated) -> El {
    let token = made.token.clone();
    let copy = button(t, t!("agents.copy-key"), Tone::Primary, true).key("copy-runner-key").on_press(
        move |s: &mut State, tx: &mut Tx| {
            tx.copy(token.clone());
            s.done(t!("agents.key-copied"));
        },
    );
    let done = button(t, t!("common.done"), Tone::Ghost, true)
        .key("runner-key-done")
        .on_press(|s: &mut State| s.runners.made = None);
    let body = col()
        .w_full()
        .py(16.0)
        .px(16.0)
        .gap(12.0)
        .child(label(t!("runners.key-made", name = made.runner.name), UI, t.text_secondary).wrap())
        .child(locked_field(t, "new-runner-key", t!("agents.key"), &made.token).w_full())
        .child(actions().mt(0.0).child(done).child(copy));
    col()
        .key("runner-made")
        .mb(24.0)
        .child(section(t, &t!("agents.key-of", name = made.runner.name), true))
        .child(card(t, [body]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_typed_between_commas_or_spaces() {
        assert_eq!(labels_of(" gpu, linux  big,"), ["gpu", "linux", "big"]);
        assert!(labels_of(" , ").is_empty());
    }

    #[test]
    fn a_line_says_whether_it_is_there_and_what_it_runs() {
        let mut runner = RegisteredRunner {
            id: "r1".into(),
            name: "gpu-box".into(),
            labels: vec!["gpu".into()],
            agents: vec![],
            created_at: "2026-12-27T10:00:00Z".into(),
            last_seen_at: None,
            online: false,
        };
        assert_eq!(details(&runner, &[]), "Never seen · gpu · Runs no agent");
        runner.last_seen_at = Some("2026-12-27T10:00:00Z".into());
        assert!(details(&runner, &[]).starts_with("Last seen Dec 27, 2026"));
        runner.online = true;
        assert!(details(&runner, &[]).starts_with("Online"));
    }
}
