use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use yrs::branch::{Branch, BranchPtr};
use yrs::undo::{Options, UndoManager};
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{Assoc, IndexedSequence, StickyIndex, Text, Transact, TransactionMut, UpdateEvent};

use crate::{CollabError, Document, common_prefix, common_suffix, offset};

/// What this copy writes, as opposed to what it receives.
const HERE: &str = "here";
/// A pause this long, in milliseconds, starts another step to undo.
const PAUSE: u64 = 500;

/// A place that stays next to the character before it, or after it, whatever is written around.
pub struct Place(Option<StickyIndex>);

/// A part of a document being written in: it follows what others change, and only undoes what was written through it.
pub struct Passage {
    doc: Document,
    /// Each end, held by the character on both sides: what others write there is told apart.
    start: (Place, Place),
    end: (Place, Place),
    undo: UndoManager<()>,
    now: Arc<AtomicU64>,
    updates: Rc<RefCell<Vec<Vec<u8>>>>,
    wrote: Cell<bool>,
}

impl Place {
    /// For the others. Empty: there is nothing to hold on to, so the start.
    pub fn encode(&self) -> Vec<u8> {
        self.0.as_ref().map(Encode::encode_v1).unwrap_or_default()
    }

    pub fn decode(place: &[u8]) -> Result<Self, CollabError> {
        Ok(Self(if place.is_empty() { None } else { Some(StickyIndex::decode_v1(place)?) }))
    }
}

impl Document {
    /// Where a place someone else holds is now. None: it is in what this copy lacks.
    pub fn locate(&self, place: &Place) -> Option<usize> {
        let Some(place) = &place.0 else { return Some(0) };
        let found = place.get_offset(&self.doc.transact())?;
        // They could name anything.
        (found.branch == BranchPtr::from(AsRef::<Branch>::as_ref(&self.text)))
            .then(|| usize::try_from(found.index).ok())?
    }

    /// Holds a place, by the character before it or the one after it.
    pub fn hold(&self, at: usize, before: bool) -> Place {
        let side = if before { Assoc::Before } else { Assoc::After };
        Place(self.text.sticky_index(&self.doc.transact(), offset(at), side))
    }

    /// Where a place is now.
    pub fn find(&self, place: &Place) -> usize {
        let found = place.0.as_ref().and_then(|place| place.get_offset(&self.doc.transact()));
        found.map_or(0, |found| usize::try_from(found.index).unwrap_or(0))
    }

    fn hold_both(&self, at: usize) -> (Place, Place) {
        (self.hold(at, true), self.hold(at, false))
    }

    pub fn passage(&self, range: Range<usize>) -> Result<Passage, CollabError> {
        let now = Arc::new(AtomicU64::new(1));
        let clock = now.clone();
        let mut undo = UndoManager::with_options(Options {
            capture_timeout_millis: PAUSE,
            tracked_origins: [HERE.into()].into(),
            capture_transaction: None,
            timestamp: Arc::new(move || clock.load(Ordering::Relaxed)),
            init_undo_stack: Vec::new(),
            init_redo_stack: Vec::new(),
        });
        undo.expand_scope(&self.doc, &self.text);
        let updates = Rc::new(RefCell::new(Vec::new()));
        let written = updates.clone();
        let listen = move |txn: &TransactionMut, event: &UpdateEvent| {
            // Writing and undoing have an origin, what is received has none.
            if txn.origin().is_some() {
                written.borrow_mut().push(event.update.clone());
            }
        };
        self.doc.observe_update_v1(key(&updates), listen).map_err(|_| CollabError::Busy)?;
        Ok(Passage {
            doc: self.clone(),
            start: self.hold_both(range.start),
            end: self.hold_both(range.end),
            undo,
            now,
            updates,
            wrote: Cell::new(false),
        })
    }
}

/// Two passages of one document do not mix: the old one may go after the next one is open.
fn key(updates: &Rc<RefCell<Vec<Vec<u8>>>>) -> usize {
    Rc::as_ptr(updates).addr()
}

impl Drop for Passage {
    fn drop(&mut self) {
        // Only fails while the document is being changed, which nothing does here.
        drop(self.doc.doc.unobserve_update_v1(key(&self.updates)));
    }
}

impl Passage {
    pub fn range(&self) -> Range<usize> {
        let text = self.doc.markdown();
        let between = |ends: &(Place, Place)| {
            let (from, to) = (self.doc.find(&ends.0), self.doc.find(&ends.1));
            // With the end of the line before: a blank line may have been half there.
            let line = text.get(..from).is_some_and(|before| before.ends_with('\n'));
            let wide = from.saturating_sub(usize::from(line && from < to));
            (from, to, wide, text.get(wide..to).unwrap_or(""))
        };
        // A paragraph others put before or after this one is not part of it.
        let (from, _, wide, added) = between(&self.start);
        let start = added.rfind("\n\n").map_or(from, |at| wide.saturating_add(at).saturating_add(2).max(from));
        let (from, last, wide, added) = between(&self.end);
        let end = added.find("\n\n").map_or(last, |at| wide.saturating_add(at).max(from));
        if start <= end { start..end } else { last..last }
    }

    pub fn text(&self) -> String {
        self.doc.markdown().get(self.range()).unwrap_or("").to_owned()
    }

    /// Turns its text into `new`, which was just typed with the caret at the byte `caret`. `now` is in milliseconds.
    pub fn write(&mut self, new: &str, caret: usize, now: u64) {
        let range = self.range();
        let all = self.doc.markdown();
        let old = all.get(range.clone()).unwrap_or("");
        if old == new {
            return;
        }
        // What was typed ends at the caret: one more "a" among others goes where they see it.
        let after = new.len().saturating_sub(caret);
        let kept_end = common_suffix(old, new).min(after);
        let (old_rest, new_rest) = (shorter(old, kept_end), shorter(new, kept_end));
        let kept = common_prefix(old_rest, new_rest);
        let (text_before, text_behind) = (all.get(..range.start).unwrap_or(""), all.get(range.end..).unwrap_or(""));
        let before = if old.is_empty() {
            blank(text_before, text_before.ends_with("\n\n"), text_before.ends_with('\n'))
        } else {
            ""
        };
        // The last line always ends: who writes in it and who adds a paragraph after it do not write at the same place.
        let behind = match text_behind {
            "" if !new.is_empty() => "\n",
            text if old.is_empty() => blank(text, text.starts_with("\n\n"), text.starts_with('\n')),
            _ => "",
        };
        self.now.store(now, Ordering::Relaxed);
        let mut txn = self.doc.doc.transact_mut_with(HERE);
        self.replace(&mut txn, range.end, 0, behind);
        self.replace(
            &mut txn,
            range.start.saturating_add(kept),
            old_rest.len().saturating_sub(kept),
            &format!("{before}{}", new_rest.get(kept..).unwrap_or("")),
        );
        drop(txn);
        let start = range.start.saturating_add(before.len());
        self.start = self.doc.hold_both(start);
        self.end = self.doc.hold_both(start.saturating_add(new.len()));
    }

    fn replace(&self, txn: &mut TransactionMut, at: usize, removed: usize, inserted: &str) {
        if removed > 0 {
            self.doc.text.remove_range(txn, offset(at), offset(removed));
        }
        if !inserted.is_empty() {
            self.doc.text.insert(txn, offset(at), inserted);
        }
        self.wrote.set(true);
    }

    /// Takes back the last thing written here, or puts it back. Says where that was, if there was one.
    pub fn undo(&mut self, redo: bool) -> Option<usize> {
        let old = self.text();
        let done = if redo { self.undo.redo_blocking() } else { self.undo.undo_blocking() };
        let new = self.text();
        let kept = common_prefix(&old, &new);
        let rest = |text: &str| text.get(kept..).unwrap_or("").to_owned();
        done.then(|| new.len().saturating_sub(common_suffix(&rest(&old), &rest(&new))))
    }

    /// Writing is over: if nothing is left, its blank lines go too.
    pub fn close(&self) {
        let range = self.range();
        let all = self.doc.markdown();
        if !self.wrote.get() || !all.get(range.clone()).unwrap_or("").trim().is_empty() {
            return;
        }
        let (before, behind) = (all.get(..range.start).unwrap_or(""), all.get(range.end..).unwrap_or(""));
        let rest = behind.trim_start_matches(['\r', '\n']);
        let start = if rest.is_empty() { before.trim_end().len() } else { range.start };
        let removed = all.len().saturating_sub(rest.len()).saturating_sub(start);
        if removed > 0 {
            self.replace(&mut self.doc.doc.transact_mut_with(HERE), start, removed, "");
        }
    }

    /// What was written here since the last call, to send.
    pub fn take_updates(&self) -> Vec<Vec<u8>> {
        self.updates.take()
    }
}

fn shorter(text: &str, end: usize) -> &str {
    text.get(..text.len().saturating_sub(end)).unwrap_or("")
}

/// What to add to leave a blank line between a new paragraph and the text beside it: all of it, or the end of a line.
fn blank(text: &str, there: bool, half: bool) -> &'static str {
    match (there || text.trim().is_empty(), half) {
        (true, _) => "",
        (false, true) => "\n",
        (false, false) => "\n\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two copies of a text, and the same passage of it on both.
    fn pair(text: &str, part: &str) -> [(Document, Passage); 2] {
        let ada = Document::default();
        ada.set_markdown(text);
        let bob = Document::from_updates([ada.encode().as_slice()]).unwrap();
        let at = text.find(part).unwrap();
        [ada, bob].map(|doc| {
            let passage = doc.passage(at..at.checked_add(part.len()).unwrap()).unwrap();
            (doc, passage)
        })
    }

    /// `text` replaces the passage, the caret after it.
    fn types((_, passage): &mut (Document, Passage), text: &str, now: u64) {
        passage.write(text, text.len(), now);
    }

    fn exchange(one: &(Document, Passage), other: &(Document, Passage)) {
        let (from, to) = (one.1.take_updates(), other.1.take_updates());
        from.iter().for_each(|update| other.0.apply(update).unwrap());
        to.iter().for_each(|update| one.0.apply(update).unwrap());
        assert_eq!(one.0.markdown(), other.0.markdown());
    }

    #[test]
    fn two_people_type_in_one_paragraph_and_each_undoes_their_own() {
        let [mut ada, mut bob] = pair("# Plan\n\nShip it.\n\nThe end.", "Ship it.");
        types(&mut ada, "Ship it. Now", 1000);
        bob.1.write("é🦀 Ship it.", 7, 1000);
        exchange(&ada, &bob);
        assert_eq!(ada.1.text(), "é🦀 Ship it. Now");
        assert_eq!(bob.1.text(), "é🦀 Ship it. Now");

        types(&mut ada, "é🦀 Ship it. Now or", 1100);
        types(&mut ada, "é🦀 Ship it. Now or later", 3000);
        exchange(&ada, &bob);
        assert!(ada.1.undo(false).is_some());
        assert_eq!(ada.1.text(), "é🦀 Ship it. Now or", "a pause starts another step");
        assert!(ada.1.undo(false).is_some() && ada.1.undo(false).is_none());
        assert_eq!(ada.1.text(), "é🦀 Ship it.", "what Bob wrote stays");
        assert_eq!(ada.1.undo(true), Some("é🦀 Ship it. Now or".len()));
        exchange(&ada, &bob);
        assert!(bob.1.undo(false).is_some());
        exchange(&ada, &bob);
        assert_eq!(ada.0.markdown(), "# Plan\n\nShip it. Now or\n\nThe end.");
    }

    #[test]
    fn a_paragraph_put_beside_is_not_part_of_it() {
        let [mut ada, bob] = pair("One.\n\nTwo.\n\nThree.", "Two.");
        ada.0.apply(&bob.0.set_markdown("One.\n\nNew.\n\nTwo.\n\nMore.\n\nThree.")).unwrap();
        assert_eq!(ada.1.text(), "Two.");
        types(&mut ada, "Two and three.", 1);
        assert_eq!(ada.0.markdown(), "One.\n\nNew.\n\nTwo and three.\n\nMore.\n\nThree.");
    }

    #[test]
    fn a_place_is_found_in_another_copy() {
        let [ada, bob] = pair("One été.", "One").map(|(doc, _)| doc);
        let sent = |doc: &Document, at| Place::decode(&doc.hold(at, true).encode()).unwrap();
        let place = sent(&ada, 6);
        ada.apply(&ada.since(&bob.version()).unwrap()).unwrap();
        bob.apply(&ada.encode()).unwrap();
        assert_eq!(bob.locate(&place), Some(6));
        bob.set_markdown("Number One été.");
        assert_eq!(bob.locate(&place), Some(13));
        // Written here, and not received there yet.
        bob.set_markdown("Number One été. More");
        assert_eq!(ada.locate(&sent(&bob, 20)), None);
        assert_eq!(Document::default().locate(&sent(&Document::default(), 0)), Some(0));
        assert!(Place::decode(b"garbage").is_err());

        // A text of another name is not the description.
        let other = yrs::Doc::new();
        let text = other.get_or_insert_text("other");
        let elsewhere = StickyIndex::from_type(&other.transact(), &text, Assoc::Before).encode_v1();
        assert_eq!(ada.locate(&Place::decode(&elsewhere).unwrap()), None);
    }

    #[test]
    fn new_paragraphs_at_the_end_stay_apart() {
        // Which of two letters at one place comes first is up to chance.
        for _ in 0..50 {
            let [mut ada, mut bob] = pair("One.\n", "One.\n").map(|(doc, _)| {
                let passage = doc.passage(5..5).unwrap();
                (doc, passage)
            });
            types(&mut bob, "Bob", 1);
            exchange(&ada, &bob);
            assert_eq!(ada.1.text(), "");
            types(&mut ada, "Ada", 1);
            types(&mut bob, "Bob.", 1);
            exchange(&ada, &bob);
            assert_eq!(ada.0.markdown(), "One.\n\nBob.\n\nAda\n");
            assert_eq!((ada.1.text(), bob.1.text()), ("Ada".into(), "Bob.".into()));

            // Undone, then typed again: still a paragraph.
            assert!(ada.1.undo(false).is_some());
            assert_eq!(ada.0.markdown(), "One.\n\nBob.\n");
            types(&mut ada, "Again", 9000);
            assert_eq!(ada.0.markdown(), "One.\n\nBob.\n\nAgain\n");
            types(&mut ada, " ", 9000);
            ada.1.close();
            assert_eq!(ada.0.markdown(), "One.\n\nBob.");

            // The first letter of both at once.
            let [mut ada, mut bob] = pair("One.\n", "One.\n").map(|(doc, _)| {
                let passage = doc.passage(5..5).unwrap();
                (doc, passage)
            });
            types(&mut ada, "A", 1);
            types(&mut bob, "B", 1);
            exchange(&ada, &bob);
            assert_eq!((ada.1.text(), bob.1.text()), ("A".into(), "B".into()), "{:?}", ada.0.markdown());
            types(&mut ada, "Ada", 1);
            types(&mut bob, "Bob", 1);
            exchange(&ada, &bob);
            let text = ada.0.markdown();
            assert!(["One.\n\nAda\n\nBob\n", "One.\n\nBob\n\nAda\n"].contains(&text.as_str()), "{text:?}");
        }
    }

    #[test]
    fn emptied_it_goes_with_its_blank_lines_and_untouched_it_stays() {
        let [mut ada, bob] = pair("One.\n\nTwo.\n\n\nThree.", "Two.");
        bob.1.close();
        assert!(bob.1.take_updates().is_empty());
        // Removed by someone else while it is open: what is typed next is a paragraph.
        ada.0.apply(&bob.0.set_markdown("One.\n\nThree.")).unwrap();
        assert_eq!(ada.1.text(), "");
        types(&mut ada, "Back.", 1);
        assert_eq!(ada.0.markdown(), "One.\n\nBack.\n\nThree.");
        types(&mut ada, "", 1);
        ada.1.close();
        assert_eq!(ada.0.markdown(), "One.\n\nThree.");
    }

    #[test]
    fn a_letter_goes_where_the_caret_is() {
        let [mut ada, mut bob] = pair("aaaa", "aaaa");
        // Ada types one after the second, Bob a word in the middle of hers.
        ada.1.write("aaaaa", 3, 1);
        bob.1.write("aaXaa", 3, 1);
        exchange(&ada, &bob);
        assert!(["aaXaaa\n\n", "aaaXaa\n\n"].contains(&ada.0.markdown().as_str()), "{}", ada.0.markdown());
        let caret = ada.0.hold(3, true);
        ada.0.apply(&bob.0.set_markdown(&format!("Hi {}", bob.0.markdown()))).unwrap();
        assert_eq!(ada.0.find(&caret), 6);
    }

    #[test]
    fn random_writing_converges_and_undoes_cleanly() {
        // A small generator: the same run each time.
        let mut seed = 7u64;
        let mut next = move |max: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % max
        };
        for _ in 0..60 {
            let mut both = pair("# T\n\nsome text\n\nend", "some text");
            for now in 0..40 {
                let (_, passage) = &mut both[next(2)];
                let mut chars: Vec<char> = passage.text().chars().collect();
                let at = next(chars.len() + 1);
                match next(4) {
                    0 if at < chars.len() => drop(chars.remove(at)),
                    1 => drop(passage.undo(false)),
                    _ => chars.insert(at, ['a', 'é', '🦀', '\n'][next(4)]),
                }
                if next(4) != 1 {
                    let new: String = chars.iter().collect();
                    let caret = chars.iter().take(at + 1).map(|c| c.len_utf8()).sum();
                    passage.write(&new, caret, 1 + now * 300);
                    assert_eq!(passage.text(), new);
                }
                if next(3) == 0 {
                    let [ada, bob] = &both;
                    exchange(ada, bob);
                }
            }
            let [ada, bob] = &mut both;
            exchange(ada, bob);
            while ada.1.undo(false).is_some() {}
            while bob.1.undo(false).is_some() {}
            exchange(ada, bob);
            let text = ada.0.markdown();
            assert!(text.starts_with("# T\n\n") && text.ends_with("\n\nend"), "{text:?}");
        }
    }
}
