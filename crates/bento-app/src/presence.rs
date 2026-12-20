//! Who else has the description open, and where they are in it. The server only passes it on (ADR-0005).

use std::time::Duration;

use bento_api::{Bytes, LiveRequest, Selection, Viewer};
use bento_collab::{Document, Place};
use rune::{Color, El, TextHighlight, Tx, row};

use crate::documents::{PACE, Shared};
use crate::state::{Session, State};
use crate::theme::{MINI, Theme, vivid};
use crate::ui::{label, small_photo};

/// How many people the header shows by name.
const NAMED: usize = 3;

/// Another connection that has a document open.
pub struct Other {
    person: Viewer,
    /// Where they write, the caret last.
    places: Option<(Place, Place)>,
}

/// What was last told of this one.
#[derive(Default)]
pub struct Told {
    selection: Option<Selection>,
    at: f64,
}

impl Other {
    fn new(person: Viewer) -> Self {
        let places = person.selection.as_ref().and_then(|selection| {
            Some((Place::decode(&selection.anchor.0).ok()?, Place::decode(&selection.focus.0).ok()?))
        });
        Self { person, places }
    }

    /// Where they write now, in bytes of the text. None too when it is in what this copy still lacks.
    fn selection(&self, document: &Document) -> Option<(usize, usize)> {
        let (anchor, focus) = self.places.as_ref()?;
        Some((document.locate(anchor)?, document.locate(focus)?))
    }

    /// The same for everyone who looks, and for all their connections.
    fn color(&self) -> Color {
        const COLORS: [&str; 6] = ["orange", "teal", "pink", "green", "red", "blue"];
        let at = self.person.member.bytes().fold(0usize, |sum, byte| sum.wrapping_mul(31).wrapping_add(byte.into()));
        vivid(COLORS.get(at.checked_rem(COLORS.len()).unwrap_or(0)).copied().unwrap_or_default())
    }
}

impl State {
    pub fn hear_here(&mut self, issue: &str, person: Viewer) {
        let Session::In(account) = &self.session else { return };
        // Their own other windows are not someone else.
        if account.current().is_some_and(|workspace| workspace.member == person.member) {
            return;
        }
        let Some(shared) = self.documents.get_mut(issue) else { return };
        let other = Other::new(person);
        match shared.others.iter_mut().find(|known| known.person.connection == other.person.connection) {
            Some(known) => *known = other,
            None => shared.others.push(other),
        }
    }

    pub fn hear_gone(&mut self, issue: &str, connection: &str) {
        if let Some(shared) = self.documents.get_mut(issue) {
            shared.others.retain(|other| other.person.connection != connection);
        }
    }

    /// Tells the others where the caret is, if it moved. `now` is in seconds.
    pub fn tell_place(&mut self, now: f64, tx: &mut Tx) {
        let Some(issue) = self.detail.issue().map(|issue| issue.id.clone()) else { return };
        let Some(shared) = self.documents.get_mut(&issue) else { return };
        // After what was written: they could not find the place yet.
        if !shared.open || !shared.waiting.is_empty() {
            return;
        }
        let open = self.detail.editing.as_ref().filter(|open| !open.lost);
        let selection = open.map(|open| {
            let [anchor, focus] = open.hold(&shared.document).map(|place| Bytes(place.encode()));
            Selection { anchor, focus }
        });
        if shared.told.selection == selection {
            return;
        }
        let left = shared.told.at + PACE - now;
        if left > 0.0 {
            return tx.wake_after(Duration::from_secs_f64(left));
        }
        shared.told = Told { selection: selection.clone(), at: now };
        self.client.say(LiveRequest::Here { issue, selection });
    }
}

/// The carets and selections of the others in a part of the text that starts at `start`, shown as `text`.
pub fn highlights(shared: &Shared, start: usize, text: &str) -> Vec<TextHighlight> {
    let mut marks = Vec::new();
    for other in &shared.others {
        let Some((anchor, focus)) = other.selection(&shared.document) else { continue };
        let end = start.saturating_add(text.len());
        let within = |at: usize| text.floor_char_boundary(at.saturating_sub(start));
        let (from, to) = (within(anchor.min(focus)), within(anchor.max(focus)));
        if from < to {
            marks.push(TextHighlight::new(from..to, other.color().alpha(0.3)));
        }
        if (start..=end).contains(&focus) {
            marks.push(TextHighlight::caret(within(focus), other.color()));
        }
    }
    marks
}

/// Those who write between these two places, the last one left out.
pub fn writers(shared: &Shared, from: usize, to: usize) -> Vec<&Other> {
    let here = |other: &&Other| other.selection(&shared.document).is_some_and(|(_, focus)| (from..to).contains(&focus));
    once_each(shared.others.iter().filter(here))
}

/// One person may have several windows.
fn once_each<'a>(others: impl Iterator<Item = &'a Other>) -> Vec<&'a Other> {
    let mut found: Vec<&Other> = Vec::new();
    for other in others {
        if found.iter().all(|known| known.person.member != other.person.member) {
            found.push(other);
        }
    }
    found
}

/// Their photos, ringed with the color of their caret, and their names if there is room for them.
pub fn people(s: &State, t: &Theme, key: &str, others: &[&Other], what: &str, named: bool) -> Option<El> {
    if others.is_empty() {
        return None;
    }
    let names = others.iter().map(|other| other.person.name.as_str()).collect::<Vec<_>>().join(", ");
    let mut line = row().key(key.to_owned()).gap(8.0).center_y().role("group").label(format!("{names} {what}"));
    for other in others.iter().take(NAMED) {
        let photo = s.issues.person(&other.person.member).and_then(|person| s.images.get(person.avatar.as_deref()?));
        let ring = small_photo(&other.person.name, photo).border(2.0, other.color());
        line = line.child(ring);
        if named {
            line = line.child(label(other.person.name.clone(), MINI, t.text_secondary).truncate().a11y_hidden());
        }
    }
    let more = others.len().saturating_sub(NAMED);
    Some(if more > 0 { line.child(label(format!("+{more}"), MINI, t.text_secondary).a11y_hidden()) } else { line })
}

/// Everyone who has the document open.
pub fn viewers(shared: &Shared) -> Vec<&Other> {
    once_each(shared.others.iter())
}
