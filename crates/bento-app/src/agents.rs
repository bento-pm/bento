//! The agents of the current workspace (#134): members that are programs, each with its own key. Its admins see them
//! all; who they let make agents, their own (ADR-0016). Who manages one changes it, its key, and who may start it.

use bento_api::{Agent, AgentDetails, AgentGrant, AgentKey, LaunchMode, Member, OnOwnerLeave, rules};
use rune::{Autofill, El, TextEdit, Tx, col, row};
use rune_kit::{MenuItem, MenuState, SelectOption};
use serde_json::{Map, Value};

use crate::client::{Body, Failure};
use crate::list::day;
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, Theme, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, field, label, locked_field, section, select_look, setting, small_button};

/// Its message, looked up when shown.
type Words = fn() -> &'static str;

const LEAVES: [(&str, OnOwnerLeave, Words); 2] = [
    ("transfer", OnOwnerLeave::Transfer, || t!("agents.leave-transfer")),
    ("deactivate", OnOwnerLeave::Deactivate, || t!("agents.leave-deactivate")),
];

const MODES: [(&str, LaunchMode, Words); 2] = [
    ("headless", LaunchMode::Headless, || t!("agents.mode-headless-help")),
    ("interactive", LaunchMode::Interactive, || t!("agents.mode-interactive-help")),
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
    pub made: Option<AgentKey>,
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
        LaunchMode::Headless => t!("agents.mode-headless"),
        LaunchMode::Interactive => t!("agents.mode-interactive"),
    }
}

impl State {
    fn agents_path(&self) -> Option<String> {
        Some(format!("{}/agents", self.workspace_path()?))
    }

    pub fn open_agents(&mut self) {
        self.agents = Agents::default();
        self.enroll = crate::enroll::Enroll::default();
        self.load_agent_machines();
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
        person.map_or_else(|| t!("agents.someone").to_owned(), |m| m.name.clone())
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

    /// An agent made or changed elsewhere takes its place in the list.
    pub fn keep_agent(&mut self, agent: Agent) {
        let list = self.agents.list.get_or_insert_default();
        list.retain(|known| known.id != agent.id);
        list.push(agent);
        list.sort_by_key(|a| a.name.to_lowercase());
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
                s.done(if on { t!("agents.granted") } else { t!("agents.grant-taken-back") });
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
                    s.done(t!("agents.saved"));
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
                s.done(t!("agents.deactivated"));
            }
        };
        self.change(request("DELETE", &format!("{path}/{id}"), Body::None), then);
    }
}

impl Page<'_> {
    pub fn agents(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let intro = t!("agents.intro");
        let mut page = col().child(label(intro, UI, t.text_secondary).wrap().mb(24.0));
        if let Some(made) = &s.agents.made {
            page = page.child(made_card(t, made));
        }
        // Admins manage them all; the others, theirs.
        let admin = self.account.current().is_some_and(bento_api::Workspace::is_admin);
        if admin {
            let add = button(t, t!("enroll.open"), Tone::Primary, true)
                .key("enroll-open")
                .on_press(|s: &mut State, tx: &mut Tx| s.open_enroll(None, tx));
            page = page.child(row().mb(24.0).child(add));
            self.enroll_dialog();
        }
        // Only an admin registers the machine an agent works on: the others make theirs with its own key.
        if !admin || s.agents.editing.is_some() {
            page = page.child(self.agent_form(s.agents.made.is_none()));
        }
        let Some(list) = &s.agents.list else {
            return page.child(label(t!("agents.loading"), UI, t.text_secondary).mt(24.0).role("status"));
        };
        if let Some(agent) = s.agents.editing.as_ref().and_then(|id| list.iter().find(|a| &a.id == id)) {
            page = page.child(self.grants(agent));
        }
        let me = self.account.current().map(|w| w.member.as_str());
        let shown: Vec<&Agent> = list.iter().filter(|a| admin || a.owner.as_deref() == me).collect();
        if shown.is_empty() {
            return page;
        }
        let title = if admin { t!("agents.agents") } else { t!("agents.my-agents") };
        page.child(section(t, title, false)).child(card(t, shown.into_iter().map(|agent| self.agent_row(agent, admin))))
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
                let remove = small_button(t, t!("common.remove"), Tone::Ghost)
                    .key(format!("agent-ungrant-{at}"))
                    .label(t!("agents.remove-grant", name = name))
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
            let none = t!("agents.no-grant-help");
            rows.push(label(none, UI, t.text_secondary).wrap().py(12.0).px(16.0));
        }
        let mut menu = crate::ui::menu("agent-grant-menu")
            .label(t!("agents.grant-to"))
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
        let trigger =
            small_button(t, t!("agents.grant-to-more"), Tone::Secondary).key("agent-grant-button").disabled(busy);
        let add = row().w_full().py(10.0).px(16.0).child(menu.trigger(trigger).build(&t.kit, self.layer));
        rows.push(add);
        let help = t!("agents.grants-help");
        col()
            .key("agent-grants")
            .child(section(t, t!("agents.who-may-start"), false))
            .child(label(help, UI, t.text_secondary).wrap().mb(8.0))
            .child(card(t, rows))
    }

    fn agent_form(&mut self, first: bool) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let help = t!("agents.name-help");
        let name = field(t, "agent-name", t!("common.name"), &s.agents.name)
            .w(self.control_width())
            .max_len(64)
            .required(true)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.agents.name)
            .on_submit(State::save_agent);
        let name = setting(t, t!("common.name"), help, name, narrow);

        let options = MODES.map(|(id, _, name)| SelectOption::new(id, name()));
        let current = MODES.iter().find(|(_, of, _)| *of == s.agents.mode).map_or("headless", |(id, _, _)| id);
        let mode = self
            .select("agent-mode", t!("agents.mode"), &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.agents.mode =
                    MODES.iter().find(|(of, _, _)| *of == id).map_or(LaunchMode::Headless, |(_, mode, _)| *mode);
            })
            .build(&t.kit, self.layer);
        let help = t!("agents.mode-help");
        let mode = setting(t, t!("agents.mode"), help, select_look(t, mode), narrow);

        let help = t!("agents.settings-help");
        let settings = field(t, "agent-settings", t!("agents.runner-settings"), &s.agents.settings)
            .w(self.control_width())
            .max_len(rules::AGENT_SETTINGS_MAX)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.agents.settings)
            .on_submit(State::save_agent);
        let settings = setting(t, t!("agents.runner-settings"), help, settings, narrow);

        let options = LEAVES.map(|(id, _, name)| SelectOption::new(id, name()));
        let current =
            LEAVES.iter().find(|(_, of, _)| *of == s.agents.on_owner_leave).map_or("transfer", |(id, _, _)| id);
        let leave = self
            .select("agent-leave", t!("agents.owner-leaves"), &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.agents.on_owner_leave =
                    LEAVES.iter().find(|(of, _, _)| *of == id).map_or(OnOwnerLeave::Transfer, |(_, leave, _)| *leave);
            })
            .build(&t.kit, self.layer);
        let help = t!("agents.owner-leaves-help");
        let leave = setting(t, t!("agents.owner-leaves"), help, select_look(t, leave), narrow);

        let editing = s.agents.editing.is_some();
        let mut buttons = actions();
        if editing {
            let cancel = button(t, t!("common.cancel"), Tone::Ghost, true)
                .key("agent-cancel")
                .on_press(|s: &mut State| s.stop_editing());
            buttons = buttons.child(cancel);
        }
        col()
            .key("agent-form")
            .child(section(t, if editing { t!("agents.change-agent") } else { t!("agents.new-agent") }, first))
            .child(card(t, [name, mode, settings, leave]))
            .child(buttons.child(
                self.submit(if editing { t!("common.save") } else { t!("agents.create-agent") }, State::save_agent),
            ))
    }

    /// Whether a machine is there to do its work. `None` until the server says.
    fn machine_line(&self, agent: &Agent) -> Option<El> {
        let t = self.t;
        let all = self.s.enroll.runners.as_ref()?.iter().filter(|runner| runner.agent == agent.id);
        // One that is there wins over those that are not.
        let (words, ink) = match all.max_by_key(|runner| runner.online) {
            Some(runner) if runner.online => (t!("enroll.ready-on", machine = runner.name), t.success_text),
            Some(runner) => (t!("enroll.offline", machine = runner.name), t.text_secondary),
            None => (t!("enroll.no-machine").to_owned(), t.text_secondary),
        };
        Some(label(words, MINI, ink).wrap().key(format!("agent-machine-{}", agent.id)))
    }

    fn agent_row(&self, agent: &Agent, admin: bool) -> El {
        let t = self.t;
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(agent.name.clone(), UI_MEDIUM, t.text).truncate())
            .children(self.machine_line(agent))
            .child(label(details(agent), MINI, t.text_secondary).wrap())
            .child(label(owner_line(self.s, agent), MINI, t.text_secondary).wrap());
        let busy = self.s.busy;
        let button = |name: &str, key: &str, what: String| {
            small_button(t, name, Tone::Ghost).key(format!("{key}-{}", agent.id)).label(what).disabled(busy)
        };
        let shown = agent.clone();
        let edit = button(t!("common.edit"), "edit-agent", t!("agents.edit-of", name = agent.name))
            .on_press(move |s: &mut State| s.edit_agent(&shown));
        let id = agent.id.clone();
        let key = button(t!("agents.new-key"), "agent-key", t!("agents.new-key-for", name = agent.name))
            .on_press(move |s: &mut State| s.replace_agent_key(&id));
        let id = agent.id.clone();
        let off = button(t!("agents.deactivate"), "deactivate-agent", t!("agents.deactivate-of", name = agent.name))
            .on_press(move |s: &mut State| s.deactivate_agent(&id));
        let there = |all: &Vec<bento_api::Runner>| all.iter().any(|r| r.agent == agent.id && r.online);
        let alone = self.s.enroll.runners.as_ref().is_some_and(|all| !there(all));
        let shown = agent.clone();
        let set_up = (admin && alone).then(|| {
            small_button(t, t!("enroll.set-up"), Tone::Secondary)
                .key(format!("set-up-agent-{}", agent.id))
                .label(t!("enroll.title-of", name = agent.name))
                .disabled(busy)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_enroll(Some(shown.clone()), tx))
        });
        row()
            .key(format!("agent-{}", agent.id))
            .w_full()
            .min_h(60.0)
            .py(10.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(words)
            .children(set_up)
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
            .map_or_else(|| t!("agents.a-team").to_owned(), |team| t!("agents.team", name = team.name)),
        (None, None) => t!("agents.whole-workspace").to_owned(),
    }
}

/// `Owned by Bob · Started by its owner, the admins and 2 more`.
fn owner_line(s: &State, agent: &Agent) -> String {
    let owner = agent
        .owner
        .as_deref()
        .map_or_else(|| t!("agents.workspace-owned").to_owned(), |o| t!("agents.owned-by", name = s.name_of(o)));
    let starts = match agent.grants.as_slice() {
        [] => t!("agents.no-grant").to_owned(),
        grants if grants.iter().any(|g| g.member.is_none() && g.team.is_none()) => {
            t!("agents.granted-everyone").to_owned()
        }
        [one] => t!("agents.granted-one", name = grantee_name(s, one)),
        grants => tn!("agents.granted-many", grants.len()),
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
    let runs_on = if labels.is_empty() {
        t!("agents.runs-anywhere").to_owned()
    } else {
        t!("agents.runs-on", labels = labels.join(", "))
    };
    let made = agent.created_at.get(..10).map(day).unwrap_or_default();
    format!("{} · {runs_on} · {}", mode_name(agent.mode), t!("agents.created", day = made))
}

fn made_card(t: &Theme, made: &AgentKey) -> El {
    let token = made.token.clone();
    let copy = button(t, t!("agents.copy-key"), Tone::Primary, true).key("copy-agent-key").on_press(
        move |s: &mut State, tx: &mut Tx| {
            tx.copy(token.clone());
            s.done(t!("agents.key-copied"));
        },
    );
    let done = button(t, t!("common.done"), Tone::Ghost, true)
        .key("agent-key-done")
        .on_press(|s: &mut State| s.agents.made = None);
    let words = t!("agents.key-made", name = made.agent.name);
    let body = col()
        .w_full()
        .py(16.0)
        .px(16.0)
        .gap(12.0)
        .child(label(words, UI, t.text_secondary).wrap())
        .child(locked_field(t, "new-agent-key", t!("agents.key"), &made.token).w_full())
        .child(actions().mt(0.0).child(done).child(copy));
    col()
        .key("agent-made")
        .mb(24.0)
        .child(section(t, &t!("agents.key-of", name = made.agent.name), true))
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
