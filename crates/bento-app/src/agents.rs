//! The agents of the current workspace (#134): members that are programs, each with its own key. Its admins see them
//! all; who they let make agents, their own (ADR-0016). Who manages one changes it, its key, and who may start it.

use bento_api::{Agent, AgentDetails, AgentGrant, AgentKey, LaunchMode, Member, OnOwnerLeave, rules};
use rune::{Autofill, El, TextEdit, Tx, col, row};
use rune_kit::{Menu, MenuItem, MenuState, SelectOption};
use serde_json::{Map, Value};

use crate::client::{Body, Failure};
use crate::list::day;
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, Theme, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, field, label, locked_field, section, select_look, setting, small_button};

const LEAVES: [(&str, OnOwnerLeave, &str); 2] = [
    ("transfer", OnOwnerLeave::Transfer, "It passes to the workspace"),
    ("deactivate", OnOwnerLeave::Deactivate, "It is deactivated"),
];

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
    on_owner_leave: OnOwnerLeave,
    /// The agent the form changes. `None`: it makes a new one.
    editing: Option<String>,
    /// The one just made or given a new key, with its token: the server gives it only once.
    made: Option<AgentKey>,
    /// The people of the workspace, for the names of owners and grants.
    people: Vec<Member>,
    grant_menu: MenuState,
}

impl Default for Agents {
    fn default() -> Self {
        Self {
            list: None,
            name: TextEdit::default(),
            mode: LaunchMode::Headless,
            settings: TextEdit::default(),
            on_owner_leave: OnOwnerLeave::Transfer,
            editing: None,
            made: None,
            people: Vec::new(),
            grant_menu: MenuState::default(),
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
        let Some(workspace) = self.workspace_path() else { return };
        self.get(&format!("{workspace}/members"), |s, people: Result<Vec<Member>, Failure>, _| {
            // Without them, owners and grants go by "Someone".
            if let Ok(people) = people {
                s.agents.people = people;
            }
        });
    }

    fn name_of(&self, member: &str) -> String {
        let person = self.agents.people.iter().find(|m| m.id == member);
        person.map_or_else(|| "Someone".to_owned(), |m| m.name.clone())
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
        self.agents.on_owner_leave = agent.on_owner_leave;
        self.agents.editing = Some(agent.id.clone());
    }

    fn stop_editing(&mut self) {
        let (list, made, people) =
            (self.agents.list.take(), self.agents.made.take(), std::mem::take(&mut self.agents.people));
        self.agents = Agents { list, made, people, ..Agents::default() };
    }

    /// Grants the agent being changed to `to`, or takes it back.
    fn grant(&mut self, to: AgentGrant, on: bool) {
        let (Some(path), Some(id)) = (self.agents_path(), self.agents.editing.clone()) else { return };
        let path = format!("{path}/{id}/grants");
        let then = move |s: &mut State, saved: Result<Agent, Failure>, _: &mut Tx| match saved {
            Ok(saved) => {
                if let Some(list) = &mut s.agents.list {
                    list.iter_mut().filter(|a| a.id == saved.id).for_each(|a| *a = saved.clone());
                }
                s.done(if on { "Granted." } else { "Grant taken back." });
            }
            Err(failure) => s.fail(failure.message),
        };
        let asked = if on {
            request("POST", &path, Body::json(&to))
        } else {
            let query = match (&to.member, &to.team) {
                (Some(member), _) => format!("?member={member}"),
                (None, Some(team)) => format!("?team={team}"),
                (None, None) => String::new(),
            };
            request("DELETE", &format!("{path}{query}"), Body::None)
        };
        self.change(asked, then);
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
        let details =
            AgentDetails { name, mode: self.agents.mode, settings, on_owner_leave: self.agents.on_owner_leave };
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
                let people = std::mem::take(&mut s.agents.people);
                s.agents = Agents { list: Some(list), made: Some(made), people, ..Agents::default() };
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
                     runner works for it with its key, and what it writes shows under its name. Only its owner, the \
                     admins, and those it is granted to start it.";
        let mut page = col().child(label(intro, UI, t.text_secondary).wrap().mb(24.0));
        if let Some(made) = &s.agents.made {
            page = page.child(made_card(t, made));
        }
        page = page.child(self.agent_form(s.agents.made.is_none()));
        let Some(list) = &s.agents.list else {
            return page.child(label("Loading the agents…", UI, t.text_secondary).mt(24.0).role("status"));
        };
        if let Some(agent) = s.agents.editing.as_ref().and_then(|id| list.iter().find(|a| &a.id == id)) {
            page = page.child(self.grants(agent));
        }
        // Admins manage them all; the others, theirs.
        let admin = self.account.current().is_some_and(bento_api::Workspace::is_admin);
        let me = self.account.current().map(|w| w.member.as_str());
        let shown: Vec<&Agent> = list.iter().filter(|a| admin || a.owner.as_deref() == me).collect();
        if shown.is_empty() {
            return page;
        }
        let title = if admin { "Agents" } else { "My agents" };
        page.child(section(t, title, false)).child(card(t, shown.into_iter().map(|agent| self.agent_row(agent))))
    }

    /// Who may start the agent being changed, and a menu to grant it to more.
    fn grants(&mut self, agent: &Agent) -> El {
        let (s, t, busy) = (self.s, self.t, self.s.busy);
        let mut rows: Vec<El> = agent
            .grants
            .iter()
            .enumerate()
            .map(|(at, grant)| {
                let name = grantee_name(s, grant);
                let taken = grant.clone();
                let remove = small_button(t, "Remove", Tone::Ghost)
                    .key(format!("agent-ungrant-{at}"))
                    .label(format!("Remove the grant to {name}"))
                    .disabled(busy)
                    .on_press(move |s: &mut State| s.grant(taken.clone(), false));
                row()
                    .key(format!("agent-grant-{at}"))
                    .w_full()
                    .min_h(48.0)
                    .py(8.0)
                    .px(16.0)
                    .gap(8.0)
                    .center_y()
                    .child(label(name, UI, t.text).grow(1.0).truncate())
                    .child(remove)
            })
            .collect();
        if rows.is_empty() {
            let none = "No one else: only its owner and the admins start it.";
            rows.push(label(none, UI, t.text_secondary).wrap().py(12.0).px(16.0));
        }
        let mut menu = Menu::new("agent-grant-menu")
            .label("Grant to")
            .gutter(4.0)
            .min_width(220.0)
            .open_state(&s.agents.grant_menu, |s: &mut State| &mut s.agents.grant_menu);
        let mut offered = vec![AgentGrant::default()];
        offered
            .extend(s.teams.list.iter().flatten().map(|team| AgentGrant { team: Some(team.id.clone()), member: None }));
        offered.extend(s.agents.people.iter().map(|m| AgentGrant { member: Some(m.id.clone()), team: None }));
        for grant in offered.into_iter().filter(|grant| !agent.grants.contains(grant)) {
            let key = match (&grant.member, &grant.team) {
                (Some(member), _) => format!("agent-grant-member-{member}"),
                (None, Some(team)) => format!("agent-grant-team-{team}"),
                (None, None) => "agent-grant-workspace".to_owned(),
            };
            let item = MenuItem::new(grantee_name(s, &grant)).key(key);
            menu = menu.item(item.on_select(move |s: &mut State| s.grant(grant.clone(), true)));
        }
        let trigger = small_button(t, "Grant to…", Tone::Secondary).key("agent-grant-button").disabled(busy);
        let add = row().w_full().py(10.0).px(16.0).child(menu.trigger(trigger).build(&t.kit, self.layer));
        rows.push(add);
        let help = "A grant lets them start its sessions, by hand or by assigning it an issue. What its key reads is \
                    its teams.";
        col()
            .key("agent-grants")
            .child(section(t, "Who may start it", false))
            .child(label(help, UI, t.text_secondary).wrap().mb(8.0))
            .child(card(t, rows))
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

        let options = LEAVES.map(|(id, _, name)| SelectOption::new(id, name));
        let current =
            LEAVES.iter().find(|(_, of, _)| *of == s.agents.on_owner_leave).map_or("transfer", |(id, _, _)| id);
        let leave = self
            .select("agent-leave", "When its owner leaves", &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.agents.on_owner_leave =
                    LEAVES.iter().find(|(of, _, _)| *of == id).map_or(OnOwnerLeave::Transfer, |(_, leave, _)| *leave);
            })
            .build(&t.kit, self.layer);
        let help =
            "Passed to the workspace, its admins manage it; deactivated, its key stops and its runs are canceled.";
        let leave = setting(t, "When its owner leaves", help, select_look(t, leave), narrow);

        let editing = s.agents.editing.is_some();
        let mut buttons = actions();
        if editing {
            let cancel =
                button(t, "Cancel", Tone::Ghost, true).key("agent-cancel").on_press(|s: &mut State| s.stop_editing());
            buttons = buttons.child(cancel);
        }
        col()
            .key("agent-form")
            .child(section(t, if editing { "Change the agent" } else { "New agent" }, first))
            .child(card(t, [name, mode, settings, leave]))
            .child(buttons.child(self.submit(if editing { "Save" } else { "Create agent" }, State::save_agent)))
    }

    fn agent_row(&self, agent: &Agent) -> El {
        let t = self.t;
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(agent.name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(details(agent), MINI, t.text_secondary).wrap())
            .child(label(owner_line(self.s, agent), MINI, t.text_secondary).wrap());
        let busy = self.s.busy;
        let button = |name: &str, key: &str, what: &str| {
            small_button(t, name, Tone::Ghost)
                .key(format!("{key}-{}", agent.id))
                .label(format!("{what} {}", agent.name))
                .disabled(busy)
        };
        let shown = agent.clone();
        let edit = button("Edit", "edit-agent", "Edit").on_press(move |s: &mut State| s.edit_agent(&shown));
        let id = agent.id.clone();
        let key = button("New key", "agent-key", "New key for").on_press(move |s: &mut State| s.replace_agent_key(&id));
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

/// A member, a team, or the whole workspace, by name.
fn grantee_name(s: &State, grant: &AgentGrant) -> String {
    match (&grant.member, &grant.team) {
        (Some(member), _) => s.name_of(member),
        (None, Some(team)) => s
            .teams
            .list
            .iter()
            .flatten()
            .find(|t| &t.id == team)
            .map_or_else(|| "A team".to_owned(), |team| format!("Team {}", team.name)),
        (None, None) => "The whole workspace".to_owned(),
    }
}

/// `Owned by Bob · Started by its owner, the admins and 2 more`.
fn owner_line(s: &State, agent: &Agent) -> String {
    let owner =
        agent.owner.as_deref().map_or_else(|| "The workspace's".to_owned(), |o| format!("Owned by {}", s.name_of(o)));
    let starts = match agent.grants.as_slice() {
        [] => "no grant".to_owned(),
        grants if grants.iter().any(|g| g.member.is_none() && g.team.is_none()) => "granted to everyone".to_owned(),
        [one] => format!("granted to {}", grantee_name(s, one)),
        grants => format!("granted to {} teams or people", grants.len()),
    };
    format!("{owner} · {starts}")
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
    col()
        .key("agent-made")
        .mb(24.0)
        .child(section(t, &format!("The key of {}", made.agent.name), true))
        .child(card(t, [body]))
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
