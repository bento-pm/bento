//! References in Markdown. `ENG-123` links to its issue; `@Ada Lovelace` names a member, its source kept as typed.
//! Both complete while typed: `@` and a name, or a team's key and a dash, in a description or a comment.

use bento_api::IssuePage;
use rune::{El, Key, KeyEvent, Tx, col, row};

use crate::client::Failure;
use crate::comments::Draft;
use crate::palette::encode;
use crate::state::State;
use crate::theme::{MINI, Theme, UI, radius};
use crate::ui::label;

const SHOWN: usize = 6;

/// Who can be named: a member's id and name.
pub type Names<'a> = [(&'a str, &'a str)];

/// `text` with each identifier of a team in `keys` made a link to its issue in `workspace`, and each `@` and a name in
/// `names` a link to their page, outside code and links.
pub fn linked(text: &str, workspace: &str, keys: &[String], names: &Names) -> String {
    if keys.is_empty() && names.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let marker = line.trim_start().get(..3).filter(|start| matches!(*start, "```" | "~~~"));
        match (fence, marker) {
            (None, Some(start)) => fence = Some(start),
            (Some(open), Some(start)) if open == start => fence = None,
            _ if fence.is_none() => {
                out.push_str(&linked_line(line, workspace, keys, names));
                continue;
            }
            _ => {}
        }
        out.push_str(line);
    }
    out
}

fn linked_line(line: &str, workspace: &str, keys: &[String], names: &Names) -> String {
    let mut out = String::with_capacity(line.len());
    let (mut code, mut at) = (false, 0);
    while let Some(c) = line.get(at..).and_then(|rest| rest.chars().next()) {
        if c == '`' {
            code = !code;
        }
        let before = line.get(..at).and_then(|done| done.chars().next_back());
        let starts = !code && before.is_none_or(|b| !(b.is_alphanumeric() || matches!(b, '-' | '/' | '[' | '_' | '@')));
        let rest = line.get(at..).unwrap_or_default();
        if starts && let Some((id, name)) = mention(rest, names) {
            out.push_str(&format!("[@{}](/{workspace}/people/{id})", name.replace(['[', ']'], "")));
            at = at.saturating_add(name.len()).saturating_add(1);
            continue;
        }
        if starts && let Some(found) = identifier(rest, keys) {
            out.push_str(&format!("[{found}](/{workspace}/issue/{found})"));
            at = at.saturating_add(found.len());
            continue;
        }
        out.push(c);
        at = at.saturating_add(c.len_utf8());
    }
    out
}

/// The member whose name follows `@` at the start of `rest`, the longest if several do.
fn mention<'a>(rest: &str, names: &Names<'a>) -> Option<(&'a str, &'a str)> {
    let after = rest.strip_prefix('@')?;
    let ends =
        |name: &str| after.get(name.len()..).and_then(|tail| tail.chars().next()).is_none_or(|c| !c.is_alphanumeric());
    let fits = names.iter().filter(|(_, name)| !name.is_empty() && after.starts_with(name) && ends(name));
    fits.max_by_key(|(_, name)| name.len()).copied()
}

/// `ENG-123` at the start of `rest`, for a team key in `keys`, not followed by a letter or digit.
fn identifier<'a>(rest: &'a str, keys: &[String]) -> Option<&'a str> {
    let (key, after) = rest.split_once('-')?;
    if !keys.iter().any(|known| known == key) {
        return None;
    }
    let digits = after.len().saturating_sub(after.trim_start_matches(|c: char| c.is_ascii_digit()).len());
    let end = key.len().checked_add(1)?.checked_add(digits)?;
    let next = rest.get(end..).and_then(|tail| tail.chars().next());
    (digits > 0 && next.is_none_or(|c| !c.is_alphanumeric())).then(|| rest.get(..end)).flatten()
}

/// What is being typed at the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Typing {
    /// After `@`: part of a name.
    Person(String),
    /// A team's key and a dash, maybe digits: `ENG-1`.
    Issue(String),
}

/// The word that ends at `caret`, where it starts, and what it is. `None` in code or after a letter.
pub fn typing(text: &str, caret: usize) -> Option<(usize, Typing)> {
    let before = text.get(..caret)?;
    let rest = before.trim_end_matches(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '@')).len();
    let word = before.len().saturating_sub(rest);
    let start = caret.checked_sub(word)?;
    let word = before.get(start..)?;
    let open = before.get(..start).and_then(|head| head.chars().next_back());
    if open.is_some_and(|c| !(c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'')))
        || before.matches('`').count() % 2 == 1
    {
        return None;
    }
    if let Some(name) = word.strip_prefix('@') {
        return (!name.contains('@')).then(|| (start, Typing::Person(name.to_owned())));
    }
    let (key, number) = word.split_once('-')?;
    let shaped = !key.is_empty()
        && key.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && key.chars().all(|c| c.is_ascii_alphanumeric())
        && number.chars().all(|c| c.is_ascii_digit());
    shaped.then(|| (start, Typing::Issue(word.to_ascii_uppercase())))
}

/// The text field something is typed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    Block,
    Comment(Draft),
}

/// One choice: what the list shows, and what replaces the typed word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub name: String,
    pub detail: String,
    pub insert: String,
}

/// The list open under a field.
#[derive(Clone, Debug)]
pub struct Suggest {
    pub field: Field,
    start: usize,
    typed: Typing,
    pub choices: Vec<Choice>,
    pub at: usize,
}

impl State {
    fn field_mut(&mut self, field: &Field) -> Option<&mut rune::TextEdit> {
        match field {
            Field::Block => self.detail.editing.as_mut().map(|open| &mut open.draft),
            Field::Comment(draft) => crate::comments::draft_mut(self, draft),
        }
    }

    /// Looks at the word at the caret of `field`, and opens, follows or closes the list.
    pub fn suggest(&mut self, field: Field) {
        let found = self.field_mut(&field).and_then(|edit| typing(&edit.text, edit.focus));
        let Some((start, typed)) = found else {
            self.detail.suggest = None;
            return;
        };
        let choices = match &typed {
            Typing::Person(name) => self.people_named(name),
            Typing::Issue(text) => {
                self.find_issues(text.clone());
                // The last list stays while the server looks.
                self.detail
                    .suggest
                    .as_ref()
                    .filter(|open| open.field == field)
                    .map(|open| open.choices.clone())
                    .unwrap_or_default()
            }
        };
        self.detail.suggest = Some(Suggest { field, start, typed, choices, at: 0 });
    }

    fn people_named(&self, typed: &str) -> Vec<Choice> {
        let typed = typed.to_lowercase();
        let matches = |name: &str| name.to_lowercase().split_whitespace().any(|word| word.starts_with(&typed));
        let people = self.issues.people().into_iter().filter(|person| typed.is_empty() || matches(&person.name));
        people
            .take(SHOWN)
            .map(|person| Choice {
                name: person.name.clone(),
                detail: String::new(),
                insert: format!("@{} ", person.name),
            })
            .collect()
    }

    fn find_issues(&mut self, text: String) {
        let Some(workspace) = self.workspace_path() else { return };
        let path = format!("{workspace}/search?q={}", encode(&text));
        self.get(&path, move |s, page: Result<IssuePage, Failure>, _| {
            let Some(open) = s.detail.suggest.as_mut().filter(|open| open.typed == Typing::Issue(text.clone())) else {
                return;
            };
            let issues = page.map(|page| page.issues).unwrap_or_default();
            open.choices = issues
                .into_iter()
                .filter(|issue| issue.identifier.starts_with(&text))
                .take(SHOWN)
                .map(|issue| Choice {
                    insert: format!("{} ", issue.identifier),
                    name: issue.identifier,
                    detail: issue.title,
                })
                .collect();
            open.at = 0;
        });
    }

    /// Puts the chosen one in place of the typed word.
    pub fn pick(&mut self, n: usize, tx: &mut Tx) {
        let Some(open) = self.detail.suggest.take() else { return };
        let Some(choice) = open.choices.get(n) else { return };
        let Some(edit) = self.field_mut(&open.field) else { return };
        let caret = edit.focus.min(edit.text.len());
        if open.start > caret || !edit.text.is_char_boundary(open.start) {
            return;
        }
        edit.set_selection(open.start, caret);
        edit.insert(&choice.insert);
        if open.field == Field::Block {
            self.write_block(tx);
        }
    }

    /// Up and down move in the list, Return or Tab picks, Escape closes it. True when the key was for it.
    pub fn suggest_key(&mut self, field: &Field, key: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(open) = self.detail.suggest.as_mut().filter(|open| open.field == *field && !open.choices.is_empty())
        else {
            return false;
        };
        let last = open.choices.len().saturating_sub(1);
        match key.key {
            Key::Down => open.at = if open.at >= last { 0 } else { open.at.saturating_add(1) },
            Key::Up => open.at = if open.at == 0 { last } else { open.at.saturating_sub(1) },
            Key::Enter | Key::Tab if key.mods == rune::Mods::default() => {
                let at = open.at;
                self.pick(at, tx);
            }
            Key::Escape => self.detail.suggest = None,
            _ => return false,
        }
        true
    }
}

/// The list under `field`, when one is open there.
pub fn list(s: &State, t: &Theme, field: &Field) -> Option<El> {
    let open = s.detail.suggest.as_ref().filter(|open| open.field == *field && !open.choices.is_empty())?;
    let lines = open.choices.iter().enumerate().map(|(n, choice)| {
        let chosen = n == open.at;
        let mut line = row()
            .key(format!("suggest-{n}"))
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(radius::CONTROL)
            .role("option")
            .checked(chosen)
            .label(if choice.detail.is_empty() {
                choice.name.clone()
            } else {
                format!("{}, {}", choice.name, choice.detail)
            })
            .hover_fill(t.tertiary_hover)
            .on_press(move |s: &mut State, tx: &mut Tx| s.pick(n, tx))
            .child(label(choice.name.clone(), UI, t.text));
        if chosen {
            line = line.fill(t.tertiary_hover);
        }
        if !choice.detail.is_empty() {
            line = line.child(label(choice.detail.clone(), MINI, t.text_secondary).truncate().grow(1.0).min_w(0.0));
        }
        line
    });
    Some(
        col()
            .key("suggest")
            .w_full()
            .max_w(420.0)
            .py(4.0)
            .role("listbox")
            .label(t!("refs.suggestions"))
            .children(lines),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_link_to_their_issue_outside_code_and_links() {
        let keys = ["ENG".to_owned()];
        let at = |text: &str| linked(text, "w", &keys, &[]);
        assert_eq!(at("See ENG-12, then ENG-3."), "See [ENG-12](/w/issue/ENG-12), then [ENG-3](/w/issue/ENG-3).");
        assert_eq!(
            at("`ENG-12` and [ENG-1](x) and /ENG-1 and XENG-1 and ENG-1a"),
            "`ENG-12` and [ENG-1](x) and /ENG-1 and XENG-1 and ENG-1a"
        );
        assert_eq!(at("OPS-1 is not ours"), "OPS-1 is not ours");
        assert_eq!(at("```\nENG-1\n```\nENG-2"), "```\nENG-1\n```\n[ENG-2](/w/issue/ENG-2)");
    }

    #[test]
    fn a_known_name_after_at_is_a_mention() {
        let names = [("m1", "Ada"), ("m2", "Ada Lovelace")];
        let at = |text: &str| linked(text, "w", &[], &names);
        assert_eq!(at("Ask @Ada Lovelace, or @Ada."), "Ask [@Ada Lovelace](/w/people/m2), or [@Ada](/w/people/m1).");
        assert_eq!(at("@Adam and me@Ada and `@Ada` and @Bob"), "@Adam and me@Ada and `@Ada` and @Bob");
    }

    #[test]
    fn the_word_at_the_caret_says_what_to_suggest() {
        let at = |text: &str| typing(text, text.len());
        assert_eq!(at("Ask @ad"), Some((4, Typing::Person("ad".into()))));
        assert_eq!(at("@"), Some((0, Typing::Person(String::new()))));
        assert_eq!(at("Fixed in eng-1"), Some((9, Typing::Issue("ENG-1".into()))));
        assert_eq!(at("See (ENG-"), Some((5, Typing::Issue("ENG-".into()))));
        for none in ["mail me@x", "a well-known", "`@ad", "ENG-1a", "plain"] {
            assert_eq!(at(none), None, "{none}");
        }
    }
}
