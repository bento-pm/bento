//! Projects, in the style of Linear: the list of those the teams one sees work on, the page of one with its
//! progress, description and milestones, and its issues. Deleting says what goes and what stays.

use std::collections::HashMap;

use bento_api::{
    Milestone, MilestoneChange, NewMilestone, NewProject, Progress, Project, ProjectChange, ProjectStatus, rules,
};
use rune::{
    Autofill, Color, El, HasPopup, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, spacer, text_input,
};
use rune_kit::{Menu, MenuItem, MenuState};

use crate::blocks;
use crate::client::{Body, Failure};
use crate::documents::PROJECT;
use crate::drafts::Place;
use crate::icons;
use crate::labels;
use crate::list::day;
use crate::presence::{people, viewers};
use crate::route::Route;
use crate::state::{State, request};
use crate::theme::{HAIRLINE, LARGE, MINI, MINI_MEDIUM, SECTION, TITLE, Theme, UI, UI_MEDIUM, hue, radius};
use crate::ui::{
    Tone, button, empty_state, icon_button, label, link, notice, opens_on, small_button, small_photo, tab, team_mark,
};

pub const PAGE: &str = "project-page";
const NEW_NAME: &str = "project-new-name";
const ADD_MILESTONE: &str = "milestone-new-name";
const ROW: f32 = 44.0;
const TEXT: f32 = 720.0;
/// What a new project is when nobody picks: the accent.
const ACCENT: &str = "#5e6ad2";

/// The tabs of the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    All,
    /// Planned, under way or paused.
    Active,
    Backlog,
    /// Completed or canceled.
    Closed,
}

impl Tab {
    /// Each with the end of its key.
    pub const ALL: [(Self, &'static str); 4] =
        [(Self::All, "all-projects"), (Self::Active, "active"), (Self::Backlog, "backlog"), (Self::Closed, "closed")];

    fn name(self) -> &'static str {
        match self {
            Self::All => t!("projects.tab-all"),
            Self::Active => t!("projects.tab-active"),
            Self::Backlog => t!("projects.tab-backlog"),
            Self::Closed => t!("projects.tab-closed"),
        }
    }

    fn shows(self, status: ProjectStatus) -> bool {
        match self {
            Self::All => true,
            Self::Active => matches!(status, ProjectStatus::Planned | ProjectStatus::Started | ProjectStatus::Paused),
            Self::Backlog => status == ProjectStatus::Backlog,
            Self::Closed => matches!(status, ProjectStatus::Completed | ProjectStatus::Canceled),
        }
    }
}

/// The dialog of a new project.
#[derive(Default)]
pub struct Form {
    pub open: bool,
    pub name: TextEdit,
    pub summary: TextEdit,
    pub description: TextEdit,
    pub status: ProjectStatus,
    pub lead: Option<String>,
    pub start: TextEdit,
    pub target: TextEdit,
    pub teams: Vec<String>,
    pub color: String,
    pub error: Option<String>,
    pub sending: bool,
    status_menu: MenuState,
    lead_menu: MenuState,
    teams_menu: MenuState,
    color_menu: MenuState,
}

/// What a dialog asks before it deletes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Deleting {
    Project,
    /// Where its issues go: another milestone, or none.
    Milestone {
        id: String,
        move_to: Option<String>,
    },
}

#[derive(Default)]
pub struct Projects {
    /// `None` until the server answers.
    pub list: Option<Vec<Project>>,
    pub error: Option<String>,
    asked: u64,
    pub tab: Tab,
    /// The one whose page is open, with its description and milestones.
    pub open: Option<Project>,
    pub(crate) open_asked: u64,
    pub open_error: Option<String>,
    /// The milestones of the projects read whole, by project.
    milestones: HashMap<String, Vec<Milestone>>,
    pub form: Form,
    name: TextEdit,
    summary: TextEdit,
    start: TextEdit,
    target: TextEdit,
    status_menu: MenuState,
    lead_menu: MenuState,
    teams_menu: MenuState,
    color_menu: MenuState,
    more_menu: MenuState,
    milestone_menus: HashMap<String, MenuState>,
    /// What is typed in the line that adds a milestone, once open.
    new_milestone: Option<TextEdit>,
    /// The milestone being renamed, and its name as typed.
    renaming: Option<(String, TextEdit)>,
    pub repositories: crate::repositories::Repositories,
    pub updates: crate::project_updates::Updates,
    /// The target date of each milestone, as typed.
    milestone_dates: HashMap<String, TextEdit>,
    pub deleting: Option<Deleting>,
    /// What extensions add to the open one.
    pub actions: Vec<bento_api::ObjectAction>,
}

impl Projects {
    pub fn get(&self, id: &str) -> Option<&Project> {
        self.list.iter().flatten().find(|project| project.id == id).or(self.open.as_ref().filter(|p| p.id == id))
    }

    /// A milestone of the projects read whole.
    pub fn milestone(&self, id: &str) -> Option<&Milestone> {
        self.milestones.values().flatten().find(|m| m.id == id)
    }

    pub fn milestones_of(&self, project: &str) -> &[Milestone] {
        self.milestones.get(project).map(Vec::as_slice).unwrap_or_default()
    }

    fn shown(&self) -> impl Iterator<Item = &Project> {
        self.list.iter().flatten().filter(move |project| self.tab.shows(project.status))
    }
}

pub fn status_name(status: ProjectStatus) -> &'static str {
    match status {
        ProjectStatus::Backlog => t!("projects.status-backlog"),
        ProjectStatus::Planned => t!("projects.status-planned"),
        ProjectStatus::Started => t!("projects.status-started"),
        ProjectStatus::Paused => t!("projects.status-paused"),
        ProjectStatus::Completed => t!("projects.status-completed"),
        ProjectStatus::Canceled => t!("projects.status-canceled"),
    }
}

/// As Linear draws them: the shape says how far, the color what kind.
pub fn status_icon(t: &Theme, status: ProjectStatus) -> El {
    let (glyph, color): (&'static rune::Icon, Color) = match status {
        ProjectStatus::Backlog => (&icons::STATE_BACKLOG, Color::srgb(hue::IDLE)),
        ProjectStatus::Planned => (&icons::STATE_UNSTARTED, Color::srgb(hue::IDLE)),
        ProjectStatus::Started => (&icons::STATE_STARTED, t.started),
        ProjectStatus::Paused => (&icons::PAUSED, t.paused),
        ProjectStatus::Completed => (&icons::STATE_COMPLETED, Color::srgb(hue::DONE)),
        ProjectStatus::Canceled => (&icons::STATE_CANCELED, Color::srgb(hue::IDLE)),
    };
    icon(glyph, 16.0).color(t.ink(color)).a11y_hidden()
}

/// The tile of a project, in its color.
pub fn mark(t: &Theme, color: &str, size: f32) -> El {
    let color = labels::color(color);
    row()
        .size(size, size)
        .center()
        .radius(size / 4.0)
        .fill(color.alpha(0.16))
        .child(icon(&icons::PROJECTS, size * 0.7).color(t.ink(color)))
        .a11y_hidden()
}

/// A thin bar: done, then under way.
pub fn bar(t: &Theme, progress: Progress, width: f32) -> El {
    let part = |n: u32| if progress.issues == 0 { 0.0 } else { width * n as f32 / progress.issues as f32 };
    row()
        .w(width)
        .h(4.0)
        .radius(2.0)
        .fill(t.translucent_strong)
        .clip_rounded(2.0)
        .child(el().w(part(progress.completed)).h(4.0).fill(Color::srgb(hue::DONE)))
        .child(el().w(part(progress.started)).h(4.0).fill(t.started))
        .a11y_hidden()
}

/// `2026-12-31` as `Dec 31`, with the year only when it is not this one's.
pub(crate) fn short_day(date: &str) -> String {
    day(date)
}

/// A date as it is typed: nothing is no date.
pub(crate) fn typed_day(text: &str) -> Result<Option<String>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let ok = text.len() == 10 && text.as_bytes().iter().enumerate().all(|(at, b)| matches!(at, 4 | 7) == (*b == b'-'));
    if ok { Ok(Some(text.to_owned())) } else { Err(t!("projects.date-invalid")) }
}

impl State {
    fn projects_path(&self) -> Option<String> {
        Some(format!("{}/projects", self.workspace_path()?))
    }

    /// Asks for the list: on entering, and when the server says projects changed.
    pub fn load_projects(&mut self) {
        let Some(path) = self.projects_path() else { return };
        self.projects.asked = self.projects.asked.wrapping_add(1);
        let asked = self.projects.asked;
        self.get(&path, move |s, list: Result<Vec<Project>, Failure>, _| {
            if s.projects.asked != asked {
                return;
            }
            match list {
                Ok(list) => {
                    s.projects.error = None;
                    s.projects.list = Some(list);
                }
                Err(failure) => s.projects.error = Some(failure.message),
            }
        });
    }

    /// Loads the list the first time it is needed, as when a menu of projects opens.
    pub fn know_projects(&mut self) {
        if self.projects.list.is_none() {
            self.load_projects();
        }
    }

    /// Only once known: a reload of what nobody looks at waits until it is looked at.
    pub fn hear_projects(&mut self) {
        if self.projects.list.is_some() {
            self.load_projects();
        }
        if self.projects.open.is_some() {
            self.refresh_project();
        }
        // The issue page names the milestones of its project.
        if let Some(project) = self.detail.issue().and_then(|issue| issue.project.clone()) {
            self.load_milestones(&project);
        }
    }

    /// The milestones of a project, for the properties of an issue.
    pub fn load_milestones(&mut self, project: &str) {
        let Some(path) = self.projects_path() else { return };
        let id = project.to_owned();
        self.get(&format!("{path}/{id}"), move |s, read: Result<Project, Failure>, _| {
            if let Ok(project) = read {
                s.projects.milestones.insert(id, project.milestones.clone().unwrap_or_default());
            }
        });
    }

    pub fn may_change_projects(&self) -> bool {
        self.account().and_then(|account| account.current()).is_some_and(|w| !w.is_guest())
    }

    /// The page the URL names: the project is read again, what is typed stays.
    pub fn open_project(&mut self, id: &str, tx: &mut Tx) {
        let fresh = self.projects.open.as_ref().is_none_or(|open| open.id != id);
        if fresh {
            self.leave_project(tx);
            self.projects.open_error = None;
            self.projects.updates = crate::project_updates::Updates::default();
            tx.focus_when_shown(PAGE, false);
            // Its page lists its docs and names its initiative.
            self.load_docs();
            self.know_initiatives();
            self.load_ai(None);
        }
        if self.issues.people().is_empty() {
            self.load_people();
        }
        self.refresh_project_id(id.to_owned());
    }

    pub(crate) fn refresh_project(&mut self) {
        let Some(id) = self.projects.open.as_ref().map(|open| open.id.clone()) else { return };
        self.refresh_project_id(id);
    }

    fn refresh_project_id(&mut self, id: String) {
        let Some(path) = self.projects_path() else { return };
        self.projects.open_asked = self.projects.open_asked.wrapping_add(1);
        let asked = self.projects.open_asked;
        self.get(&format!("{path}/{id}"), move |s, read: Result<Project, Failure>, tx| {
            if s.projects.open_asked != asked {
                return;
            }
            match read {
                Ok(project) => s.show_project(project, tx),
                Err(failure) if failure.status == 401 => s.sign_out(tx),
                Err(failure) if failure.status == 404 => s.show(Route::NotFound, tx),
                Err(failure) => s.projects.open_error = Some(failure.message),
            }
        });
        self.load_project_updates(&id);
    }

    /// Shows what the server has. What is being typed stays.
    fn show_project(&mut self, mut project: Project, tx: &mut Tx) {
        let name = format!("{PROJECT}{}", project.id);
        self.open_document(&name);
        project.description = self.written(&name).or(project.description);
        let page = &mut self.projects;
        page.repositories.saved(&project, tx);
        let old = page.open.replace(project.clone());
        let text = |p: &Project, field: usize| match field {
            0 => p.name.clone(),
            1 => p.summary.clone(),
            2 => p.start_date.clone().unwrap_or_default(),
            _ => p.target_date.clone().unwrap_or_default(),
        };
        for (field, draft) in
            [&mut page.name, &mut page.summary, &mut page.start, &mut page.target].into_iter().enumerate()
        {
            let saved = text(&project, field);
            if draft.text != saved && old.as_ref().is_none_or(|old| draft.text == text(old, field)) {
                *draft = TextEdit::new(saved);
            }
        }
        let before = page.milestones.insert(project.id.clone(), project.milestones.clone().unwrap_or_default());
        for m in project.milestones.iter().flatten() {
            let saved = m.target_date.clone().unwrap_or_default();
            let old = before
                .iter()
                .flatten()
                .find(|old| old.id == m.id)
                .map(|old| old.target_date.clone().unwrap_or_default());
            let draft = page.milestone_dates.entry(m.id.clone()).or_default();
            if draft.text != saved && old.is_none_or(|old| draft.text == old) {
                *draft = TextEdit::new(saved);
            }
        }
        if let Some(known) = page.list.iter_mut().flatten().find(|known| known.id == project.id) {
            *known = Project { description: None, description_version: None, milestones: None, ..project.clone() };
        }
        tx.set_title(format!("{} · Bento", project.name));
        self.load_project_actions();
    }

    /// Closes the page. What was typed is not lost.
    pub fn leave_project(&mut self, tx: &mut Tx) {
        if self.projects.open.is_none() {
            return;
        }
        if self.account().is_some() {
            for field in [Field::Name, Field::Summary, Field::Start, Field::Target] {
                self.save_project_field(field);
            }
            self.close_block(false, tx);
        }
        if let Some(id) = self.projects.open.take().map(|open| open.id) {
            self.leave_document(&format!("{PROJECT}{id}"));
        }
        let page = &mut self.projects;
        page.open_asked = page.open_asked.wrapping_add(1);
        (page.new_milestone, page.renaming, page.deleting) = (None, None, None);
        page.repositories = crate::repositories::Repositories::default();
        page.updates = crate::project_updates::Updates::default();
        self.drop_draft(&Place::Project);
        self.detail.editing = None;
    }

    fn project_path(&self) -> Option<String> {
        Some(format!("{}/{}", self.projects_path()?, self.projects.open.as_ref()?.id))
    }

    /// Sends a change of the open project; the answer is the project.
    pub(crate) fn save_project(&mut self, change: &ProjectChange) {
        let Some(path) = self.project_path() else { return };
        self.send_project("PATCH", &path, Body::json(change));
    }

    fn send_project(&mut self, method: &'static str, path: &str, body: Body) {
        let asked = self.projects.open_asked;
        self.change(request(method, path, body), move |s, saved: Result<Project, Failure>, tx| match saved {
            Ok(project) if s.projects.open_asked == asked => {
                s.notice = None;
                s.show_project(project, tx);
            }
            Ok(_) => {}
            Err(failure) => s.fail(failure.message),
        });
    }

    fn save_project_field(&mut self, field: Field) {
        let Some(project) = self.projects.open.as_ref().filter(|_| self.may_change_projects()) else { return };
        let page = &self.projects;
        let (draft, saved) = match field {
            Field::Name => (&page.name, project.name.clone()),
            Field::Summary => (&page.summary, project.summary.clone()),
            Field::Start => (&page.start, project.start_date.clone().unwrap_or_default()),
            Field::Target => (&page.target, project.target_date.clone().unwrap_or_default()),
        };
        let text = draft.text.replace(['\r', '\n'], " ").trim().to_owned();
        if text == saved {
            return;
        }
        let mut change = ProjectChange::default();
        match field {
            Field::Name if rules::valid_title(&text) => change.name = Some(text),
            Field::Name => return self.fail(rules::TITLE_INVALID),
            Field::Summary => change.summary = Some(text),
            Field::Start | Field::Target => match typed_day(&text) {
                Ok(day) if field == Field::Start => change.start_date = Some(day),
                Ok(day) => change.target_date = Some(day),
                Err(message) => return self.fail(message),
            },
        }
        self.save_project(&change);
    }

    fn toggle_project_team(&mut self, team: String) {
        let Some(project) = &self.projects.open else { return };
        let mut teams = project.teams.clone();
        if teams.contains(&team) {
            if teams.len() == 1 {
                return self.fail(t!("projects.one-team-kept"));
            }
            teams.retain(|known| *known != team);
        } else {
            teams.push(team);
        }
        // Those they do not see stay: the server keeps them.
        let seen = |id: &String| self.teams.list.iter().flatten().any(|team| team.id == *id);
        let teams = teams.into_iter().filter(seen).collect();
        self.save_project(&ProjectChange { teams: Some(teams), ..ProjectChange::default() });
    }

    fn delete_project(&mut self, tx: &mut Tx) {
        let Some(path) = self.project_path() else { return };
        let name = self.projects.open.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        self.projects.deleting = None;
        self.change(
            request("DELETE", &path, Body::None),
            move |s, left: Result<Vec<Project>, Failure>, tx| match left {
                Ok(list) => {
                    s.projects.list = Some(list);
                    s.go(Route::Projects, tx);
                    s.done(t!("projects.deleted", name = name));
                }
                Err(failure) => s.fail(failure.message),
            },
        );
        let _ = tx;
    }

    fn add_milestone(&mut self) {
        let Some(path) = self.project_path() else { return };
        let Some(draft) = &self.projects.new_milestone else { return };
        let name = draft.text.trim().to_owned();
        if name.is_empty() {
            self.projects.new_milestone = None;
            return;
        }
        if !rules::valid_title(&name) {
            return self.fail(rules::TITLE_INVALID);
        }
        self.projects.new_milestone = Some(TextEdit::default());
        let body = Body::json(&NewMilestone { name, target_date: None });
        self.send_project("POST", &format!("{path}/milestones"), body);
    }

    fn change_milestone(&mut self, id: &str, change: &MilestoneChange) {
        let Some(workspace) = self.workspace_path() else { return };
        self.send_project("PATCH", &format!("{workspace}/milestones/{id}"), Body::json(change));
    }

    fn save_milestone_date(&mut self, id: &str) {
        let Some(draft) = self.projects.milestone_dates.get(id) else { return };
        let known = self.projects.open.as_ref().and_then(|p| p.milestones.as_ref()?.iter().find(|m| m.id == id));
        let Some(known) = known else { return };
        match typed_day(&draft.text) {
            Ok(day) if day == known.target_date => {}
            Ok(day) => {
                self.change_milestone(id, &MilestoneChange { target_date: Some(day), ..MilestoneChange::default() })
            }
            Err(message) => self.fail(message),
        }
    }

    fn rename_milestone(&mut self) {
        let Some((id, draft)) = self.projects.renaming.take() else { return };
        let name = draft.text.trim().to_owned();
        let known = self.projects.open.as_ref().and_then(|p| p.milestones.as_ref()?.iter().find(|m| m.id == id));
        if known.is_none_or(|known| known.name == name) {
            return;
        }
        if !rules::valid_title(&name) {
            return self.fail(rules::TITLE_INVALID);
        }
        self.change_milestone(&id, &MilestoneChange { name: Some(name), ..MilestoneChange::default() });
    }

    fn delete_milestone(&mut self) {
        let (Some(workspace), Some(Deleting::Milestone { id, move_to })) =
            (self.workspace_path(), self.projects.deleting.take())
        else {
            return;
        };
        let to = move_to.map(|to| format!("?move_to={to}")).unwrap_or_default();
        self.send_project("DELETE", &format!("{workspace}/milestones/{id}{to}"), Body::None);
    }

    pub fn open_new_project(&mut self, tx: &mut Tx) {
        if !self.may_change_projects() {
            return;
        }
        if !self.projects.form.open {
            let team = self.listed_team().or_else(|| self.own_teams().next()).map(|team| team.id.clone());
            let form = &mut self.projects.form;
            if form.teams.is_empty() {
                form.teams.extend(team);
            }
            if form.color.is_empty() {
                form.color = ACCENT.to_owned();
            }
            form.open = true;
            form.error = None;
        }
        if self.issues.people().is_empty() {
            self.load_people();
        }
        tx.focus_when_shown(NEW_NAME, false);
    }

    fn create_project(&mut self, tx: &mut Tx) {
        let form = &self.projects.form;
        if form.sending {
            return;
        }
        let name = form.name.text.trim().to_owned();
        let checked = (|| {
            if !rules::valid_title(&name) {
                return Err(rules::TITLE_INVALID);
            }
            if form.teams.is_empty() {
                return Err(t!("projects.pick-team"));
            }
            Ok((typed_day(&form.start.text)?, typed_day(&form.target.text)?))
        })();
        let (start_date, target_date) = match checked {
            Ok(dates) => dates,
            Err(message) => {
                self.projects.form.error = Some(message.to_owned());
                return;
            }
        };
        let Some(path) = self.projects_path() else { return };
        let new = NewProject {
            name,
            summary: form.summary.text.trim().to_owned(),
            color: Some(form.color.clone()).filter(|color| !color.is_empty()),
            status: form.status,
            lead: form.lead.clone(),
            start_date,
            target_date,
            teams: form.teams.clone(),
            initiative: None,
            description: form.description.text.trim().to_owned(),
            repositories: Vec::new(),
        };
        self.projects.form.sending = true;
        self.projects.form.error = None;
        self.client.call(request("POST", &path, Body::json(&new)), |s, made: Result<Project, Failure>, tx| {
            s.projects.form.sending = false;
            match made {
                Ok(project) => {
                    s.projects.form = Form::default();
                    if let Some(list) = &mut s.projects.list {
                        list.push(Project { description: None, milestones: None, ..project.clone() });
                        list.sort_by_key(|p| p.name.to_lowercase());
                    }
                    if let Some(workspace) = s.account().and_then(|a| a.current()).map(|w| w.url_key.clone()) {
                        s.go(Route::Project { workspace, id: project.id, issues: false }, tx);
                    }
                }
                Err(failure) => s.projects.form.error = Some(failure.message),
            }
        });
        let _ = tx;
    }

    pub fn project_route(&self, id: &str, issues: bool) -> Option<Route> {
        let workspace = self.account()?.current()?.url_key.clone();
        Some(Route::Project { workspace, id: id.to_owned(), issues })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Name,
    Summary,
    Start,
    Target,
}

pub(crate) fn line(t: &Theme, key: &str) -> El {
    el().key(key.to_owned()).h(HAIRLINE).fill(t.border)
}

pub(crate) fn failed(t: &Theme, error: &str, retry: fn(&mut State, &mut Tx)) -> El {
    let words = label(error.to_owned(), UI, t.danger_text).wrap().role("alert");
    let again = small_button(t, t!("projects.try-again"), Tone::Secondary).key("projects-retry").on_press(retry);
    col().grow(1.0).center().gap(12.0).px(16.0).child(words).child(again)
}

/// The list of projects.
pub fn list(s: &State, t: &Theme, narrow: bool, layer: &mut Vec<El>) -> El {
    let page = &s.projects;
    let tabs =
        Tab::ALL.into_iter().fold(row().gap(4.0).role("group").label(t!("projects.views")), |bar, (tab_, end)| {
            let on = page.tab == tab_;
            let key = format!("projects-tab-{end}");
            bar.child(
                tab(t, tab_.name(), tab_.name(), on)
                    .key(key)
                    .role("button")
                    .checked(on)
                    .on_press(move |s: &mut State| s.projects.tab = tab_),
            )
        });
    let mut header = row()
        .key("projects-header")
        .h(44.0)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .child(label(t!("projects.projects"), UI_MEDIUM, t.text).role("heading").level(1));
    // On a phone the tabs go below, where they fit.
    let compact = crate::ui::compact();
    if !compact {
        header = header.child(tabs.clone());
    }
    header = header.child(spacer());
    if s.may_change_projects() {
        let new = small_button(t, t!("projects.new"), Tone::Primary).key("projects-new").has_popup(HasPopup::Dialog);
        header = header.child(new.on_press(State::open_new_project));
    }
    let mut view = col().key("projects").child(header);
    if compact {
        view = view.child(row().key("projects-tabs").px(16.0).pb(8.0).child(tabs));
    }
    let mut view = view.child(line(t, "projects-line"));
    if let Some(message) = &s.notice {
        view = view.child(col().px(16.0).pt(16.0).child(notice(t, message)));
    }
    let create = || {
        s.may_change_projects().then(|| {
            small_button(t, t!("projects.create"), Tone::Primary)
                .key("projects-empty-new")
                .on_press(State::open_new_project)
        })
    };
    let body = match &page.list {
        _ if page.error.is_some() => failed(t, page.error.as_deref().unwrap_or_default(), |s, _| s.load_projects()),
        None => col().grow(1.0).center().child(label(t!("projects.loading"), UI, t.text_secondary).role("status")),
        Some(list) if list.is_empty() => {
            empty_state(t, &icons::PROJECTS, t!("projects.empty-title"), t!("projects.empty-text"), create())
        }
        Some(_) if page.shown().next().is_none() => {
            let all = small_button(t, t!("projects.show-all"), Tone::Secondary).key("projects-show-all");
            let all = all.on_press(|s: &mut State| s.projects.tab = Tab::All);
            empty_state(t, &icons::PROJECTS, t!("projects.empty-view-title"), t!("projects.empty-view-text"), Some(all))
        }
        Some(_) => {
            let progress = (t!("projects.progress"), 92.0);
            let columns = if narrow {
                columns(t, &[(t!("updates.health"), 48.0), progress])
            } else {
                let (health, lead) = ((t!("updates.health"), HEALTH), (t!("projects.lead"), LEAD));
                columns(t, &[health, lead, (t!("projects.target-date"), 96.0), (t!("projects.teams"), 72.0), progress])
            };
            let rows = page.shown().map(|project| {
                // The row itself is a link: the line of the list is around it.
                col()
                    .w_full()
                    .key(format!("line-{}", project.id))
                    .role("listitem")
                    .child(project_row(s, t, project, narrow))
            });
            col().grow(1.0).min_h(0.0).child(columns).child(
                col()
                    .key("projects-list")
                    .grow(1.0)
                    .min_h(0.0)
                    .py(4.0)
                    .scroll(ScrollSpec { stick_bottom: false })
                    .role("list")
                    .label(t!("projects.projects"))
                    .children(rows),
            )
        }
    };
    dialog(s, t, layer);
    view.child(body)
}

/// How wide the column of a photo is: that of its name.
pub(crate) const LEAD: f32 = 76.0;

const HEALTH: f32 = 112.0;

/// The names of the columns over a list, each as wide as its column. The name of the row takes what is left.
pub(crate) fn columns(t: &Theme, names: &[(&str, f32)]) -> El {
    let head = |name: &str| label(name.to_owned(), MINI, t.text_tertiary).truncate();
    let line_of = row().h(32.0).px(24.0).gap(16.0).center_y().child(head(t!("common.name")).grow(1.0));
    col()
        .key("columns")
        .w_full()
        .child(line_of.children(names.iter().map(|&(name, width)| head(name).w(width))))
        .child(line(t, "columns-line"))
}

pub(crate) fn lead_photo(s: &State, t: &Theme, lead: Option<&str>) -> El {
    let person = lead.and_then(|id| s.issues.people().into_iter().find(|person| person.id == id));
    match person {
        Some(person) => small_photo(&person.name, person.avatar.as_deref().and_then(|path| s.images.get(path)))
            .help(person.name.clone()),
        None => icon(&icons::NOBODY, 16.0).color(t.text_tertiary).a11y_hidden(),
    }
}

fn project_row(s: &State, t: &Theme, project: &Project, narrow: bool) -> El {
    let percent = project.progress.percent();
    let mut name = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(10.0)
        .center_y()
        .child(mark(t, &project.color, 20.0))
        .child(label(project.name.clone(), UI_MEDIUM, t.text).truncate().shrink());
    if !narrow && !project.summary.is_empty() {
        name = name.child(label(project.summary.clone(), UI, t.text_tertiary).truncate().shrink().grow(1.0).min_w(0.0));
    }
    let mut line = row()
        .h(ROW - 4.0)
        .grow(1.0)
        .min_w(0.0)
        .px(16.0)
        .gap(16.0)
        .center_y()
        .radius(radius::CONTROL)
        .hover_fill(t.translucent)
        .child(status_icon(t, project.status).help(status_name(project.status)))
        .child(name);
    let mut told: Vec<String> =
        Some(project.summary.clone()).filter(|summary| !summary.is_empty()).into_iter().collect();
    let health = project.health.map(|health| (health, crate::project_updates::health_name(health)));
    told.extend(health.map(|(_, name)| name.to_owned()));
    line = line.child(
        row()
            .w(if narrow { 48.0 } else { HEALTH })
            .gap(6.0)
            .center_y()
            .children(health.map(|(health, name)| crate::project_updates::health_icon(t, health).help(name)))
            .children(health.filter(|_| !narrow).map(|(_, name)| label(name, MINI, t.text_secondary).truncate())),
    );
    if !narrow {
        let target = project.target_date.as_deref().map(short_day).unwrap_or_default();
        let teams = project.teams.iter().filter_map(|id| s.teams.list.iter().flatten().find(|team| team.id == *id));
        let names: Vec<String> = teams.map(|team| team.key.clone()).collect();
        told.extend((!target.is_empty()).then(|| t!("projects.target-told", day = target)));
        told.extend((!names.is_empty()).then(|| names.join(", ")));
        line = line
            .child(row().w(LEAD).child(lead_photo(s, t, project.lead.as_deref())))
            .child(label(target, MINI, t.text_secondary).w(96.0))
            .child(label(names.join(", "), MINI, t.text_secondary).truncate().w(72.0));
    }
    let progress = row().w(92.0).gap(8.0).center_y().child(bar(t, project.progress, 48.0)).child(label(
        format!("{percent}%"),
        MINI.features("'tnum' 1"),
        t.text_secondary,
    ));
    let line = line.child(progress);
    let Some(to) = s.project_route(&project.id, false) else { return line };
    let mut words =
        t!("projects.row-label", name = project.name, status = status_name(project.status), percent = percent);
    for more in told {
        words = format!("{words}, {more}");
    }
    link(row().key(format!("project-{}", project.id)).h(ROW).px(8.0).center_y().label(words).child(line), to)
}

/// A property of a project, in its small rounded box, which opens its menu.
pub(crate) fn chip(t: &Theme, mark: El, name: impl Into<String>, set: bool) -> El {
    row()
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(radius::CONTROL)
        .border(HAIRLINE, t.border_solid)
        .hover_fill(t.tertiary_hover)
        .hover_border(t.border_solid_hover)
        .focus_ring(1.0, -1.0, t.accent)
        .child(mark)
        .child(label(name, MINI_MEDIUM, if set { t.text } else { t.text_secondary }).truncate())
}

/// `wire` says where what is typed goes. It is for the input: on the box around it, a screen reader finds no field.
pub(crate) fn typed_chip(t: &Theme, key: &str, name: &str, value: &TextEdit, wire: impl FnOnce(El) -> El) -> El {
    let input = text_input(value, MINI_MEDIUM)
        .single_line()
        .key(key.to_owned())
        .label(name)
        .w(76.0)
        .py(3.0)
        .max_len(10)
        .autofill(Autofill::Off)
        .description(t!("projects.date-help"))
        .color(t.text)
        .caret_color(t.text)
        .placeholder(name, t.text_secondary);
    row()
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(radius::CONTROL)
        .border(HAIRLINE, t.border_solid)
        .hover_border(t.border_solid_hover)
        .focus_within_ring(1.0, -1.0, t.accent)
        .child(icon(&icons::CALENDAR, 14.0).color(t.text_secondary).a11y_hidden())
        .child(wire(input))
}

fn menu(key: &str, name: &str, current: String) -> Menu {
    opens_on(key, current).label(name).gutter(4.0).min_width(220.0)
}

/// The menus of the properties, for the dialog and for the page: what is chosen, and what a choice does.
struct Choices<'a> {
    prefix: &'a str,
    status: ProjectStatus,
    lead: Option<&'a str>,
    teams: &'a [String],
    color: &'a str,
}

fn status_menu(t: &Theme, c: &Choices, set: impl Fn(&mut State, ProjectStatus) + Clone + 'static) -> Menu {
    let key = |status: ProjectStatus| format!("{}-status-{}", c.prefix, status.name().to_lowercase().replace(' ', "-"));
    ProjectStatus::ALL.into_iter().fold(
        menu(&format!("{}-status", c.prefix), t!("common.status"), key(c.status)),
        |menu, status| {
            let set = set.clone();
            let item = MenuItem::new(status_name(status))
                .key(key(status))
                .lead(status_icon(t, status))
                .checked(status == c.status);
            menu.item(item.on_select(move |s: &mut State| set(s, status)))
        },
    )
}

fn lead_menu(s: &State, t: &Theme, c: &Choices, set: impl Fn(&mut State, Option<String>) + Clone + 'static) -> Menu {
    let current = c.lead.unwrap_or("none");
    let menu = menu(&format!("{}-lead", c.prefix), t!("projects.lead"), format!("{}-lead-{current}", c.prefix));
    let nobody = MenuItem::new(t!("projects.no-lead"))
        .key(format!("{}-lead-none", c.prefix))
        .lead(icon(&icons::NOBODY, 16.0).color(t.text_secondary).a11y_hidden())
        .checked(c.lead.is_none());
    let unset = set.clone();
    let menu = menu.item(nobody.on_select(move |s: &mut State| unset(s, None)));
    s.issues.people().into_iter().fold(menu, |menu, person| {
        let (id, set) = (person.id.clone(), set.clone());
        let photo = small_photo(&person.name, person.avatar.as_deref().and_then(|path| s.images.get(path)));
        let item = MenuItem::new(person.name.clone()).key(format!("{}-lead-{id}", c.prefix)).lead(photo);
        let item = item.checked(c.lead == Some(id.as_str()));
        menu.item(item.on_select(move |s: &mut State| set(s, Some(id.clone()))))
    })
}

fn teams_menu(s: &State, c: &Choices, toggle: impl Fn(&mut State, String) + Clone + 'static) -> Menu {
    let first = s.teams.list.iter().flatten().next().map(|team| team.id.clone()).unwrap_or_default();
    let menu = menu(&format!("{}-teams", c.prefix), t!("projects.teams"), format!("{}-team-{first}", c.prefix));
    s.teams.list.iter().flatten().fold(menu, |menu, team| {
        let (id, toggle) = (team.id.clone(), toggle.clone());
        let item = MenuItem::new(team.name.clone()).key(format!("{}-team-{id}", c.prefix));
        let item = item.lead(team_mark(&team.key, 16.0)).checked(c.teams.contains(&id));
        menu.item(item.close_on_select(false).on_select(move |s: &mut State| toggle(s, id.clone())))
    })
}

fn color_menu(c: &Choices, set: impl Fn(&mut State, String) + Clone + 'static) -> Menu {
    let menu = menu(
        &format!("{}-color", c.prefix),
        t!("projects.color"),
        format!("{}-color-{}", c.prefix, c.color.trim_start_matches('#')),
    );
    rules::LABEL_COLORS.into_iter().fold(menu, |menu, color| {
        let set = set.clone();
        let item = MenuItem::new(color_name(color))
            .key(format!("{}-color-{}", c.prefix, color.trim_start_matches('#')))
            .lead(row().size(16.0, 16.0).center().child(labels::dot(color)))
            .checked(c.color == color);
        menu.item(item.on_select(move |s: &mut State| set(s, color.to_owned())))
    })
}

fn color_name(color: &str) -> &'static str {
    match color {
        "#95a2b3" => t!("projects.color-gray"),
        "#5e6ad2" => t!("projects.color-indigo"),
        "#26b5ce" => t!("projects.color-teal"),
        "#4cb782" => t!("projects.color-green"),
        "#f2c94c" => t!("projects.color-yellow"),
        "#f2994a" => t!("projects.color-orange"),
        "#eb5757" => t!("projects.color-red"),
        "#f7c8c1" => t!("projects.color-pink"),
        _ => t!("projects.color-purple"),
    }
}

/// The mark of the first of the teams, which `team_names` names.
fn teams_mark(s: &State, teams: &[String]) -> El {
    let first = teams.iter().find_map(|id| s.teams.list.iter().flatten().find(|team| team.id == *id));
    first.map_or_else(|| icon(&icons::TEAMS, 14.0).a11y_hidden(), |team| team_mark(&team.key, 14.0))
}

fn team_names(s: &State, teams: &[String]) -> String {
    let names: Vec<String> = teams
        .iter()
        .filter_map(|id| s.teams.list.iter().flatten().find(|team| team.id == *id))
        .map(|team| team.name.clone())
        .collect();
    match names.as_slice() {
        [] => t!("projects.teams").to_owned(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} +{}", rest.len()),
    }
}

pub(crate) fn person_name(s: &State, lead: Option<&str>) -> Option<String> {
    let lead = lead?;
    Some(
        s.issues
            .people()
            .into_iter()
            .find(|person| person.id == lead)
            .map_or(t!("projects.someone-who-left").into(), |p| p.name.clone()),
    )
}

/// The dialog of a new project, high on the screen as the one of a new issue.
fn dialog(s: &State, t: &Theme, layer: &mut Vec<El>) {
    let form = &s.projects.form;
    if !form.open {
        return;
    }
    let mut menus = Vec::new();
    let header = row()
        .h(48.0)
        .pl(20.0)
        .pr(10.0)
        .gap(6.0)
        .center_y()
        .child(label(t!("projects.new"), MINI, t.text_secondary).role("heading").level(2))
        .child(spacer())
        .child(
            icon_button(t, &icons::CLOSE, t!("common.close"))
                .help(t!("projects.close-esc"))
                .key("project-new-close")
                .hover_fill(t.tertiary_hover)
                .on_press(|s: &mut State| s.projects.form.open = false),
        );
    let tile = mark(t, &form.color, 32.0);
    let name = text_input(&form.name, LARGE)
        .single_line()
        .key(NEW_NAME)
        .label(t!("projects.project-name"))
        .w_full()
        .max_len(255)
        .required(true)
        .autofill(Autofill::Off)
        .autofocus()
        .color(t.title)
        .caret_color(t.text)
        .placeholder(t!("projects.project-name"), t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.projects.form.name)
        .on_submit(State::create_project);
    let summary = text_input(&form.summary, UI)
        .single_line()
        .key("project-new-summary")
        .label(t!("projects.summary"))
        .w_full()
        .py(2.5)
        .max_len(255)
        .autofill(Autofill::Off)
        .color(t.text)
        .caret_color(t.text)
        .placeholder(t!("projects.summary-placeholder"), t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.projects.form.summary)
        .on_submit(State::create_project);
    let c = Choices {
        prefix: "project-new",
        status: form.status,
        lead: form.lead.as_deref(),
        teams: &form.teams,
        color: &form.color,
    };
    let status = status_menu(t, &c, |s, status| s.projects.form.status = status)
        .open_state(&form.status_menu, |s: &mut State| &mut s.projects.form.status_menu)
        .trigger(chip(t, status_icon(t, form.status), status_name(form.status), true).key("project-new-status-button"))
        .build(&t.kit, &mut menus);
    let lead_name = person_name(s, form.lead.as_deref());
    let lead = lead_menu(s, t, &c, |s, lead| s.projects.form.lead = lead)
        .open_state(&form.lead_menu, |s: &mut State| &mut s.projects.form.lead_menu)
        .trigger(
            chip(
                t,
                lead_photo(s, t, form.lead.as_deref()),
                lead_name.clone().unwrap_or(t!("projects.lead").into()),
                lead_name.is_some(),
            )
            .key("project-new-lead-button"),
        )
        .build(&t.kit, &mut menus);
    let teams = teams_menu(s, &c, |s, team| {
        let teams = &mut s.projects.form.teams;
        if teams.contains(&team) { teams.retain(|known| *known != team) } else { teams.push(team) }
    })
    .open_state(&form.teams_menu, |s: &mut State| &mut s.projects.form.teams_menu)
    .trigger(
        chip(t, teams_mark(s, &form.teams), team_names(s, &form.teams), !form.teams.is_empty())
            .key("project-new-teams-button"),
    )
    .build(&t.kit, &mut menus);
    let color = color_menu(&c, |s, color| s.projects.form.color = color)
        .open_state(&form.color_menu, |s: &mut State| &mut s.projects.form.color_menu)
        .trigger(chip(t, labels::dot(&form.color), color_name(&form.color), true).key("project-new-color-button"))
        .build(&t.kit, &mut menus);
    let start = typed_chip(t, "project-new-start", t!("projects.start-date"), &form.start, |input| {
        input.on_edit(|s: &mut State| &mut s.projects.form.start)
    });
    let target = typed_chip(t, "project-new-target", t!("projects.target-date"), &form.target, |input| {
        input.on_edit(|s: &mut State| &mut s.projects.form.target)
    });
    let chips =
        row().gap(6.0).flex_wrap().child(status).child(lead).child(teams).child(start).child(target).child(color);
    let description = text_input(&form.description, crate::theme::BODY)
        .return_inserts_newline(true)
        .indent_with_tab(false)
        .wrap_anywhere()
        .key("project-new-description")
        .label(t!("common.description"))
        .w_full()
        .min_h(96.0)
        .color(t.text)
        .caret_color(t.text)
        .placeholder(t!("projects.description-placeholder"), t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.projects.form.description);
    let fields = col()
        .px(20.0)
        .pt(4.0)
        .pb(16.0)
        .gap(12.0)
        .child(tile)
        .child(name)
        .child(summary)
        .child(chips)
        .child(description);
    let create = button(
        t,
        if form.sending { t!("projects.creating") } else { t!("projects.create") },
        Tone::Primary,
        !form.sending,
    )
    .key("project-new-create");
    let create = if form.sending { create } else { create.on_press(State::create_project) };
    let mut footer = row().min_h(52.0).py(8.0).px(16.0).gap(12.0).center_y();
    if let Some(error) = &form.error {
        footer = footer
            .child(label(error.clone(), MINI, t.danger_text).wrap().shrink().key("project-new-error").role("alert"));
    }
    let cancel = small_button(t, t!("common.cancel"), Tone::Ghost)
        .key("project-new-cancel")
        .on_press(|s: &mut State| s.projects.form.open = false);
    let footer = footer.child(spacer()).child(cancel).child(create);
    let panel = col()
        .w(720.0)
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("dialog")
        .label(t!("projects.new"))
        .modal(false, |s: &mut State| s.projects.form.open = false)
        .focus_return("projects-new")
        .on_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let send = event.key == Key::Enter && event.mods.cmd;
            if send {
                s.create_project(tx);
            }
            send
        })
        .child(header)
        .child(fields)
        .child(el().w_full().h(HAIRLINE).fill(t.border).a11y_hidden())
        .child(footer);
    layer.push(
        col()
            .key("project-new-dialog")
            .absolute(crate::ui::origin().0, crate::ui::origin().1)
            .w_full()
            .h_full()
            .items_center()
            .pt(96.0)
            .fill(t.overlay)
            .child(t.raise_high(panel)),
    );
    layer.append(&mut menus);
}

/// The header of a project's pages: where it is, its tabs, who else is here, and its actions.
fn header(s: &State, t: &Theme, project: &Project, issues: bool, narrow: bool, layer: &mut Vec<El>) -> El {
    let crumb =
        link(label(t!("projects.projects"), UI_MEDIUM, t.text_secondary).key("project-crumb").py(2.5), Route::Projects);
    let name = row()
        .gap(8.0)
        .center_y()
        .min_w(0.0)
        .child(mark(t, &project.color, 18.0))
        .child(label(project.name.clone(), UI_MEDIUM, t.text).truncate().role("heading").level(1));
    let page = |name: &'static str, on: bool, key: &str| {
        let tab = tab(t, name, name, on).key(key.to_owned());
        let tab = if on { tab.current(rune::Current::Page) } else { tab };
        match s.project_route(&project.id, key == "project-tab-issues") {
            Some(to) => link(tab, to),
            None => tab,
        }
    };
    let tabs = row()
        .gap(4.0)
        .role("navigation")
        .label(t!("common.project"))
        .child(page(t!("projects.overview"), !issues, "project-tab-overview"))
        .child(page(t!("projects.issues"), issues, "project-tab-issues"));
    let others = s.documents.get(&format!("{PROJECT}{}", project.id)).map(viewers).unwrap_or_default();
    let others = people(s, t, "project-viewers", &others, t!("projects.here-too"), !narrow);
    let button =
        |glyph, name: &str, key: &str| icon_button(t, glyph, name).key(key.to_owned()).hover_fill(t.tertiary_hover);
    let here = s.project_route(&project.id, false).map(|route| crate::issue::address(s, &route)).unwrap_or_default();
    let copy = here.clone();
    let copy_link = button(&icons::LINK, t!("projects.copy-link"), "project-copy-link")
        .help(t!("projects.copy-link"))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.copy(copy.clone());
            s.done(t!("projects.link-copied"));
        });
    let mut more = crate::ui::menu("project-more")
        .label(t!("projects.actions"))
        .gutter(4.0)
        .min_width(200.0)
        .open_state(&s.projects.more_menu, |s: &mut State| &mut s.projects.more_menu)
        .item(MenuItem::new(t!("projects.copy-link")).key("project-more-copy-link").on_select_tx(
            move |s: &mut State, tx: &mut Tx| {
                tx.copy(here.clone());
                s.done(t!("projects.link-copied"));
            },
        ));
    more = crate::actions::in_menu(more, &s.projects.actions, &project.id);
    if s.may_change_projects() {
        let delete =
            MenuItem::new(t!("projects.delete-ellipsis")).key("project-delete").icon(&icons::TRASH).danger(true);
        more = more.separator().item(delete.on_select(|s: &mut State| s.projects.deleting = Some(Deleting::Project)));
    }
    let more = more.trigger(button(&icons::MORE, t!("projects.actions"), "project-more-button")).build(&t.kit, layer);
    let compact = crate::ui::compact();
    // On a phone the tabs go below, where they fit.
    let (beside, below) = if compact { (None, Some(row().px(16.0).pb(8.0).child(tabs))) } else { (Some(tabs), None) };
    let line = row()
        .key("project-header")
        .h(44.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(crumb)
        .child(crate::ui::chevron(t))
        .child(name)
        .children(beside.map(|tabs| tabs.ml(8.0)))
        .child(spacer())
        .children(others)
        .child(copy_link)
        .child(more);
    col().w_full().child(line).children(below)
}

/// The issues tab: the header of the project over the list of its issues.
pub fn issues_header(s: &State, t: &Theme, narrow: bool, layer: &mut Vec<El>) -> Option<El> {
    let project = s.projects.open.as_ref()?;
    let header = header(s, t, project, true, narrow, layer);
    let only = s.issues.milestone.as_deref().and_then(|id| project.milestones.iter().flatten().find(|m| m.id == id));
    let Some(only) = only else { return Some(header) };
    // The milestone they came from, which a press takes off.
    let filter = row()
        .key("project-milestone-filter")
        .h(36.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(label(t!("projects.milestone"), MINI, t.text_tertiary))
        .child(
            chip(t, icon(&icons::MILESTONE, 14.0).color(t.text_secondary).a11y_hidden(), only.name.clone(), true)
                .child(icon(&icons::CLOSE, 12.0).color(t.text_secondary).a11y_hidden())
                .key("project-milestone-filter-clear")
                .role("button")
                .label(t!("projects.show-all-issues", name = only.name))
                .on_press(|s: &mut State| s.issues.only_milestone(None)),
        );
    Some(col().w_full().child(header).child(line(t, "project-filter-line")).child(filter))
}

/// The overview of a project.
pub fn page(s: &State, t: &Theme, window: (f32, f32), narrow: bool, layer: &mut Vec<El>) -> El {
    let Some(project) = &s.projects.open else {
        let body = match &s.projects.open_error {
            Some(error) => failed(t, error, |s, tx| {
                if let Route::Project { id, .. } = s.route.clone() {
                    s.open_project(&id, tx);
                }
            }),
            None => col()
                .grow(1.0)
                .center()
                .child(label(t!("projects.loading-project"), UI, t.text_secondary).role("status")),
        };
        return col().key(PAGE).h_full().child(body);
    };
    let editable = s.may_change_projects();
    let room = crate::ui::main_width(window) - 48.0;
    let mut content = col().key("project-text").w(TEXT.min(room)).gap(20.0);
    if let Some(message) = &s.notice {
        content = content.child(notice(t, message).mb(0.0));
    }
    content = content.child(mark(t, &project.color, 36.0)).child(identity(s, t, project, editable));
    content = content.child(properties(s, t, project, editable, layer));
    content = content.children(crate::repositories::view(s, t, project, editable, TEXT.min(room), layer));
    content = content.children(crate::project_github::view(s, t, project));
    content = content.child(progress(s, t, project));
    content = content.child(crate::project_updates::view(s, t, project));
    let name = format!("{PROJECT}{}", project.id);
    let text = project.description.as_deref().unwrap_or_default();
    content = content
        .child(section_title(t, t!("common.description")))
        .child(blocks::view(s, t, &name, text, editable))
        .child(milestones(s, t, project, editable, layer))
        .child(crate::initiatives::docs_of(s, t, Some(&project.id), None));
    let body = col()
        .key(PAGE)
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec { stick_bottom: false })
        .focusable(true)
        .role("region")
        .label(project.name.clone())
        .child(row().w_full().justify_center().px(24.0).pt(32.0).pb(64.0).child(content));
    if let Some(deleting) = &s.projects.deleting {
        layer.push(delete_dialog(s, t, project, deleting, window));
    }
    layer.extend(crate::project_github::dialog(s, t, project, window));
    col().h_full().child(header(s, t, project, false, narrow, layer)).child(line(t, "project-header-line")).child(body)
}

pub(crate) fn section_title(t: &Theme, name: &str) -> El {
    label(name.to_owned(), MINI_MEDIUM, t.text_secondary).role("heading").level(2).mt(8.0)
}

fn identity(s: &State, t: &Theme, project: &Project, editable: bool) -> El {
    if !editable {
        let mut words = col()
            .gap(6.0)
            .child(label(project.name.clone(), TITLE, t.title).wrap().key("project-name").role("heading").level(2));
        if !project.summary.is_empty() {
            words =
                words.child(label(project.summary.clone(), SECTION, t.text_secondary).wrap().key("project-summary"));
        }
        return words;
    }
    let name = text_input(&s.projects.name, TITLE)
        .single_line()
        .key("project-name")
        .label(t!("projects.project-name"))
        .w_full()
        .py(4.0)
        .max_len(255)
        .autofill(Autofill::Off)
        .color(t.title)
        .caret_color(t.title)
        .on_edit(|s: &mut State| &mut s.projects.name)
        .on_submit(|s: &mut State, _: &mut Tx| s.save_project_field(Field::Name))
        .on_focus_change(|s: &mut State, on, _: &mut Tx| {
            if !on {
                s.save_project_field(Field::Name);
            }
        });
    let summary = text_input(&s.projects.summary, SECTION)
        .single_line()
        .key("project-summary")
        .label(t!("projects.summary"))
        .w_full()
        .py(1.0)
        .max_len(255)
        .autofill(Autofill::Off)
        .color(t.text_secondary)
        .caret_color(t.text)
        .placeholder(t!("projects.summary-placeholder"), t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.projects.summary)
        .on_submit(|s: &mut State, _: &mut Tx| s.save_project_field(Field::Summary))
        .on_focus_change(|s: &mut State, on, _: &mut Tx| {
            if !on {
                s.save_project_field(Field::Summary);
            }
        });
    col().gap(2.0).child(name).child(summary)
}

/// Status, lead, dates, teams and color, in a row of chips as in Linear.
fn properties(s: &State, t: &Theme, project: &Project, editable: bool, layer: &mut Vec<El>) -> El {
    let lead_name = person_name(s, project.lead.as_deref());
    let lead_chip = chip(
        t,
        lead_photo(s, t, project.lead.as_deref()),
        lead_name.clone().unwrap_or(t!("projects.lead").into()),
        lead_name.is_some(),
    );
    let status_chip = chip(t, status_icon(t, project.status), status_name(project.status), true);
    let teams_chip = chip(t, teams_mark(s, &project.teams), team_names(s, &project.teams), true);
    let row_ = row().key("project-properties").role("group").label(t!("projects.properties")).gap(6.0).flex_wrap();
    if !editable {
        let date = |value: &Option<String>, none: &str, some: fn(String) -> String| {
            let words = value.as_deref().map_or_else(|| none.to_owned(), |d| some(short_day(d)));
            chip(t, icon(&icons::CALENDAR, 14.0).color(t.text_secondary).a11y_hidden(), words, value.is_some())
        };
        return row_
            .child(status_chip)
            .child(lead_chip)
            .child(teams_chip)
            .child(crate::initiatives::project_chip(s, t, project, false, layer))
            .child(date(&project.start_date, t!("projects.no-start"), |day| t!("projects.start-day", day = day)))
            .child(date(&project.target_date, t!("projects.no-target"), |day| t!("projects.target-day", day = day)));
    }
    let c = Choices {
        prefix: "project",
        status: project.status,
        lead: project.lead.as_deref(),
        teams: &project.teams,
        color: &project.color,
    };
    let status = status_menu(t, &c, |s, status| {
        s.save_project(&ProjectChange { status: Some(status), ..ProjectChange::default() })
    })
    .open_state(&s.projects.status_menu, |s: &mut State| &mut s.projects.status_menu)
    .trigger(status_chip.key("project-status-button"))
    .build(&t.kit, layer);
    let lead =
        lead_menu(s, t, &c, |s, lead| s.save_project(&ProjectChange { lead: Some(lead), ..ProjectChange::default() }))
            .open_state(&s.projects.lead_menu, |s: &mut State| &mut s.projects.lead_menu)
            .trigger(lead_chip.key("project-lead-button"))
            .build(&t.kit, layer);
    let initiative = crate::initiatives::project_chip(s, t, project, true, layer);
    let teams = teams_menu(s, &c, State::toggle_project_team)
        .open_state(&s.projects.teams_menu, |s: &mut State| &mut s.projects.teams_menu)
        .trigger(teams_chip.key("project-teams-button"))
        .build(&t.kit, layer);
    let color =
        color_menu(&c, |s, color| s.save_project(&ProjectChange { color: Some(color), ..ProjectChange::default() }))
            .open_state(&s.projects.color_menu, |s: &mut State| &mut s.projects.color_menu)
            .trigger(chip(t, labels::dot(&project.color), color_name(&project.color), true).key("project-color-button"))
            .build(&t.kit, layer);
    let start = typed_chip(t, "project-start", t!("projects.start-date"), &s.projects.start, |input| {
        input
            .on_edit(|s: &mut State| &mut s.projects.start)
            .on_submit(|s: &mut State, _: &mut Tx| s.save_project_field(Field::Start))
            .on_focus_change(|s: &mut State, on, _: &mut Tx| {
                if !on {
                    s.save_project_field(Field::Start);
                }
            })
    });
    let target = typed_chip(t, "project-target", t!("projects.target-date"), &s.projects.target, |input| {
        input
            .on_edit(|s: &mut State| &mut s.projects.target)
            .on_submit(|s: &mut State, _: &mut Tx| s.save_project_field(Field::Target))
            .on_focus_change(|s: &mut State, on, _: &mut Tx| {
                if !on {
                    s.save_project_field(Field::Target);
                }
            })
    });
    row_.child(status)
        .child(lead)
        .child(teams)
        .child(initiative)
        .child(start)
        .child(target)
        .child(color)
        .children(crate::repositories::add_first(s, t, project))
}

/// How far it went, as a card: the share done, a bar, and what is left.
fn progress(s: &State, t: &Theme, project: &Project) -> El {
    let p = project.progress;
    let percent = p.percent();
    let left = p.issues.saturating_sub(p.completed);
    let mut facts =
        vec![tn!("projects.issues-done", usize::try_from(p.issues).unwrap_or(usize::MAX), completed = p.completed)];
    if p.started > 0 {
        facts.push(tn!("projects.in-progress", usize::try_from(p.started).unwrap_or(usize::MAX)));
    }
    if left > 0 && p.issues > 0 {
        facts.push(tn!("projects.left", usize::try_from(left).unwrap_or(usize::MAX)));
    }
    let mut dates = Vec::new();
    if let Some(start) = &project.start_date {
        dates.push(t!("projects.started-day", day = short_day(start)));
    }
    if let Some(target) = &project.target_date {
        dates.push(t!("projects.target-day", day = short_day(target)));
    }
    let issues = s.project_route(&project.id, true).map(|to| {
        let words = row()
            .key("project-view-issues")
            .h(24.0)
            .px(6.0)
            .gap(4.0)
            .center_y()
            .radius(radius::CONTROL)
            .label(t!("projects.view-issues"))
            .hover_fill(t.tertiary_hover)
            .focus_ring(1.0, -1.0, t.accent)
            .child(label(t!("projects.view-issues"), MINI_MEDIUM, t.text_secondary))
            .child(icon(&icons::CHEVRON_RIGHT, 12.0).color(t.text_secondary).a11y_hidden());
        link(words, to)
    });
    let top = row()
        .gap(8.0)
        .center_y()
        .child(status_icon(t, project.status))
        .child(label(status_name(project.status), UI_MEDIUM, t.text))
        .child(spacer())
        // On a phone there is no room for them, and they are in the properties above.
        .children((!crate::ui::compact()).then(|| label(dates.join(" · "), MINI, t.text_secondary)))
        .children(issues);
    let numbers = row()
        .gap(8.0)
        .items_end()
        .child(label(format!("{percent}%"), TITLE.features("'tnum' 1"), t.title).key("project-percent"))
        .child(label(t!("projects.complete"), UI, t.text_secondary).mb(3.0));
    col()
        .key("project-progress")
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(10.0)
        .fill(t.card)
        .border(HAIRLINE, t.border_solid)
        .role("group")
        .label(t!("projects.progress-label", percent = percent, facts = facts.join(", ")))
        .child(top)
        .child(numbers)
        .child(bar(t, p, TEXT - 34.0).w_full())
        .child(label(facts.join(" · "), MINI.features("'tnum' 1"), t.text_secondary).key("project-progress-facts"))
}

fn milestones(s: &State, t: &Theme, project: &Project, editable: bool, layer: &mut Vec<El>) -> El {
    let list = project.milestones.as_deref().unwrap_or_default();
    let mut block = col().key("project-milestones").gap(2.0).child(
        row()
            .gap(8.0)
            .center_y()
            .child(section_title(t, t!("projects.milestones")))
            .child(label(list.len().to_string(), MINI, t.text_tertiary).mt(8.0)),
    );
    if list.is_empty() && !editable {
        block = block.child(label(t!("projects.no-milestones"), UI, t.text_secondary).py(6.0));
    }
    for (at, milestone) in list.iter().enumerate() {
        block = block.child(milestone_row(s, t, milestone, at, list.len(), editable, layer));
    }
    if !editable {
        return block;
    }
    let adding = match &s.projects.new_milestone {
        Some(draft) => row()
            .key("milestone-new")
            .h(36.0)
            .px(8.0)
            .gap(10.0)
            .center_y()
            .radius(radius::CONTROL)
            .border(HAIRLINE, t.border_solid)
            .child(icon(&icons::MILESTONE, 14.0).color(t.text_secondary).a11y_hidden())
            .child(
                text_input(draft, UI)
                    .single_line()
                    .key(ADD_MILESTONE)
                    .label(t!("projects.milestone-name"))
                    .grow(1.0)
                    .max_len(255)
                    .autofill(Autofill::Off)
                    .autofocus()
                    .color(t.text)
                    .caret_color(t.text)
                    .placeholder(t!("projects.milestone-placeholder"), t.text_tertiary)
                    .on_edit(|s: &mut State| s.projects.new_milestone.get_or_insert_default())
                    .on_submit(|s: &mut State, _: &mut Tx| s.add_milestone())
                    .on_key(|s: &mut State, event: &KeyEvent, _: &mut Tx| {
                        let out = event.key == Key::Escape;
                        if out {
                            s.projects.new_milestone = None;
                        }
                        out
                    }),
            ),
        None => row()
            .key("milestone-add")
            .h(32.0)
            .px(8.0)
            .gap(10.0)
            .center_y()
            .radius(radius::CONTROL)
            .role("button")
            .label(t!("projects.add-milestone"))
            .hover_fill(t.translucent)
            .focus_ring(1.0, -1.0, t.accent)
            .child(icon(&icons::PLUS, 14.0).color(t.text_secondary).a11y_hidden())
            .child(label(t!("projects.add-milestone"), UI, t.text_secondary))
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.projects.new_milestone = Some(TextEdit::default());
                tx.focus_when_shown(ADD_MILESTONE, false);
            }),
    };
    block.child(adding)
}

fn milestone_row(s: &State, t: &Theme, m: &Milestone, at: usize, of: usize, editable: bool, layer: &mut Vec<El>) -> El {
    let p = m.progress;
    let renaming = s.projects.renaming.as_ref().filter(|(id, _)| *id == m.id);
    let name = match renaming {
        Some((_, draft)) => text_input(draft, UI)
            .single_line()
            .key(format!("milestone-rename-{}", m.id))
            .label(t!("projects.milestone-name"))
            .grow(1.0)
            .max_len(255)
            .autofill(Autofill::Off)
            .autofocus()
            .color(t.text)
            .caret_color(t.text)
            .on_edit(|s: &mut State| &mut s.projects.renaming.get_or_insert_default().1)
            .on_submit(|s: &mut State, _: &mut Tx| s.rename_milestone())
            .on_focus_change(|s: &mut State, on, _: &mut Tx| {
                if !on {
                    s.rename_milestone();
                }
            }),
        None => {
            // As in Linear: the milestone opens the project's issues, only its own.
            let (only, project) = (m.id.clone(), s.projects.open.as_ref().map(|p| p.id.clone()).unwrap_or_default());
            label(m.name.clone(), UI_MEDIUM, t.text)
                .truncate()
                .py(2.5)
                .key(format!("milestone-open-{}", m.id))
                .role("link")
                .label(t!("projects.issues-of", name = m.name))
                .focus_ring(1.0, -1.0, t.accent)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.issues.only_milestone(Some(only.clone()));
                    if let Some(route) = s.project_route(&project, true) {
                        s.go(route, tx);
                    }
                })
                .grow(1.0)
                .min_w(0.0)
        }
    };
    let target = if editable {
        let (edit_id, save_id, blur_id) = (m.id.clone(), m.id.clone(), m.id.clone());
        let draft = s.projects.milestone_dates.get(&m.id).cloned().unwrap_or_default();
        text_input(&draft, MINI)
            .single_line()
            .key(format!("milestone-date-{}", m.id))
            .label(t!("projects.target-date-of", name = m.name))
            .description(t!("projects.date-help"))
            .w(76.0)
            .py(3.0)
            .max_len(10)
            .autofill(Autofill::Off)
            .color(t.text_secondary)
            .caret_color(t.text)
            .placeholder(t!("projects.target-date"), t.text_tertiary)
            .on_edit(move |s: &mut State| s.projects.milestone_dates.entry(edit_id.clone()).or_default())
            .on_submit(move |s: &mut State, _: &mut Tx| s.save_milestone_date(&save_id))
            .on_focus_change(move |s: &mut State, on, _: &mut Tx| {
                if !on {
                    s.save_milestone_date(&blur_id);
                }
            })
    } else {
        label(m.target_date.as_deref().map(short_day).unwrap_or_default(), MINI, t.text_tertiary)
    };
    let mut line = row()
        .key(format!("milestone-{}", m.id))
        .h(36.0)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(radius::CONTROL)
        .hover_fill(t.translucent)
        .role("listitem")
        .label(t!("projects.milestone-label", name = m.name, completed = p.completed, issues = p.issues))
        .child(
            icon(&icons::MILESTONE, 14.0)
                .color(if p.issues > 0 && p.completed == p.issues { Color::srgb(hue::DONE) } else { t.text_secondary })
                .a11y_hidden(),
        )
        .child(name)
        .child(target)
        .child(bar(t, p, 64.0))
        .child(
            label(format!("{}/{}", p.completed, p.issues), MINI.features("'tnum' 1"), t.text_secondary)
                .w(40.0)
                .align(rune::Align::End),
        );
    if !editable {
        return line;
    }
    let id = m.id.clone();
    let menu_id = id.clone();
    let state = s.projects.milestone_menus.get(&m.id).cloned().unwrap_or_default();
    let item = |name: &str, key: &str| MenuItem::new(name).key(format!("milestone-{key}-{id}"));
    let (rename_id, up_id, down_id, delete_id) = (id.clone(), id.clone(), id.clone(), id.clone());
    let name_now = m.name.clone();
    let mut menu = crate::ui::menu(format!("milestone-menu-{id}"))
        .label(t!("projects.milestone-actions-of", name = m.name))
        .gutter(4.0)
        .min_width(200.0)
        .open_state(&state, move |s: &mut State| s.projects.milestone_menus.entry(menu_id.clone()).or_default())
        .item(item(t!("common.rename"), "rename").icon(&icons::EDIT).on_select_tx(
            move |s: &mut State, tx: &mut Tx| {
                s.projects.renaming = Some((rename_id.clone(), TextEdit::new(name_now.clone())));
                tx.focus_when_shown(format!("milestone-rename-{rename_id}"), false);
            },
        ));
    if at > 0 {
        let to = u32::try_from(at.saturating_sub(1)).unwrap_or_default();
        menu =
            menu.item(item(t!("projects.move-up"), "up").icon(&icons::CHEVRON_UP).on_select(move |s: &mut State| {
                s.change_milestone(&up_id, &MilestoneChange { position: Some(to), ..MilestoneChange::default() });
            }));
    }
    if at.saturating_add(1) < of {
        let to = u32::try_from(at.saturating_add(1)).unwrap_or_default();
        menu = menu.item(item(t!("projects.move-down"), "down").icon(&icons::CHEVRON_DOWN).on_select(
            move |s: &mut State| {
                s.change_milestone(&down_id, &MilestoneChange { position: Some(to), ..MilestoneChange::default() });
            },
        ));
    }
    let menu = menu.separator().item(
        item(t!("projects.delete-milestone-ellipsis"), "delete").icon(&icons::TRASH).danger(true).on_select(
            move |s: &mut State| {
                s.projects.deleting = Some(Deleting::Milestone { id: delete_id.clone(), move_to: None })
            },
        ),
    );
    let trigger = icon_button(t, &icons::MORE, t!("projects.milestone-actions"))
        .key(format!("milestone-more-{}", m.id))
        .hover_fill(t.tertiary_hover);
    line = line.child(menu.trigger(trigger).build(&t.kit, layer));
    line
}

/// Says what goes and what stays before anything does.
fn delete_dialog(s: &State, t: &Theme, project: &Project, deleting: &Deleting, window: (f32, f32)) -> El {
    let p = project.progress;
    let milestones = project.milestones.as_deref().unwrap_or_default();
    let (title, mut body, action): (String, El, El) = match deleting {
        Deleting::Project => {
            let issues = usize::try_from(p.issues).unwrap_or_default();
            let facts = col()
                .gap(6.0)
                .child(fact(t, &icons::ISSUES, tn!("projects.delete-issues-stay", issues)))
                .child(fact(t, &icons::MILESTONE, tn!("projects.delete-milestones", milestones.len())))
                .child(fact(t, &icons::EDIT, t!("projects.delete-description").to_owned()))
                .child(fact(t, &icons::REPLY, t!("projects.delete-updates").to_owned()));
            let delete = button(t, t!("projects.delete"), Tone::Danger, !s.busy).key("project-confirm-delete");
            (t!("projects.delete-title", name = project.name), facts, delete.on_press(State::delete_project))
        }
        Deleting::Milestone { id, move_to } => {
            let Some(gone) = milestones.iter().find(|m| m.id == *id) else { return el() };
            let issues = usize::try_from(gone.progress.issues).unwrap_or_default();
            let mut choices = col().gap(2.0).role("radiogroup").label(t!("projects.its-issues"));
            let choice = |name: String, key: String, to: Option<String>| {
                let on = *move_to == to;
                let dot = el()
                    .size(14.0, 14.0)
                    .radius(7.0)
                    .border(if on { 4.0 } else { 1.0 }, if on { t.accent } else { t.border_solid });
                let gone_id = id.clone();
                row()
                    .key(key)
                    .h(32.0)
                    .px(8.0)
                    .gap(10.0)
                    .center_y()
                    .radius(radius::CONTROL)
                    .role("radio")
                    .checked(on)
                    .label(name.clone())
                    .hover_fill(t.translucent)
                    .focus_ring(1.0, -1.0, t.accent)
                    .child(dot)
                    .child(label(name, UI, t.text))
                    .on_press(move |s: &mut State| {
                        s.projects.deleting = Some(Deleting::Milestone { id: gone_id.clone(), move_to: to.clone() })
                    })
            };
            if issues > 0 {
                choices = choices.child(choice(t!("projects.move-none").into(), "milestone-move-none".into(), None));
                for other in milestones.iter().filter(|m| m.id != *id) {
                    choices = choices.child(choice(
                        t!("projects.move-to", name = other.name),
                        format!("milestone-move-{}", other.id),
                        Some(other.id.clone()),
                    ));
                }
            }
            let words = if issues == 0 {
                t!("projects.milestone-empty").to_owned()
            } else {
                tn!("projects.milestone-issues", issues)
            };
            let body = col().gap(10.0).child(label(words, UI, t.text_secondary).wrap()).child(choices);
            let delete =
                button(t, t!("projects.delete-milestone"), Tone::Danger, !s.busy).key("milestone-confirm-delete");
            (t!("projects.delete-title", name = gone.name), body, delete.on_press(|s: &mut State| s.delete_milestone()))
        }
    };
    body = body.mb(20.0);
    let cancel = button(t, t!("common.cancel"), Tone::Ghost, true)
        .key("project-cancel-delete")
        .on_press(|s: &mut State| s.projects.deleting = None);
    let panel = col()
        .w(460.0_f32.min(window.0 - 32.0))
        .padding(20.0)
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("alertdialog")
        .label(title.clone())
        .modal(true, |s: &mut State| s.projects.deleting = None)
        .focus_return("project-more-button")
        .child(label(title, SECTION, t.title).role("heading").level(2).mb(12.0))
        .child(body)
        .child(row().gap(8.0).child(spacer()).child(cancel).child(action));
    el().key("project-delete-dialog")
        .absolute(crate::ui::origin().0, crate::ui::origin().1)
        .size(window.0, window.1)
        .center()
        .fill(t.overlay)
        .child(t.raise_high(panel))
}

fn fact(t: &Theme, glyph: &'static rune::Icon, words: String) -> El {
    row()
        .gap(10.0)
        .center_y()
        .child(icon(glyph, 14.0).color(t.text_secondary).a11y_hidden())
        .child(label(words, UI, t.text).wrap().shrink())
}
