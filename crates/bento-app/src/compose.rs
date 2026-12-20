//! The dialog that creates an issue.

use bento_api::{Issue, NewIssue, Priority, Team, TeamPerson, rules};
use rune::{Autofill, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, row};
use rune_kit::{ControlSize, Placement, Select, SelectAppearance, SelectOption, SelectState};

use crate::client::{Body, Failure};
use crate::issues::priority_name;
use crate::state::{State, request};
use crate::theme::{HAIRLINE, NARROW, SECTION, Theme, UI};
use crate::ui::{Tone, button, field, label, long_field, named, select_look};

const TITLE: &str = "compose-title";
pub const NOBODY: &str = "nobody";
const GAP: f32 = 12.0;
const PADDING: f32 = 20.0;

/// The issue being written. Closing the dialog keeps it; creating or canceling it empties it.
#[derive(Default)]
pub struct Compose {
    pub open: bool,
    /// Id of the team.
    team: String,
    pub title: TextEdit,
    pub description: TextEdit,
    /// None: the first state of the team.
    state: Option<String>,
    priority: Priority,
    /// Id of a membership.
    assignee: Option<String>,
    due_date: TextEdit,
    estimate: TextEdit,
    /// The members of the team.
    people: Vec<TeamPerson>,
    team_select: SelectState,
    state_select: SelectState,
    priority_select: SelectState,
    assignee_select: SelectState,
    sending: bool,
    pub error: Option<String>,
}

impl Compose {
    fn is_blank(&self) -> bool {
        self.title.text.trim().is_empty() && self.description.text.trim().is_empty()
    }

    /// What the server would refuse is refused here first, when it is simple to tell.
    fn issue(&self) -> Result<NewIssue, &'static str> {
        let title = self.title.text.trim().to_owned();
        if !rules::valid_title(&title) {
            return Err(rules::TITLE_INVALID);
        }
        let filled = |field: &TextEdit| Some(field.text.trim().to_owned()).filter(|text| !text.is_empty());
        Ok(NewIssue {
            title,
            description: self.description.text.trim().to_owned(),
            state: self.state.clone(),
            priority: self.priority,
            estimate: estimate(&self.estimate.text)?,
            due_date: filled(&self.due_date),
            assignee: self.assignee.clone(),
        })
    }
}

/// An estimate as it is typed; nothing typed is no estimate.
pub fn estimate(text: &str) -> Result<Option<u8>, &'static str> {
    let text = Some(text.trim()).filter(|text| !text.is_empty());
    text.map(str::parse).transpose().map_err(|_| "The estimate must be a whole number from 0 to 255.")
}

impl State {
    /// The teams where they may create an issue: theirs.
    pub fn own_teams(&self) -> impl Iterator<Item = &Team> {
        self.teams.list.iter().flatten().filter(|team| team.joined)
    }

    pub fn may_compose(&self) -> bool {
        self.own_teams().next().is_some()
    }

    /// Opens the dialog on what was left in it, or on an empty issue of the team in sight.
    pub fn open_compose(&mut self, _: &mut Tx) {
        let here = self.listed_team().filter(|team| team.joined).or_else(|| self.own_teams().next());
        let Some(here) = here.map(|team| team.id.clone()) else { return };
        if self.compose.is_blank() {
            self.compose = Compose::default();
        }
        if !self.own_teams().any(|team| team.id == self.compose.team) {
            self.set_compose_team(here);
        } else {
            self.load_compose_team();
        }
        self.notice = None;
        self.compose.error = None;
        self.compose.open = true;
    }

    /// States and members belong to one team.
    fn set_compose_team(&mut self, team: String) {
        if self.compose.team == team {
            return;
        }
        self.compose.team = team;
        self.compose.state = None;
        self.compose.assignee = None;
        self.compose.people.clear();
        self.load_compose_team();
    }

    fn load_compose_team(&mut self) {
        let Some(workspace) = self.workspace_path() else { return };
        let team = self.compose.team.clone();
        self.load_states([team.clone()]);
        self.get(
            &format!("{workspace}/teams/{team}/members"),
            move |s, people: Result<Vec<TeamPerson>, Failure>, _| {
                if s.workspace_path() != Some(workspace) || s.compose.team != team {
                    return;
                }
                match people {
                    Ok(people) => s.compose.people = people.into_iter().filter(|person| person.joined).collect(),
                    Err(failure) => s.compose.error = Some(failure.message),
                }
            },
        );
    }

    fn create_issue(&mut self, tx: &mut Tx) {
        let Some(workspace) = self.workspace_path().filter(|_| !self.compose.sending) else { return };
        let issue = match self.compose.issue() {
            Ok(issue) => issue,
            Err(message) => {
                self.compose.error = Some(message.to_owned());
                if message == rules::TITLE_INVALID {
                    tx.focus(TITLE, true);
                }
                return;
            }
        };
        self.compose.sending = true;
        self.compose.error = None;
        let path = format!("{workspace}/teams/{}/issues", self.compose.team);
        self.change(request("POST", &path, Body::json(&issue)), move |s, created: Result<Issue, Failure>, tx| {
            if s.workspace_path() != Some(workspace) {
                return;
            }
            match created {
                Ok(issue) => {
                    s.compose = Compose::default();
                    s.done(format!("{} created.", issue.identifier));
                    s.add_issue(issue, tx);
                }
                Err(failure) => {
                    s.compose.sending = false;
                    s.compose.error = Some(failure.message);
                }
            }
        });
    }
}

pub fn dialog(s: &State, t: &Theme, window: (f32, f32), layer: &mut Vec<El>) {
    let form = &s.compose;
    if !form.open {
        return;
    }
    let width = 640.0_f32.min(window.0 - 32.0);
    let inner = width - PADDING * 2.0;
    let columns = if window.0 <= NARROW { 1 } else { 3 };
    let column = if columns == 1 { inner } else { (inner - GAP * 2.0) / 3.0 };
    // Their lists open over the dialog.
    let mut lists = Vec::new();

    let teams: Vec<_> = s.own_teams().map(|team| SelectOption::new(team.id.clone(), team.name.clone())).collect();
    let team = select("compose-team", "Team", teams, &form.team, column)
        .open_state(&form.team_select, |s: &mut State| &mut s.compose.team_select)
        .on_choose(|s: &mut State, team: &str, _: &mut Tx| s.set_compose_team(team.to_owned()));
    let team = select_look(t, team.build(&t.kit, &mut lists));

    let states = s.issues.states_of(&form.team);
    let current = form.state.as_deref().or_else(|| states.first().map(|state| state.id.as_str())).unwrap_or_default();
    let options = states.iter().map(|state| SelectOption::new(state.id.clone(), state.name.clone())).collect();
    let state = select("compose-state", "Status", options, current, column)
        .open_state(&form.state_select, |s: &mut State| &mut s.compose.state_select)
        .on_choose(|s: &mut State, state: &str, _: &mut Tx| s.compose.state = Some(state.to_owned()));
    let state = select_look(t, state.build(&t.kit, &mut lists));

    let options = PRIORITIES.map(|priority| SelectOption::new(priority_name(priority), priority_name(priority)));
    let priority = select("compose-priority", "Priority", options.into(), priority_name(form.priority), column)
        .open_state(&form.priority_select, |s: &mut State| &mut s.compose.priority_select)
        .on_choose(|s: &mut State, name: &str, _: &mut Tx| {
            s.compose.priority = PRIORITIES.into_iter().find(|p| priority_name(*p) == name).unwrap_or_default();
        });
    let priority = select_look(t, priority.build(&t.kit, &mut lists));

    let people = form.people.iter().map(|person| SelectOption::new(person.id.clone(), person.name.clone()));
    let options = std::iter::once(SelectOption::new(NOBODY, "No assignee")).chain(people).collect();
    let current = form.assignee.as_deref().unwrap_or(NOBODY);
    let assignee = select("compose-assignee", "Assignee", options, current, column)
        .open_state(&form.assignee_select, |s: &mut State| &mut s.compose.assignee_select)
        .on_choose(|s: &mut State, member: &str, _: &mut Tx| {
            s.compose.assignee = Some(member.to_owned()).filter(|member| member != NOBODY);
        });
    let assignee = select_look(t, assignee.build(&t.kit, &mut lists));

    let due_date = field(t, "compose-due-date", "Due date", &form.due_date)
        .w_full()
        .max_len(10)
        .autofill(Autofill::Off)
        .placeholder("2026-12-31", t.text_tertiary)
        .description("Year, month and day, such as 2026-12-31.")
        .on_edit(|s: &mut State| &mut s.compose.due_date)
        .on_submit(State::create_issue);
    let estimate = field(t, "compose-estimate", "Estimate", &form.estimate)
        .w_full()
        .max_len(3)
        .autofill(Autofill::Off)
        .on_edit(|s: &mut State| &mut s.compose.estimate)
        .on_submit(State::create_issue);

    let title = field(t, TITLE, "Title", &form.title)
        .w_full()
        .max_len(255)
        .required(true)
        .invalid(form.error.as_deref() == Some(rules::TITLE_INVALID))
        .autofill(Autofill::Off)
        .autofocus()
        .on_edit(|s: &mut State| &mut s.compose.title)
        .on_submit(State::create_issue);
    let description = long_field(t, "compose-description", "Description", &form.description)
        .w_full()
        .placeholder("Markdown", t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.compose.description)
        .on_submit(State::create_issue);

    let mut properties = vec![
        ("Status", state),
        ("Priority", priority),
        ("Assignee", assignee),
        ("Due date", due_date),
        ("Estimate", estimate),
    ]
    .into_iter();
    let mut fields = col()
        .gap(GAP)
        .px(PADDING)
        .py(2.0)
        .child(named(t, "Team", team).w(column))
        .child(named(t, "Title", title))
        .child(named(t, "Description", description));
    while properties.len() > 0 {
        let line = properties.by_ref().take(columns).map(|(name, control)| named(t, name, control).w(column));
        fields = fields.child(row().gap(GAP).children(line));
    }

    let mut panel = col()
        .w(width)
        .max_h(window.1 - 32.0)
        .py(PADDING)
        .gap(16.0)
        .radius(12.0)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("dialog")
        .label("New issue")
        // A press outside would hide a long text by accident: Escape and the buttons close it.
        .modal(false, |s: &mut State| s.compose.open = false)
        .on_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let send = event.key == Key::Enter && event.mods.cmd;
            if send {
                s.create_issue(tx);
            }
            send
        })
        .child(label("New issue", SECTION, t.title).role("heading").level(2).px(PADDING))
        .child(
            col().key("compose-fields").min_h(0.0).shrink().scroll(ScrollSpec { stick_bottom: false }).child(fields),
        );
    if let Some(error) = &form.error {
        panel =
            panel.child(label(error.clone(), UI, t.danger_text).wrap().px(PADDING).key("compose-error").role("alert"));
    }
    let cancel = button(t, "Cancel", Tone::Ghost, true).key("compose-cancel");
    let cancel = cancel.on_press(|s: &mut State| s.compose = Compose::default());
    let create = button(t, if form.sending { "Creating…" } else { "Create issue" }, Tone::Primary, !form.sending);
    let create = create.key("compose-create");
    let create = if form.sending { create } else { create.on_press(State::create_issue) };
    let cancel = if form.sending { button(t, "Cancel", Tone::Ghost, false).key("compose-cancel") } else { cancel };
    let panel =
        panel.child(row().key("compose-actions").px(PADDING).justify_end().gap(8.0).child(cancel).child(create));
    layer.push(
        el().key("compose-dialog")
            .absolute(0.0, 0.0)
            .size(window.0, window.1)
            .center()
            .fill(t.overlay)
            .child(t.raise_high(panel)),
    );
    layer.append(&mut lists);
}

pub const PRIORITIES: [Priority; 5] =
    [Priority::None, Priority::Urgent, Priority::High, Priority::Medium, Priority::Low];

pub fn select(key: &str, name: &str, options: Vec<SelectOption>, current: &str, width: f32) -> Select {
    Select::options(key, options)
        .label(name)
        .current(Some(current))
        .appearance(SelectAppearance::Field)
        .control_size(ControlSize::Large)
        // With `Cx::web_focus` the list would keep the focus to itself, where the arrows do nothing.
        .popup_autofocus(true)
        .placement(Placement::BottomStart)
        .width(width)
}
