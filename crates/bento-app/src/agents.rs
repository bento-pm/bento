//! The agents of the current workspace, for its admins (#134): members that are programs, each with its own key.

use bento_api::{Agent, AgentDetails, AgentKey, LaunchMode, rules};
use rune::{Autofill, El, TextEdit, Tx, col, row};
use rune_kit::SelectOption;
use serde_json::{Map, Value};

use crate::client::{Body, Failure};
use crate::list::day;
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, Theme, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, field, label, locked_field, section, select_look, setting, small_button};

const MODES: [(&str, LaunchMode, &str); 2] = [
    ("headless", LaunchMode::Headless, "Headless: a runner goes on alone"),
    ("interactive", LaunchMode::Interactive, "Interactive: a person drives it in an ADE"),
];

pub struct Agents {
    /// `None` until the server answers.
    list: Option<Vec<Agent>>,
    name: TextEdit,
    mode: LaunchMode,
    settings: TextEdit,
    /// The agent the form changes. `None`: it makes a new one.
    editing: Option<String>,
    /// The one just made or given a new key, with its token: the server gives it only once.
    made: Option<AgentKey>,
}

impl Default for Agents {
    fn default() -> Self {
        Self {
            list: None,
            name: TextEdit::default(),
            mode: LaunchMode::Headless,
            settings: TextEdit::default(),
            editing: None,
            made: None,
        }
    }
}

/// What is typed in the settings field: a JSON object, or nothing.
fn parse_settings(text: &str) -> Option<Map<String, Value>> {
    let text = text.trim();
    let settings = if text.is_empty() { Map::new() } else { serde_json::from_str(text).ok()? };
    rules::valid_agent_settings(&settings).then_some(settings)
}

fn mode_name(mode: LaunchMode) -> &'static str {
    match mode {
        LaunchMode::Headless => "Headless",
        LaunchMode::Interactive => "Interactive",
    }
}

impl State {
    fn agents_path(&self) -> Option<String> {
        Some(format!("{}/agents", self.workspace_path()?))
    }

    pub fn open_agents(&mut self) {
        self.agents = Agents::default();
        let Some(path) = self.agents_path() else { return };
        self.get(&path, |s, list: Result<Vec<Agent>, Failure>, _| s.got_agents(list));
    }

    fn got_agents(&mut self, list: Result<Vec<Agent>, Failure>) {
        // The token of an agent just made does not wait on another screen.
        if self.route != Route::Agents {
            return;
        }
        match list {
            Ok(list) => self.agents.list = Some(list),
            Err(failure) => self.fail(failure.message),
        }
    }

    /// Fills the form with an agent, to change it.
    fn edit_agent(&mut self, agent: &Agent) {
        let settings = if agent.settings.is_empty() {
            String::new()
        } else {
            serde_json::to_string(&agent.settings).unwrap_or_default()
        };
        self.agents.name = TextEdit::new(agent.name.clone());
        self.agents.mode = agent.mode;
        self.agents.settings = TextEdit::new(settings);
        self.agents.editing = Some(agent.id.clone());
    }

    fn stop_editing(&mut self) {
        let (list, made) = (self.agents.list.take(), self.agents.made.take());
        self.agents = Agents { list, made, ..Agents::default() };
    }

    fn save_agent(&mut self, _: &mut Tx) {
        let Some(path) = self.agents_path() else { return };
        let name = self.agents.name.text.trim().to_owned();
        if !rules::valid_name(&name) {
            return self.fail(rules::NAME_INVALID);
        }
        let Some(settings) = parse_settings(&self.agents.settings.text) else {
            return self.fail(rules::AGENT_SETTINGS_INVALID);
        };
        let editing =
            self.agents.editing.as_ref().and_then(|id| self.agents.list.iter().flatten().find(|a| &a.id == id));
        let on_owner_leave = editing.map(|agent| agent.on_owner_leave).unwrap_or_default();
        let details = AgentDetails { name, mode: self.agents.mode, settings, on_owner_leave };
        if let Some(id) = self.agents.editing.clone() {
            let then = |s: &mut State, saved: Result<Agent, Failure>, _: &mut Tx| match saved {
                Ok(saved) if s.route == Route::Agents => {
                    if let Some(list) = &mut s.agents.list {
                        list.iter_mut().filter(|a| a.id == saved.id).for_each(|a| *a = saved.clone());
                    }
                    s.stop_editing();
                    s.done("Agent saved.");
                }
                Ok(_) => {}
                Err(failure) => s.fail(failure.message),
            };
            return self.change(request("PATCH", &format!("{path}/{id}"), Body::json(&details)), then);
        }
        let then = |s: &mut State, made: Result<AgentKey, Failure>, tx: &mut Tx| match made {
            Ok(made) if s.route == Route::Agents => {
                let mut list = s.agents.list.take().unwrap_or_default();
                list.push(made.agent.clone());
                list.sort_by_key(|a| a.name.to_lowercase());
                s.agents = Agents { list: Some(list), made: Some(made), ..Agents::default() };
                s.notice = None;
                tx.focus_when_shown("copy-agent-key", true);
            }
            Ok(_) => {}
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("POST", &path, Body::json(&details)), then);
    }

    fn replace_agent_key(&mut self, id: &str) {
        let Some(path) = self.agents_path() else { return };
        let then = |s: &mut State, made: Result<AgentKey, Failure>, tx: &mut Tx| match made {
            Ok(made) if s.route == Route::Agents => {
                s.agents.made = Some(made);
                s.notice = None;
                tx.focus_when_shown("copy-agent-key", true);
            }
            Ok(_) => {}
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("POST", &format!("{path}/{id}/key"), Body::None), then);
    }

    fn deactivate_agent(&mut self, id: &str) {
        let Some(path) = self.agents_path() else { return };
        let gone = id.to_owned();
        let then = move |s: &mut State, left: Result<Vec<Agent>, Failure>, _: &mut Tx| {
            let ok = left.is_ok();
            s.got_agents(left);
            if ok {
                s.agents.made.take_if(|made| made.agent.id == gone);
                if s.agents.editing.as_ref() == Some(&gone) {
                    s.stop_editing();
                }
                s.done("Agent deactivated. Its key no longer works.");
            }
        };
        self.change(request("DELETE", &format!("{path}/{id}"), Body::None), then);
    }
}

impl Page<'_> {
    pub fn agents(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let intro = "An agent is a member that is a program. Add it to a team to assign it that team's issues: a \
                     runner works for it with its key, and what it writes shows under its name.";
        let mut page = col().child(label(intro, UI, t.text_secondary).wrap().mb(24.0));
        if let Some(made) = &s.agents.made {
            page = page.child(made_card(t, made));
        }
        page = page.child(self.agent_form(s.agents.made.is_none()));
        let Some(list) = &s.agents.list else {
            return page.child(label("Loading the agents…", UI, t.text_secondary).mt(24.0).role("status"));
        };
        if list.is_empty() {
            return page;
        }
        page.child(section(t, "Agents", false)).child(card(t, list.iter().map(|agent| self.agent_row(agent))))
    }

    fn agent_form(&mut self, first: bool) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let help = "How people see it, and pick it as an assignee.";
        let name = field(t, "agent-name", "Name", &s.agents.name)
            .w(self.control_width())
            .max_len(64)
            .required(true)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.agents.name)
            .on_submit(State::save_agent);
        let name = setting(t, "Name", help, name, narrow);

        let options = MODES.map(|(id, _, name)| SelectOption::new(id, name));
        let current = MODES.iter().find(|(_, of, _)| *of == s.agents.mode).map_or("headless", |(id, _, _)| id);
        let mode = self
            .select("agent-mode", "Mode", &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.agents.mode =
                    MODES.iter().find(|(of, _, _)| *of == id).map_or(LaunchMode::Headless, |(_, mode, _)| *mode);
            })
            .build(&t.kit, self.layer);
        let help = "Which kind of runner takes its sessions.";
        let mode = setting(t, "Mode", help, select_look(t, mode), narrow);

        let help = r#"JSON handed to its runners, such as {"runs_on": ["linux"]}. runs_on picks the machines."#;
        let settings = field(t, "agent-settings", "Runner settings", &s.agents.settings)
            .w(self.control_width())
            .max_len(rules::AGENT_SETTINGS_MAX)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.agents.settings)
            .on_submit(State::save_agent);
        let settings = setting(t, "Runner settings", help, settings, narrow);

        let editing = s.agents.editing.is_some();
        let mut buttons = actions();
        if editing {
            let cancel =
                button(t, "Cancel", Tone::Ghost, true).key("agent-cancel").on_press(|s: &mut State| s.stop_editing());
            buttons = buttons.child(cancel);
        }
        col()
            .child(section(t, if editing { "Change the agent" } else { "New agent" }, first))
            .child(card(t, [name, mode, settings]))
            .child(buttons.child(self.submit(if editing { "Save" } else { "Create agent" }, State::save_agent)))
    }

    fn agent_row(&self, agent: &Agent) -> El {
        let t = self.t;
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(agent.name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(details(agent), MINI, t.text_secondary).wrap());
        let busy = self.s.busy;
        let button = |name: &str, key: &str, what: &str| {
            small_button(t, name, Tone::Ghost)
                .key(format!("{key}-{}", agent.id))
                .label(format!("{what} {}", agent.name))
                .disabled(busy)
        };
        let shown = agent.clone();
        let edit = button("Edit", "edit-agent", "Change").on_press(move |s: &mut State| s.edit_agent(&shown));
        let id = agent.id.clone();
        let key =
            button("New key", "agent-key", "A new key for").on_press(move |s: &mut State| s.replace_agent_key(&id));
        let id = agent.id.clone();
        let off = button("Deactivate", "deactivate-agent", "Deactivate")
            .on_press(move |s: &mut State| s.deactivate_agent(&id));
        row()
            .key(format!("agent-{}", agent.id))
            .w_full()
            .min_h(60.0)
            .py(10.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(words)
            .child(edit)
            .child(key)
            .child(off)
    }
}

/// `Headless · Runs on linux, gpu · Created Dec 23, 2026`.
fn details(agent: &Agent) -> String {
    let labels: Vec<&str> = agent
        .settings
        .get("runs_on")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let runs_on = if labels.is_empty() { "Runs anywhere".to_owned() } else { format!("Runs on {}", labels.join(", ")) };
    let made = agent.created_at.get(..10).map(day).unwrap_or_default();
    format!("{} · {runs_on} · Created {made}", mode_name(agent.mode))
}

fn made_card(t: &Theme, made: &AgentKey) -> El {
    let token = made.token.clone();
    let copy =
        button(t, "Copy key", Tone::Primary, true).key("copy-agent-key").on_press(move |s: &mut State, tx: &mut Tx| {
            tx.copy(token.clone());
            s.done("Key copied.");
        });
    let done =
        button(t, "Done", Tone::Ghost, true).key("agent-key-done").on_press(|s: &mut State| s.agents.made = None);
    let words = format!(
        "Copy it now: it is not shown again. Give it to the runners of {}: they call Bento with it, as the agent.",
        made.agent.name
    );
    let body = col()
        .w_full()
        .py(16.0)
        .px(16.0)
        .gap(12.0)
        .child(label(words, UI, t.text_secondary).wrap())
        .child(locked_field(t, "new-agent-key", "Key", &made.token).w_full())
        .child(actions().mt(0.0).child(done).child(copy));
    col().mb(24.0).child(section(t, &format!("The key of {}", made.agent.name), true)).child(card(t, [body]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_a_json_object_or_nothing() {
        assert_eq!(parse_settings("  "), Some(Map::new()));
        let settings = parse_settings(r#"{"runs_on": ["linux"], "pipeline": "review"}"#).unwrap();
        assert_eq!(settings["pipeline"], "review");
        assert_eq!(parse_settings("[1]"), None);
        assert_eq!(parse_settings("{not json"), None);
        assert_eq!(parse_settings(r#"{"runs_on": "linux"}"#), None);
    }

    #[test]
    fn a_line_says_how_it_runs() {
        let settings = parse_settings(r#"{"runs_on": ["linux", "gpu"]}"#).unwrap();
        let mut agent = Agent {
            id: "a1".into(),
            name: "Reviewer".into(),
            mode: LaunchMode::Headless,
            settings,
            owner: None,
            on_owner_leave: bento_api::OnOwnerLeave::Transfer,
            grants: Vec::new(),
            may_start: true,
            created_at: "2026-12-23T10:00:00Z".into(),
        };
        assert_eq!(details(&agent), "Headless · Runs on linux, gpu · Created Dec 23, 2026");
        agent.settings = Map::new();
        agent.mode = LaunchMode::Interactive;
        assert_eq!(details(&agent), "Interactive · Runs anywhere · Created Dec 23, 2026");
    }
}
