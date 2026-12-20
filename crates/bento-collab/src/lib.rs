//! Markdown text that several people edit at once (ADR-0005). Compiles to wasm: the server and
//! the clients run this same code.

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
}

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

    /// The whole document.
    pub fn encode(&self) -> Vec<u8> {
        self.doc.transact().encode_state_as_update_v1(&StateVector::default())
    }

    /// Turns the text into `new` and returns the update to send. Only the part that differs is
    /// rewritten, so call it on the version `new` was written from: what others changed since
    /// is then merged and not undone.
    pub fn set_markdown(&self, new: &str) -> Vec<u8> {
        let old = self.markdown();
        let start = common_prefix(&old, new);
        let (old_rest, new_rest) = (old.get(start..).unwrap_or(""), new.get(start..).unwrap_or(""));
        let end = common_suffix(old_rest, new_rest);
        let removed = old_rest.len().saturating_sub(end);
        let inserted = new_rest.get(..new_rest.len().saturating_sub(end)).unwrap_or("");

        let mut txn = self.doc.transact_mut();
        let at = offset(start);
        if removed > 0 {
            self.text.remove_range(&mut txn, at, offset(removed));
        }
        if !inserted.is_empty() {
            self.text.insert(&mut txn, at, inserted);
        }
        txn.encode_update_v1()
    }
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
    fn garbage_is_an_error() {
        assert!(Document::default().apply(b"not an update").is_err());
    }
}
