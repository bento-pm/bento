//! The dialog that creates an issue.

use bento_api::{Issue, IssueTemplate, NewIssue, Priority, Team, TeamPerson, rules};
use rune::{Autofill, El, Icon, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, spacer, text_input};
use rune_kit::{Menu, MenuItem, MenuState, Switch};

use crate::client::{Body, Failure};
use crate::drafts::{self, Place};
use crate::icons;
use crate::issues::{Trait, priority_key, priority_name};
use crate::list::{priority_icon, state_icon};
use crate::route::Route;
use crate::state::{State, request};
use crate::templates::{self, Filling, criteria_of, valid_criteria};
use crate::theme::{BODY, HAIRLINE, LARGE, MINI, MINI_MEDIUM, Theme, radius};
use crate::ui::{Tone, button, icon_button, label, opens_on, small_button, small_photo, team_mark};

const TITLE: &str = "compose-title";
pub const NOBODY: &str = "nobody";
const PADDING: f32 = 20.0;

/// The issue being written. Closing the dialog keeps it; creating or canceling it empties it.
#[derive(Default)]
pub struct Compose {
    pub open: bool,
    /// Id of the team.
    pub team: String,
    pub title: TextEdit,
    pub description: TextEdit,
    /// None: the first state of the team.
    state: Option<String>,
    priority: Priority,
    /// Id of a membership.
    pub assignee: Option<String>,
    labels: Vec<String>,
    /// One per line. Shown only when a template brought some.
    criteria: TextEdit,
    pub filling: Filling,
    due_date: TextEdit,
    estimate: TextEdit,
    /// The members of the team.
    pub people: Vec<TeamPerson>,
    /// Id of a project; its team joins it.
    pub project: Option<String>,
    /// The team and id of the cycle whose page it was opened on.
    pub cycle: Option<(String, String)>,
    project_menu: MenuState,
    team_menu: MenuState,
    state_menu: MenuState,
    priority_menu: MenuState,
    assignee_menu: MenuState,
    label_menu: MenuState,
    /// Stays open after creating, for the next issue.
    more: bool,
    /// Id and identifier of the issue it will be a sub-issue of.
    parent: Option<(String, String)>,
    sending: bool,
    pub error: Option<String>,
}

impl Compose {
    /// Nothing was typed: what a template wrote does not count.
    fn is_blank(&self) -> bool {
        let (now, from) = (self.content(), &self.filling.from);
        (now.title.trim().is_empty() || now.title == from.title)
            && (now.description.trim().is_empty() || now.description == from.description)
            && (now.criteria.is_empty() || now.criteria == from.criteria)
    }

    /// What of it a template may write.
    pub fn content(&self) -> IssueTemplate {
        IssueTemplate {
            title: self.title.text.clone(),
            description: self.description.text.clone(),
            labels: self.labels.clone(),
            priority: self.priority,
            assignee: self.assignee.clone(),
            criteria: criteria_of(&self.criteria.text),
        }
    }

    pub fn write(&mut self, new: IssueTemplate) {
        let old = self.content();
        for (field, old, new) in [
            (&mut self.title, old.title, new.title),
            (&mut self.description, old.description, new.description),
            (&mut self.criteria, old.criteria.join("\n"), new.criteria.join("\n")),
        ] {
            if old != new {
                drafts::replace(field, &new);
            }
        }
        (self.labels, self.priority, self.assignee) = (new.labels, new.priority, new.assignee);
    }

    /// Its team, title and description, once there is something written.
    pub fn written(&self) -> Option<(String, String, String)> {
        let empty = self.title.text.trim().is_empty() && self.description.text.trim().is_empty();
        (!empty).then(|| (self.team.clone(), self.title.text.clone(), self.description.text.clone()))
    }

    /// What the server would refuse is refused here first, when it is simple to tell.
    fn issue(&self) -> Result<NewIssue, &'static str> {
        let title = self.title.text.trim().to_owned();
        if !rules::valid_title(&title) {
            return Err(rules::TITLE_INVALID);
        }
        let criteria = criteria_of(&self.criteria.text);
        if !valid_criteria(&criteria) {
            return Err(rules::CRITERIA_INVALID);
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
            labels: self.labels.clone(),
            parent: self.parent.as_ref().map(|parent| parent.0.clone()),
            project: self.project.clone(),
            milestone: None,
            // A cycle is of one team: in another, the issue is in none.
            cycle: self.cycle.as_ref().filter(|(team, _)| *team == self.team).map(|(_, cycle)| cycle.clone()),
            criteria,
            template: None,
        })
    }
}

/// An estimate as it is typed; nothing typed is no estimate.
pub fn estimate(text: &str) -> Result<Option<u8>, &'static str> {
    let text = Some(text.trim()).filter(|text| !text.is_empty());
    text.map(str::parse).transpose().map_err(|_| t!("compose.estimate-invalid"))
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
            // In a project, a new issue is of it.
            if let Route::Project { id, .. } = &self.route {
                self.compose.project = Some(id.clone());
            }
            // In a cycle, of it.
            self.compose.cycle = self.open_cycle().map(|cycle| (cycle.team.clone(), cycle.id.clone()));
            self.compose.filling.due = true;
        }

        if !self.own_teams().any(|team| team.id == self.compose.team) {
            self.set_compose_team(here);
        } else {
            self.load_compose_team();
        }
        self.notice = None;
        self.compose.error = None;
        self.compose.parent = None;
        self.compose.open = true;
        self.drawer = false;
    }

    /// From the + of the sub-issues: in the team of the parent, when they are in it.
    pub fn compose_sub_issue(&mut self, (id, team, identifier): (String, String, String), tx: &mut Tx) {
        self.open_compose(tx);
        if self.own_teams().any(|own| own.id == team) {
            self.set_compose_team(team);
        }
        self.compose.parent = Some((id, identifier));
    }

    /// From the + of a group: the new issue starts with what the group has.
    pub fn compose_in(&mut self, of: &Trait, tx: &mut Tx) {
        self.open_compose(tx);
        let form = &mut self.compose;
        match of {
            Trait::State { name, .. } => {
                let state = self.issues.states_of(&form.team).iter().find(|state| state.name == *name);
                form.state = state.map(|state| state.id.clone());
            }
            Trait::Priority(priority) => form.priority = *priority,
            Trait::Assignee(member) => form.assignee.clone_from(member),
            Trait::Ci(_) | Trait::Project(_) | Trait::Cycle(_) | Trait::Label(_) => {}
        }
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
        let (labels, form) = (&self.labels, &mut self.compose);
        let ours = |id: &String| labels.for_team(&form.team).any(|label| label.id == *id);
        form.labels.retain(ours);
        form.filling.from.labels.retain(ours);
        form.filling.due = true;
        self.load_compose_team();
    }

    fn load_compose_team(&mut self) {
        let Some(workspace) = self.workspace_path() else { return };
        let team = self.compose.team.clone();
        self.load_ai(Some(&team));
        self.load_states([team.clone()]);
        self.load_templates();
        self.get(
            &format!("{workspace}/teams/{team}/members"),
            move |s, people: Result<Vec<TeamPerson>, Failure>, _| {
                if s.workspace_path() != Some(workspace) || s.compose.team != team {
                    return;
                }
                match people {
                    Ok(people) => {
                        s.compose.people = people.into_iter().filter(|person| person.joined).collect();
                        s.check_compose_assignee();
                    }
                    Err(failure) => s.compose.error = Some(failure.message),
                }
            },
        );
    }

    fn create_issue(&mut self, tx: &mut Tx) {
        let Some(workspace) = self.workspace_path().filter(|_| !self.compose.sending) else { return };
        // One deleted meanwhile is no longer on screen.
        let labels = &self.labels;
        self.compose.labels.retain(|id| labels.get(id).is_some());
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
                    s.drop_draft(&Place::Compose);
                    // Created one by one, it opens; with Create more, the dialog stays for the next.
                    let open = if s.compose.more { None } else { s.issue_route(&issue) };
                    if s.compose.more {
                        // The next issue keeps the team and the properties chosen.
                        let form = &mut s.compose;
                        (form.title, form.description, form.due_date, form.estimate) = Default::default();
                        form.criteria = TextEdit::default();
                        form.sending = false;
                        s.use_template_again();
                        tx.focus(TITLE, true);
                    } else {
                        s.compose = Compose::default();
                    }
                    s.done(t!("compose.created", id = issue.identifier));
                    s.add_issue(issue);
                    if let Some(route) = open {
                        s.go(route, tx);
                    }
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
    let heading = s
        .compose
        .parent
        .as_ref()
        .map_or_else(|| t!("compose.new-issue").to_owned(), |p| t!("compose.new-sub-issue", parent = p.1));
    let form = &s.compose;
    if !form.open {
        return;
    }
    let width = 900.0_f32.min(window.0 - 48.0);
    // Their menus open over the dialog.
    let mut menus = Vec::new();

    let header = row()
        .key("compose-header")
        .h(48.0)
        .pl(PADDING)
        .pr(10.0)
        .gap(6.0)
        .center_y()
        .child(team_menu(s).trigger(team_chip(s, t)).build(&t.kit, &mut menus))
        .child(icon(&icons::CHEVRON_RIGHT, 12.0).color(t.text_tertiary).a11y_hidden())
        .child(label(heading, MINI, t.text_secondary).role("heading").level(2))
        .child(spacer())
        .children(templates::compose_menu(s, t, &mut menus))
        .child(
            icon_button(t, &icons::CLOSE, t!("common.close"))
                .help(t!("compose.close-help"))
                .key("compose-close")
                .hover_fill(t.tertiary_hover)
                .on_press(|s: &mut State| s.compose.open = false),
        );

    let title = text_input(&form.title, LARGE)
        .single_line()
        .key(TITLE)
        .label(t!("compose.issue-title"))
        .w_full()
        .max_len(255)
        .required(true)
        .autofill(Autofill::Off)
        .autofocus()
        .color(t.title)
        .caret_color(t.text)
        .placeholder(t!("compose.issue-title"), t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.compose.title)
        .on_submit(State::create_issue);
    let title = match form.error.as_deref().filter(|error| *error == rules::TITLE_INVALID) {
        Some(error) => title.invalid(true).description(error),
        None => title,
    };
    let title = col()
        .w_full()
        .gap(2.0)
        .child(label(t!("compose.title"), MINI_MEDIUM, t.text_secondary).a11y_hidden())
        .child(title);
    let description = text_input(&form.description, BODY)
        .return_inserts_newline(true)
        .indent_with_tab(false)
        .wrap_anywhere()
        .key("compose-description")
        .label(t!("common.description"))
        .w_full()
        .min_h(132.0)
        .color(t.text)
        .caret_color(t.text)
        .placeholder(t!("compose.add-description"), t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.compose.description)
        .on_submit(State::create_issue);
    let asked = !form.criteria.text.is_empty() || !form.filling.from.criteria.is_empty();
    let criteria = asked.then(|| {
        let name = t!("criteria.done-when");
        let typed = text_input(&form.criteria, BODY)
            .return_inserts_newline(true)
            .indent_with_tab(false)
            .wrap_anywhere()
            .key("compose-criteria")
            .min_h(24.0)
            .label(name)
            .description(t!("compose.criteria-help"))
            .w_full()
            .color(t.text)
            .caret_color(t.text)
            .placeholder(t!("compose.criteria-help"), t.text_tertiary)
            .on_edit(|s: &mut State| &mut s.compose.criteria)
            .on_submit(State::create_issue);
        col().gap(2.0).child(label(name, MINI_MEDIUM, t.text_secondary).a11y_hidden()).child(typed)
    });
    let writing = col().key("compose-fields").min_h(0.0).shrink().scroll(ScrollSpec { stick_bottom: false }).child(
        col().px(PADDING).pt(6.0).gap(10.0).child(title).child(description).children(criteria).children(drafts::panel(
            s,
            t,
            &Place::Compose,
        )),
    );

    let chips = [
        state_menu(s, t).trigger(state_chip(s, t)).build(&t.kit, &mut menus),
        priority_menu(s, t).trigger(priority_chip(s, t)).build(&t.kit, &mut menus),
        assignee_menu(s, t).trigger(assignee_chip(s, t)).build(&t.kit, &mut menus),
        project_menu(s, t).trigger(project_chip(s, t)).build(&t.kit, &mut menus),
        templates::label_menu(
            &s.labels,
            ("compose-labels", &form.team),
            &form.labels,
            &form.label_menu,
            |s| &mut s.compose.label_menu,
            |s| Some(&mut s.compose.labels),
        )
        .trigger(templates::label_chip(t, &s.labels, &form.labels))
        .build(&t.kit, &mut menus),
        typed_chip(t, &icons::ESTIMATE, "compose-estimate", t!("compose.estimate"), &form.estimate, 3, 60.0, |input| {
            input.on_edit(|s: &mut State| &mut s.compose.estimate).on_submit(State::create_issue)
        }),
        typed_chip(
            t,
            &icons::CALENDAR,
            "compose-due-date",
            t!("compose.due-date"),
            &form.due_date,
            10,
            62.0,
            |input| {
                input
                    .description(t!("compose.due-date-help"))
                    .on_edit(|s: &mut State| &mut s.compose.due_date)
                    .on_submit(State::create_issue)
            },
        ),
    ];
    let properties = row().key("compose-properties").px(PADDING).pt(12.0).pb(16.0).gap(6.0).flex_wrap().children(chips);

    let more = Switch::new(form.more)
        .key("compose-more")
        .label(t!("compose.create-more"))
        .web()
        .flat()
        .track_on_color(t.accent)
        .on_toggle(|s: &mut State| s.compose.more = !s.compose.more)
        .build(&t.kit)
        .min_h(24.0);
    let create = button(
        t,
        if form.sending { t!("compose.creating") } else { t!("compose.create-issue") },
        Tone::Primary,
        !form.sending,
    )
    .key("compose-create");
    let create = if form.sending { create } else { create.on_press(State::create_issue) };
    let mut footer = row().key("compose-actions").min_h(52.0).py(8.0).px(16.0).gap(12.0).center_y();
    if let Some(error) = &form.error {
        footer =
            footer.child(label(error.clone(), MINI, t.danger_text).wrap().shrink().key("compose-error").role("alert"));
    } else if !form.is_blank() && !form.sending {
        // Closing keeps the draft; this throws it away.
        let discard = small_button(t, t!("compose.discard"), Tone::Ghost).key("compose-cancel");
        footer = footer.child(discard.on_press(|s: &mut State| {
            s.compose = Compose::default();
            s.drop_draft(&Place::Compose);
        }));
    }
    let footer = footer.children(drafts::button(s, t, Place::Compose)).child(spacer()).child(more).child(create);

    let panel = col()
        .w(width)
        .max_h(window.1 - 32.0)
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("dialog")
        .label(t!("compose.new-issue"))
        // A press outside would hide a long text by accident: Escape and the close button keep the draft.
        .modal(false, |s: &mut State| s.compose.open = false)
        .on_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let send = event.key == Key::Enter && event.mods.cmd;
            if send {
                s.create_issue(tx);
            }
            send
        })
        .child(header)
        .children(templates::compose_question(s, t))
        .child(writing)
        .child(properties)
        .child(el().w_full().h(HAIRLINE).fill(t.border).a11y_hidden())
        .child(footer);
    // High on the screen, as in Linear: the text has room to grow under it.
    let top = (window.1 * 0.12).clamp(16.0, 120.0);
    layer.push(
        col()
            .key("compose-dialog")
            .absolute(crate::ui::origin().0, crate::ui::origin().1)
            .size(window.0, window.1)
            .items_center()
            .pt(top)
            .fill(t.overlay)
            .child(t.raise_high(panel)),
    );
    layer.append(&mut menus);
}

/// A property of the issue in its small rounded box, which opens its menu.
pub fn chip(t: &Theme, mark: El, name: impl Into<String>, set: bool) -> El {
    row()
        .h(26.0)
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

/// A chip that is typed in.
/// `wire` says where what is typed goes. It is for the input: on the box around it, a screen reader finds no field.
#[expect(clippy::too_many_arguments, reason = "two callers, side by side")]
fn typed_chip(
    t: &Theme,
    glyph: &'static Icon,
    key: &str,
    name: &str,
    value: &TextEdit,
    max: usize,
    w: f32,
    wire: impl FnOnce(El) -> El,
) -> El {
    let input = text_input(value, MINI_MEDIUM)
        .single_line()
        .key(key.to_owned())
        .label(name)
        .w(w)
        .py(3.0)
        .max_len(max)
        .autofill(Autofill::Off)
        .color(t.text)
        .caret_color(t.text)
        .placeholder(name, t.text_secondary);
    row()
        .h(26.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(radius::CONTROL)
        .border(HAIRLINE, t.border_solid)
        .hover_border(t.border_solid_hover)
        .focus_within_ring(1.0, -1.0, t.accent)
        .child(icon(glyph, 14.0).color(t.text_secondary).a11y_hidden())
        .child(wire(input))
}

pub fn menu(
    key: &str,
    name: &str,
    current: String,
    state: &MenuState,
    access: fn(&mut State) -> &mut MenuState,
) -> Menu {
    opens_on(key, current).label(name).gutter(4.0).min_width(200.0).open_state(state, access)
}

fn team_chip(s: &State, t: &Theme) -> El {
    let key = s.own_teams().find(|team| team.id == s.compose.team).map(|team| team.key.clone()).unwrap_or_default();
    row()
        .h(24.0)
        .px(6.0)
        .gap(6.0)
        .center_y()
        .radius(radius::CONTROL)
        .border(HAIRLINE, t.border_solid)
        .hover_fill(t.tertiary_hover)
        .focus_ring(1.0, -1.0, t.accent)
        .child(team_mark(&key, 14.0))
        .child(label(key, MINI_MEDIUM, t.text))
}

fn team_menu(s: &State) -> Menu {
    let form = &s.compose;
    let current = format!("compose-team-{}", form.team);
    let menu = menu("compose-team", t!("common.team"), current, &form.team_menu, |s| &mut s.compose.team_menu);
    s.own_teams()
        .fold(menu, |menu, team| {
            let id = team.id.clone();
            let item = MenuItem::new(team.name.clone())
                .key(format!("compose-team-{id}"))
                .lead(team_mark(&team.key, 16.0))
                .checked(team.id == form.team);
            menu.item(item.on_select(move |s: &mut State| s.set_compose_team(id.clone())))
        })
        .min_width(220.0)
}

fn chosen_state(s: &State) -> Option<&bento_api::WorkflowState> {
    let states = s.issues.states_of(&s.compose.team);
    match &s.compose.state {
        Some(id) => states.iter().find(|state| &state.id == id),
        None => states.first(),
    }
}

fn state_chip(s: &State, t: &Theme) -> El {
    match chosen_state(s) {
        Some(state) => chip(t, state_icon(t, state.category, &state.color), state.name.clone(), true),
        None => {
            chip(t, icon(&icons::STATE_BACKLOG, 16.0).color(t.text_secondary).a11y_hidden(), t!("common.status"), false)
        }
    }
}

fn state_menu(s: &State, t: &Theme) -> Menu {
    let form = &s.compose;
    let chosen = chosen_state(s).map(|state| state.id.clone()).unwrap_or_default();
    let menu = menu("compose-state", t!("common.status"), format!("compose-state-{chosen}"), &form.state_menu, |s| {
        &mut s.compose.state_menu
    });
    s.issues.states_of(&form.team).iter().fold(menu, |menu, state| {
        let id = state.id.clone();
        let item = MenuItem::new(state.name.clone())
            .key(format!("compose-state-{id}"))
            .lead(state_icon(t, state.category, &state.color))
            .checked(state.id == chosen);
        menu.item(item.on_select(move |s: &mut State| s.compose.state = Some(id.clone())))
    })
}

fn priority_chip(s: &State, t: &Theme) -> El {
    let priority = s.compose.priority;
    let name = if priority == Priority::None { t!("common.priority") } else { priority_name(priority) };
    chip(t, priority_icon(t, priority), name, priority != Priority::None)
}

fn priority_menu(s: &State, t: &Theme) -> Menu {
    let form = &s.compose;
    let key = |p: Priority| format!("compose-priority-{}", priority_key(p));
    let menu = menu("compose-priority", t!("common.priority"), key(form.priority), &form.priority_menu, |s| {
        &mut s.compose.priority_menu
    });
    PRIORITIES.into_iter().fold(menu, |menu, priority| {
        let item = MenuItem::new(priority_name(priority))
            .key(key(priority))
            .lead(priority_icon(t, priority))
            .checked(priority == form.priority);
        menu.item(item.on_select(move |s: &mut State| s.compose.priority = priority))
    })
}

fn person_photo(s: &State, person: &TeamPerson) -> El {
    small_photo(&person.name, person.avatar.as_deref().and_then(|path| s.images.get(path)))
}

fn assignee_chip(s: &State, t: &Theme) -> El {
    let form = &s.compose;
    match form.assignee.as_deref().and_then(|id| form.people.iter().find(|person| person.id == id)) {
        Some(person) => chip(t, person_photo(s, person), person.name.clone(), true),
        None => chip(t, icon(&icons::NOBODY, 16.0).color(t.text_secondary).a11y_hidden(), t!("common.assignee"), false),
    }
}

fn assignee_menu(s: &State, t: &Theme) -> Menu {
    let form = &s.compose;
    let current = form.assignee.as_deref().unwrap_or(NOBODY);
    let menu = menu(
        "compose-assignee",
        t!("common.assignee"),
        format!("compose-assignee-{current}"),
        &form.assignee_menu,
        |s| &mut s.compose.assignee_menu,
    );
    let nobody = MenuItem::new(t!("compose.no-assignee"))
        .key(format!("compose-assignee-{NOBODY}"))
        .lead(icon(&icons::NOBODY, 16.0).color(t.text_secondary).a11y_hidden())
        .checked(form.assignee.is_none());
    let menu = menu.item(nobody.on_select(|s: &mut State| s.compose.assignee = None));
    form.people.iter().filter(|person| s.issues.assignable(person)).fold(menu, |menu, person| {
        let id = person.id.clone();
        let item = MenuItem::new(person.name.clone())
            .key(format!("compose-assignee-{id}"))
            .lead(person_photo(s, person))
            .checked(form.assignee.as_deref() == Some(id.as_str()));
        menu.item(item.on_select(move |s: &mut State| s.compose.assignee = Some(id.clone())))
    })
}

fn project_chip(s: &State, t: &Theme) -> El {
    match s.compose.project.as_deref().and_then(|id| s.projects.get(id)) {
        Some(project) => chip(t, crate::projects::mark(t, &project.color, 16.0), project.name.clone(), true),
        None => {
            chip(t, icon(&icons::PROJECTS, 16.0).color(t.text_secondary).a11y_hidden(), t!("common.project"), false)
        }
    }
}

fn project_menu(s: &State, t: &Theme) -> Menu {
    let form = &s.compose;
    let current = form.project.as_deref().unwrap_or(NOBODY);
    let menu =
        menu("compose-project", t!("common.project"), format!("compose-project-{current}"), &form.project_menu, |s| {
            &mut s.compose.project_menu
        })
        .on_toggle(State::know_projects);
    let none = MenuItem::new(t!("compose.no-project"))
        .key(format!("compose-project-{NOBODY}"))
        .lead(icon(&icons::PROJECTS, 16.0).color(t.text_secondary).a11y_hidden())
        .checked(form.project.is_none());
    let menu = menu.item(none.on_select(|s: &mut State| s.compose.project = None));
    s.projects.list.iter().flatten().fold(menu, |menu, project| {
        let id = project.id.clone();
        let item = MenuItem::new(project.name.clone())
            .key(format!("compose-project-{id}"))
            .lead(crate::projects::mark(t, &project.color, 16.0))
            .checked(form.project.as_deref() == Some(id.as_str()));
        menu.item(item.on_select(move |s: &mut State| s.compose.project = Some(id.clone())))
    })
}

pub const PRIORITIES: [Priority; 5] =
    [Priority::None, Priority::Urgent, Priority::High, Priority::Medium, Priority::Low];
