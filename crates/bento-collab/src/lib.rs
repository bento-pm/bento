//! Markdown text that several people edit at once (ADR-0005). Compiles to wasm: the server and
//! the clients run this same code.

mod mentions;
mod passage;

use std::ops::Range;

pub use mentions::{Names, mention, mentioned, replace};
pub use passage::{Passage, Place};
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{Doc, GetString, OffsetKind, Options, ReadTxn, StateVector, Text, TextRef, Transact, Update};

const ROOT: &str = "markdown";

#[derive(Debug, thiserror::Error)]
pub enum CollabError {
    #[error("not a valid document update")]
    Decode(#[from] yrs::encoding::read::Error),
    #[error("the update cannot be applied")]
    Apply(#[from] yrs::error::UpdateError),
    #[error("the update follows another one that is not there")]
    Missing,
    #[error("the document is being changed")]
    Busy,
}

/// A clone is the same document, not a copy of it.
#[derive(Clone)]
pub struct Document {
    doc: Doc,
    text: TextRef,
}

impl Default for Document {
    fn default() -> Self {
        let doc = Doc::with_options(Options { offset_kind: OffsetKind::Bytes, ..Options::default() });
        let text = doc.get_or_insert_text(ROOT);
        Self { doc, text }
    }
}

impl Document {
    /// Rebuilds a document from updates, in any order.
    pub fn from_updates<'a>(updates: impl IntoIterator<Item = &'a [u8]>) -> Result<Self, CollabError> {
        let doc = Self::default();
        for update in updates {
            doc.apply(update)?;
        }
        Ok(doc)
    }

    /// Merges a change made elsewhere. Applying it twice changes nothing.
    pub fn apply(&self, update: &[u8]) -> Result<(), CollabError> {
        let update = Update::decode_v1(update)?;
        Ok(self.doc.transact_mut().apply_update(update)?)
    }

    /// Like `apply`, but refuses what cannot be merged yet. Says whether it brought anything.
    pub fn take(&self, update: &[u8]) -> Result<bool, CollabError> {
        let update = Update::decode_v1(update)?;
        let mut txn = self.doc.transact_mut();
        let before = txn.snapshot();
        txn.apply_update(update)?;
        if txn.has_missing_updates() {
            return Err(CollabError::Missing);
        }
        Ok(txn.snapshot() != before)
    }

    pub fn markdown(&self) -> String {
        self.text.get_string(&self.doc.transact())
    }

    /// What this copy holds, for the other side to compute what is missing.
    pub fn version(&self) -> Vec<u8> {
        self.doc.transact().state_vector().encode_v1()
    }

    /// Everything the copy at `version` lacks.
    pub fn since(&self, version: &[u8]) -> Result<Vec<u8>, CollabError> {
        let version = StateVector::decode_v1(version)?;
        Ok(self.doc.transact().encode_state_as_update_v1(&version))
    }

    /// Whether both copies hold the same changes.
    pub fn same_as(&self, other: &Self) -> bool {
        self.doc.transact().snapshot() == other.doc.transact().snapshot()
    }

    /// The whole document.
    pub fn encode(&self) -> Vec<u8> {
        self.doc.transact().encode_state_as_update_v1(&StateVector::default())
    }

    /// Turns the text into `new` and returns the update to send. Only what differs in each block is
    /// rewritten, so call it on the version `new` was written from: what others changed since
    /// is then merged and not undone.
    pub fn set_markdown(&self, new: &str) -> Vec<u8> {
        let old = self.markdown();
        let mut txn = self.doc.transact_mut();
        // The last one first: what comes before it does not move.
        for (range, text) in replacements(&old, new).into_iter().rev() {
            let old = old.get(range.clone()).unwrap_or("");
            let start = common_prefix(old, text);
            let (old_rest, new_rest) = (old.get(start..).unwrap_or(""), text.get(start..).unwrap_or(""));
            let end = common_suffix(old_rest, new_rest);
            let removed = old_rest.len().saturating_sub(end);
            let inserted = new_rest.get(..new_rest.len().saturating_sub(end)).unwrap_or("");
            let at = offset(range.start.saturating_add(start));
            if removed > 0 {
                self.text.remove_range(&mut txn, at, offset(removed));
            }
            if !inserted.is_empty() {
                self.text.insert(&mut txn, at, inserted);
            }
        }
        txn.encode_update_v1()
    }
}

/// Several updates in one.
pub fn merge(updates: &[Vec<u8>]) -> Result<Vec<u8>, CollabError> {
    Ok(yrs::merge_updates_v1(updates)?)
}

/// Cuts Markdown where blank lines separate it. Fenced code stays in one piece, and what is indented stays
/// with the line it belongs to, such as the second paragraph of an item. Each block keeps the
/// blank lines after it: end to end, they are the text.
pub fn blocks(markdown: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let (mut start, mut at) = (0, 0usize);
    let mut fence = None;
    let mut after_blank = false;
    for line in markdown.split_inclusive('\n') {
        let text = line.trim();
        if after_blank && !text.is_empty() && !line.starts_with([' ', '\t']) {
            blocks.extend(markdown.get(start..at));
            start = at;
        }
        fence = match fence {
            Some((mark, length)) if closes(text, mark, length) => None,
            None => opens(text),
            open => open,
        };
        after_blank = fence.is_none() && text.is_empty();
        at = at.saturating_add(line.len());
    }
    blocks.extend(markdown.get(start..).filter(|last| !last.is_empty()));
    blocks
}

fn opens(line: &str) -> Option<(char, usize)> {
    let mark = line.chars().next().filter(|mark| matches!(mark, '`' | '~'))?;
    let length = line.chars().take_while(|c| *c == mark).count();
    // Three marks and more further on the line: code inside a sentence.
    let inline = mark == '`' && line.trim_start_matches(mark).contains(mark);
    (length >= 3 && !inline).then_some((mark, length))
}

fn closes(line: &str, mark: char, length: usize) -> bool {
    line.chars().all(|c| c == mark) && line.chars().count() >= length
}

/// Above it, comparing every block with every other one is too slow: what differs is one piece.
const COMPARED: usize = 1_000_000;

/// The parts of `old` to replace to get `new`, in order, each with its new text.
fn replacements<'a>(old: &str, new: &'a str) -> Vec<(Range<usize>, &'a str)> {
    let (old_blocks, new_blocks) = (blocks(old), blocks(new));
    let (from, to) = (starts(&old_blocks), starts(&new_blocks));
    let mut parts = Vec::new();
    let mut replace = |olds: Range<usize>, news: Range<usize>| {
        let place = |starts: &[usize], blocks: &Range<usize>| {
            starts.get(blocks.start).copied().unwrap_or(0)..starts.get(blocks.end).copied().unwrap_or(0)
        };
        parts.push((place(&from, &olds), new.get(place(&to, &news)).unwrap_or("")));
    };
    for (olds, news) in changed(&old_blocks, &new_blocks) {
        if olds.len() == news.len() {
            olds.zip(news).for_each(|(a, b)| replace(a..a.saturating_add(1), b..b.saturating_add(1)));
        } else {
            replace(olds, news);
        }
    }
    parts
}

/// Where each block starts, then where the last one ends.
fn starts(blocks: &[&str]) -> Vec<usize> {
    let ends = blocks.iter().scan(0usize, |at, block| {
        *at = at.saturating_add(block.len());
        Some(*at)
    });
    std::iter::once(0).chain(ends).collect()
}

/// The runs of blocks that are not in both, around the longest series of blocks that are.
fn changed(old: &[&str], new: &[&str]) -> Vec<(Range<usize>, Range<usize>)> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (old.get(head..).unwrap_or_default(), new.get(head..).unwrap_or_default());
    let tail = old.iter().rev().zip(new.iter().rev()).take_while(|(a, b)| a == b).count();
    let (rows, columns) = (old.len().saturating_sub(tail), new.len().saturating_sub(tail));
    let shift = |run: Range<usize>| run.start.saturating_add(head)..run.end.saturating_add(head);
    if rows == 0 && columns == 0 {
        return Vec::new();
    }
    if rows.saturating_mul(columns) > COMPARED {
        return vec![(shift(0..rows), shift(0..columns))];
    }

    // How many blocks are in both from here to the end, for each pair of places.
    let width = columns.saturating_add(1);
    let cell = |row: usize, column: usize| row.saturating_mul(width).saturating_add(column);
    let mut common = vec![0u32; cell(rows.saturating_add(1), 0)];
    let both = |common: &[u32], row, column| common.get(cell(row, column)).copied().unwrap_or(0);
    for row in (0..rows).rev() {
        for column in (0..columns).rev() {
            let (below, right) = (row.saturating_add(1), column.saturating_add(1));
            let best = if old.get(row) == new.get(column) {
                both(&common, below, right).saturating_add(1)
            } else {
                both(&common, below, column).max(both(&common, row, right))
            };
            if let Some(place) = common.get_mut(cell(row, column)) {
                *place = best;
            }
        }
    }

    let mut runs = Vec::new();
    let (mut row, mut column) = (0usize, 0usize);
    let (mut old_start, mut new_start) = (0, 0);
    while row < rows || column < columns {
        if row < rows && column < columns && old.get(row) == new.get(column) {
            if old_start < row || new_start < column {
                runs.push((shift(old_start..row), shift(new_start..column)));
            }
            (row, column) = (row.saturating_add(1), column.saturating_add(1));
            (old_start, new_start) = (row, column);
        } else if column >= columns
            || (row < rows
                && both(&common, row.saturating_add(1), column) >= both(&common, row, column.saturating_add(1)))
        {
            row = row.saturating_add(1);
        } else {
            column = column.saturating_add(1);
        }
    }
    if old_start < rows || new_start < columns {
        runs.push((shift(old_start..rows), shift(new_start..columns)));
    }
    runs
}

#[expect(clippy::expect_used, reason = "yrs addresses text with u32, a 4 GiB text cannot get in")]
fn offset(n: usize) -> u32 {
    u32::try_from(n).expect("text under 4 GiB")
}

/// Bytes, cut on a character.
fn common_prefix(a: &str, b: &str) -> usize {
    a.chars().zip(b.chars()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum()
}

fn common_suffix(a: &str, b: &str) -> usize {
    a.chars().rev().zip(b.chars().rev()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy_of(doc: &Document) -> Document {
        Document::from_updates([doc.encode().as_slice()]).unwrap()
    }

    #[test]
    fn two_people_editing_at_once_end_with_the_same_text() {
        let alice = Document::default();
        alice.set_markdown("# Plan\n\nShip it.\n");
        let bob = copy_of(&alice);

        let from_alice = alice.set_markdown("# Plan B\n\nShip it.\n");
        let from_bob = bob.set_markdown("# Plan\n\nShip it on Monday.\n");
        bob.apply(&from_alice).unwrap();
        alice.apply(&from_bob).unwrap();

        assert_eq!(alice.markdown(), "# Plan B\n\nShip it on Monday.\n");
        assert_eq!(bob.markdown(), alice.markdown());
    }

    #[test]
    fn updates_merge_out_of_order_and_more_than_once() {
        let doc = Document::default();
        let first = doc.set_markdown("one");
        let second = doc.set_markdown("one two");
        let other = Document::from_updates([&second[..], &first, &second]).unwrap();
        assert_eq!(other.markdown(), "one two");
    }

    #[test]
    fn only_what_is_missing_is_sent() {
        let doc = Document::default();
        doc.set_markdown(&"long text ".repeat(1000));
        let other = copy_of(&doc);
        doc.set_markdown(&format!("{}!", doc.markdown()));
        let missing = doc.since(&other.version()).unwrap();
        assert!(missing.len() < 100, "{} bytes", missing.len());
        other.apply(&missing).unwrap();
        assert_eq!(other.markdown(), doc.markdown());
    }

    #[test]
    fn edits_around_wide_characters() {
        let doc = Document::default();
        for text in ["é🦀x", "è🦀x", "è🦀🦀x", "🦀", "", "日本"] {
            doc.set_markdown(text);
            assert_eq!(doc.markdown(), text);
            assert_eq!(copy_of(&doc).markdown(), text);
        }
    }

    #[test]
    fn blocks_are_cut_at_blank_lines_outside_code() {
        let text = "\n# Plan\nintro\n\n\n- a\n- b\n\n```rust\nfn a() {}\n\n~~~\n```\nafter\n\n~~~~\n~~~\n\nstill code";
        let cut = blocks(text);
        assert_eq!(cut.concat(), text);
        assert_eq!(cut[1..4], ["# Plan\nintro\n\n\n", "- a\n- b\n\n", "```rust\nfn a() {}\n\n~~~\n```\nafter\n\n"]);
        assert_eq!(cut.len(), 5);
        assert_eq!(blocks("```a``` b\n\nc"), ["```a``` b\n\n", "c"]);
        assert_eq!(blocks("- a\n\n  more\n\n- b"), ["- a\n\n  more\n\n", "- b"]);
        assert!(blocks("").is_empty());
    }

    #[test]
    fn a_text_changed_at_both_ends_leaves_the_middle_to_the_others() {
        let read = "# Plan\n\nWhy.\n\nShip it.\n\nThe end.\n";
        let alice = Document::default();
        alice.set_markdown(read);
        let agent = copy_of(&alice);
        alice.set_markdown("# Plan\n\nWhy not.\n\nShip it on Monday.\n\nThe end.\n");
        // A block added, one removed, and two others changed around.
        let update = agent.set_markdown("# Plan B\n\nFirst.\n\nWhy.\n\nShip it.\n\nThe very end.\n");
        alice.apply(&update).unwrap();
        assert_eq!(alice.markdown(), "# Plan B\n\nFirst.\n\nWhy not.\n\nShip it on Monday.\n\nThe very end.\n");
    }

    #[test]
    fn any_text_turns_into_any_other() {
        // Every text of up to 5 blocks among 3.
        let all: Vec<String> = (0..=5u32)
            .flat_map(|length| (0..3usize.pow(length)).map(move |n| (n, length)))
            .map(|(n, length)| (0..length).map(|at| ["a\n\n", "b é\n\n", "b è\n\n"][n / 3usize.pow(at) % 3]).collect())
            .collect();
        for (old, new) in all.iter().step_by(7).flat_map(|old| all.iter().map(move |new| (old, new))) {
            let doc = Document::default();
            doc.set_markdown(old);
            doc.set_markdown(new);
            assert_eq!(doc.markdown(), *new, "from {old:?}");
        }
        let many = |word: &str| (0..1500).map(|n| format!("{word} {n}\n\n")).collect::<String>();
        let doc = Document::default();
        doc.set_markdown(&many("one"));
        doc.set_markdown(&many("two"));
        assert_eq!(doc.markdown(), many("two"));
    }

    #[test]
    fn copies_are_the_same_once_they_hold_the_same_changes() {
        let doc = Document::default();
        let updates: Vec<_> = ["abc", "abcd", "ad", "d", "xd", ""].map(|text| doc.set_markdown(text)).into();
        let copy = Document::default();
        assert!(!copy.same_as(&doc));
        for update in updates.iter().rev().chain(&updates) {
            copy.apply(update).unwrap();
        }
        assert!(copy.same_as(&doc) && doc.same_as(&copy));
        let copy = Document::from_updates([merge(&updates).unwrap().as_slice()]).unwrap();
        assert!(copy.same_as(&doc) && copy_of(&doc).same_as(&copy));
        doc.set_markdown("z");
        assert!(!copy.same_as(&doc));
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(Document::default().apply(b"not an update").is_err());
    }

    #[test]
    fn an_update_is_taken_once_and_not_before_the_one_it_follows() {
        let doc = Document::default();
        let (first, second) = (doc.set_markdown("One"), doc.set_markdown("One two"));
        let removal = doc.set_markdown("two");
        let copy = Document::default();
        assert!(copy.take(&first).unwrap());
        assert!(!copy.take(&first).unwrap());
        assert!(copy.take(&second).unwrap() && copy.take(&removal).unwrap() && !copy.take(&removal).unwrap());
        assert_eq!(copy.markdown(), "two");
        assert!(matches!(Document::default().take(&second), Err(CollabError::Missing)));
        assert!(Document::default().take(b"not an update").is_err());
    }
}
