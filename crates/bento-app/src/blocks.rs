//! The description of an issue or a project, edited one block at a time: what one types goes at once to
//! the others, and what they type shows there (ADR-0005).

use bento_collab::{Document, Passage, Place, blocks};
use rune::time::UNIX_EPOCH;
use rune::{Cursor, El, KeyEvent, TextEdit, Tx, col, row};
use rune_kit::Markdown;

use crate::documents::Shared;
use crate::icons;
use crate::presence::{highlights, people, writers};
use crate::refs::{Field, MENTION, linked};
use crate::route::Route;
use crate::state::State;
use crate::theme::{BODY, CODE, Theme, UI};
use crate::ui::{bare_field, icon_button, label};

const EDITOR: &str = "block-editor";
const NEW: &str = "edit-new";
/// In characters. What is written at once has to go in one message of the server.
const LENGTH_MAX: usize = 200_000;

/// A block being written. What is typed goes at once in the document everyone shares.
pub struct Editing {
    pub draft: TextEdit,
    passage: Passage,
    /// The server does not take it any more: it is only there to be copied.
    pub lost: bool,
}

impl Editing {
    /// Holds the caret, or both ends of the selection, while others write: what they put beside it is not selected.
    pub fn hold(&self, document: &Document) -> [Place; 2] {
        let start = self.passage.range().start;
        let (from, to) = self.draft.range();
        [self.draft.anchor, self.draft.focus].map(|at| document.hold(start.saturating_add(at), from == to || at == to))
    }

    /// Shows what others wrote.
    pub fn follow(&mut self, document: &Document, carets: &[Place; 2]) {
        let start = self.passage.range().start;
        self.draft.amend_text(self.passage.text());
        let [anchor, focus] = carets.each_ref().map(|place| document.find(place).saturating_sub(start));
        if (self.draft.anchor, self.draft.focus) != (anchor, focus) {
            self.draft.set_selection(anchor, focus);
        }
        self.forget();
    }

    /// An input method is putting a word together.
    pub fn composing(&self) -> bool {
        self.draft.is_composing()
    }

    /// The field would undo what others wrote: the document remembers instead.
    fn forget(&mut self) {
        self.draft.clear_history();
    }
}

impl State {
    /// Opens a block, in place of the one that is open. No text: a new one at the end.
    fn edit_block(&mut self, at: usize, text: &str, tx: &mut Tx) {
        self.close_block(false, tx);
        let shared = self.described().and_then(|(name, _)| self.documents.get(&name));
        let Some(shared) = shared.filter(|shared| shared.ready) else {
            return self.fail("The description cannot be changed until the connection is back.");
        };
        let all = shared.document.markdown();
        let mut end = 0usize;
        let places = blocks(&all).into_iter().enumerate().filter_map(|(place, block)| {
            let start = end;
            end = end.saturating_add(block.len());
            (block == text).then_some((place, start))
        });
        // It may have moved since it was drawn.
        let start = match text {
            "" => Some(all.len()),
            _ => places.min_by_key(|(place, _)| place.abs_diff(at)).map(|(_, start)| start),
        };
        let Some(start) = start else { return };
        let text = text.trim_end();
        match shared.document.passage(start..start.saturating_add(text.len())) {
            Ok(passage) => {
                self.detail.editing = Some(Editing { draft: TextEdit::new(text.to_owned()), passage, lost: false });
                tx.focus_when_shown(EDITOR, false);
            }
            Err(e) => self.fail(format!("This block cannot be changed: {e}.")),
        }
    }

    pub(crate) fn write_block(&mut self, tx: &mut Tx) {
        let Some(open) = &mut self.detail.editing else { return };
        let now = tx.wall_time().duration_since(UNIX_EPOCH).unwrap_or_default();
        open.passage.write(&open.draft.text, open.draft.focus, u64::try_from(now.as_millis()).unwrap_or(u64::MAX));
        open.forget();
        let updates = open.passage.take_updates();
        self.wrote(updates);
    }

    /// Undoes what was typed in the block, and nothing others wrote.
    fn undo_block(&mut self, redo: bool) {
        let Some(open) = self.detail.editing.as_mut().filter(|open| !open.lost) else { return };
        open.draft.cancel_composition();
        let Some(caret) = open.passage.undo(redo) else { return };
        open.draft.amend_text(open.passage.text());
        open.draft.set_caret(caret);
        open.forget();
        let updates = open.passage.take_updates();
        self.wrote(updates);
    }

    /// `by_key`: the focus goes back to its button.
    pub fn close_block(&mut self, by_key: bool, tx: &mut Tx) {
        let Some(open) = self.detail.editing.take().filter(|open| !open.lost) else { return };
        open.passage.close();
        self.wrote(open.passage.take_updates());
        if by_key {
            let text = self.described().map(|(_, text)| text).unwrap_or_default();
            let at = blocks(text.get(..open.passage.range().start).unwrap_or_default()).len();
            let left = !open.passage.text().trim().is_empty();
            tx.focus_when_shown(if left { format!("edit-{at}") } else { NEW.to_owned() }, true);
        }
    }
}

/// Markdown as it reads. A ```mermaid fence draws its diagram, ```math and ```latex their formula, and a
/// fence in a known language its colored code; any other fence shows as code.
/// `ENG-123` links to its issue, and a mention shows who it is.
pub fn markdown(s: &State, t: &Theme, key: &str, text: &str) -> El {
    let workspace = s.account().and_then(|account| account.current()).map(|w| w.url_key.clone()).unwrap_or_default();
    let keys: Vec<String> = s.teams.list.iter().flatten().map(|team| team.key.clone()).collect();
    let issues = Route::Issue { workspace, identifier: String::new() }.url();
    let people = s.issues.people();
    let named: Vec<(&str, &str)> = people.iter().map(|person| (person.id.as_str(), person.name.as_str())).collect();
    let text = linked(text, issues.trim_end_matches('/'), &keys, &named);
    let names: Vec<(String, String)> =
        people.iter().map(|person| (format!("{MENTION}{}", person.id), person.name.clone())).collect();
    Markdown::new(&text)
        .key(format!("{key}-markdown"))
        .html_as_text(true)
        .link_help(move |url| {
            let name = names.iter().find(|(link, _)| link == url).map(|(_, name)| name.clone());
            url.starts_with(MENTION).then(|| name.unwrap_or_else(|| "Someone who left".to_owned()))
        })
        .on_link_tx(|s: &mut State, url, tx| {
            if url.starts_with(MENTION) {
                return;
            }
            if url.starts_with('/') {
                return s.go(Route::parse(url), tx);
            }
            if tx.open_url(url).is_err() {
                s.fail(format!("This link cannot be opened: {url}"));
            }
        })
        .build(&t.kit)
}

/// The description of an issue or a project; `name` is the one the live connection gives it.
pub fn view(s: &State, t: &Theme, name: &str, text: &str, editable: bool) -> El {
    let page = col().key("issue-description").gap(12.0);
    if !editable {
        return page.child(if text.trim().is_empty() {
            label("No description.", UI, t.text_secondary)
        } else {
            markdown(s, t, "description", text)
        });
    }
    let shared = s.documents.get(name);
    // `from` blocks and `start` bytes come before this part.
    let shown = |part: &str, from: usize, mut start: usize| -> Vec<El> {
        let mut rows = Vec::new();
        for (at, block) in blocks(part).into_iter().enumerate() {
            let end = start.saturating_add(block.len());
            if !block.trim().is_empty() {
                let at = from.saturating_add(at);
                // At the end of the text, no block follows for who is there.
                let last = end.saturating_add(usize::from(end == text.len()));
                let here = shared.map(|shared| writers(shared, start, last)).unwrap_or_default();
                let here = people(s, t, &format!("block-{at}-people"), &here, "writing here", false);
                rows.push(closed(s, t, at, block, here));
            }
            start = end;
        }
        rows
    };
    let page = match &s.detail.editing {
        Some(open) => {
            let range = open.passage.range();
            let before = text.get(..range.start).unwrap_or_default();
            let after = text.get(range.end..).unwrap_or_default().trim_start_matches(['\r', '\n']);
            // As they are numbered once it is closed, so that a press on one still finds it.
            let from = blocks(text.get(..range.end).unwrap_or_default()).len();
            let start = text.len().saturating_sub(after.len());
            let here = shared.map(|shared| writers(shared, range.start, range.end.saturating_add(1)));
            let here = people(s, t, "block-people", &here.unwrap_or_default(), "writing here", true);
            page.children(shown(before, 0, 0))
                .child(editor(s, t, open, shared, here))
                .children(shown(after, from, start))
        }
        None => page.children(shown(text, 0, 0)),
    };
    // Empty, the place of the text says so; otherwise a line under it continues it, shown on hover.
    let empty = text.trim().is_empty();
    let (name, words) = if empty { ("Add description", "Add description…") } else { ("Write more", "Write more…") };
    let words = label(words, BODY, t.text_tertiary);
    let add = row()
        .key(NEW)
        .w_full()
        .min_h(if empty { 32.0 } else { 28.0 })
        .px(8.0)
        .center_y()
        .radius(6.0)
        .role("button")
        .label(name)
        .cursor(Cursor::Text)
        .hover_group()
        .hover_fill(t.translucent)
        .focus_ring(1.0, -1.0, t.accent)
        .child(if empty { words } else { words.group_opacity(0.0, 1.0) });
    page.child(add.on_press(|s: &mut State, tx: &mut Tx| s.edit_block(usize::MAX, "", tx)))
}

/// A block to read: a press in it opens it, as in Linear. Its links still open, and its pencil, shown on hover,
/// is how the keyboard and screen readers open it.
fn closed(s: &State, t: &Theme, at: usize, block: &str, here: Option<El>) -> El {
    let start: String = block.trim().chars().take(40).collect();
    let text = block.to_owned();
    let opened = text.clone();
    let edit = icon_button(t, &icons::EDIT, &format!("Edit block: {}", start.replace('\n', " ")))
        .key(format!("edit-{at}"))
        .size(24.0, 24.0)
        .hover_fill(t.tertiary_hover)
        .group_opacity(0.0, 1.0)
        .on_press(move |s: &mut State, tx: &mut Tx| s.edit_block(at, &text, tx));
    let key = format!("block-{at}");
    let text = markdown(s, t, &key, block);
    row()
        .key(format!("block-row-{at}"))
        .w_full()
        .px(8.0)
        .py(2.0)
        .gap(4.0)
        .items_start()
        .radius(6.0)
        .cursor(Cursor::Text)
        .hover_group()
        .hover_fill(t.translucent)
        .on_press(move |s: &mut State, tx: &mut Tx| s.edit_block(at, &opened, tx))
        .child(col().key(key).grow(1.0).min_w(0.0).child(text))
        .children(here.map(|people| people.h(24.0)))
        .child(edit)
}

fn editor(s: &State, t: &Theme, open: &Editing, shared: Option<&Shared>, here: Option<El>) -> El {
    let connected = shared.is_some_and(|shared| shared.open);
    let start = open.passage.range().start;
    let marks = shared.map(|shared| highlights(shared, start, &open.draft.text)).unwrap_or_default();
    let code = fenced(&open.draft.text);
    let field = bare_field(t, EDITOR, "Block, in Markdown", &open.draft);
    // Code is written in the code font: Inter would draw `-->` as an arrow.
    let field = if code { field.font(CODE) } else { field };
    let field = field
        .w_full()
        .min_h(24.0)
        .max_len(LENGTH_MAX)
        .read_only(open.lost)
        .text_highlights(marks)
        .description("Saved as you type. Escape, or Control and Return, closes it.")
        .on_edit_opt(|s: &mut State| s.detail.editing.as_mut().map(|open| &mut open.draft))
        .on_input_change(|s: &mut State, tx: &mut Tx| {
            s.write_block(tx);
            s.suggest(Field::Block);
        })
        .on_submit(|s: &mut State, tx: &mut Tx| s.close_block(true, tx))
        .on_focus_change(|s: &mut State, on, tx: &mut Tx| {
            // What could not be saved stays until they leave the page.
            if !on && s.detail.editing.as_ref().is_some_and(|open| !open.lost) {
                s.close_block(false, tx);
            }
        });
    let problem = match (open.lost, connected) {
        (true, _) => "This was not saved, and the description cannot be changed here any more. Copy what you need.",
        (false, false) => "The connection is lost. What you write is saved when it is back.",
        (false, true) => "",
    };
    // In place of the block, a light box: what is written shows as it will read.
    col()
        .key("block-open")
        .w_full()
        .gap(4.0)
        .px(8.0)
        .py(6.0)
        .radius(6.0)
        .fill(t.translucent)
        .focus_within_ring(1.0, -1.0, t.accent)
        .on_key_preview(|s: &mut State, key: &KeyEvent, tx: &mut Tx| {
            if s.suggest_key(&Field::Block, key, tx) {
                return true;
            }
            let redo = match key.edit_command() {
                Some('z') => key.mods.shift,
                Some('y') => true,
                _ => return false,
            };
            s.undo_block(redo);
            true
        })
        .on_escape(|s: &mut State, tx: &mut Tx| s.close_block(true, tx))
        .child(field)
        .children(crate::refs::list(s, t, &Field::Block))
        .children(code.then(|| markdown(s, t, "block-preview", &open.draft.text)))
        .child(label(problem, UI, t.danger_text).key("block-problem").wrap().role("status"))
        .children(here)
}

/// A block of code, a diagram or math: what it draws shows under its source while it is written.
fn fenced(block: &str) -> bool {
    let block = block.trim_start();
    block.starts_with("```") || block.starts_with("~~~")
}
