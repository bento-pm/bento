//! Labels: what the server says one may see, the marks that show them, and the screen that manages them.

use bento_api::{Label, LabelChange, LabelGroup, LabelGroupChange, Labels, NewLabel, NewLabelGroup, rules};
use rune::{Autofill, Color, El, TextEdit, Tx, col, el, row, spacer};
use rune_kit::SelectOption;

use crate::client::{Body, Failure};
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, Theme, UI, UI_MEDIUM, hue};
use crate::ui::{Tone, button, card, field, label, section, select_look, small_button};

/// What the scope select names the workspace by.
const SHARED: &str = "shared";
/// Said for `rules::LABEL_COLORS`, in the same order.
pub fn color_names() -> [&'static str; 9] {
    [
        t!("labels.color-gray"),
        t!("labels.color-indigo"),
        t!("labels.color-teal"),
        t!("labels.color-green"),
        t!("labels.color-yellow"),
        t!("labels.color-orange"),
        t!("labels.color-red"),
        t!("labels.color-rose"),
        t!("labels.color-purple"),
    ]
}
/// What a group select names no group by.
const NO_GROUP: &str = "none";

#[derive(Default)]
pub struct LabelBook {
    /// The workspace they are of: an answer about another one is ignored.
    workspace: Option<String>,
    pub groups: Vec<LabelGroup>,
    pub list: Vec<Label>,
    pub error: Option<String>,
    label: LabelForm,
    group: GroupForm,
}

#[derive(Default)]
struct LabelForm {
    /// The label being changed; `None`: a new one.
    editing: Option<String>,
    name: TextEdit,
    color: String,
    scope: String,
    group: String,
}

#[derive(Default)]
struct GroupForm {
    editing: Option<String>,
    name: TextEdit,
    scope: String,
}

impl LabelBook {
    pub fn get(&self, id: &str) -> Option<&Label> {
        self.list.iter().find(|label| label.id == id)
    }

    /// Those an issue of `team` may hold: the shared ones and the team's.
    pub fn for_team<'a>(&'a self, team: &'a str) -> impl Iterator<Item = &'a Label> {
        self.list.iter().filter(move |label| label.team.as_deref().is_none_or(|of| of == team))
    }

    fn group_name(&self, id: Option<&str>) -> Option<&str> {
        self.groups.iter().find(|group| Some(group.id.as_str()) == id).map(|group| group.name.as_str())
    }
}

/// `held` with `id` added, and the other one of its group taken off.
pub fn add(book: &LabelBook, held: &[String], id: &str) -> Vec<String> {
    let group = book.get(id).and_then(|label| label.group.clone());
    let mut labels: Vec<String> = held
        .iter()
        .filter(|other| *other != id && (group.is_none() || book.get(other).and_then(|l| l.group.clone()) != group))
        .cloned()
        .collect();
    labels.push(id.to_owned());
    labels
}

pub fn color(hex: &str) -> Color {
    let rgb = hex.strip_prefix('#').and_then(|hex| u32::from_str_radix(hex, 16).ok());
    Color::srgb(rgb.unwrap_or(hue::IDLE))
}

pub fn dot(hex: &str) -> El {
    el().size(8.0, 8.0).radius(4.0).fill(color(hex)).a11y_hidden()
}

/// A label as it shows on an issue.
pub fn chip(t: &Theme, label_: &Label) -> El {
    row()
        .h(22.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(11.0)
        .border(1.0, t.border_solid)
        .child(dot(&label_.color))
        .child(label(label_.name.clone(), MINI, t.text_secondary).truncate())
        .label(label_.name.clone())
}

impl State {
    pub fn load_labels(&mut self) {
        let Some(workspace) = self.workspace_path() else { return };
        self.labels.workspace = Some(workspace.clone());
        self.get(&format!("{workspace}/labels"), move |s, labels: Result<Labels, Failure>, _| {
            if s.labels.workspace.as_deref() != Some(workspace.as_str()) {
                return;
            }
            match labels {
                Ok(labels) => {
                    s.labels.error = None;
                    (s.labels.groups, s.labels.list) = (labels.groups, labels.labels);
                }
                Err(failure) => s.labels.error = Some(failure.message),
            }
        });
    }

    /// Where they may put labels and groups: the workspace if they administer it, and the teams they are in.
    /// Ids and names.
    fn label_scopes(&self) -> Vec<(String, String)> {
        let admin = self.account().and_then(|account| account.current()).is_some_and(|w| w.is_admin());
        let mut scopes = Vec::new();
        if admin {
            scopes.push((SHARED.to_owned(), t!("labels.whole-workspace").to_owned()));
        }
        scopes.extend(self.own_teams().map(|team| (team.id.clone(), team.name.clone())));
        scopes
    }

    fn scope_options(&self) -> Vec<SelectOption> {
        self.label_scopes().into_iter().map(|(id, name)| SelectOption::new(id, name)).collect()
    }

    /// The scope chosen, or the first one they have: the teams may come after the form was opened.
    fn scope_or_first(&self, chosen: &str) -> String {
        let scopes = self.label_scopes();
        if scopes.iter().any(|(id, _)| id == chosen) {
            return chosen.to_owned();
        }
        scopes.into_iter().next().map(|(id, _)| id).unwrap_or_default()
    }

    fn may_manage(&self, team: Option<&str>) -> bool {
        let scope = team.unwrap_or(SHARED);
        self.label_scopes().iter().any(|(id, _)| id == scope)
    }

    /// Empties both forms, for a new label in the first place they may put one.
    pub fn open_labels(&mut self) {
        let first = self.label_scopes().into_iter().next().map(|(id, _)| id).unwrap_or_default();
        let colors = rules::LABEL_COLORS;
        self.labels.label = LabelForm {
            color: colors
                .get(self.labels.list.len().checked_rem(colors.len()).unwrap_or(0))
                .copied()
                .unwrap_or("#95a2b3")
                .to_owned(),
            scope: first.clone(),
            group: NO_GROUP.to_owned(),
            ..LabelForm::default()
        };
        self.labels.group = GroupForm { scope: first, ..GroupForm::default() };
        self.load_labels();
    }

    fn edit_label(&mut self, id: &str, tx: &mut Tx) {
        let Some(label) = self.labels.get(id).cloned() else { return };
        self.labels.label = LabelForm {
            editing: Some(label.id),
            name: TextEdit::new(label.name),
            color: label.color,
            scope: label.team.unwrap_or_else(|| SHARED.to_owned()),
            group: label.group.unwrap_or_else(|| NO_GROUP.to_owned()),
        };
        tx.focus_when_shown("label-name", true);
    }

    fn edit_group(&mut self, id: &str, tx: &mut Tx) {
        let Some(group) = self.labels.groups.iter().find(|group| group.id == id).cloned() else { return };
        self.labels.group = GroupForm {
            editing: Some(group.id),
            name: TextEdit::new(group.name),
            scope: group.team.unwrap_or_else(|| SHARED.to_owned()),
        };
        tx.focus_when_shown("group-name", true);
    }

    fn save_label(&mut self, _: &mut Tx) {
        let Some(workspace) = self.workspace_path() else { return };
        let form = &self.labels.label;
        let name = form.name.text.trim().to_owned();
        if !rules::valid_name(&name) {
            return self.fail(rules::NAME_INVALID);
        }
        let group = Some(form.group.clone()).filter(|group| group != NO_GROUP);
        let request = match &form.editing {
            Some(id) => {
                let change = LabelChange { name: Some(name), color: Some(form.color.clone()), group: Some(group) };
                request("PATCH", &format!("{workspace}/labels/{id}"), Body::json(&change))
            }
            None => {
                let team = Some(self.scope_or_first(&form.scope)).filter(|scope| scope != SHARED);
                let new = NewLabel { name, color: form.color.clone(), team, group };
                request("POST", &format!("{workspace}/labels"), Body::json(&new))
            }
        };
        let done = if form.editing.is_some() { t!("labels.label-saved") } else { t!("labels.label-created") };
        self.change(request, move |s, saved: Result<Label, Failure>, _| match saved {
            Ok(_) => {
                s.done(done);
                s.open_labels();
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    fn save_group(&mut self, _: &mut Tx) {
        let Some(workspace) = self.workspace_path() else { return };
        let form = &self.labels.group;
        let name = form.name.text.trim().to_owned();
        if !rules::valid_name(&name) {
            return self.fail(rules::NAME_INVALID);
        }
        let request = match &form.editing {
            Some(id) => {
                request("PATCH", &format!("{workspace}/label-groups/{id}"), Body::json(&LabelGroupChange { name }))
            }
            None => {
                let team = Some(self.scope_or_first(&form.scope)).filter(|scope| scope != SHARED);
                request("POST", &format!("{workspace}/label-groups"), Body::json(&NewLabelGroup { name, team }))
            }
        };
        self.change(request, |s, saved: Result<LabelGroup, Failure>, _| match saved {
            Ok(_) => {
                s.done(t!("labels.group-saved"));
                s.open_labels();
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    fn delete_label_or_group(&mut self, path: String, done: &'static str) {
        let Some(workspace) = self.workspace_path() else { return };
        self.change(
            request("DELETE", &format!("{workspace}/{path}"), Body::None),
            move |s, left: Result<Labels, Failure>, _| match left {
                Ok(left) => {
                    (s.labels.groups, s.labels.list) = (left.groups, left.labels);
                    s.done(done);
                    s.open_labels();
                }
                Err(failure) => s.fail(failure.message),
            },
        );
    }
}

impl Page<'_> {
    pub fn labels_page(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let book = &s.labels;
        let mut page = col();
        if let Some(error) = &book.error {
            page = page.child(label(error.clone(), UI, t.danger_text).wrap().role("alert").mb(16.0));
        }
        let mut scopes: Vec<(Option<String>, String)> = vec![(None, t!("labels.whole-workspace").to_owned())];
        scopes.extend(s.teams.list.iter().flatten().map(|team| (Some(team.id.clone()), team.name.clone())));
        for (at, (team, name)) in scopes.iter().enumerate() {
            let mine = |of: &Option<String>| of == team;
            let groups: Vec<&LabelGroup> = book.groups.iter().filter(|group| mine(&group.team)).collect();
            let labels: Vec<&Label> = book.list.iter().filter(|label| mine(&label.team)).collect();
            if groups.is_empty() && labels.is_empty() {
                continue;
            }
            let may = s.may_manage(team.as_deref());
            let rows = groups
                .iter()
                .map(|group| self.group_row(group, may))
                .chain(labels.iter().map(|label| self.label_row(label, may)));
            page =
                page.child(section(t, name, at == 0 && book.error.is_none())).child(card(t, rows.collect::<Vec<_>>()));
        }
        if book.list.is_empty() && book.groups.is_empty() {
            page = page.child(label(t!("labels.no-labels"), UI, t.text_secondary).key("no-labels"));
        }
        if s.label_scopes().is_empty() {
            let words = t!("labels.join-a-team");
            return page.child(label(words, UI, t.text_secondary).wrap().mt(24.0));
        }
        page.child(self.label_form()).child(self.group_form())
    }

    fn label_row(&self, label_: &Label, may: bool) -> El {
        let t = self.t;
        let group = self.s.labels.group_name(label_.group.as_deref());
        let mut line = row()
            .key(format!("label-{}", label_.id))
            .w_full()
            .min_h(44.0)
            .px(16.0)
            .gap(10.0)
            .center_y()
            .child(dot(&label_.color))
            .child(label(label_.name.clone(), UI_MEDIUM, t.text).truncate());
        if let Some(group) = group {
            line = line.child(label(t!("labels.in-group", group = group), MINI, t.text_secondary).truncate());
        }
        line = line.child(spacer());
        if !may {
            return line;
        }
        let (edit, delete) = (label_.id.clone(), label_.id.clone());
        line.child(
            small_button(t, t!("common.edit"), Tone::Ghost)
                .key(format!("label-edit-{}", label_.id))
                .label(t!("labels.edit-of", name = label_.name))
                .on_press(move |s: &mut State, tx: &mut Tx| s.edit_label(&edit, tx)),
        )
        .child(
            small_button(t, t!("common.delete"), Tone::Ghost)
                .key(format!("label-delete-{}", label_.id))
                .label(t!("labels.delete-of", name = label_.name))
                .on_press(move |s: &mut State| {
                    s.delete_label_or_group(format!("labels/{delete}"), t!("labels.label-deleted"))
                }),
        )
    }

    fn group_row(&self, group: &LabelGroup, may: bool) -> El {
        let t = self.t;
        let count = self.s.labels.list.iter().filter(|label| label.group.as_ref() == Some(&group.id)).count();
        let words = tn!("labels.group-count", count);
        let mut line = row()
            .key(format!("group-{}", group.id))
            .w_full()
            .min_h(44.0)
            .px(16.0)
            .gap(10.0)
            .center_y()
            .child(label(group.name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(words, MINI, t.text_secondary))
            .child(spacer());
        if !may {
            return line;
        }
        let (edit, delete) = (group.id.clone(), group.id.clone());
        line = line.child(
            small_button(t, t!("common.rename"), Tone::Ghost)
                .key(format!("group-edit-{}", group.id))
                .label(t!("labels.rename-of", name = group.name))
                .on_press(move |s: &mut State, tx: &mut Tx| s.edit_group(&edit, tx)),
        );
        line.child(
            small_button(t, t!("common.delete"), Tone::Ghost)
                .key(format!("group-delete-{}", group.id))
                .label(t!("labels.delete-of", name = group.name))
                .on_press(move |s: &mut State| {
                    s.delete_label_or_group(format!("label-groups/{delete}"), t!("labels.group-deleted"))
                }),
        )
    }

    fn label_form(&mut self) -> El {
        let (s, t, width) = (self.s, self.t, self.control_width());
        let form = &s.labels.label;
        let name = field(t, "label-name", t!("common.name"), &form.name)
            .w(width)
            .max_len(64)
            .autofill(Autofill::Off)
            .on_edit(|s: &mut State| &mut s.labels.label.name)
            .on_submit(State::save_label);
        let colors = rules::LABEL_COLORS.iter().zip(color_names()).map(|(hex, name)| SelectOption::new(*hex, name));
        let colors: Vec<SelectOption> = colors.collect();
        let color = self
            .select("label-color", t!("labels.color"), &colors, &form.color, false)
            .on_choose(|s: &mut State, hex: &str, _: &mut Tx| s.labels.label.color = hex.to_owned());
        let mut rows = vec![
            crate::ui::setting(t, t!("common.name"), "", name, self.narrow()),
            crate::ui::setting_with(
                row().gap(8.0).center_y().child(dot(&form.color)).child(label(t!("labels.color"), UI_MEDIUM, t.text)),
                select_look(t, color.build(&t.kit, self.layer)),
                self.narrow(),
            ),
        ];
        // A label stays where it was made.
        if form.editing.is_none() {
            let scope = self
                .select(
                    "label-scope",
                    t!("labels.belongs-to"),
                    &s.scope_options(),
                    &s.scope_or_first(&form.scope),
                    false,
                )
                .on_choose(|s: &mut State, scope: &str, _: &mut Tx| {
                    s.labels.label.scope = scope.to_owned();
                    s.labels.label.group = NO_GROUP.to_owned();
                });
            let help = t!("labels.scope-help");
            rows.push(crate::ui::setting(
                t,
                t!("labels.belongs-to"),
                help,
                select_look(t, scope.build(&t.kit, self.layer)),
                self.narrow(),
            ));
        }
        let chosen = if form.editing.is_some() { form.scope.clone() } else { s.scope_or_first(&form.scope) };
        let scope = Some(chosen.as_str()).filter(|scope| *scope != SHARED);
        let mut groups = vec![SelectOption::new(NO_GROUP, t!("labels.no-group"))];
        let fitting = s.labels.groups.iter().filter(|group| group.team.as_deref() == scope);
        groups.extend(fitting.map(|group| SelectOption::new(group.id.clone(), group.name.clone())));
        let group = self
            .select("label-group", t!("labels.group"), &groups, &form.group, false)
            .on_choose(|s: &mut State, group: &str, _: &mut Tx| s.labels.label.group = group.to_owned());
        let help = t!("labels.group-help");
        rows.push(crate::ui::setting(
            t,
            t!("labels.group"),
            help,
            select_look(t, group.build(&t.kit, self.layer)),
            self.narrow(),
        ));
        let editing = form.editing.is_some();
        let mut buttons = actions();
        if editing {
            let cancel = button(t, t!("common.cancel"), Tone::Ghost, true).key("label-cancel");
            buttons = buttons.child(cancel.on_press(|s: &mut State| s.open_labels()));
        }
        let save = if editing { t!("labels.save-label") } else { t!("labels.create-label") };
        let save = button(t, save, Tone::Primary, !s.busy).key("label-save");
        let save = if s.busy { save } else { save.on_press(State::save_label) };
        let title = if editing { t!("labels.edit-label") } else { t!("labels.new-label") };
        col().child(section(t, title, false)).child(card(t, rows)).child(buttons.child(save))
    }

    fn group_form(&mut self) -> El {
        let (s, t, width) = (self.s, self.t, self.control_width());
        let form = &s.labels.group;
        let name = field(t, "group-name", t!("labels.group-name"), &form.name)
            .w(width)
            .max_len(64)
            .autofill(Autofill::Off)
            .on_edit(|s: &mut State| &mut s.labels.group.name)
            .on_submit(State::save_group);
        let mut rows =
            vec![crate::ui::setting(t, t!("common.name"), t!("labels.group-name-help"), name, self.narrow())];
        if form.editing.is_none() {
            let scope = self
                .select(
                    "group-scope",
                    t!("labels.group-belongs-to"),
                    &s.scope_options(),
                    &s.scope_or_first(&form.scope),
                    false,
                )
                .on_choose(|s: &mut State, scope: &str, _: &mut Tx| s.labels.group.scope = scope.to_owned());
            rows.push(crate::ui::setting(
                t,
                t!("labels.belongs-to"),
                "",
                select_look(t, scope.build(&t.kit, self.layer)),
                self.narrow(),
            ));
        }
        let editing = form.editing.is_some();
        let mut buttons = actions();
        if editing {
            let cancel = button(t, t!("common.cancel"), Tone::Ghost, true).key("group-cancel");
            buttons = buttons.child(cancel.on_press(|s: &mut State| s.open_labels()));
        }
        let save = button(
            t,
            if editing { t!("labels.rename-group") } else { t!("labels.create-group") },
            Tone::Primary,
            !s.busy,
        )
        .key("group-save");
        let save = if s.busy { save } else { save.on_press(State::save_group) };
        col()
            .child(section(t, if editing { t!("labels.rename-group") } else { t!("labels.new-group") }, false))
            .child(card(t, rows))
            .child(buttons.child(save))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labeled(id: &str, group: Option<&str>) -> Label {
        Label { id: id.into(), team: None, group: group.map(Into::into), name: id.into(), color: "#eb5757".into() }
    }

    #[test]
    fn adding_a_label_takes_off_the_other_one_of_its_group() {
        let book = LabelBook {
            list: vec![labeled("bug", Some("kind")), labeled("feature", Some("kind")), labeled("ui", None)],
            ..LabelBook::default()
        };
        let held = vec!["bug".to_owned(), "ui".to_owned()];
        assert_eq!(add(&book, &held, "feature"), ["ui", "feature"]);
        assert_eq!(add(&book, &held, "bug"), ["ui", "bug"]);
        assert_eq!(add(&book, &["bug".to_owned()], "ui"), ["bug", "ui"]);
        assert_eq!(color("#eb5757"), Color::srgb(0xeb5757));
    }
}
