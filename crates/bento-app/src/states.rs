//! The statuses of a team, under its settings (ADR-0051): added, renamed, recolored, ordered and deleted there.

use bento_api::{NewWorkflowState, StateCategory, StateRole, WorkflowState, WorkflowStateChange, rules};
use rune::{Autofill, El, TextEdit, Tx, col, row, spacer};
use rune_kit::{SelectOption, Switch};

use crate::client::{Body, Failure, Request};
use crate::icons;
use crate::labels::color_names;
use crate::settings::Page;
use crate::state::{State, request};
use crate::theme::{MINI, MINI_MEDIUM, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, field, icon_button, label, pill, section, select_look};

const CATEGORIES: [StateCategory; 5] = [
    StateCategory::Backlog,
    StateCategory::Unstarted,
    StateCategory::Started,
    StateCategory::Completed,
    StateCategory::Canceled,
];

/// What is open in the list, in place of a line of it.
#[derive(Clone, Default, PartialEq, Eq)]
enum Open {
    #[default]
    Nothing,
    New(StateCategory),
    /// The id of the state.
    Edit(String),
    Delete(String),
}

#[derive(Default)]
pub struct StateForm {
    open: Open,
    name: TextEdit,
    color: String,
    /// It takes what Bento does in its category.
    role: bool,
    /// Where the issues of the one to delete go; empty: the first one offered.
    to: String,
    error: Option<String>,
}

fn category_name(category: StateCategory) -> &'static str {
    match category {
        StateCategory::Backlog => t!("states.backlog"),
        StateCategory::Unstarted => t!("states.unstarted"),
        StateCategory::Started => t!("states.started"),
        StateCategory::Completed => t!("states.completed"),
        StateCategory::Canceled => t!("states.canceled"),
    }
}

/// What Bento does with one state of this category.
fn role_of(category: StateCategory) -> Option<StateRole> {
    match category {
        StateCategory::Started => Some(StateRole::Review),
        StateCategory::Completed => Some(StateRole::Done),
        StateCategory::Backlog | StateCategory::Unstarted | StateCategory::Canceled => None,
    }
}

/// The word beside the state that has it, and what it means.
fn role_words(role: StateRole) -> (&'static str, &'static str) {
    match role {
        StateRole::Review => (t!("states.review"), t!("states.review-help")),
        StateRole::Done => (t!("states.merged"), t!("states.merged-help")),
    }
}

/// Where the issues of `state` may go: those of its category first.
fn heirs<'a>(states: &'a [WorkflowState], state: &WorkflowState) -> Vec<&'a WorkflowState> {
    let mut others: Vec<_> = states.iter().filter(|other| other.id != state.id).collect();
    others.sort_by_key(|other| other.category != state.category);
    others
}

impl State {
    fn open_state(&mut self, open: Open, tx: &mut Tx) {
        let Some(team) = self.edited_team().map(|team| team.id.clone()) else { return };
        let states = self.issues.states_of(&team);
        let of = |id: &str| states.iter().find(|state| state.id == id);
        let (form, focus) = match &open {
            Open::Nothing => return self.close_state(tx),
            Open::New(category) => {
                let like = states.iter().rfind(|state| state.category == *category);
                let color = like.map_or_else(|| "#95a2b3".to_owned(), |state| state.color.clone());
                (StateForm { color, ..StateForm::default() }, "state-name")
            }
            Open::Edit(id) => {
                let Some(state) = of(id) else { return };
                let name = TextEdit::new(state.name.clone());
                let (color, role) = (state.color.clone(), state.role.is_some());
                (StateForm { name, color, role, ..StateForm::default() }, "state-name")
            }
            Open::Delete(_) => (StateForm::default(), "state-to"),
        };
        self.teams.states = StateForm { open, ..form };
        tx.focus_when_shown(focus, true);
    }

    /// The focus goes back to what opened it, or to the next best once that is gone.
    fn close_state(&mut self, tx: &mut Tx) {
        let open = std::mem::take(&mut self.teams.states).open;
        let back = match open {
            Open::Nothing => return,
            Open::New(category) => format!("state-add-{category:?}"),
            Open::Edit(id) => format!("state-edit-{id}"),
            Open::Delete(id) => {
                let states = self.edited_team().map(|team| self.issues.states_of(&team.id)).unwrap_or_default();
                if states.iter().any(|state| state.id == id) { format!("state-delete-{id}") } else { "states".into() }
            }
        };
        tx.focus_when_shown(back, false);
    }

    /// Each of these answers the states as they are now.
    fn send_state(&mut self, request: Request, then: impl FnOnce(&mut Self, &mut Tx) + Send + 'static) {
        let Some(team) = self.edited_team().map(|team| team.id.clone()) else { return };
        let (workspace, route) = (self.workspace_id(), self.route.clone());
        self.change(request, move |s, states: Result<Vec<WorkflowState>, Failure>, tx| {
            if s.workspace_id() != workspace {
                return;
            }
            match states {
                Ok(states) => {
                    s.issues.put_states(team, states);
                    if s.route == route {
                        then(s, tx);
                    }
                }
                Err(failure) if s.route != route => drop(failure),
                // Beside what they did, when it is open.
                Err(failure) if s.teams.states.open != Open::Nothing => {
                    s.say(failure.message.clone(), rune::LiveRegion::Assertive);
                    s.teams.states.error = Some(failure.message);
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn save_state(&mut self, _: &mut Tx) {
        let Some(path) = self.team_path() else { return };
        let form = &self.teams.states;
        let name = form.name.text.trim().to_owned();
        if !rules::valid_name(&name) {
            self.teams.states.error = Some(rules::NAME_INVALID.to_owned());
            return;
        }
        let color = form.color.clone();
        let request = match &form.open {
            Open::New(category) => {
                let new = NewWorkflowState { name, category: *category, color };
                request("POST", &format!("{path}/states"), Body::json(&new))
            }
            Open::Edit(id) => {
                let states = self.edited_team().map(|team| self.issues.states_of(&team.id)).unwrap_or_default();
                let Some(state) = states.iter().find(|state| state.id == *id) else { return };
                let role = role_of(state.category).filter(|role| form.role && state.role != Some(*role));
                let change = WorkflowStateChange { name: Some(name), color: Some(color), place: None, role };
                request("PATCH", &format!("{path}/states/{id}"), Body::json(&change))
            }
            Open::Nothing | Open::Delete(_) => return,
        };
        self.send_state(request, |s, tx| {
            s.close_state(tx);
            s.done(t!("states.saved"));
        });
    }

    fn move_state(&mut self, id: &str, place: usize, last: usize, tx: &mut Tx) {
        let (Some(path), false) = (self.team_path(), self.busy) else { return };
        let place_sent = u32::try_from(place).unwrap_or(u32::MAX);
        let change = WorkflowStateChange { place: Some(place_sent), ..WorkflowStateChange::default() };
        // At an end, the button that was pressed goes off.
        if place == 0 {
            tx.focus_when_shown(format!("state-down-{id}"), false);
        } else if place == last {
            tx.focus_when_shown(format!("state-up-{id}"), false);
        }
        self.send_state(request("PATCH", &format!("{path}/states/{id}"), Body::json(&change)), |_, _| {});
    }

    fn delete_state(&mut self, id: &str, to: &str) {
        let Some(path) = self.team_path() else { return };
        let delete = request("DELETE", &format!("{path}/states/{id}?to={to}"), Body::None);
        self.send_state(delete, |s, tx| {
            s.close_state(tx);
            s.done(t!("states.deleted"));
        });
    }
}

impl Page<'_> {
    /// `None` until the server answers.
    pub fn team_states(&mut self, may_change: bool) -> Option<El> {
        let (s, t) = (self.s, self.t);
        let states = s.issues.states_of(&s.edited_team()?.id);
        if states.is_empty() {
            return None;
        }
        // The states are every list's: a guest only reads them.
        let may = may_change && self.account.current().is_some_and(|w| !w.is_guest());
        let form = &s.teams.states;
        let mut rows = Vec::new();
        for category in CATEGORIES {
            let all: Vec<_> = states.iter().filter(|state| state.category == category).collect();
            let mut part = col().w_full().py(8.0).role("group").label(category_name(category));
            let mut head = row()
                .min_h(28.0)
                .px(16.0)
                .center_y()
                .child(label(category_name(category), MINI_MEDIUM, t.text_secondary).grow(1.0));
            if may {
                let add = t!("states.add-to", category = category_name(category));
                head = head.child(
                    icon_button(t, &icons::PLUS, &add)
                        .key(format!("state-add-{category:?}"))
                        .hover_fill(t.tertiary_hover)
                        .focus_ring(1.0, -1.0, t.accent)
                        .on_press(move |s: &mut State, tx: &mut Tx| s.open_state(Open::New(category), tx)),
                );
            }
            part = part.child(head);
            for (place, state) in all.iter().enumerate() {
                part = part.child(match &form.open {
                    Open::Edit(id) if may && *id == state.id => self.state_form(category, Some(state)),
                    Open::Delete(id) if may && *id == state.id => self.delete_state_form(states, state),
                    _ => self.state_row(state, (place, all.len()), may),
                });
            }
            if may && form.open == Open::New(category) {
                part = part.child(self.state_form(category, None));
            }
            rows.push(part);
        }
        let title = section(t, t!("states.title"), false).mb(4.0);
        let help = label(t!("states.help"), UI, t.text_secondary).wrap().mb(12.0);
        Some(col().key("states").child(title).child(help).child(card(t, rows)))
    }

    fn state_row(&self, state: &WorkflowState, (place, count): (usize, usize), may: bool) -> El {
        let t = self.t;
        let mut line = row()
            .key(format!("state-{}", state.id))
            .w_full()
            .min_h(40.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(crate::list::state_icon(t, state.category, &state.color))
            .child(label(state.name.clone(), UI_MEDIUM, t.text).truncate());
        if let Some(role) = state.role {
            let (word, help) = role_words(role);
            line = line.child(pill(t, word).help(help));
        }
        line = line.child(spacer());
        if !may {
            return line;
        }
        let name = state.name.as_str();
        let last = count.saturating_sub(1);
        let button = |key: &str, glyph, name: String| {
            icon_button(t, glyph, &name).key(format!("state-{key}-{}", state.id)).focus_ring(1.0, -1.0, t.accent)
        };
        let off = |button: El| button.disabled(true).layer_opacity(0.4);
        let mut buttons = row();
        if count > 1 {
            for (key, glyph, name, to) in [
                ("up", &icons::CHEVRON_UP, t!("states.move-up", name = name), place.checked_sub(1)),
                ("down", &icons::CHEVRON_DOWN, t!("states.move-down", name = name), Some(place.saturating_add(1))),
            ] {
                let one = button(key, glyph, name);
                let id = state.id.clone();
                buttons = buttons.child(match to.filter(|to| *to <= last) {
                    Some(to) => one
                        .hover_fill(t.tertiary_hover)
                        .on_press(move |s: &mut State, tx: &mut Tx| s.move_state(&id, to, last, tx)),
                    None => off(one),
                });
            }
        }
        let [edit, delete] = [(); 2].map(|()| state.id.clone());
        buttons = buttons.child(
            button("edit", &icons::EDIT, t!("states.edit", name = name))
                .hover_fill(t.tertiary_hover)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_state(Open::Edit(edit.clone()), tx)),
        );
        let trash = if count > 1 { t!("states.delete", name = name) } else { t!("states.last", name = name) };
        let trash = button("delete", &icons::TRASH, trash);
        line.child(buttons.child(if count > 1 {
            trash
                .hover_fill(t.tertiary_hover)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_state(Open::Delete(delete.clone()), tx))
        } else {
            off(trash)
        }))
    }

    /// The frame of what replaces a line: its fields, what went wrong, and its buttons.
    fn state_box(&self, body: El, confirm: El) -> El {
        let t = self.t;
        let mut all = col().w_full().px(16.0).py(12.0).gap(12.0).fill(t.sub.alpha(0.6)).child(body);
        if let Some(error) = &self.s.teams.states.error {
            all = all.child(label(error.clone(), MINI, t.danger_text).wrap().key("state-error").role("alert"));
        }
        let cancel = button(t, t!("common.cancel"), Tone::Ghost, true).key("state-cancel").on_press(State::close_state);
        all.child(row().gap(8.0).child(spacer()).child(cancel).child(confirm))
    }

    /// For the state `of`, or a new one.
    fn state_form(&mut self, category: StateCategory, of: Option<&WorkflowState>) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let form = &s.teams.states;
        let name = field(t, "state-name", t!("common.name"), &form.name)
            .max_len(64)
            .autofill(Autofill::Off)
            .invalid(form.error.is_some())
            .on_edit(|s: &mut State| &mut s.teams.states.name)
            .on_submit(State::save_state);
        let mut colors: Vec<SelectOption> =
            rules::LABEL_COLORS.iter().zip(color_names()).map(|(hex, name)| SelectOption::new(*hex, name)).collect();
        // The first states have colors of their own, and the API takes any.
        if let Some(of) = of.filter(|of| !rules::LABEL_COLORS.contains(&of.color.as_str())) {
            colors.insert(0, SelectOption::new(of.color.clone(), t!("states.own-color")));
        }
        let color = self
            .select("state-color", t!("labels.color"), &colors, &form.color, false)
            .on_choose(|s: &mut State, hex: &str, _: &mut Tx| s.teams.states.color = hex.to_owned());
        let color = if narrow { color } else { color.width(160.0) };
        let color = select_look(t, color.build(&t.kit, self.layer));
        let icon = crate::list::state_icon(t, category, &form.color);
        let name = row().gap(8.0).center_y().grow(1.0).min_w(0.0).child(icon).child(name.grow(1.0).min_w(0.0));
        let fields = if narrow { col() } else { row().center_y() };
        let mut body = col().gap(12.0).child(fields.w_full().gap(12.0).child(name).child(color));
        if let (Some(role), Some(of)) = (role_of(category), of) {
            let (word, help) = role_words(role);
            let switch = Switch::new(form.role)
                .key("state-role")
                .label(word)
                .hide_label()
                // It is given to another state, not taken back.
                .disabled(of.role == Some(role))
                .on_toggle(|s: &mut State| s.teams.states.role = !s.teams.states.role)
                .build(&t.kit)
                .min_h(24.0)
                .description(help);
            let words = crate::ui::name_and_help(t, word, help).grow(1.0).min_w(0.0);
            body = body.child(row().gap(12.0).center_y().child(words).child(switch));
        }
        let save = button(t, if of.is_some() { t!("common.save") } else { t!("common.add") }, Tone::Primary, !s.busy);
        let save = save.key("state-save");
        self.state_box(body, if s.busy { save } else { save.on_press(State::save_state) })
    }

    fn delete_state_form(&mut self, states: &[WorkflowState], state: &WorkflowState) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let heirs = heirs(states, state);
        let chosen = heirs.iter().find(|heir| heir.id == s.teams.states.to).or(heirs.first());
        let to = chosen.map(|heir| heir.id.clone()).unwrap_or_default();
        let options: Vec<_> = heirs.iter().map(|heir| SelectOption::new(heir.id.clone(), heir.name.clone())).collect();
        let select = self
            .select("state-to", t!("states.issues-to"), &options, &to, false)
            .on_choose(|s: &mut State, to: &str, _: &mut Tx| s.teams.states.to = to.to_owned());
        let select = if narrow { select } else { select.width(200.0) };
        let select = select_look(t, select.build(&t.kit, self.layer));
        let title = t!("states.delete-title", name = state.name);
        let words = crate::ui::name_and_help(t, &title, t!("states.delete-help"));
        let body = if narrow { col() } else { row().center_y() };
        let words = if narrow { words } else { words.grow(1.0).min_w(0.0) };
        let id = state.id.clone();
        let delete = button(t, t!("common.delete"), Tone::Danger, !s.busy).key("state-confirm-delete");
        let delete = if s.busy { delete } else { delete.on_press(move |s: &mut State| s.delete_state(&id, &to)) };
        self.state_box(body.w_full().gap(12.0).child(words).child(select), delete)
    }
}
