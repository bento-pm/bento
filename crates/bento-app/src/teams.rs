//! The teams of the current workspace: what is known of them, and their settings screens.

use bento_api::{Team, TeamDetails, TeamPerson, rules};
use rune::{Autofill, El, TextEdit, Tx, col, row, spacer};
use rune_kit::Switch;

use crate::client::{Body, Failure};
use crate::compose::Compose;
use crate::issues::Issues;
use crate::preference;
use crate::route::Route;
use crate::settings::Page;
use crate::state::{State, request};
use crate::theme::{MINI, UI, UI_MEDIUM};
use crate::ui::{
    Tone, card, chevron, empty_state, field, label, link, locked_field, photo, pill, section, setting, small_button,
    team_mark,
};

#[derive(Default)]
pub struct Teams {
    /// The workspace they belong to.
    workspace: Option<String>,
    /// `None` until the server answers.
    pub list: Option<Vec<Team>>,
    /// Why the server did not give them.
    pub error: Option<String>,
    form: TeamForm,
    /// What is open among the states of the team.
    pub states: crate::states::StateForm,
}

#[derive(Default)]
struct TeamForm {
    name: TextEdit,
    key: TextEdit,
    /// The key follows the name until someone types one.
    key_typed: bool,
    private: bool,
    people: Vec<TeamPerson>,
}

impl TeamForm {
    fn new(team: &Team) -> Self {
        Self {
            name: TextEdit::new(team.name.clone()),
            key: TextEdit::new(team.key.clone()),
            key_typed: true,
            private: team.private,
            people: Vec::new(),
        }
    }

    fn name_changed(&mut self) {
        if !self.key_typed {
            let name = &self.name.text;
            let key = if name.trim().is_empty() { String::new() } else { rules::suggest_team_key(name) };
            self.key = TextEdit::new(key);
        }
    }

    fn key_changed(&mut self) {
        self.key_typed = !self.key.text.is_empty();
    }

    /// What the server would refuse is refused here first, with the same words.
    fn details(&self) -> Result<TeamDetails, &'static str> {
        let name = self.name.text.trim().to_owned();
        if !rules::valid_name(&name) {
            return Err(rules::NAME_INVALID);
        }
        let typed = self.key.text.trim().to_uppercase();
        let key = if typed.is_empty() { rules::suggest_team_key(&name) } else { typed };
        if !rules::valid_team_key(&key) {
            return Err(rules::TEAM_KEY_INVALID);
        }
        Ok(TeamDetails { key, name, private: self.private })
    }
}

#[cfg(test)]
impl Teams {
    pub fn type_name(&mut self, name: &str) {
        self.form.name = TextEdit::new(name);
        self.form.name_changed();
    }
}

impl State {
    /// Loads the teams when the current workspace is not the one they were read for.
    pub fn follow_workspace(&mut self) {
        let current = self.account().and_then(|account| account.current());
        let (current, last) = (current.map(|w| w.id.clone()), current.map(|w| w.last_change));
        if self.teams.workspace == current {
            return;
        }
        self.teams = Teams { workspace: current, ..Teams::default() };
        self.issues = Issues::kept();
        self.compose = Compose::default();
        self.inbox = crate::inbox::Inbox::default();
        self.forget_told();
        self.attention = crate::attention::Attention::default();
        self.projects = crate::projects::Projects::default();
        self.search = crate::search::Search::default();
        self.views = crate::views::Views::default();
        self.steps = crate::first_steps::Steps::default();
        self.follow(last);
        self.load_teams();
        self.load_inbox();
        self.load_attention();
    }

    pub fn load_teams(&mut self) {
        self.teams.error = None;
        let Some(path) = self.teams_path() else { return };
        self.get(&path.clone(), move |s, teams: Result<Vec<Team>, Failure>, tx| {
            if s.teams_path() != Some(path) {
                return; // They switched to another workspace meanwhile.
            }
            match teams {
                Ok(teams) => {
                    // The teams they see say which labels they see.
                    s.load_labels();
                    s.load_views();
                    s.issues.keep_teams(&teams);
                    s.follow_key(&teams, tx);
                    let first = s.teams.list.replace(teams).is_none();
                    if matches!(s.route, Route::Team(_)) {
                        // What they are typing stays.
                        if first || s.edited_team().is_none() {
                            s.open_team(tx)
                        } else {
                            s.load_team_people()
                        }
                        // Asked once, or again after changes were missed.
                        let team = s.edited_team().map(|team| team.id.clone());
                        s.load_states(team);
                    } else if s.detail.issue().is_some() {
                        s.refresh_issue();
                    } else if matches!(
                        s.route,
                        Route::Projects
                            | Route::Project { issues: false, .. }
                            | Route::Initiatives
                            | Route::Initiative { .. }
                            | Route::Docs
                            | Route::Doc { .. }
                            | Route::Search(_)
                    ) {
                        // The leads are people of the workspace, read through a team.
                        if s.issues.people().is_empty() {
                            s.load_people();
                        }
                    } else if s.route.in_shell() {
                        s.open_issues(tx);
                    }
                }
                Err(failure) => s.teams.error = Some(failure.message),
            }
        });
    }

    /// The list that is open goes on under the new key of its team.
    fn follow_key(&mut self, teams: &[Team], tx: &mut Tx) {
        let Route::TeamIssues { workspace, key } = &self.route else { return };
        let Some(old) = self.listed_team() else { return };
        let Some(new) = teams.iter().find(|team| team.id == old.id && team.key != *key) else { return };
        let route = Route::TeamIssues { workspace: workspace.clone(), key: new.key.clone() };
        preference::follow(tx.replace_url(&route.url()));
        self.route = route;
    }

    pub fn workspace_id(&self) -> Option<String> {
        self.teams.workspace.clone()
    }

    /// Where the server has the current workspace.
    pub fn workspace_path(&self) -> Option<String> {
        self.teams.workspace.as_ref().map(|id| format!("/api/v1/workspaces/{id}"))
    }

    fn teams_path(&self) -> Option<String> {
        Some(format!("{}/teams", self.workspace_path()?))
    }

    pub fn team_path(&self) -> Option<String> {
        let Route::Team(id) = &self.route else { return None };
        Some(format!("{}/{id}", self.teams_path()?))
    }

    /// The team whose settings are open.
    pub fn edited_team(&self) -> Option<&Team> {
        let Route::Team(id) = &self.route else { return None };
        self.teams.list.as_ref()?.iter().find(|team| team.id == *id)
    }

    /// Fills the form of the team in the URL. While the teams are not there yet, `follow_workspace` calls it again.
    pub fn open_team(&mut self, tx: &mut Tx) {
        self.teams.form = self.edited_team().map(TeamForm::new).unwrap_or_default();
        self.teams.states = crate::states::StateForm::default();
        if !matches!(self.route, Route::Team(_)) || self.teams.list.is_none() {
            return;
        }
        if self.edited_team().is_none() {
            return self.show(Route::Teams, tx);
        }
        self.load_team_people();
        self.load_flow();
        self.load_pull_requests();
        self.load_budget();
        self.load_templates();
        let team = self.edited_team().map(|team| team.id.clone());
        self.load_states(team);
    }

    fn load_team_people(&mut self) {
        let Some(path) = self.team_path() else { return };
        self.get(&format!("{path}/members"), move |s, people: Result<Vec<TeamPerson>, Failure>, _| {
            if s.team_path() != Some(path) {
                return;
            }
            match people {
                Ok(people) => {
                    s.load_images(people.iter().filter_map(|person| person.avatar.clone()).collect());
                    s.teams.form.people = people;
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    /// After people joined or left these teams.
    pub fn refresh_people(&mut self, teams: &[String]) {
        if self.edited_team().is_some_and(|team| teams.contains(&team.id)) {
            self.load_team_people();
        }
        match self.detail.issue().map(|issue| issue.team.clone()).filter(|team| teams.contains(team)) {
            Some(team) => self.load_team(team),
            None => self.load_people(),
        }
    }

    fn save_team(&mut self, _: &mut Tx) {
        let details = match self.teams.form.details() {
            Ok(details) => details,
            Err(message) => return self.fail(message),
        };
        let editing = self.team_path();
        let (method, path) = match &editing {
            Some(path) => ("PATCH", path.clone()),
            None => {
                let Some(path) = self.teams_path() else { return };
                ("POST", path)
            }
        };
        let (route, workspace) = (self.route.clone(), self.teams.workspace.clone());
        self.change(request(method, &path, Body::json(&details)), move |s, saved: Result<Vec<Team>, Failure>, tx| {
            match saved {
                Ok(teams) if s.teams.workspace == workspace => s.teams.list = Some(teams),
                Ok(_) => return,
                Err(failure) if s.route == route => return s.fail(failure.message),
                Err(_) => return,
            }
            if s.route != route {
                return;
            }
            if editing.is_some() {
                let people = std::mem::take(&mut s.teams.form.people);
                s.teams.form = s.edited_team().map(TeamForm::new).unwrap_or_default();
                s.teams.form.people = people;
                s.done(t!("teams.saved"));
            } else {
                s.go(Route::Teams, tx);
                s.done(t!("teams.created"));
            }
        });
    }

    /// Adds someone to the team that is open, or takes them out.
    fn set_team_member(&mut self, id: String, joined: bool) {
        let Some(team) = self.team_path() else { return };
        let method = if joined { "PUT" } else { "DELETE" };
        let (route, workspace) = (self.route.clone(), self.teams.workspace.clone());
        let request = request(method, &format!("{team}/members/{id}"), Body::None);
        self.change(request, move |s, saved: Result<Vec<Team>, Failure>, tx| {
            match saved {
                Ok(teams) if s.teams.workspace == workspace => s.teams.list = Some(teams),
                Ok(_) => return,
                Err(failure) if s.route == route => return s.fail(failure.message),
                Err(_) => return,
            }
            if s.route != route {
                return;
            }
            s.notice = None;
            if s.edited_team().is_none() {
                // They left a private team: it is out of their sight.
                return s.show(Route::Teams, tx);
            }
            for person in s.teams.form.people.iter_mut().filter(|person| person.id == id) {
                person.joined = joined;
            }
        });
    }
}

fn members(count: i64) -> String {
    tn!("teams.members", usize::try_from(count).unwrap_or(0))
}

impl Page<'_> {
    /// Says why there is nothing to draw yet.
    fn teams_wait(&self) -> El {
        let (t, teams) = (self.t, &self.s.teams);
        match &teams.error {
            Some(error) => label(error.clone(), UI, t.danger_text).wrap().role("alert"),
            None => label(t!("teams.loading"), UI, t.text_secondary).role("status"),
        }
    }

    pub fn teams(&self) -> El {
        let t = self.t;
        let Some(teams) = &self.s.teams.list else { return col().child(self.teams_wait()) };
        if teams.is_empty() {
            let words = t!("teams.empty");
            return col().h(320.0).child(empty_state(t, &crate::icons::PROFILE, t!("teams.empty-title"), words, None));
        }
        card(t, teams.iter().map(|team| self.team_row(team)))
    }

    fn team_row(&self, team: &Team) -> El {
        let t = self.t;
        let words = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(8.0)
            .center_y()
            .child(label(team.name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(team.key.clone(), MINI, t.text_secondary));
        let count = members(team.members);
        let mut line = row()
            .key(format!("team-{}", team.id))
            .w_full()
            .min_h(48.0)
            .px(16.0)
            .gap(12.0)
            .center_y()
            .child(team_mark(&team.key, 20.0))
            .child(words);
        let mut name = format!("{}, {}, {count}", team.name, team.key);
        if !self.narrow() {
            line = line.child(label(count, MINI, t.text_secondary));
        }
        for (on, word) in [(team.private, t!("teams.private")), (team.joined, t!("teams.joined"))] {
            if on {
                line = line.child(pill(t, word));
                name = format!("{name}, {word}");
            }
        }
        let line = line.child(chevron(t)).hover_fill(t.sub.alpha(0.6)).focus_ring(1.0, -1.0, t.accent).label(name);
        link(line, Route::Team(team.id.clone()))
    }

    pub fn team_form(&mut self) -> El {
        let (t, form, narrow, width) = (self.t, &self.s.teams.form, self.narrow(), self.control_width());
        let editing = self.s.edited_team();
        if editing.is_none() && self.s.route != Route::NewTeam {
            return col().child(self.teams_wait());
        }
        let admin = self.account.current().is_some_and(|w| w.is_admin());
        // The others read it, and may join.
        let may_change = admin || editing.is_none_or(|team| team.joined);
        let name_help = t!("teams.name-help");
        let key_help = t!("teams.key-help");
        let private_help = t!("teams.private-help");
        let (name, key, private) = if may_change {
            let name = field(t, "team-name", t!("common.name"), &form.name)
                .w(width)
                .max_len(64)
                .required(true)
                .autofill(Autofill::Off)
                .description(name_help)
                .on_edit(|s: &mut State| &mut s.teams.form.name)
                .on_input_change(|s: &mut State, _: &mut Tx| s.teams.form.name_changed())
                .on_submit(State::save_team);
            let key = field(t, "team-key", t!("teams.key"), &form.key)
                .w(width)
                .max_len(7)
                .autofill(Autofill::Off)
                .description(key_help)
                .on_edit(|s: &mut State| &mut s.teams.form.key)
                .on_input_change(|s: &mut State, _: &mut Tx| s.teams.form.key_changed())
                .on_submit(State::save_team);
            let private = Switch::new(form.private)
                .key("team-private")
                .label(t!("teams.private"))
                .hide_label()
                .on_toggle(|s: &mut State| s.teams.form.private = !s.teams.form.private)
                .build(&t.kit)
                .min_h(24.0)
                .description(private_help);
            (name, key, private)
        } else {
            let locked = |key, name, value: &str| locked_field(t, key, name, value).w(width);
            let private = label(if form.private { t!("teams.yes") } else { t!("teams.no") }, UI, t.text_secondary);
            (
                locked("team-name", t!("common.name"), &form.name.text),
                locked("team-key", t!("teams.key"), &form.key.text),
                private,
            )
        };
        let rows = [
            setting(t, t!("common.name"), name_help, name, narrow),
            setting(t, t!("teams.key"), key_help, key, narrow),
            setting(t, t!("teams.private"), private_help, private, false),
        ];
        let mut page = col().child(section(t, t!("teams.general"), true)).child(card(t, rows));
        if may_change {
            let cancel = link(crate::ui::button(t, t!("common.cancel"), Tone::Ghost, true), Route::Teams);
            let save = if editing.is_some() { t!("teams.save-changes") } else { t!("teams.create-team") };
            page = page.child(crate::settings::actions().child(cancel).child(self.submit(save, State::save_team)));
        }
        if let Some(team) = editing {
            let words = col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(label(t!("teams.recurring-tasks"), UI_MEDIUM, t.text))
                .child(label(t!("teams.recurring-tasks-help"), UI, t.text_secondary).wrap());
            let line = row()
                .key("team-recurring-tasks")
                .w_full()
                .min_h(60.0)
                .py(12.0)
                .px(16.0)
                .gap(12.0)
                .center_y()
                .child(words)
                .child(chevron(t))
                .hover_fill(t.sub.alpha(0.6))
                .focus_ring(1.0, -1.0, t.accent)
                .label(t!("teams.recurring-tasks-label"));
            page = page
                .child(section(t, t!("teams.recurring-tasks"), false))
                .child(card(t, [link(line, Route::RecurringTasks(team.id.clone()))]))
                .child(self.team_templates(team, may_change));
        }
        let Some(team) = editing else { return page };
        if !form.people.is_empty() {
            let people: Vec<El> = form.people.iter().map(|person| self.person_row(person, may_change)).collect();
            page = page.child(section(t, t!("common.members"), false)).child(card(t, people));
        }
        let admin = self.account.current().is_some_and(|workspace| workspace.is_admin());
        page.children(self.team_states(may_change))
            .children(self.team_flow(may_change))
            .children(self.team_pull_requests(&team.id, may_change))
            .children(self.budget(admin))
    }

    fn person_row(&self, person: &TeamPerson, may_change: bool) -> El {
        let (t, busy) = (self.t, self.s.busy);
        let is_me = person.user.as_ref() == Some(&self.account.id);
        let image = person.avatar.as_deref().and_then(|path| self.s.images.get(path));
        let name = if is_me { t!("teams.you", name = person.name) } else { person.name.clone() };
        let mut line = row()
            .w_full()
            .min_h(48.0)
            .px(16.0)
            .gap(12.0)
            .center_y()
            .child(photo(&person.name, image))
            .child(label(name.clone(), UI_MEDIUM, t.text).truncate())
            .child(spacer());
        let (action, action_name, tone) = match (person.joined, is_me) {
            (true, true) => (t!("teams.leave"), t!("teams.leave-name", name = name), Tone::Ghost),
            (true, false) => (t!("common.remove"), t!("teams.remove-name", name = name), Tone::Ghost),
            (false, true) => (t!("teams.join"), t!("teams.join-name", name = name), Tone::Secondary),
            (false, false) => (t!("common.add"), t!("teams.add-name", name = name), Tone::Secondary),
        };
        if person.user.is_none() {
            line = line.child(pill(t, t!("teams.agent")));
        }
        if person.joined {
            line = line.child(pill(t, t!("common.member")));
        }
        if !may_change && !is_me {
            return line;
        }
        let (id, joined) = (person.id.clone(), !person.joined);
        let button = small_button(t, action, tone).key(format!("member-{id}")).label(action_name);
        line.child(if busy {
            button.disabled(true)
        } else {
            button.on_press(move |s: &mut State| s.set_team_member(id.clone(), joined))
        })
    }
}
