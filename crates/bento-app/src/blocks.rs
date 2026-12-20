//! The description of an issue, edited one block at a time: what one writes only touches that block, and is
//! merged with what others wrote meanwhile (ADR-0005).

use bento_api::{Issue, IssueChange};
use bento_collab::blocks;
use rune::{El, TextEdit, Tx, col, row};
use rune_kit::Markdown;

use crate::icons;
use crate::state::State;
use crate::theme::{MINI, Theme, UI};
use crate::ui::{Tone, icon_button, label, long_field, small_button};

const EDITOR: &str = "block-editor";
const NEW: &str = "edit-new";

/// A block being written.
pub struct Editing {
    /// Its place in `base`; the number of blocks for a new one at the end.
    at: usize,
    /// The description it was opened from, and its version.
    base: String,
    version: i64,
    draft: TextEdit,
    sending: bool,
    /// They closed it from the keyboard: the focus goes back to its button.
    by_key: bool,
    /// The place and the text of the block they went to while this one was on its way.
    then: Option<(usize, String)>,
    error: Option<String>,
}

/// The description with another text for one of its blocks. Nothing left of it removes it.
fn rewritten(base: &str, at: usize, text: &str) -> String {
    let all = blocks(base);
    let text = text.trim_end().trim_start_matches(['\r', '\n']);
    let (before, rest) = all.split_at(at.min(all.len()));
    let before = before.concat();
    match rest.split_first() {
        None if text.is_empty() => base.to_owned(),
        None if before.trim().is_empty() => text.to_owned(),
        None => format!("{}\n\n{text}", before.trim_end()),
        Some((_, after)) if text.is_empty() => format!("{before}{}", after.concat()),
        Some((old, after)) => {
            let blank = old.get(old.trim_end().len()..).unwrap_or_default();
            format!("{before}{text}{blank}{}", after.concat())
        }
    }
}

impl State {
    /// Opens a block, after the one that is open is saved. No text: a new one at the end.
    fn edit_block(&mut self, at: usize, text: &str, tx: &mut Tx) {
        self.save_block(false, tx);
        if let Some(open) = &mut self.detail.editing {
            open.then = Some((at, text.to_owned()));
            return;
        }
        let Some(issue) = self.detail.issue() else { return };
        let (Some(base), Some(version)) = (issue.description.clone(), issue.description_version) else { return };
        let all = blocks(&base);
        // It may have moved: what others wrote came with the last answer.
        let places = all.iter().enumerate().filter(|(_, block)| **block == text).map(|(place, _)| place);
        let place = if text.is_empty() { Some(all.len()) } else { places.min_by_key(|place| place.abs_diff(at)) };
        let Some(at) = place else { return };
        self.detail.editing = Some(Editing {
            at,
            base,
            version,
            draft: TextEdit::new(text.trim_end().to_owned()),
            sending: false,
            by_key: false,
            then: None,
            error: None,
        });
        tx.focus_when_shown(EDITOR, false);
    }

    pub fn save_block(&mut self, by_key: bool, tx: &mut Tx) {
        let Some(open) = self.detail.editing.as_mut().filter(|open| !open.sending) else { return };
        open.by_key = by_key;
        let text = rewritten(&open.base, open.at, &open.draft.text);
        if text == open.base {
            return self.close_block(tx);
        }
        open.sending = true;
        open.error = None;
        let description_version = Some(open.version);
        self.save(&IssueChange { description: Some(text), description_version, ..IssueChange::default() });
    }

    /// The block is saved, or there was nothing to save.
    pub fn close_block(&mut self, tx: &mut Tx) {
        let Some(closed) = self.detail.editing.take() else { return };
        if let Some((at, text)) = closed.then {
            return self.edit_block(at, &text, tx);
        }
        if closed.by_key {
            let text = self.detail.issue().and_then(|issue| issue.description.as_deref()).unwrap_or_default();
            let left = blocks(text).get(closed.at).is_some_and(|block| !block.trim().is_empty());
            let button = if left { format!("edit-{}", closed.at) } else { NEW.to_owned() };
            tx.focus_when_shown(button, true);
        }
    }

    /// The server refused it: the text stays in the field.
    pub fn reopen_block(&mut self, error: String) {
        if let Some(open) = &mut self.detail.editing {
            open.sending = false;
            open.then = None;
            open.error = Some(error);
        }
    }
}

fn markdown(t: &Theme, key: &str, text: &str) -> El {
    Markdown::new(text)
        .key(format!("{key}-markdown"))
        .html_as_text(true)
        .on_link_tx(|s: &mut State, url, tx| {
            if tx.open_url(url).is_err() {
                s.fail(format!("This link cannot be opened: {url}"));
            }
        })
        .build(&t.kit)
}

pub fn view(s: &State, t: &Theme, issue: &Issue, editable: bool) -> El {
    let text = issue.description.as_deref().unwrap_or_default();
    let page = col().key("issue-description").gap(12.0);
    if !editable {
        return page.child(if text.trim().is_empty() {
            label("No description.", UI, t.text_secondary)
        } else {
            markdown(t, "description", text)
        });
    }
    let open = s.detail.editing.as_ref();
    let all = blocks(open.map_or(text, |open| &open.base));
    let shown = all.iter().enumerate().filter(|(_, block)| !block.trim().is_empty());
    let mut page = page.children(shown.map(|(at, block)| match open.filter(|open| open.at == at) {
        Some(open) => editor(t, open),
        None => closed(t, at, block),
    }));
    if let Some(open) = open.filter(|open| open.at >= all.len()) {
        page = page.child(editor(t, open));
    }
    let name = if text.trim().is_empty() { "Add a description" } else { "Add a block" };
    let add = small_button(t, name, Tone::Ghost).key(NEW).self_start();
    page.child(add.on_press(|s: &mut State, tx: &mut Tx| s.edit_block(usize::MAX, "", tx)))
}

/// A block to read, and the button that opens it. The text itself is not pressed: its links, its selection and
/// what a screen reader says of it stay as they are.
fn closed(t: &Theme, at: usize, block: &str) -> El {
    let start: String = block.trim().chars().take(40).collect();
    let text = block.to_owned();
    let edit = icon_button(t, &icons::EDIT, &format!("Edit block: {}", start.replace('\n', " ")))
        .key(format!("edit-{at}"))
        .hover_fill(t.tertiary_hover)
        .on_press(move |s: &mut State, tx: &mut Tx| s.edit_block(at, &text, tx));
    let key = format!("block-{at}");
    let text = markdown(t, &key, block);
    row()
        .key(format!("block-row-{at}"))
        .w_full()
        .gap(4.0)
        .items_start()
        .child(col().key(key).grow(1.0).min_w(0.0).child(text))
        .child(edit)
}

fn editor(t: &Theme, open: &Editing) -> El {
    let page = col().key("block-open").w_full().gap(4.0);
    if open.sending {
        return page.child(markdown(t, "block-sent", &open.draft.text)).child(label("Saving…", MINI, t.text_secondary));
    }
    let field = long_field(t, EDITOR, "Block, in Markdown", &open.draft)
        .w_full()
        .min_h(64.0)
        .description("Control and Return, or leaving the field, saves. Escape cancels.")
        .on_edit_opt(|s: &mut State| s.detail.editing.as_mut().map(|open| &mut open.draft))
        .on_submit(|s: &mut State, tx: &mut Tx| s.save_block(true, tx))
        .on_focus_change(|s: &mut State, on, tx: &mut Tx| {
            if !on {
                s.save_block(false, tx);
            }
        });
    let page = page
        // Before the field loses the focus, which would save it.
        .on_escape(|s: &mut State, tx: &mut Tx| {
            if let Some(open) = &mut s.detail.editing {
                open.by_key = true;
                s.close_block(tx);
            }
        })
        .child(field);
    let hint = "Markdown · Ctrl+Enter saves · Esc cancels";
    let page = page.child(label(hint, MINI, t.text_secondary).wrap().a11y_hidden());
    match &open.error {
        Some(error) => page.child(label(error.clone(), UI, t.danger_text).wrap().key("block-error").role("alert")),
        None => page,
    }
}

#[cfg(test)]
mod tests {
    use super::rewritten;

    #[test]
    fn one_block_is_rewritten_in_its_place() {
        let base = "# Plan\n\nWhy.\n\n\nThe end.\n";
        assert_eq!(rewritten(base, 1, "Why not.\n"), "# Plan\n\nWhy not.\n\n\nThe end.\n");
        assert_eq!(rewritten(base, 1, "One.\n\nTwo."), "# Plan\n\nOne.\n\nTwo.\n\n\nThe end.\n");
        assert_eq!(rewritten(base, 1, " \n"), "# Plan\n\nThe end.\n");
        assert_eq!(rewritten(base, 2, "The end."), base);
        assert_eq!(rewritten(base, 3, "More."), "# Plan\n\nWhy.\n\n\nThe end.\n\nMore.");
        assert_eq!(rewritten(base, 3, ""), base);
        assert_eq!(rewritten("", 0, "First."), "First.");
    }
}
