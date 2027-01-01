//! Templates of issues (#405): the ones they see, what they write in the form of a new issue, and the screen that
//! manages them.

use bento_api::{
    DefaultTemplate, IssueTemplate, NamedTemplate, NamedTemplateChange, NewNamedTemplate, Priority, Team, TeamPerson,
    rules,
};
use rune::{Autofill, El, TextEdit, Tx, col, icon, row};
use rune_kit::{Menu, MenuItem, MenuState, SelectOption};

use crate::client::{Body, Failure};
use crate::compose::{NOBODY, PRIORITIES, chip, menu};
use crate::icons;
use crate::issues::{priority_key, priority_name};
use crate::labels::{self, LabelBook};
use crate::recurring::pressable;
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, Theme, UI, UI_MEDIUM};
use crate::ui::{
    Tone, area_field, button, card, chevron, field, label, link, pill, section, select_look, setting, small_button,
    team_mark,
};

/// What the selects name the workspace by.
const SHARED: &str = "shared";
/// What they name no template by.
const NONE: &str = "none";

#[derive(Default)]
pub struct Templates {
    /// The workspace they are of: an answer about another one is ignored.
    workspace: Option<String>,
    /// `None` until the server answers.
    list: Option<Vec<NamedTemplate>>,
    form: Option<Form>,
    label_menu: MenuState,
    /// The one whose Delete was pressed, waiting for a second press.
    deleting: Option<String>,
}

impl Templates {
    fn get(&self, id: &str) -> Option<&NamedTemplate> {
        self.list.iter().flatten().find(|saved| saved.id == id)
    }

    /// Those a new issue of `team` may start from: its own, then those of the workspace.
    fn for_team<'a>(&'a self, team: &'a str) -> impl Iterator<Item = &'a NamedTemplate> {
        let own = self.list.iter().flatten().filter(move |saved| saved.team.as_deref() == Some(team));
        own.chain(self.list.iter().flatten().filter(|saved| saved.team.is_none()))
    }

    fn default_of(&self, team: &str) -> Option<&NamedTemplate> {
        self.list.iter().flatten().find(|saved| saved.default_for.iter().any(|of| of == team))
    }
}

/// The template of the new issue being written.
#[derive(Default)]
pub struct Filling {
    /// Its id. None: an empty issue.
    id: Option<String>,
    /// What it wrote in the form: a field that still says so was not typed.
    pub from: IssueTemplate,
    /// Once the templates are read, the form takes the one it starts from.
    pub due: bool,
    /// Chosen by hand: another team that has it too keeps it.
    picked: bool,
    /// The one that would replace what was typed, waiting for a yes.
    asking: Option<String>,
    menu: MenuState,
}

/// What `now` becomes with the template `new` after the template `from`: a field nobody typed in takes what the new
/// one says; one they did keeps it, unless they let it `replace` theirs.
fn merged(now: &IssueTemplate, from: &IssueTemplate, new: &IssueTemplate, replace: bool) -> IssueTemplate {
    fn one<T: Clone + Default + PartialEq>([now, from, new]: [&T; 3], replace: bool) -> T {
        let typed = now != from && *now != T::default();
        if !typed || (replace && *new != T::default()) { new.clone() } else { now.clone() }
    }
    IssueTemplate {
        title: one([&now.title, &from.title, &new.title], replace),
        description: one([&now.description, &from.description, &new.description], replace),
        labels: one([&now.labels, &from.labels, &new.labels], replace),
        priority: one([&now.priority, &from.priority, &new.priority], replace),
        assignee: one([&now.assignee, &from.assignee, &new.assignee], replace),
        criteria: one([&now.criteria, &from.criteria, &new.criteria], replace),
    }
}

/// One per line, as they are typed.
pub fn criteria_of(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect()
}

pub fn valid_criteria(criteria: &[String]) -> bool {
    criteria.len() <= rules::CRITERIA_MAX && criteria.iter().all(|text| rules::valid_criterion(text))
}

/// The labels an issue of `team` may hold (no team: the shared ones), ticked when `held`. They stay open.
pub fn label_menu(
    book: &LabelBook,
    (key, team): (&str, &str),
    held: &[String],
    state: &MenuState,
    access: fn(&mut State) -> &mut MenuState,
    labels: fn(&mut State) -> Option<&mut Vec<String>>,
) -> Menu {
    let item_key = |id: &str| format!("{key}-{id}");
    let first = book.for_team(team).next().map_or_else(|| item_key(NONE), |label| item_key(&label.id));
    book.for_team(team).fold(menu(key, t!("common.labels"), first, state, access), |menu, label| {
        let id = label.id.clone();
        let item = MenuItem::new(label.name.clone())
            .key(item_key(&id))
            .lead(row().size(16.0, 16.0).center().child(labels::dot(&label.color)))
            .checked(held.contains(&id))
            .close_on_select(false);
        menu.item(item.on_select(move |s: &mut State| {
            let Some(held) = labels(s).map(|held| held.clone()) else { return };
            let changed = if held.contains(&id) {
                held.into_iter().filter(|other| *other != id).collect()
            } else {
                labels::add(&s.labels, &held, &id)
            };
            if let Some(held) = labels(s) {
                *held = changed;
            }
        }))
    })
}

pub fn label_chip(t: &Theme, book: &LabelBook, held: &[String]) -> El {
    let held: Vec<_> = held.iter().filter_map(|id| book.get(id)).collect();
    let mark = match held.as_slice() {
        [one] => labels::dot(&one.color),
        _ => icon(&icons::LABEL, 16.0).color(t.text_secondary).a11y_hidden(),
    };
    let names: Vec<_> = held.iter().map(|label| label.name.as_str()).collect();
    let name = if names.is_empty() { t!("common.labels").to_owned() } else { names.join(", ") };
    chip(t, mark, name, !names.is_empty()).max_w(240.0)
}

/// Where a template is from, before its name.
fn mark(s: &State, t: &Theme, team: Option<&str>) -> El {
    match team.and_then(|id| s.teams.list.iter().flatten().find(|team| team.id == id)) {
        Some(team) => team_mark(&team.key, 16.0),
        None => icon(&icons::WORKSPACE, 16.0).color(t.text_secondary).a11y_hidden(),
    }
}

impl State {
    fn templates_path(&self) -> Option<String> {
        Some(format!("{}/issue-templates", self.workspace_path()?))
    }

    pub fn load_templates(&mut self) {
        let Some(path) = self.templates_path() else { return };
        if self.templates.workspace.as_ref() != Some(&path) {
            self.templates = Templates { workspace: Some(path.clone()), ..Templates::default() };
        }
        self.get(&path.clone(), move |s, list: Result<Vec<NamedTemplate>, Failure>, _| {
            if s.templates_path() != Some(path) {
                return;
            }
            match list {
                Ok(list) => {
                    s.templates.list = Some(list);
                    s.start_from_template();
                }
                Err(failure) if s.compose.open => s.compose.error = Some(failure.message),
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    /// The form opened, or went to another team: it takes the template chosen by hand if that team has it too, else
    /// the default one of the team. What was typed meanwhile stays.
    fn start_from_template(&mut self) {
        if !std::mem::take(&mut self.compose.filling.due) {
            return;
        }
        let (team, filling) = (self.compose.team.clone(), &self.compose.filling);
        let kept =
            filling.id.clone().filter(|id| filling.picked && self.templates.for_team(&team).any(|x| x.id == *id));
        self.compose.filling.picked = kept.is_some();
        let id = kept.or_else(|| self.templates.default_of(&team).map(|saved| saved.id.clone()));
        self.use_template(id, false);
    }

    /// What a template says, without an assignee this team does not have or they may not choose.
    fn content_of(&self, id: Option<&String>) -> IssueTemplate {
        let mut template =
            id.and_then(|id| self.templates.get(id)).map(|saved| saved.template.clone()).unwrap_or_default();
        template.assignee = template.assignee.filter(|id| self.may_assign(id));
        template
    }

    /// Until the people of the team are read, anyone.
    fn may_assign(&self, id: &str) -> bool {
        let people = &self.compose.people;
        people.is_empty() || people.iter().any(|person| person.id == id && self.issues.assignable(person))
    }

    /// The people of the team came: a template may have named someone else.
    pub fn check_compose_assignee(&mut self) {
        if self.compose.assignee.as_ref().is_some_and(|id| !self.may_assign(id)) {
            self.compose.assignee = None;
        }
    }

    fn use_template(&mut self, id: Option<String>, replace: bool) {
        let new = self.content_of(id.as_ref());
        let content = merged(&self.compose.content(), &self.compose.filling.from, &new, replace);
        self.compose.write(content);
        let filling = &mut self.compose.filling;
        (filling.id, filling.from, filling.asking) = (id, new, None);
    }

    /// The next issue, with Create more, starts as this one did.
    pub fn use_template_again(&mut self) {
        self.use_template(self.compose.filling.id.clone(), false);
    }

    /// Chosen in the form. It asks first when it would replace something typed.
    fn pick_template(&mut self, id: Option<String>) {
        let (now, from, new) = (self.compose.content(), &self.compose.filling.from, self.content_of(id.as_ref()));
        (self.compose.filling.due, self.compose.filling.picked) = (false, true);
        if id.is_some() && merged(&now, from, &new, false) != merged(&now, from, &new, true) {
            self.compose.filling.asking = id;
            return;
        }
        self.use_template(id, false);
    }

    /// The answer to what was asked: `None` leaves the form as it is.
    fn answer_template(&mut self, replace: Option<bool>, tx: &mut Tx) {
        let asked = self.compose.filling.asking.take();
        if let (Some(id), Some(replace)) = (asked, replace) {
            self.use_template(Some(id), replace);
        }
        tx.focus_when_shown("compose-title", true);
    }
}

/// The templates of the team, in the form of a new issue. Nothing when it has none.
pub fn compose_menu(s: &State, t: &Theme, menus: &mut Vec<El>) -> Option<El> {
    let form = &s.compose;
    s.templates.for_team(&form.team).next()?;
    let chosen = form.filling.id.as_deref();
    let key = |id: &str| format!("compose-template-{id}");
    let first = key(chosen.unwrap_or(NONE));
    let choices =
        menu("compose-template", t!("templates.template"), first, &form.filling.menu, |s| &mut s.compose.filling.menu);
    let none = MenuItem::new(t!("templates.none"))
        .key(key(NONE))
        .lead(icon(&icons::COMPOSE, 16.0).color(t.text_secondary).a11y_hidden())
        .checked(chosen.is_none());
    let choices = choices.item(none.on_select(|s: &mut State| s.pick_template(None)));
    let choices = s.templates.for_team(&form.team).fold(choices, |menu, saved| {
        let id = saved.id.clone();
        let item = MenuItem::new(saved.name.clone())
            .key(key(&id))
            .lead(mark(s, t, saved.team.as_deref()))
            .checked(chosen == Some(id.as_str()));
        menu.item(item.on_select(move |s: &mut State| s.pick_template(Some(id.clone()))))
    });
    let name = chosen.and_then(|id| s.templates.get(id)).map(|saved| saved.name.clone());
    let set = name.is_some();
    let glyph = icon(&icons::COMPOSE, 16.0).color(t.text_secondary).a11y_hidden();
    let chip = chip(t, glyph, name.unwrap_or_else(|| t!("templates.template").to_owned()), set).max_w(200.0);
    Some(choices.trigger(chip).build(&t.kit, menus))
}

/// Whether the template chosen may replace what they typed.
pub fn compose_question(s: &State, t: &Theme) -> Option<El> {
    let name = &s.templates.get(s.compose.filling.asking.as_ref()?)?.name;
    let answer = |key: &str, word: &str, tone: Tone, replace: Option<bool>| {
        small_button(t, word, tone)
            .key(key.to_owned())
            .on_press(move |s: &mut State, tx: &mut Tx| s.answer_template(replace, tx))
    };
    let buttons = row()
        .gap(8.0)
        .child(answer("template-replace", t!("templates.replace"), Tone::Secondary, Some(true)))
        .child(answer("template-keep", t!("templates.keep"), Tone::Ghost, Some(false)))
        .child(answer("template-cancel", t!("common.cancel"), Tone::Ghost, None));
    let words = label(t!("templates.ask", name = name), UI, t.text).wrap().role("alert");
    Some(col().key("template-question").gap(8.0).px(20.0).py(12.0).fill(t.sub).child(words).child(buttons))
}

/// A template being written: a new one, or one being changed.
#[derive(Default)]
struct Form {
    /// Id of the template changed.
    editing: Option<String>,
    /// `SHARED`, or the id of its team, where it stays.
    scope: String,
    name: TextEdit,
    title: TextEdit,
    description: TextEdit,
    /// One per line.
    criteria: TextEdit,
    priority: Priority,
    /// Id of a membership.
    assignee: Option<String>,
    labels: Vec<String>,
    /// Who may be assigned.
    people: Vec<TeamPerson>,
}

impl Form {
    fn team(&self) -> Option<&str> {
        Some(self.scope.as_str()).filter(|scope| *scope != SHARED)
    }

    fn of(saved: &NamedTemplate) -> Self {
        let template = saved.template.clone();
        Self {
            editing: Some(saved.id.clone()),
            scope: saved.team.clone().unwrap_or_else(|| SHARED.to_owned()),
            name: TextEdit::new(saved.name.clone()),
            title: TextEdit::new(template.title),
            description: TextEdit::new(template.description),
            criteria: TextEdit::new(template.criteria.join("\n")),
            priority: template.priority,
            assignee: template.assignee,
            labels: template.labels,
            people: Vec::new(),
        }
    }

    /// What the server would refuse is refused here first, with the field to go to.
    fn checked(&self) -> Result<(String, IssueTemplate), (&'static str, &'static str)> {
        let (name, title) = (self.name.text.trim().to_owned(), self.title.text.trim().to_owned());
        for (text, key) in [(&name, "template-name"), (&title, "template-title")] {
            if !rules::valid_title(text) {
                return Err((rules::TITLE_INVALID, key));
            }
        }
        let criteria = criteria_of(&self.criteria.text);
        if !valid_criteria(&criteria) {
            return Err((rules::CRITERIA_INVALID, "template-criteria"));
        }
        let template = IssueTemplate {
            title,
            description: self.description.text.trim().to_owned(),
            labels: self.labels.clone(),
            priority: self.priority,
            assignee: self.assignee.clone(),
            criteria,
        };
        Ok((name, template))
    }
}

impl State {
    pub fn open_templates(&mut self) {
        (self.templates.form, self.templates.deleting) = (None, None);
        self.load_templates();
    }

    /// Where they may put a template: the workspace if they administer it, and the teams they may change.
    fn template_scopes(&self) -> Vec<(&str, &str)> {
        let Some(workspace) = self.account().and_then(|account| account.current()).filter(|w| !w.is_guest()) else {
            return Vec::new();
        };
        let admin = workspace.is_admin();
        let teams = self.teams.list.iter().flatten().filter(|team| admin || team.joined);
        let teams = teams.map(|team| (team.id.as_str(), team.name.as_str()));
        admin.then(|| (SHARED, t!("labels.whole-workspace"))).into_iter().chain(teams).collect()
    }

    fn may_change_template(&self, team: Option<&str>) -> bool {
        self.template_scopes().iter().any(|(id, _)| *id == team.unwrap_or(SHARED))
    }

    fn new_template(&mut self, tx: &mut Tx) {
        let Some(scope) = self.template_scopes().first().map(|(id, _)| (*id).to_owned()) else { return };
        self.templates.form = Some(Form { scope, ..Form::default() });
        self.load_template_people();
        tx.focus_when_shown("template-name", true);
    }

    fn edit_template(&mut self, id: &str, tx: &mut Tx) {
        self.templates.form = self.templates.get(id).map(Form::of);
        self.load_template_people();
        tx.focus_when_shown("template-name", true);
    }

    /// Another team has other people and labels.
    fn set_template_scope(&mut self, scope: &str) {
        let Some(form) = &mut self.templates.form else { return };
        scope.clone_into(&mut form.scope);
        form.assignee = None;
        form.people.clear();
        let (labels, team) = (&self.labels, form.team().unwrap_or_default().to_owned());
        form.labels.retain(|held| labels.for_team(&team).any(|label| label.id == *held));
        self.load_template_people();
    }

    /// Any team gives everyone of the workspace, and says who is in it.
    fn load_template_people(&mut self) {
        let (Some(workspace), Some(form)) = (self.workspace_path(), &self.templates.form) else { return };
        let scope = form.scope.clone();
        let team = form.team().or_else(|| self.teams.list.iter().flatten().next().map(|team| team.id.as_str()));
        let Some(team) = team.map(str::to_owned) else { return };
        self.get(&format!("{workspace}/teams/{team}/members"), move |s, got: Result<Vec<TeamPerson>, Failure>, _| {
            let Some(form) = s.templates.form.as_mut().filter(|form| form.scope == scope) else { return };
            match got {
                Ok(people) => {
                    form.people = people.into_iter().filter(|person| person.joined || scope == SHARED).collect();
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn save_template(&mut self, tx: &mut Tx) {
        let (Some(path), Some(form)) = (self.templates_path(), &self.templates.form) else { return };
        let (name, template) = match form.checked() {
            Ok(checked) => checked,
            Err((message, key)) => {
                tx.focus_when_shown(key, true);
                return self.fail(message);
            }
        };
        let request = match &form.editing {
            Some(id) => {
                let change = NamedTemplateChange { name: Some(name), template: Some(template) };
                request("PATCH", &format!("{path}/{id}"), Body::json(&change))
            }
            None => {
                let new = NewNamedTemplate { name, team: form.team().map(str::to_owned), template };
                request("POST", &path, Body::json(&new))
            }
        };
        self.change(request, |s, saved: Result<NamedTemplate, Failure>, _| match saved {
            Ok(_) => {
                s.done(t!("templates.saved"));
                s.open_templates();
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    fn ask_to_delete_template(&mut self, id: &str, tx: &mut Tx) {
        self.templates.deleting = Some(id.to_owned());
        tx.focus_when_shown(format!("confirm-delete-template-{id}"), true);
    }

    fn delete_template(&mut self, id: &str) {
        let Some(path) = self.templates_path() else { return };
        self.templates.deleting = None;
        let deleted = id.to_owned();
        let then = move |s: &mut State, left: Result<Vec<NamedTemplate>, Failure>, _: &mut Tx| match left {
            Ok(left) => {
                s.templates.list = Some(left);
                s.templates.form.take_if(|form| form.editing.as_ref() == Some(&deleted));
                s.done(t!("templates.deleted"));
            }
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("DELETE", &format!("{path}/{id}"), Body::None), then);
    }

    pub(crate) fn set_default_template(&mut self, team: &str, id: &str) {
        let Some(workspace) = self.workspace_path() else { return };
        let body = DefaultTemplate { template: Some(id.to_owned()).filter(|id| id != NONE) };
        let path = format!("{workspace}/teams/{team}/default-template");
        let then = |s: &mut State, list: Result<Vec<NamedTemplate>, Failure>, _: &mut Tx| match list {
            Ok(list) => {
                s.templates.list = Some(list);
                s.done(t!("templates.default-saved"));
            }
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("PUT", &path, Body::json(&body)), then);
    }
}

impl Page<'_> {
    /// In the settings of a team: what its new issues start from, and the way to its templates.
    pub fn team_templates(&mut self, team: &Team, may_change: bool) -> El {
        let (s, t) = (self.s, self.t);
        let current = s.templates.default_of(&team.id);
        let (name, help) = (t!("templates.default"), t!("templates.default-help"));
        let control = if may_change && self.account.current().is_some_and(|w| !w.is_guest()) {
            let mut options = vec![SelectOption::new(NONE, t!("templates.none"))];
            options.extend(s.templates.for_team(&team.id).map(|x| SelectOption::new(x.id.clone(), x.name.clone())));
            let chosen = current.map_or(NONE, |saved| saved.id.as_str());
            let id = team.id.clone();
            let select = self
                .select("team-default-template", name, &options, chosen, s.busy || s.templates.list.is_none())
                .on_choose(move |s: &mut State, template, _: &mut Tx| s.set_default_template(&id, template))
                .build(&t.kit, self.layer);
            select_look(t, select)
        } else {
            label(current.map_or(t!("templates.none"), |saved| saved.name.as_str()), UI, t.text_secondary).truncate()
        };
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(t!("templates.manage"), UI_MEDIUM, t.text))
            .child(label(t!("templates.manage-help"), UI, t.text_secondary).wrap());
        let manage = row()
            .key("team-templates")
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
            .label(t!("templates.manage-label"));
        let rows = [setting(t, name, help, control, self.narrow()), link(manage, Route::Templates)];
        col().child(section(t, t!("templates.templates"), false)).child(card(t, rows))
    }

    pub fn templates_page(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let mut page = col().child(label(t!("templates.intro"), UI, t.text_secondary).wrap().mb(24.0));
        if s.templates.form.is_some() {
            page = page.child(self.template_form());
        } else if !s.template_scopes().is_empty() {
            let new = button(t, t!("templates.new"), Tone::Primary, true)
                .key("new-template")
                .on_press(|s: &mut State, tx: &mut Tx| s.new_template(tx));
            page = page.child(row().child(new));
        }
        let (Some(list), Some(teams)) = (&s.templates.list, &s.teams.list) else {
            return page.child(label(t!("common.loading"), UI, t.text_secondary).mt(24.0).role("status"));
        };
        if list.is_empty() {
            return page.child(label(t!("templates.none-yet"), UI, t.text_secondary).mt(24.0).key("no-templates"));
        }
        let scopes = std::iter::once((None, t!("labels.whole-workspace")))
            .chain(teams.iter().map(|team| (Some(team.id.as_str()), team.name.as_str())));
        for (team, name) in scopes {
            let may = s.may_change_template(team);
            let rows: Vec<El> = list
                .iter()
                .filter(|saved| saved.team.as_deref() == team)
                .map(|saved| self.template_row(saved, may))
                .collect();
            if !rows.is_empty() {
                page = page.child(section(t, name, false)).child(card(t, rows));
            }
        }
        page
    }

    fn template_row(&self, saved: &NamedTemplate, may_change: bool) -> El {
        let (s, t) = (self.s, self.t);
        let mut name = row().gap(8.0).center_y().child(label(saved.name.clone(), UI_MEDIUM, t.text).truncate());
        let teams = s.teams.list.iter().flatten().filter(|team| saved.default_for.contains(&team.id));
        let teams: Vec<&str> = teams.map(|team| team.key.as_str()).collect();
        if !teams.is_empty() {
            name = name.child(pill(t, &t!("templates.default-for", teams = teams.join(", "))));
        }
        let title = label(saved.template.title.clone(), MINI, t.text_secondary).truncate();
        let words = col().grow(1.0).min_w(0.0).gap(2.0).child(name).child(title);
        let line = row().key(format!("template-{}", saved.id)).w_full().min_h(60.0).py(10.0).px(16.0).gap(8.0);
        let line = line.center_y().child(words);
        if !may_change {
            return line;
        }
        let (edit, delete, confirm) = (saved.id.clone(), saved.id.clone(), saved.id.clone());
        let delete_label = t!("labels.delete-of", name = saved.name);
        if s.templates.deleting.as_ref() == Some(&saved.id) {
            let cancel = small_button(t, t!("common.cancel"), Tone::Ghost)
                .key(format!("cancel-delete-template-{}", saved.id))
                .on_press(|s: &mut State| s.templates.deleting = None);
            let sure = small_button(t, t!("common.delete"), Tone::Danger)
                .key(format!("confirm-delete-template-{}", saved.id))
                .label(delete_label);
            let sure = pressable(sure, s.busy, |b| b.on_press(move |s: &mut State| s.delete_template(&confirm)));
            return line.child(cancel).child(sure);
        }
        line.child(
            small_button(t, t!("common.edit"), Tone::Ghost)
                .key(format!("edit-template-{}", saved.id))
                .label(t!("labels.edit-of", name = saved.name))
                .on_press(move |s: &mut State, tx: &mut Tx| s.edit_template(&edit, tx)),
        )
        .child(
            small_button(t, t!("common.delete"), Tone::Ghost)
                .key(format!("delete-template-{}", saved.id))
                .label(delete_label)
                .on_press(move |s: &mut State, tx: &mut Tx| s.ask_to_delete_template(&delete, tx)),
        )
    }

    fn template_form(&mut self) -> El {
        let (s, t, narrow, width) = (self.s, self.t, self.narrow(), self.control_width());
        let Some(form) = &s.templates.form else { return col() };
        let typed = |key: &str, name: &str, help: &str, value: &TextEdit| {
            field(t, key, name, value)
                .w(width)
                .max_len(255)
                .required(true)
                .autofill(Autofill::Off)
                .description(help)
                .on_submit(State::save_template)
        };
        let help = t!("templates.name-help");
        let name = typed("template-name", t!("common.name"), help, &form.name)
            .on_edit_opt(|s: &mut State| s.templates.form.as_mut().map(|f| &mut f.name));
        let mut rows = vec![setting(t, t!("common.name"), help, name, narrow)];

        // A template stays where it was made.
        if form.editing.is_none() {
            let scopes = s.template_scopes();
            let options: Vec<_> = scopes.iter().map(|(id, name)| SelectOption::new(*id, *name)).collect();
            let scope = self
                .select("template-scope", t!("labels.belongs-to"), &options, &form.scope, false)
                .on_choose(|s: &mut State, scope, _: &mut Tx| s.set_template_scope(scope))
                .build(&t.kit, self.layer);
            let help = t!("templates.scope-help");
            rows.push(setting(t, t!("labels.belongs-to"), help, select_look(t, scope), narrow));
        }

        let help = t!("templates.title-help");
        let title = typed("template-title", t!("compose.issue-title"), help, &form.title)
            .on_edit_opt(|s: &mut State| s.templates.form.as_mut().map(|f| &mut f.title));
        rows.push(setting(t, t!("compose.issue-title"), help, title, narrow));

        let help = t!("recurring.description-help");
        let description = area_field(t, "template-description", t!("recurring.issue-description"), &form.description)
            .w(width)
            .max_len(40_000)
            .description(help)
            .on_edit_opt(|s: &mut State| s.templates.form.as_mut().map(|f| &mut f.description));
        rows.push(setting(t, t!("recurring.issue-description"), help, description, narrow));

        let help = t!("recurring.criteria-help");
        let criteria = area_field(t, "template-criteria", t!("criteria.done-when"), &form.criteria)
            .w(width)
            .description(help)
            .on_edit_opt(|s: &mut State| s.templates.form.as_mut().map(|f| &mut f.criteria));
        rows.push(setting(t, t!("criteria.done-when"), help, criteria, narrow));

        let options = PRIORITIES.map(|p| SelectOption::new(priority_key(p), priority_name(p)));
        let priority = self
            .select("template-priority", t!("common.priority"), &options, priority_key(form.priority), false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                if let Some(form) = &mut s.templates.form {
                    form.priority = PRIORITIES.into_iter().find(|p| priority_key(*p) == id).unwrap_or_default();
                }
            })
            .build(&t.kit, self.layer);
        rows.push(setting(t, t!("common.priority"), "", select_look(t, priority), narrow));

        let mut people = vec![SelectOption::new(NOBODY, t!("common.nobody"))];
        people.extend(form.people.iter().map(|p| SelectOption::new(p.id.clone(), p.name.clone())));
        let chosen = form.assignee.as_deref().unwrap_or(NOBODY);
        let help = if form.team().is_some() { "" } else { t!("templates.assignee-help") };
        let assignee = self
            .select("template-assignee", t!("common.assignee"), &people, chosen, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                if let Some(form) = &mut s.templates.form {
                    form.assignee = Some(id.to_owned()).filter(|id| id != NOBODY);
                }
            })
            .build(&t.kit, self.layer);
        rows.push(setting(t, t!("common.assignee"), help, select_look(t, assignee), narrow));

        let team = form.team().unwrap_or_default();
        if s.labels.for_team(team).next().is_some() {
            let help = if team.is_empty() { t!("templates.labels-help") } else { "" };
            let choices = label_menu(
                &s.labels,
                ("template-labels", team),
                &form.labels,
                &s.templates.label_menu,
                |s| &mut s.templates.label_menu,
                |s| s.templates.form.as_mut().map(|form| &mut form.labels),
            );
            let labels = choices.trigger(label_chip(t, &s.labels, &form.labels)).build(&t.kit, self.layer);
            rows.push(setting(t, t!("common.labels"), help, labels, narrow));
        }

        let editing = form.editing.is_some();
        let cancel = button(t, t!("common.cancel"), Tone::Ghost, true)
            .key("template-form-cancel")
            .on_press(|s: &mut State| s.templates.form = None);
        let save = if editing { t!("common.save") } else { t!("templates.create") };
        col()
            .child(section(t, if editing { t!("templates.change") } else { t!("templates.new") }, true))
            .child(card(t, rows))
            .child(actions().child(cancel).child(self.submit(save, State::save_template)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bug() -> IssueTemplate {
        IssueTemplate {
            title: "Bug: ".into(),
            description: "## Steps".into(),
            labels: vec!["bug".into()],
            priority: Priority::High,
            assignee: Some("m1".into()),
            criteria: vec!["It is fixed".into()],
        }
    }

    #[test]
    fn a_template_fills_what_nobody_typed() {
        let (empty, bug) = (IssueTemplate::default(), bug());
        assert_eq!(merged(&empty, &empty, &bug, false), bug);
        let typed = IssueTemplate { title: "It crashes".into(), ..empty.clone() };
        let kept = merged(&typed, &empty, &bug, false);
        assert_eq!(kept, IssueTemplate { title: "It crashes".into(), ..bug.clone() });
        assert_eq!(merged(&typed, &empty, &bug, true), bug, "once they said yes");
    }

    #[test]
    fn another_template_takes_back_only_what_the_last_one_wrote() {
        let (empty, bug) = (IssueTemplate::default(), bug());
        let feature = IssueTemplate { title: "Feature: ".into(), ..empty.clone() };
        assert_eq!(merged(&bug, &bug, &feature, false), feature);
        let typed = IssueTemplate { description: "## Steps\nOpen it".into(), ..bug.clone() };
        // It says nothing of the description: even a yes does not empty it.
        for replace in [false, true] {
            let now = merged(&typed, &bug, &feature, replace);
            assert_eq!((now.title.as_str(), now.description.as_str()), ("Feature: ", "## Steps\nOpen it"));
            assert!(now.labels.is_empty() && now.assignee.is_none());
        }
        assert_eq!(merged(&typed, &bug, &empty, false).description, typed.description, "no template");
    }
}
