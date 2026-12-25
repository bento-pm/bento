//! The descriptions that are open here, kept the same as on the server while several people write (ADR-0005).

use std::collections::HashMap;
use std::time::Duration;

use bento_api::{Bytes, LiveRequest, Viewer};
use bento_collab::{CollabError, Document, merge};
use rune::Tx;

use crate::client::Client;
use crate::presence::{self, Other};
use crate::state::State;

/// What is typed in this time, in seconds, goes in one message.
pub const PACE: f64 = 0.1;

/// By issue, or by `project:<id>`.
pub type Documents = HashMap<String, Shared>;

/// How the live connection names the description of a project.
pub const PROJECT: &str = "project:";

/// What the server says of a document, by issue.
pub enum Told {
    /// What this copy lacks, then what the server holds.
    Document(String, Bytes, Bytes),
    Edits(String, Vec<Bytes>),
    Closed(String),
    Here(String, Viewer),
    /// The connection that left.
    Gone(String, String),
}

#[derive(Default)]
pub struct Shared {
    pub document: Document,
    /// What the server has, as far as it said.
    saved: Document,
    /// The server answered: the document holds the description.
    pub ready: bool,
    /// It did on the connection there is now.
    pub open: bool,
    /// Written here and not sent yet.
    pub waiting: Vec<Vec<u8>>,
    sent_at: f64,
    /// They left the page: kept until everything is saved.
    left: bool,
    /// The other connections that have it open.
    pub others: Vec<Other>,
    pub told: presence::Told,
}

impl Shared {
    fn send(&mut self, issue: &str, client: &mut Client) {
        match merge(&std::mem::take(&mut self.waiting)) {
            Ok(update) => client.say(LiveRequest::Edit { issue: issue.to_owned(), update: Bytes(update) }),
            Err(e) => eprintln!("what was written cannot be sent: {e}"),
        }
    }
}

impl State {
    /// The description on the page, by the name the live connection gives it, and its text as shown.
    pub fn described(&self) -> Option<(String, &str)> {
        if let Some(issue) = self.detail.issue() {
            return Some((issue.id.clone(), issue.description.as_deref().unwrap_or_default()));
        }
        if let Some(initiative) = self.initiatives.open.as_ref().filter(|_| self.route.is_initiative()) {
            let name = format!("{}{}", crate::initiatives::INITIATIVE, initiative.id);
            return Some((name, initiative.description.as_deref().unwrap_or_default()));
        }
        if let Some(doc) = self.initiatives.doc.as_ref().filter(|_| self.route.is_doc()) {
            return Some((
                format!("{}{}", crate::initiatives::DOC, doc.id),
                doc.content.as_deref().unwrap_or_default(),
            ));
        }
        let project = self.projects.open.as_ref()?;
        Some((format!("{PROJECT}{}", project.id), project.description.as_deref().unwrap_or_default()))
    }

    fn described_mut(&mut self, name: &str) -> Option<&mut Option<String>> {
        if let Some(issue) = self.detail.issue.as_mut() {
            return (issue.id == name).then_some(&mut issue.description);
        }
        if let Some(initiative) = self.initiatives.open.as_mut()
            && format!("{}{}", crate::initiatives::INITIATIVE, initiative.id) == name
        {
            return Some(&mut initiative.description);
        }
        if let Some(doc) = self.initiatives.doc.as_mut()
            && format!("{}{}", crate::initiatives::DOC, doc.id) == name
        {
            return Some(&mut doc.content);
        }
        let project = self.projects.open.as_mut()?;
        (format!("{PROJECT}{}", project.id) == name).then_some(&mut project.description)
    }

    /// Follows the description of an issue, from now or as soon as there is a connection.
    pub fn open_document(&mut self, issue: &str) {
        if let Some(shared) = self.documents.get_mut(issue) {
            shared.left = false;
            return;
        }
        self.documents.insert(issue.to_owned(), Shared::default());
        if self.live.on {
            self.client.say(LiveRequest::Open { issue: issue.to_owned(), has: None });
        }
    }

    /// The connection is new.
    pub fn open_documents(&mut self) {
        for (issue, shared) in &self.documents {
            let has = shared.ready.then(|| Bytes(shared.saved.version()));
            self.client.say(LiveRequest::Open { issue: issue.clone(), has });
        }
    }

    pub fn lose_documents(&mut self) {
        for shared in self.documents.values_mut() {
            shared.open = false;
            shared.others.clear();
            shared.told = presence::Told::default();
        }
        // It is told again on the next connection.
        self.live.documents.clear();
    }

    pub fn leave_document(&mut self, issue: &str) {
        let Some(shared) = self.documents.get_mut(issue) else { return };
        shared.left = true;
        if shared.open && !shared.waiting.is_empty() {
            shared.send(issue, &mut self.client);
        }
        self.drop_saved(issue);
    }

    /// Lets go of a document they left, once everything is saved.
    fn drop_saved(&mut self, issue: &str) {
        if self.documents.get(issue).is_some_and(|shared| shared.left && shared.document.same_as(&shared.saved)) {
            self.documents.remove(issue);
            if self.live.on {
                self.client.say(LiveRequest::Close { issue: issue.to_owned() });
            }
        }
    }

    /// The description as it is here.
    pub fn written(&self, issue: &str) -> Option<String> {
        self.documents.get(issue).filter(|shared| shared.ready).map(|shared| shared.document.markdown())
    }

    /// Sends what was written, and shows it on the page.
    pub fn wrote(&mut self, updates: Vec<Vec<u8>>) {
        let Some((name, _)) = self.described() else { return };
        let Some(shared) = self.documents.get_mut(&name) else { return };
        shared.waiting.extend(updates);
        let text = shared.document.markdown();
        if let Some(description) = self.described_mut(&name) {
            *description = Some(text);
        }
    }

    /// Sends what waits, when it is time. `now` is in seconds.
    pub fn send_edits(&mut self, now: f64, tx: &mut Tx) {
        for (issue, shared) in self.documents.iter_mut().filter(|(_, shared)| shared.open) {
            let left = shared.sent_at + PACE - now;
            if shared.waiting.is_empty() {
                continue;
            }
            if left > 0.0 {
                tx.wake_after(Duration::from_secs_f64(left));
            } else {
                shared.sent_at = now;
                shared.send(issue, &mut self.client);
            }
        }
    }

    /// Takes in what was told. A browser refuses a letter typed on a text that changed since its last frame, and
    /// an input method drops its word: while a block is open, this waits for the next frame and the end of the word.
    /// Says whether it did.
    pub fn hear_documents(&mut self, tx: &mut Tx) -> bool {
        let in_frame = std::mem::take(&mut self.live.in_frame);
        if self.live.documents.is_empty() {
            return false;
        }
        match &self.detail.editing {
            Some(open) if open.composing() => {
                tx.wake_after(Duration::from_secs_f64(PACE));
                return false;
            }
            Some(_) if !in_frame => {
                self.live.in_frame = true;
                // Until then, Rune only calls `poll` from a frame.
                tx.wake_after(Duration::ZERO);
                return false;
            }
            _ => {}
        }
        for told in std::mem::take(&mut self.live.documents) {
            match told {
                Told::Document(issue, update, has) => self.hear_document(&issue, update, &has),
                Told::Edits(issue, updates) => self.hear_edits(&issue, &updates),
                Told::Closed(issue) => self.hear_closed(&issue),
                Told::Here(issue, person) => self.hear_here(&issue, person),
                Told::Gone(issue, connection) => self.hear_gone(&issue, &connection),
            }
        }
        true
    }

    /// The server opened it. `update`: what this copy lacks; `has`: what the server holds.
    fn hear_document(&mut self, issue: &str, update: Bytes, has: &Bytes) {
        let Some(shared) = self.documents.get_mut(issue) else { return };
        (shared.ready, shared.open) = (true, true);
        self.hear_edits(issue, &[update]);
        let Some(shared) = self.documents.get_mut(issue) else { return };
        // Written while there was no connection, or lost with it.
        shared.waiting.clear();
        if !shared.document.same_as(&shared.saved) {
            match shared.document.since(&has.0) {
                Ok(update) => shared.waiting.push(update),
                Err(e) => eprintln!("what was written cannot be sent: {e}"),
            }
        }
    }

    /// Someone wrote; it may be what was sent from here, which is then saved.
    fn hear_edits(&mut self, issue: &str, updates: &[Bytes]) {
        let here = self.described().is_some_and(|(name, _)| name == issue);
        let Some(shared) = self.documents.get_mut(issue) else { return };
        let mut editing = self.detail.editing.as_mut().filter(|_| here);
        let carets = editing.as_ref().map(|open| open.hold(&shared.document));
        let apply = |update: &Bytes| -> Result<(), CollabError> {
            shared.saved.apply(&update.0)?;
            shared.document.apply(&update.0)
        };
        if let Err(e) = updates.iter().try_for_each(apply) {
            eprintln!("a description cannot be read: {e}");
            return self.hear_closed(issue);
        }
        if let (Some(open), Some(carets)) = (&mut editing, carets) {
            open.follow(&shared.document, &carets);
        }
        let text = shared.document.markdown();
        if let Some(description) = self.described_mut(issue) {
            *description = Some(text);
        }
        self.drop_saved(issue);
    }

    /// They may not write in it any more, or not even read it.
    fn hear_closed(&mut self, issue: &str) {
        let Some(shared) = self.documents.remove(issue) else { return };
        let lost = !shared.document.same_as(&shared.saved);
        let here = self.described().is_some_and(|(name, _)| name == issue);
        match &mut self.detail.editing {
            Some(open) if here && lost => open.lost = true,
            editing if here => *editing = None,
            _ => {}
        }
        if lost {
            self.fail("The last changes to the description could not be saved.");
        }
    }
}
