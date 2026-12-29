//! What must be true for the open issue to be done: one line each, that people write and agents are judged by (#302).

use bento_api::{Criterion, CriterionDraft, rules};
use rune::{Autofill, El, Key, KeyEvent, TextEdit, Tx, col, el, row, text_input};

use crate::blocks::markdown;
use crate::client::{Body, Failure};
use crate::icons;
use crate::recurring::pressable;
use crate::state::{State, request};
use crate::theme::{MINI, SECTION, Theme, UI, radius};
use crate::ui::{Tone, icon_button, label, small_button};

const FIELD: &str = "criterion-field";
const ADD: &str = "add-criterion";

#[derive(Default)]
pub struct Criteria {
    /// `None` until the server answers.
    pub list: Option<Vec<Criterion>>,
    /// The one being written: its id, or none for a new one at the end.
    form: Option<Option<String>>,
    typed: TextEdit,
}

/// The items of the task lists of a Markdown text that fit as criteria, their boxes ticked or not.
pub fn tasks(text: &str) -> Vec<String> {
    let mut code = false;
    let items = text.lines().filter_map(|line| {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            code = !code;
        }
        let item = line.strip_prefix(['-', '*', '+']).filter(|_| !code)?.trim_start();
        let item = ["[ ]", "[x]", "[X]"].iter().find_map(|tick| item.strip_prefix(tick))?.trim();
        rules::valid_criterion(item).then(|| item.to_owned())
    });
    items.take(rules::CRITERIA_MAX).collect()
}

impl State {
    pub fn load_criteria(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let (path, id) = (format!("{workspace}/issues/{}/criteria", issue.id), issue.id.clone());
        self.get(&path, move |s, list: Result<Vec<Criterion>, Failure>, _| {
            s.show_criteria(&id, list);
        });
    }

    /// Whether they are shown.
    fn show_criteria(&mut self, id: &str, list: Result<Vec<Criterion>, Failure>) -> bool {
        if self.detail.issue().is_none_or(|issue| issue.id != id) {
            return false;
        }
        match list {
            Ok(list) => {
                self.detail.criteria.list = Some(list);
                true
            }
            Err(failure) => {
                self.fail(failure.message);
                false
            }
        }
    }

    pub(crate) fn criterion_drafts(&self) -> Vec<CriterionDraft> {
        let list = self.detail.criteria.list.iter().flatten();
        list.map(|c| CriterionDraft { id: Some(c.id.clone()), text: c.text.clone() }).collect()
    }

    /// Sends the whole list, one at a time: `then` runs once it is saved.
    pub(crate) fn save_criteria(
        &mut self,
        list: &[CriterionDraft],
        then: impl FnOnce(&mut Self, &mut Tx) + Send + 'static,
    ) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let (path, id) = (format!("{workspace}/issues/{}/criteria", issue.id), issue.id.clone());
        self.change(request("PUT", &path, Body::json(&list)), move |s, saved: Result<Vec<Criterion>, Failure>, tx| {
            if s.show_criteria(&id, saved) {
                s.notice = None;
                then(s, tx);
            }
        });
    }

    fn write_criterion(&mut self, id: Option<String>, text: String, tx: &mut Tx) {
        self.detail.criteria.typed = TextEdit::new(text);
        self.detail.criteria.form = Some(id);
        tx.focus_when_shown(FIELD, true);
    }

    fn close_criterion(&mut self, tx: &mut Tx) {
        let back = match self.detail.criteria.form.take().flatten() {
            Some(id) => format!("edit-criterion-{id}"),
            None => ADD.to_owned(),
        };
        tx.focus_when_shown(back, true);
    }

    /// Return in the field. After a new one, the field stays for the next.
    fn submit_criterion(&mut self, tx: &mut Tx) {
        let Some(form) = self.detail.criteria.form.clone().filter(|_| !self.busy) else { return };
        let text = self.detail.criteria.typed.text.trim().to_owned();
        if text.is_empty() {
            return self.close_criterion(tx);
        }
        let mut list = self.criterion_drafts();
        match &form {
            Some(id) => match list.iter_mut().find(|draft| draft.id.as_ref() == Some(id)) {
                Some(draft) => draft.text.clone_from(&text),
                // Someone removed it meanwhile: what was typed is kept as a new one.
                None => list.push(CriterionDraft { id: None, text: text.clone() }),
            },
            None => list.push(CriterionDraft { id: None, text: text.clone() }),
        }
        if !rules::valid_criterion(&text) || list.len() > rules::CRITERIA_MAX {
            return self.fail(rules::CRITERIA_INVALID);
        }
        self.save_criteria(&list, move |s, tx| match form {
            Some(_) => s.close_criterion(tx),
            // What is typed since stays, and Escape closed it for good.
            None if s.detail.criteria.form.is_some() && s.detail.criteria.typed.text.trim() == text => {
                s.write_criterion(None, String::new(), tx);
            }
            None => {}
        });
    }

    fn move_criterion(&mut self, id: &str, down: bool) {
        let mut list = self.criterion_drafts();
        let Some(at) = list.iter().position(|draft| draft.id.as_deref() == Some(id)) else { return };
        let to = if down { at.checked_add(1).filter(|to| *to < list.len()) } else { at.checked_sub(1) };
        let Some(to) = to else { return };
        list.swap(at, to);
        // Its buttons were off meanwhile. At an end, the way it came from is the only one left.
        let end = if down { to.saturating_add(1) == list.len() } else { to == 0 };
        let back = format!("{}-criterion-{id}", if down == end { "up" } else { "down" });
        self.save_criteria(&list, |_, tx| tx.focus_when_shown(back, true));
    }

    fn remove_criterion(&mut self, id: &str) {
        let mut list = self.criterion_drafts();
        list.retain(|draft| draft.id.as_deref() != Some(id));
        self.save_criteria(&list, |_, tx| tx.focus_when_shown(ADD, true));
    }

    fn take_tasks(&mut self) {
        let text = self.detail.issue().and_then(|issue| issue.description.as_deref()).unwrap_or_default();
        let list: Vec<_> = tasks(text).into_iter().map(|text| CriterionDraft { id: None, text }).collect();
        self.save_criteria(&list, |_, tx| tx.focus_when_shown(ADD, true));
    }
}

fn field(t: &Theme, typed: &TextEdit) -> El {
    let field = text_input(typed, UI)
        .single_line()
        .key(FIELD)
        .label(t!("criteria.field"))
        .w_full()
        .py(2.5)
        .max_len(rules::CRITERION_MAX)
        .autofill(Autofill::Off)
        .color(t.text)
        .caret_color(t.accent)
        .placeholder(t!("criteria.placeholder"), t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.detail.criteria.typed)
        .on_submit(|s: &mut State, tx: &mut Tx| s.submit_criterion(tx))
        .on_input_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let escape = event.key == Key::Escape;
            if escape {
                s.close_criterion(tx);
            }
            escape
        });
    let boxed =
        row().h(32.0).px(8.0).radius(radius::CONTROL).border(1.0, t.border).focus_within_ring(1.0, -1.0, t.accent);
    boxed.center_y().child(field)
}

fn line(s: &State, t: &Theme, criterion: &Criterion, (first, last): (bool, bool), editable: bool) -> El {
    let id = &criterion.id;
    let text = markdown(s, t, &format!("criterion-text-{id}"), &criterion.text);
    let line = row()
        .key(format!("criterion-{id}"))
        .role("listitem")
        .w_full()
        .min_h(32.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .radius(radius::CONTROL)
        .hover_group()
        .hover_fill(t.translucent)
        .child(el().size(4.0, 4.0).radius(2.0).fill(t.text_tertiary).mr(8.0).a11y_hidden())
        .child(col().grow(1.0).min_w(0.0).py(4.0).child(text));
    if !editable {
        return line;
    }
    let text = &criterion.text;
    let button = |icon, name: String, key: &str| {
        icon_button(t, icon, &name)
            .key(format!("{key}-criterion-{id}"))
            .size(24.0, 24.0)
            .hover_fill(t.tertiary_hover)
            .group_opacity(0.0, 1.0)
    };
    let [up, down, off, edit] = [(); 4].map(|()| id.clone());
    let typed = text.clone();
    line.child(pressable(
        button(&icons::CHEVRON_UP, t!("criteria.move-up", text = text), "up"),
        s.busy || first,
        move |b| b.on_press(move |s: &mut State| s.move_criterion(&up, false)),
    ))
    .child(pressable(
        button(&icons::CHEVRON_DOWN, t!("criteria.move-down", text = text), "down"),
        s.busy || last,
        move |b| b.on_press(move |s: &mut State| s.move_criterion(&down, true)),
    ))
    .child(pressable(button(&icons::EDIT, t!("criteria.edit", text = text), "edit"), s.busy, move |b| {
        b.on_press(move |s: &mut State, tx: &mut Tx| s.write_criterion(Some(edit.clone()), typed.clone(), tx))
    }))
    .child(pressable(button(&icons::CLOSE, t!("criteria.remove", text = text), "remove"), s.busy, move |b| {
        b.on_press(move |s: &mut State| s.remove_criterion(&off))
    }))
}

/// Under the description. Nothing for who may only read an issue without any. The heading is there while they load, so
/// that what is under it does not move.
pub fn view(s: &State, t: &Theme, description: &str, editable: bool) -> Option<El> {
    let page = &s.detail.criteria;
    let list = page.list.as_deref().unwrap_or_default();
    if list.is_empty() && !editable {
        return None;
    }
    let mut heading =
        row().gap(8.0).center_y().child(label(t!("criteria.done-when"), SECTION, t.title).role("heading").level(2));
    if !list.is_empty() {
        heading = heading.child(label(list.len().to_string(), MINI, t.text_secondary));
    }
    if editable && list.len() < rules::CRITERIA_MAX {
        let add = icon_button(t, &icons::PLUS, t!("criteria.add")).key(ADD).hover_fill(t.tertiary_hover);
        // The whole list is sent: not before it is known.
        let add = pressable(add, page.list.is_none(), |b| {
            b.on_press(|s: &mut State, tx: &mut Tx| s.write_criterion(None, String::new(), tx))
        });
        heading = heading.child(el().grow(1.0)).child(add);
    }
    let mut section = col().key("criteria-section").w_full().gap(8.0).child(heading);
    let form = page.form.as_ref().filter(|_| editable);
    if !list.is_empty() {
        let last = list.len().saturating_sub(1);
        let lines = list.iter().enumerate().map(|(at, criterion)| {
            if form.is_some_and(|open| open.as_ref() == Some(&criterion.id)) {
                field(t, &page.typed)
            } else {
                line(s, t, criterion, (at == 0, at == last), editable)
            }
        });
        section =
            section.child(col().key("criteria").gap(2.0).role("list").label(t!("criteria.done-when")).children(lines));
    }
    // A new one, or one that someone removed while it was reworded.
    if form.is_some_and(|open| !list.iter().any(|criterion| open.as_ref() == Some(&criterion.id))) {
        section = section.child(field(t, &page.typed));
    }
    let found = tasks(description).len();
    if editable && page.list.is_some() && list.is_empty() && found > 0 {
        let take = small_button(t, &tn!("criteria.take-tasks", found), Tone::Ghost).key("take-tasks");
        section = section.child(row().child(pressable(take, s.busy, |b| b.on_press(State::take_tasks))));
    }
    Some(section)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_task_list_is_found_in_a_text() {
        let text = "Intro\n- [ ] It saves\n  * [x] It says so\n- plain\n- [ ]\n```\n- [ ] code\n```\n1. [ ] no";
        assert_eq!(super::tasks(text), ["It saves", "It says so"]);
        assert_eq!(super::tasks(&"- [ ] a\n".repeat(30)).len(), 20);
    }
}
