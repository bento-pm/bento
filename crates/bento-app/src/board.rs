//! The issues of a list as a board: a column for each group, a card for each issue.

use std::rc::Rc;

use bento_api::{Issue, IssueChange};
use rune::{DragPayload, El, Key, KeyEvent, PayloadHover, PayloadHoverPhase, PointerEvent, ScrollSpec, Tx, col, row};

use crate::client::{Body, Failure};
use crate::issues::{GroupBy, Trait};
use crate::list::{mark, priority_icon};
use crate::state::{State, request};
use crate::theme::{MINI, Theme, UI, UI_MEDIUM};
use crate::ui::{label, link};

const COLUMN: f32 = 280.0;

/// What a card carries while it is dragged: the id of its issue.
struct Card(String);

/// The columns, each with the trait its issues have, in the order of the list.
pub fn columns(s: &State) -> Vec<(Option<Trait>, Vec<Rc<Issue>>)> {
    let list = &s.issues;
    let mut columns: Vec<(Option<Trait>, Vec<Rc<Issue>>)> = Vec::new();
    for row in &list.rows {
        match &row.content {
            crate::issues::Content::Group { of, .. } => columns.push((Some(of.clone()), Vec::new())),
            crate::issues::Content::Issue(at) => {
                let Some(issue) = list.shared(*at) else { continue };
                match columns.last_mut() {
                    Some((_, cards)) => cards.push(issue),
                    None => columns.push((None, vec![issue])),
                }
            }
        }
    }
    // By status, the states of the team without issues are columns too: something may move there.
    if let (GroupBy::State, Some(team)) = (list.group, s.listed_team()) {
        let mut all = Vec::new();
        for state in list.states_of(&team.id).iter().filter(|state| list.shows_state(state)) {
            let of = Trait::State { category: state.category, name: state.name.clone(), color: state.color.clone() };
            let at = columns.iter().position(|(known, _)| known.as_ref().map(Trait::key) == Some(of.key()));
            all.push(match at {
                Some(at) => columns.remove(at),
                None => (Some(of), Vec::new()),
            });
        }
        all.append(&mut columns);
        return all;
    }
    columns
}

impl State {
    /// Moves an issue to a column, at once: it takes the trait of the column, and goes back if the server refuses.
    pub fn move_issue(&mut self, id: &str, to: &Trait) -> bool {
        let Some(workspace) = self.workspace_path() else { return false };
        let Some(issue) = self.issues.all_issues().find(|issue| issue.id == id).cloned() else { return false };
        let Some(change) = self.issues.change_to(&issue, to) else { return false };
        let mut moved = issue.clone();
        moved.state = change.state.clone().unwrap_or(moved.state);
        moved.priority = change.priority.unwrap_or(moved.priority);
        moved.assignee = change.assignee.clone().unwrap_or(moved.assignee);
        self.issues.merge(moved);
        self.refresh_issues();
        let path = format!("{workspace}/issues/{id}");
        self.change(request("PATCH", &path, Body::json(&change)), move |s, saved: Result<Issue, Failure>, _| {
            match saved {
                Ok(saved) => s.issues.merge(saved),
                Err(failure) => {
                    s.issues.merge(issue);
                    s.fail(failure.message);
                }
            }
            s.refresh_issues();
        });
        true
    }

    /// From the keyboard: to the column before or after its own. The card keeps the focus.
    fn step_issue(&mut self, id: &str, after: bool, tx: &mut Tx) {
        let columns = columns(self);
        let Some(at) = columns.iter().position(|(_, cards)| cards.iter().any(|issue| issue.id == id)) else { return };
        let to = if after { at.checked_add(1) } else { at.checked_sub(1) };
        if let Some(Some(of)) = to.and_then(|to| columns.get(to)).map(|(of, _)| of.clone())
            && self.move_issue(id, &of)
        {
            tx.focus_when_shown_in(format!("column-{}", of.key()), format!("card-{id}"), true);
        }
    }
}

fn card(s: &State, t: &Theme, issue: &Issue, column: &str) -> El {
    let list = &s.issues;
    let id = issue.id.clone();
    let mut top = row().gap(8.0).center_y().child(label(issue.identifier.clone(), MINI, t.text_secondary).grow(1.0));
    if let Some(member) = &issue.assignee {
        top = top.child(mark(t, list, &s.images, &Trait::Assignee(Some(member.clone()))));
    }
    let mut bottom = row().gap(6.0).center_y().flex_wrap();
    if issue.priority != bento_api::Priority::None {
        bottom = bottom.child(priority_icon(t, issue.priority));
    }
    for held in issue.labels.iter().filter_map(|id| s.labels.get(id)).take(2) {
        bottom = bottom.child(crate::labels::chip(t, held).max_w(120.0).a11y_hidden());
    }
    let title = label(issue.title.clone(), UI_MEDIUM, t.text).wrap().max_lines(3);
    let (dragged, moved) = (id.clone(), id.clone());
    let card = col()
        .key(format!("card-{}", issue.id))
        .w_full()
        .px(12.0)
        .py(12.0)
        .gap(8.0)
        .radius(8.0)
        .fill(t.raised)
        .border(1.0, t.border)
        .hover_border(t.border_solid_hover)
        .focus_ring(1.0, 0.0, t.accent)
        .label(format!("{} {}, in {column}", issue.identifier, issue.title))
        .help("Alt and the left or right arrow move it to the next column")
        .child(top)
        .child(title)
        .child(bottom)
        .on_drag_payload(move |_: &State| Some(DragPayload::new(Card(dragged.clone()))))
        .drag_preview_label(issue.identifier.clone())
        .on_key(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let after = match event.key {
                Key::Left => false,
                Key::Right => true,
                _ => return false,
            };
            if !event.mods.alt {
                return false;
            }
            s.step_issue(&moved, after, tx);
            true
        });
    let card = match s.issue_route(issue) {
        Some(route) => link(card, route),
        None => card,
    };
    col().w_full().role("listitem").child(card)
}

pub fn view(s: &State, t: &Theme) -> El {
    let list = &s.issues;
    let mut board =
        row().key("board").grow(1.0).min_h(0.0).w_full().gap(12.0).px(12.0).py(12.0).items_start().scroll_x();
    for (of, cards) in columns(s) {
        let name = of.as_ref().map_or_else(|| "All issues".to_owned(), |of| list.name_of(of));
        let key = of.as_ref().map_or_else(|| "all".to_owned(), Trait::key);
        let mut head = row().h(32.0).px(4.0).gap(8.0).center_y();
        if let Some(of) = &of {
            head = head.child(mark(t, list, &s.images, of));
        }
        head = head.child(label(name.clone(), UI_MEDIUM, t.text)).child(label(
            cards.len().to_string(),
            UI,
            t.text_secondary,
        ));
        let lines = cards.iter().map(|issue| card(s, t, issue, &name));
        let lines = col().w_full().gap(8.0).children(lines);
        let hovered = list.drop_on.as_deref() == Some(key.as_str());
        let mut column = col()
            .key(format!("column-{key}"))
            .w(COLUMN)
            .h_full()
            .min_h(0.0)
            .gap(4.0)
            .px(4.0)
            .py(4.0)
            .radius(10.0)
            .fill(if hovered { t.tertiary_hover } else { t.sub })
            .role("list")
            .label(format!("{name}, {} issues", cards.len()))
            .child(head)
            .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(lines));
        if let Some(of) = of {
            let (over, entered) = (key.clone(), of.clone());
            column = column
                .on_payload_hover(move |s: &mut State, hover: &PayloadHover, _: &mut Tx| {
                    s.issues.drop_on = match hover.phase() {
                        PayloadHoverPhase::Leave => None,
                        _ => Some(over.clone()),
                    };
                })
                .on_payload_drop_as(move |s: &mut State, card: &Card, _: PointerEvent, _: &mut Tx| {
                    s.issues.drop_on = None;
                    s.move_issue(&card.0, &entered);
                });
        }
        board = board.child(column);
    }
    board
}

/// What dropping it in another column changes, or None when it is already there.
pub fn change(issue: &Issue, to: &Trait, state: Option<String>) -> Option<IssueChange> {
    let change = match to {
        Trait::State { .. } => {
            IssueChange { state: Some(state?).filter(|id| *id != issue.state), ..Default::default() }
        }
        Trait::Priority(priority) => {
            IssueChange { priority: Some(*priority).filter(|p| *p != issue.priority), ..Default::default() }
        }
        Trait::Assignee(member) => {
            IssueChange { assignee: Some(member.clone()).filter(|m| *m != issue.assignee), ..Default::default() }
        }
    };
    (change != IssueChange::default()).then_some(change)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issues::tests::issue;
    use bento_api::{Priority, StateCategory};

    #[test]
    fn a_card_takes_what_its_new_column_has() {
        let one = issue("1", "eng-todo", Priority::None);
        let doing = Trait::State { category: StateCategory::Started, name: "Doing".into(), color: String::new() };
        let to_doing = change(&one, &doing, Some("eng-doing".into())).unwrap();
        assert_eq!(to_doing.state.as_deref(), Some("eng-doing"));
        assert_eq!(change(&one, &doing, Some("eng-todo".into())), None, "already there");
        assert_eq!(change(&one, &doing, None), None, "no such state in its team");
        assert_eq!(change(&one, &Trait::Priority(Priority::High), None).unwrap().priority, Some(Priority::High));
        let nobody = change(&Issue { assignee: Some("m1".into()), ..one }, &Trait::Assignee(None), None).unwrap();
        assert_eq!(nobody.assignee, Some(None));
    }
}
