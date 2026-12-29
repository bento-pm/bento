//! The page where a merge request is decided on (#308): what was asked, the proof of each criterion, what to look at,
//! the diff with its notes, and the decision, always in sight. On a wide window the diff has
//! the height of the page and the rest is beside it. J and K go through the diff, C writes a note.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use bento_api::{ExternalLink, LinkKind, LinkState, NewReview, NotSentBack, Review, ReviewNote, ReviewSubmitted};
use bento_api::{Verdict, rules};
use rune::{El, GrowthSpec, Key, KeyEvent, Mods, ScrollSpec, TextEdit, Tx, col, el, row, spacer};
use rune_kit::ScrollBarStyle;
use rune_kit::syntax::Highlight;

use crate::changes::{Kind, Line, Mark, Passages, Shown, between, mark, passages, whole};
use crate::client::{Body, Failure};
use crate::code::{Diff, commit, parse};
use crate::drafts::Place;
use crate::route::Route;
use crate::state::{State, request};
use crate::theme::{CODE, HAIRLINE, MINI, MINI_MEDIUM, SECTION, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{Tone, bare_field, button, icon_small_button, label, link, notice, pill, small_button};

const DIFF: &str = "review-diff";
const NOTE: &str = "review-note";
/// A file with more lines starts folded: a lock file, most often.
const FOLD: usize = 500;
/// How far Page Up and Page Down go.
const PAGE: usize = 20;

/// A note, and the line it is about: it finds it again after a push.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Noted {
    note: ReviewNote,
    quote: String,
}

/// What they wrote and did not send yet.
#[derive(Default)]
pub struct Draft {
    text: TextEdit,
    notes: Vec<Noted>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.text.trim().is_empty() && self.notes.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    /// Index of the file.
    File(usize),
    /// Of the file, and of its line.
    Line(usize, usize),
    /// Index of the note.
    Note(usize),
}

impl Row {
    fn key(self) -> String {
        match self {
            Self::File(file) => format!("review-file-{file}"),
            Self::Line(file, line) => format!("review-line-{file}-{line}"),
            Self::Note(note) => format!("review-note-{note}"),
        }
    }
}

type Colors = (u64, Rc<[Highlight]>);

/// A diff being read, then read.
struct Read {
    attachment: String,
    diff: Option<Diff>,
}

#[derive(Default)]
pub struct Reviewing {
    /// Those of the issue, the last first; `None` until the server answers.
    pub reviews: Option<Vec<Review>>,
    /// What the rules say of its merge requests.
    pub rules: Vec<bento_api::MergeRuleSaid>,
    /// The merge request, once known.
    url: Option<String>,
    /// The commit they read: the decision is about it.
    head: Option<String>,
    now: Option<Read>,
    /// What they read in their last review, when the merge request moved since.
    before: Option<Read>,
    /// Only what changed since that review.
    since: bool,
    /// How many files did not change since.
    same: usize,
    files: Vec<Shown>,
    /// Of each file.
    passages: Vec<Passages>,
    /// Those of the passages shown so far, by file and passage, with the version of `Prose` they come from.
    colors: RefCell<BTreeMap<(usize, usize), Colors>>,
    folded: BTreeSet<String>,
    rows: Vec<(String, Row)>,
    /// Goes up with `rows`.
    revision: u64,
    at: usize,
    draft: Draft,
    /// The note being written.
    noting: Option<(Noted, TextEdit)>,
    asked: bool,
    sending: bool,
    /// They were told of a push.
    told: bool,
}

impl Reviewing {
    pub fn take_draft(&mut self) -> Option<(String, Draft)> {
        // A note being written counts too.
        self.keep_note();
        let url = self.url.clone()?;
        let draft = std::mem::take(&mut self.draft);
        (!draft.is_empty()).then_some((url, draft))
    }

    fn compare(&mut self) {
        let Some(now) = self.now.as_ref().and_then(|read| read.diff.as_ref()) else { return };
        let before = self.before.as_ref().filter(|_| self.since);
        (self.files, self.same) = match before.map(|read| read.diff.as_ref()) {
            Some(Some(before)) => between(before, now),
            // It comes: nothing yet rather than all of it for a blink.
            Some(None) => return,
            None => (whole(now), 0),
        };
        self.passages = self.files.iter().map(|file| passages(&file.lines)).collect();
        self.colors.borrow_mut().clear();
        let long = self.files.iter().filter(|file| file.lines.len() > FOLD).map(|file| file.path.clone());
        self.folded = long.collect();
        self.at = 0;
        self.lay_out();
    }

    /// Makes `rows` of what is unfolded. They stay on the line they are on.
    fn lay_out(&mut self) {
        let here = self.row();
        let mut rows = Vec::new();
        for (n, file) in self.files.iter().enumerate() {
            rows.push(Row::File(n));
            if self.folded.contains(&file.path) {
                continue;
            }
            for (at, line) in file.lines.iter().enumerate() {
                rows.push(Row::Line(n, at));
                if let Some(note) = self.note_at(&file.path, line) {
                    rows.push(Row::Note(note));
                }
            }
        }
        self.rows = rows.into_iter().map(|row| (row.key(), row)).collect();
        self.at = here.and_then(|here| self.rows.iter().position(|(_, row)| *row == here)).unwrap_or_default();
        self.revision = self.revision.wrapping_add(1);
    }

    fn note_at(&self, path: &str, line: &Line) -> Option<usize> {
        let side = line.side()?;
        let here = |noted: &Noted| noted.note.path == path && noted.note.side == side && noted.note.line == line.number;
        self.draft.notes.iter().position(here)
    }

    fn row(&self) -> Option<Row> {
        self.rows.get(self.at).map(|(_, row)| *row)
    }

    fn line(&self, row: Row) -> Option<(&Shown, &Line)> {
        let Row::Line(file, line) = row else { return None };
        let file = self.files.get(file)?;
        Some((file, file.lines.get(line)?))
    }

    /// Goes there, past the notes, which are read with their line.
    fn step(&mut self, down: bool, by: usize) {
        for _ in 0..by {
            let mut to = self.at;
            loop {
                let next = if down { to.checked_add(1) } else { to.checked_sub(1) };
                let Some((next, (_, row))) = next.and_then(|next| Some((next, self.rows.get(next)?))) else { return };
                to = next;
                if !matches!(row, Row::Note(_)) {
                    break;
                }
            }
            self.at = to;
        }
    }

    fn step_file(&mut self, down: bool) {
        let mut files = self.rows.iter().enumerate().filter(|(_, (_, row))| matches!(row, Row::File(_)));
        let to =
            if down { files.find(|(at, _)| *at > self.at) } else { files.take_while(|(at, _)| *at < self.at).last() };
        if let Some((to, _)) = to {
            self.at = to;
        }
    }

    fn toggle(&mut self, file: usize) {
        let Some(path) = self.files.get(file).map(|file| file.path.clone()) else { return };
        if !self.folded.remove(&path) {
            self.folded.insert(path);
        }
        self.lay_out();
    }

    /// The notes find their line again in a newer diff. One whose line is gone goes to the text: nothing is lost.
    fn place_notes(&mut self) {
        let Some(diff) = self.now.as_ref().and_then(|read| read.diff.as_ref()) else { return };
        let files = whole(diff);
        let mut lost = String::new();
        self.draft.notes.retain_mut(|noted| {
            let lines = files.iter().filter(|file| file.path == noted.note.path).flat_map(|file| &file.lines);
            let same = lines.filter(|line| line.side() == Some(noted.note.side) && line.text == noted.quote);
            match same.min_by_key(|line| line.number.abs_diff(noted.note.line)) {
                Some(line) => {
                    noted.note.line = line.number;
                    true
                }
                None => {
                    lost.push_str(&format!("\n\n`{}`:\n\n> {}\n\n{}", noted.note.path, noted.quote, noted.note.text));
                    false
                }
            }
        });
        if !lost.is_empty() {
            self.draft.text = TextEdit::new(format!("{}{lost}", self.draft.text.text).trim().to_owned());
        }
    }

    /// Saves the note being written; an empty one goes away.
    fn keep_note(&mut self) {
        let Some((mut noted, text)) = self.noting.take() else { return };
        let same = |other: &Noted| {
            (&other.note.path, other.note.side, other.note.line) == (&noted.note.path, noted.note.side, noted.note.line)
        };
        self.draft.notes.retain(|other| !same(other));
        noted.note.text = text.text.trim().to_owned();
        if !noted.note.text.is_empty() {
            self.draft.notes.push(noted);
        }
        self.lay_out();
    }
}

/// Why nothing can be decided now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    Loading,
    /// It was pushed to since the page opened.
    Moved,
    /// The diff there is of an earlier commit.
    Behind,
    Unknown,
    Closed,
    NotTheirs,
}

/// A merge request that waits for a decision, whose commit is known.
pub fn reviewable(link: &ExternalLink) -> bool {
    link.kind == LinkKind::MergeRequest
        && link.head.is_some()
        && matches!(link.state, Some(LinkState::Open | LinkState::Draft))
}

impl State {
    pub fn load_reviews(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let (path, id) = (format!("{workspace}/issues/{}/reviews", issue.id), issue.id.clone());
        let (rules, of) = (format!("{workspace}/issues/{}/merge-rules", issue.id), issue.id.clone());
        self.get(&rules, move |s, list: Result<Vec<bento_api::MergeRuleSaid>, Failure>, _| {
            // Only words beside the review: without them, a person decides as well.
            if let (Ok(list), true) = (list, s.detail.issue().is_some_and(|issue| issue.id == of)) {
                s.detail.review.rules = list;
            }
        });
        self.get(&path, move |s, list: Result<Vec<Review>, Failure>, _| {
            if s.detail.issue().is_none_or(|issue| issue.id != id) {
                return;
            }
            match list {
                Ok(list) => {
                    s.detail.review.reviews = Some(list);
                    s.begin_review();
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn reviewed_link(&self) -> Option<&ExternalLink> {
        let url = self.detail.review.url.as_ref()?;
        self.detail.code.list.iter().find(|link| &link.url == url)
    }

    /// The URL of the merge request being read, once there is code to say something about.
    pub fn readable_review(&self) -> Option<&str> {
        let diff = self.detail.review.now.as_ref()?.diff.as_ref()?;
        self.reviewed_link().filter(|_| !diff.files.is_empty()).map(|link| link.url.as_str())
    }

    /// Once the links and the reviews are there: finds what to read. Later calls change nothing.
    pub fn begin_review(&mut self) {
        if !matches!(self.route, Route::Review { .. }) {
            return;
        }
        if self.blocked() == Some(Block::Moved) && !self.detail.review.told {
            self.detail.review.told = true;
            self.say(t!("review.moved").to_owned(), rune::LiveRegion::Polite);
        }
        let Route::Review { url, .. } = &self.route else { return };
        let page = &self.detail.review;
        if page.url.is_some() || page.reviews.is_none() || !self.detail.code.read {
            return;
        }
        let links = &self.detail.code.list;
        let named = links.iter().find(|link| &link.url == url && link.kind == LinkKind::MergeRequest);
        let Some(link) = named.or_else(|| links.iter().find(|link| reviewable(link))) else { return };
        let url = link.url.clone();
        self.detail.review.draft = self.review_drafts.remove(&url).unwrap_or_default();
        self.detail.review.url = Some(url);
        self.read_review();
    }

    /// Reads the merge request as it is now, and what they read in their last review.
    fn read_review(&mut self) {
        let Some(link) = self.reviewed_link() else { return };
        let me = self.me().map(|me| me.member.clone());
        let mine = |review: &&Review| review.url == link.url && review.author.is_some() && review.author == me;
        let last = self.detail.review.reviews.iter().flatten().find(mine);
        let last = last.filter(|review| Some(&review.head) != link.head.as_ref());
        let read = |attachment: Option<String>| attachment.map(|attachment| Read { attachment, diff: None });
        let (head, now) = (link.head.clone(), read(link.attachment.clone()));
        let before = read(last.and_then(|review| review.diff.clone())).filter(|_| now.is_some());
        let page = &mut self.detail.review;
        (page.head, page.since, page.told) = (head, before.is_some(), false);
        (page.files, page.rows) = (Vec::new(), Vec::new());
        page.revision = page.revision.wrapping_add(1);
        let wanted: Vec<String> = [&now, &before].into_iter().flatten().map(|read| read.attachment.clone()).collect();
        (page.now, page.before) = (now, before);
        for attachment in wanted {
            self.read_diff(attachment);
        }
    }

    fn read_diff(&mut self, attachment: String) {
        let Some(workspace) = self.workspace_path() else { return };
        let path = format!("{workspace}/attachments/{attachment}");
        self.client.send(request("GET", &path, Body::None), move |s, read, _| {
            let page = &mut s.detail.review;
            let current = page.now.as_ref().is_some_and(|read| read.attachment == attachment);
            let slot = if current { &mut page.now } else { &mut page.before };
            let Some(slot) = slot.as_mut().filter(|slot| slot.attachment == attachment) else { return };
            match read {
                Ok(bytes) => {
                    slot.diff = Some(parse(&String::from_utf8_lossy(&bytes)));
                    if slot.diff.as_ref().is_some_and(|diff| diff.too_large) {
                        // Only the names of its files are known: there is nothing to compare.
                        page.since = false;
                    }
                    if current {
                        page.place_notes();
                    }
                    page.compare();
                }
                // Without what they read then, all of it is shown.
                Err(_) if !current => {
                    (page.before, page.since) = (None, false);
                    page.compare();
                }
                Err(failure) => {
                    page.now = None;
                    s.fail(failure.message);
                }
            }
        });
    }

    /// The colors of the code of a line.
    fn code_colors(&self, t: &Theme, row: Row) -> Vec<rune::Span> {
        let page = &self.detail.review;
        let find = || {
            let Row::Line(file, at) = row else { return None };
            let (shown, line) = page.line(row)?;
            let read = page.passages.get(file)?;
            let (passage, start) = (*read.places.get(at)?)?;
            let version = self.prose.version();
            let mut known = page.colors.borrow_mut();
            if known.get(&(file, passage)).is_none_or(|(of, _)| *of != version) {
                let colors = self.prose.highlight(&shown.path, read.texts.get(passage)?)?;
                known.insert((file, passage), (version, colors));
            }
            let (_, colors) = known.get(&(file, passage))?;
            let end = start.saturating_add(line.text.len());
            let first = colors.partition_point(|(range, _)| range.end <= start);
            let here = colors.iter().skip(first).take_while(|(range, _)| range.start < end);
            let here = here.map(|(range, paint)| {
                (range.start.saturating_sub(start)..range.end.min(end).saturating_sub(start), *paint)
            });
            Some(t.syntax.spans(&here.collect::<Vec<_>>(), 0))
        };
        find().unwrap_or_default()
    }

    fn blocked(&self) -> Option<Block> {
        let page = &self.detail.review;
        let Some(link) = self.reviewed_link() else { return Some(Block::Loading) };
        let own = self.detail.issue().is_some_and(|issue| self.may_edit(issue));
        let name = |id: &String| {
            let file = self.detail.attachments.list.iter().find(|file| &file.id == id)?;
            commit(&file.file_name)
        };
        if !own {
            Some(Block::NotTheirs)
        } else if matches!(link.state, Some(LinkState::Merged | LinkState::Closed)) {
            Some(Block::Closed)
        } else if link.head.is_none() {
            Some(Block::Unknown)
        } else if link.head != page.head || link.attachment.as_ref() != page.now.as_ref().map(|read| &read.attachment) {
            Some(Block::Moved)
        } else if page.now.as_ref().is_some_and(|read| read.diff.is_none()) {
            Some(Block::Loading)
        } else if link.attachment.as_ref().and_then(name).is_some_and(|of| Some(of) != link.head.as_deref()) {
            Some(Block::Behind)
        } else {
            None
        }
    }

    /// The keys of the diff, wherever the focus is on the page.
    pub fn review_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if (Mods { shift: false, ..event.mods }) != Mods::default() || self.detail.review.rows.is_empty() {
            return false;
        }
        let page = &mut self.detail.review;
        match &event.key {
            Key::Text(text) if text == "j" => page.step(true, 1),
            Key::Text(text) if text == "k" => page.step(false, 1),
            Key::Text(text) if text == "J" => page.step_file(true),
            Key::Text(text) if text == "K" => page.step_file(false),
            Key::Down => page.step(true, 1),
            Key::Up => page.step(false, 1),
            Key::PageDown => page.step(true, PAGE),
            Key::PageUp => page.step(false, PAGE),
            Key::Home => page.at = 0,
            Key::End => page.at = page.rows.len().saturating_sub(1),
            Key::Enter => match page.row() {
                Some(Row::File(file)) => page.toggle(file),
                _ => return false,
            },
            Key::Text(text) if text == "c" => {
                self.write_note(tx);
                return true;
            }
            _ => return false,
        }
        tx.focus(DIFF, true);
        true
    }

    /// Opens the note of the line they are on.
    fn write_note(&mut self, tx: &mut Tx) {
        let page = &mut self.detail.review;
        // One being written on another line is not lost.
        page.keep_note();
        let Some((file, line)) = page.row().and_then(|row| page.line(row)) else { return };
        let Some(side) = line.side() else { return };
        let written = page.note_at(&file.path, line).and_then(|at| page.draft.notes.get(at)).cloned();
        let noted = written.unwrap_or_else(|| Noted {
            note: ReviewNote { path: file.path.clone(), line: line.number, side, text: String::new() },
            quote: line.text.clone(),
        });
        if page.draft.notes.len() >= rules::REVIEW_NOTES_MAX && noted.note.text.is_empty() {
            return self.fail(t!("review.too-many-notes", max = rules::REVIEW_NOTES_MAX));
        }
        let text = TextEdit::new(noted.note.text.clone());
        page.noting = Some((noted, text));
        tx.focus_when_shown(NOTE, true);
    }

    fn close_note(&mut self, keep: bool, tx: &mut Tx) {
        if keep {
            self.detail.review.keep_note();
        } else {
            self.detail.review.noting = None;
        }
        tx.focus_when_shown(DIFF, true);
    }

    fn load_newer(&mut self, tx: &mut Tx) {
        self.detail.review.keep_note();
        self.read_review();
        tx.focus_when_shown(DIFF, false);
    }

    /// `merge`: once approved, asks for its merge too.
    fn decide(&mut self, verdict: Verdict, merge: bool) {
        if self.blocked().is_some() || self.detail.review.sending {
            return;
        }
        let page = &self.detail.review;
        if verdict == Verdict::ChangesRequested && page.draft.is_empty() {
            return self.fail(t!("review.say-what"));
        }
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let (Some(url), Some(head)) = (page.url.clone(), page.head.clone()) else { return };
        let notes = page.draft.notes.iter().map(|noted| noted.note.clone()).collect();
        let text = page.draft.text.text.trim().to_owned();
        let body = Body::json(&NewReview { url: url.clone(), head: head.clone(), verdict, text, notes });
        let path = format!("{workspace}/issues/{}/reviews", issue.id);
        self.detail.review.sending = true;
        self.change(request("POST", &path, body), move |s, sent: Result<ReviewSubmitted, Failure>, tx| {
            let here = s.detail.review.url.as_ref() == Some(&url);
            if here {
                s.detail.review.sending = false;
            }
            match sent {
                Ok(sent) => {
                    // Before the next one opens: it is of this issue.
                    let merge = merge && here;
                    if merge {
                        s.ask_merge(url.clone(), head);
                    }
                    if here {
                        s.detail.review.draft = Draft::default();
                        s.next_attention(&url, tx);
                    }
                    s.load_attention();
                    if merge {
                        return;
                    }
                    s.done(match (verdict, sent.session, sent.not_sent_back) {
                        (Verdict::Approved, ..) => t!("review.approved"),
                        (_, Some(_), _) => t!("review.sent-back"),
                        (_, _, Some(NotSentBack::NotGranted)) => t!("review.not-granted"),
                        (_, _, Some(NotSentBack::Busy)) => t!("review.busy"),
                        (_, _, Some(NotSentBack::Gone)) => t!("review.gone"),
                        (_, _, Some(NotSentBack::OverBudget)) => t!("review.over-budget"),
                        (_, None, None) => t!("review.changes-asked"),
                    });
                }
                Err(failure) => {
                    // It may have moved: what the page says must be so.
                    s.load_code();
                    s.fail(failure.message);
                }
            }
        });
    }
}

/// A window lower than this scrolls the decision with the page: it would leave no room for the rest.
const SHORT: f32 = 480.0;
/// From this width on, there is room for the code and the rest side by side.
const BESIDE: f32 = 1100.0;
const ASIDE: f32 = 340.0;

#[cfg(test)]
impl State {
    pub fn review_colored(&self, t: &Theme) -> Vec<Vec<(u32, u32)>> {
        let rows = self.detail.review.rows.iter().map(|(_, row)| self.code_colors(t, *row));
        rows.map(|spans| spans.iter().map(|span| (span.start, span.end)).collect()).collect()
    }

    pub fn review_notes(&self) -> Vec<&str> {
        self.detail.review.draft.notes.iter().map(|noted| noted.note.text.as_str()).collect()
    }
}

pub fn view(s: &State, t: &Rc<Theme>, window: (f32, f32), narrow: bool) -> El {
    let Some(issue) = s.detail.issue() else {
        let words = s.issues.error.as_deref().unwrap_or(t!("review.loading"));
        return col().child(
            col().key(crate::issue::PAGE).grow(1.0).center().child(label(words, UI, t.text_secondary).role("status")),
        );
    };
    let page = &s.detail.review;
    let back = s.issue_route(issue);
    let identifier = label(issue.identifier.clone(), UI_MEDIUM, t.text_secondary);
    let mut header = row().key("review-header").h(44.0).px(16.0).gap(8.0).center_y();
    if let Some(back) = back {
        let to = row().h(24.0).center_y().label(issue.identifier.clone()).key("review-issue").child(identifier);
        header = header.child(link(to, back)).child(crate::ui::chevron(t));
    }
    header = header.child(label(t!("route.review"), UI_MEDIUM, t.text).role("heading").level(1));
    let link = s.reviewed_link();
    if let Some(link) = link {
        header = header.child(spacer()).child(forge(t, link, "review-forge"));
    }
    let frame = col().h_full().child(header).child(el().h(HAIRLINE).fill(t.border));
    let Some(link) = link else {
        let known = page.reviews.is_some() && s.detail.code.read;
        let words = if known { t!("review.nothing") } else { t!("review.loading") };
        let words = label(words, UI, t.text_secondary).role("status").wrap();
        return frame.child(col().key(crate::issue::PAGE).grow(1.0).center().px(16.0).child(words));
    };
    let title = label(issue.title.clone(), SECTION, t.title).wrap().role("heading").level(2);
    let run = link.session.as_ref().and_then(|id| s.detail.sessions.list.iter().find(|run| &run.id == id));
    let behind = bento_api::behind(&s.detail.sessions.list, link);
    let about = col()
        .w_full()
        .gap(20.0)
        .child(asked(s, t, issue.description.as_deref(), title))
        .children(crate::evidence::beside(s, t, run))
        .children(crate::decisions::view(s, t, "review", 2, behind.into_iter().rev()))
        .child(look_at(s, t, link, run))
        .children(crate::drafts::button(s, t, Place::Review).map(|ask| row().ml(-8.0).child(ask)))
        .children(crate::drafts::panel(s, t, &Place::Review));
    let code = diff(s, t, link, narrow);
    // On a short window, the decision scrolls with the rest.
    let (last, below) = if window.1 < SHORT { (Some(decision(s, t)), None) } else { (None, Some(decision(s, t))) };
    let below = below.map(|decision| col().w_full().child(el().h(HAIRLINE).fill(t.border)).child(decision));
    // As the page of an issue: the arrows scroll it, and opening it brings the keyboard here.
    let page = col()
        .key(crate::issue::PAGE)
        .focusable(true)
        .role("region")
        .label(format!("{} {}", t!("route.review"), issue.identifier))
        .scroll(ScrollSpec { stick_bottom: false });
    if window.0 < BESIDE {
        let content = col().w_full().gap(20.0).child(about).child(code);
        let content = col().w_full().padding(if narrow { 12.0 } else { 24.0 }).child(content);
        return frame.child(scroll_bar(t, page.child(content).children(last))).children(below);
    }
    let code = scroll_bar(t, page.child(col().w_full().padding(16.0).child(code)));
    // It takes the keyboard too: a long list of criteria has nothing else to stop on, and the arrows scroll it.
    let about = col()
        .key("review-about")
        .focusable(true)
        .role("region")
        .label(issue.title.clone())
        .focus_ring(1.0, -1.0, t.accent)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(col().w_full().child(col().w_full().padding(16.0).child(about)).children(last));
    let beside = row()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .child(col().grow(1.0).min_w(0.0).h_full().child(code))
        .child(el().w(HAIRLINE).h_full().fill(t.border))
        .child(col().w(ASIDE).h_full().child(scroll_bar(t, about)).children(below));
    frame.child(beside)
}

fn forge(t: &Theme, link: &ExternalLink, key: &str) -> El {
    let url = link.url.clone();
    small_button(t, t!("review.on-the-forge"), Tone::Secondary).key(key.to_owned()).on_press(
        move |s: &mut State, tx: &mut Tx| {
            if tx.open_url(&url).is_err() {
                s.fail(t!("code.open-failed"));
            }
        },
    )
}

/// The title, and the description on demand.
fn asked(s: &State, t: &Theme, description: Option<&str>, title: El) -> El {
    let part = col().w_full().gap(8.0).child(title);
    let Some(text) = description.filter(|text| !text.trim().is_empty()) else { return part };
    let open = s.detail.review.asked;
    let glyph = if open { &crate::icons::CHEVRON_DOWN } else { &crate::icons::CHEVRON_RIGHT };
    let toggle = icon_small_button(t, glyph, t!("review.description"), Tone::Secondary)
        .key("review-description")
        .expanded(open)
        .on_press(|s: &mut State| s.detail.review.asked = !s.detail.review.asked);
    let shown = open.then(|| crate::blocks::markdown(s, t, "review-description-text", text));
    part.child(row().child(toggle)).children(shown)
}

/// The CI, the size, the rounds and their cost, and what they said last time.
fn look_at(s: &State, t: &Theme, link: &ExternalLink, run: Option<&bento_api::AgentSession>) -> El {
    let page = &s.detail.review;
    let heading = label(t!("review.look-at"), SECTION, t.title).role("heading").level(2);
    let mut facts = row().gap(12.0).flex_wrap().center_y().children(crate::code::badge(t, link.ci_status));
    if let Some(diff) = page.now.as_ref().and_then(|read| read.diff.as_ref()) {
        let sum = |of: fn(&crate::code::DiffFile) -> usize| {
            diff.files.iter().fold(0usize, |sum, file| sum.saturating_add(of(file)))
        };
        let mut size = tn!("code.files", diff.files.len());
        if !diff.too_large {
            size = format!("{size} · +{} −{}", sum(|file| file.added), sum(|file| file.removed));
        }
        facts = facts.child(label(size, MINI, t.text_secondary));
    }
    let threads = crate::rounds::threads(&s.detail.sessions.list);
    let thread = run.and_then(|run| threads.iter().find(|thread| thread.iter().any(|other| other.id == run.id)));
    facts = facts.children(thread.map(|thread| crate::rounds::total(t, thread)));
    let mut part = col().w_full().gap(8.0).child(heading).child(facts);
    part = part.children(crate::code::merging(s, t, link, "review"));
    part = part.children(crate::merge_rules::beside(s, t, link));
    let me = s.me().map(|me| &me.member);
    let mine = |review: &&Review| review.url == link.url && review.author.is_some() && review.author.as_ref() == me;
    if let Some(last) = page.reviews.iter().flatten().find(mine) {
        let at = last.head.get(..7).unwrap_or(&last.head);
        let said = match last.verdict {
            Verdict::Approved => t!("review.you-approved", sha = at),
            Verdict::ChangesRequested => t!("review.you-asked", sha = at),
        };
        part = part.child(label(said, MINI, t.text_secondary).wrap());
        if !last.text.is_empty() {
            part = part.child(crate::blocks::markdown(s, t, "review-last", &last.text));
        }
        for note in &last.notes {
            let words = format!("{}:{} — {}", note.path, note.line, note.text);
            part = part.child(label(words, MINI, t.text_secondary).wrap());
        }
    }
    part
}

fn diff(s: &State, t: &Rc<Theme>, link: &ExternalLink, narrow: bool) -> El {
    let page = &s.detail.review;
    let heading = label(t!("review.changes"), SECTION, t.title).role("heading").level(2);
    let part = col().w_full().gap(8.0);
    let warn = |words: &str| label(words, UI, t.danger_text).wrap();
    let Some(now) = &page.now else {
        return part.child(heading).child(warn(t!("review.no-diff"))).child(row().child(forge(t, link, "review-read")));
    };
    let Some(read) = &now.diff else {
        return part.child(heading).child(label(t!("code.loading-changes"), UI, t.text_secondary).role("status"));
    };
    let mut head = row().gap(8.0).flex_wrap().center_y().child(heading);
    if page.before.is_some() && !read.too_large {
        let words = if page.since { t!("review.show-all") } else { t!("review.show-since") };
        head = head.child(small_button(t, words, Tone::Secondary).key("review-since").on_press(|s: &mut State| {
            s.detail.review.since = !s.detail.review.since;
            s.detail.review.compare();
        }));
    }
    let mut part = part.child(head);
    if read.too_large {
        part = part.child(warn(t!("review.too-large"))).child(row().child(forge(t, link, "review-read")));
    }
    if page.since {
        let mut words = t!("review.since-help").to_owned();
        if page.same > 0 {
            words = format!("{words} {}", tn!("review.unchanged", page.same));
        }
        part = part.child(label(words, MINI, t.text_secondary).wrap());
    }
    if page.rows.is_empty() {
        let words = if page.since { t!("review.nothing-since") } else { t!("review.empty") };
        return part.child(label(words, UI, t.text_secondary).role("status"));
    }
    let selected = page.rows.get(page.at).map(|(key, _)| key.clone()).unwrap_or_default();
    let colors = Rc::clone(t);
    let rows = col()
        .key("review-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            page.rows.len(),
            24.0,
            |s: &State, at| s.detail.review.rows.get(at).map_or("", |(key, _)| key.as_str()).into(),
            move |s: &State, at| line(s, &colors, at, narrow),
        )
        .virtual_rows_version(page.revision.wrapping_add(s.prose.version()))
        .reveal_selected(true)
        .virtual_selected_row(Some(selected.as_str()));
    // One Tab stop: the keys move inside. The lines are filled: they leave its focus ring some room.
    let list = col()
        .key(DIFF)
        .w_full()
        .padding(2.0)
        .radius(radius::CARD)
        .border(HAIRLINE, t.border_solid)
        .focusable(true)
        .role("listbox")
        .label(t!("review.changes-help"))
        .active_descendant(selected)
        .on_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| s.review_key(event, tx))
        .focus_ring(1.0, -1.0, t.accent)
        .child(rows);
    part.child(label(t!("review.keys"), MINI, t.text_secondary).wrap()).child(list)
}

/// Always there when there is more to see: it tells where in the page they are.
fn scroll_bar(t: &Theme, page: El) -> El {
    let bar = ScrollBarStyle::from_kit(&t.kit).thumb(t.field_border).thumb_hover(t.field_border_hover);
    // The bar is sized by a box of its own: not by what scrolls.
    let area = col().grow(1.0).min_h(0.0).w_full();
    area.child(bar.always_visible().fill_viewport(page).grow(1.0).min_h(0.0).w_full())
}

fn mark_name(mark: Mark) -> &'static str {
    match mark {
        Mark::Test => t!("review.test"),
        Mark::Migration => t!("review.migration"),
        Mark::Dependencies => t!("review.dependencies"),
    }
}

fn line(s: &State, t: &Theme, at: usize, narrow: bool) -> El {
    let page = &s.detail.review;
    let Some((key, of)) = page.rows.get(at) else { return el() };
    let here = page.at == at;
    let shown = row().w_full().role("option").checked(here).focusable(false);
    let chosen = key.clone();
    let choose = move |s: &mut State, tx: &mut Tx| {
        let page = &mut s.detail.review;
        let Some(at) = page.rows.iter().position(|(key, _)| *key == chosen) else { return };
        page.at = at;
        if let Some(Row::File(file)) = page.row() {
            page.toggle(file);
        }
        tx.focus(DIFF, false);
    };
    match *of {
        Row::File(n) => {
            let Some(file) = page.files.get(n) else { return el() };
            let folded = page.folded.contains(&file.path);
            let counts = if file.binary {
                t!("code.binary").to_owned()
            } else {
                format!("+{} −{}", file.count(Kind::Added), file.count(Kind::Removed))
            };
            let mark = mark(&file.path).map(mark_name);
            let state = if folded { t!("review.folded") } else { t!("review.unfolded") };
            let mut name = vec![file.path.as_str(), counts.as_str(), state];
            name.extend(mark);
            let name = name.join(", ");
            let glyph = if folded { &crate::icons::CHEVRON_RIGHT } else { &crate::icons::CHEVRON_DOWN };
            let head =
                shown.min_h(32.0).px(8.0).gap(8.0).center_y().fill(if here { t.tertiary_selected } else { t.sub });
            let head = if here { head.border(1.0, t.accent) } else { head };
            head.label(name)
                .child(rune::icon(glyph, 16.0).color(t.text_secondary).a11y_hidden())
                .child(label(file.path.clone(), CODE, t.text).truncate().min_w(0.0))
                .children(mark.map(|mark| pill(t, mark)))
                .child(spacer())
                .child(label(counts, MINI, t.text_secondary))
                .on_press(choose)
        }
        Row::Line(..) => {
            let Some((file, line)) = page.line(*of) else { return el() };
            let (sign, fill) = match line.kind {
                Kind::Hunk => ("", Some(t.sub)),
                Kind::Same => (" ", None),
                Kind::Added => ("+", Some(t.success_tint)),
                Kind::Removed => ("−", Some(t.danger_tint)),
                Kind::Undone => ("↩", None),
            };
            let what = match line.kind {
                Kind::Added => Some(t!("review.added")),
                Kind::Removed => Some(t!("review.removed")),
                Kind::Undone => Some(t!("review.undone")),
                Kind::Hunk | Kind::Same => None,
            };
            let number = (line.number > 0).then(|| line.number.to_string());
            let mut name: Vec<String> = number.iter().map(|n| t!("review.line", number = n)).collect();
            name.extend(what.map(str::to_owned));
            name.extend(line.fresh.then(|| t!("review.since-yours").to_owned()));
            name.push(line.text.clone());
            let note = page.note_at(&file.path, line).and_then(|at| page.draft.notes.get(at));
            name.extend(note.map(|noted| t!("review.your-note", text = noted.note.text)));
            let ink = if matches!(line.kind, Kind::Hunk | Kind::Undone) { t.text_secondary } else { t.text };
            // What the keyboard is on is framed: the fill already says what the line is.
            let mut shown = shown.items_start().label(name.join(", "));
            if let Some(fill) = fill {
                shown = shown.fill(fill);
            }
            if here {
                shown = shown.border(1.0, t.accent);
            }
            let fresh = el().w(3.0).h_full();
            let fresh = if line.fresh { fresh.fill(t.accent) } else { fresh };
            let gutter = label(number.unwrap_or_default(), CODE, t.text_secondary);
            shown
                .min_h(24.0)
                .child(fresh.a11y_hidden())
                .child(row().w(if narrow { 34.0 } else { 48.0 }).justify_end().child(gutter))
                .child(row().w(20.0).justify_center().child(label(sign, CODE, ink)))
                .child(
                    label(line.text.clone(), CODE, ink)
                        .spans(s.code_colors(t, *of))
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0)
                        .pr(8.0),
                )
                .on_press(choose)
        }
        Row::Note(n) => {
            let Some(noted) = page.draft.notes.get(n) else { return el() };
            let name = t!("review.your-note", text = noted.note.text);
            shown.px(12.0).py(8.0).gap(8.0).fill(t.card).label(name).child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(label(t!("review.note"), MINI_MEDIUM, t.text_secondary))
                    .child(label(noted.note.text.clone(), UI, t.text).wrap()),
            )
        }
    }
}

/// The decision, or the note being written, always in sight.
fn decision(s: &State, t: &Theme) -> El {
    let page = &s.detail.review;
    let bar = col().key("review-decision").w_full().px(16.0).py(12.0).gap(8.0).role("region");
    let mut bar = bar.label(t!("review.decision"));
    if let Some(message) = &s.notice {
        bar = bar.child(notice(t, message).mb(0.0));
    }
    let framed = |field: El| {
        let frame = row().w_full().px(10.0).py(6.0).radius(radius::CONTROL).border(1.0, t.field_border);
        frame.focus_within_ring(1.0, -1.0, t.accent).child(field)
    };
    if let Some((noted, text)) = &page.noting {
        let name = t!("review.note-on", path = noted.note.path, line = noted.note.line);
        let field = bare_field(t, NOTE, &name, text)
            .w_full()
            .min_h(40.0)
            .max_len(rules::INSTRUCTIONS_MAX)
            .on_edit_opt(|s: &mut State| s.detail.review.noting.as_mut().map(|(_, text)| text))
            .on_input_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
                let send = event.key == Key::Enter && event.mods.cmd;
                let done = send || event.key == Key::Escape;
                if done {
                    s.close_note(send, tx);
                }
                done
            });
        let cancel = small_button(t, t!("common.cancel"), Tone::Ghost).key("review-note-cancel");
        let keep = small_button(t, t!("review.keep-note"), Tone::Primary).key("review-note-keep");
        let buttons = row()
            .gap(8.0)
            .justify_end()
            .child(cancel.on_press(|s: &mut State, tx: &mut Tx| s.close_note(false, tx)))
            .child(keep.on_press(|s: &mut State, tx: &mut Tx| s.close_note(true, tx)));
        return bar.child(label(name, MINI_MEDIUM, t.text_secondary).truncate()).child(framed(field)).child(buttons);
    }
    let blocked = s.blocked();
    let why = blocked.map(|block| match block {
        Block::Loading => t!("review.loading"),
        Block::Moved => t!("review.moved"),
        Block::Behind => t!("review.behind"),
        Block::Unknown => t!("review.unknown-commit"),
        Block::Closed => t!("review.closed"),
        Block::NotTheirs => t!("review.not-yours"),
    });
    if let Some(why) = why {
        let mut line = row().gap(8.0).flex_wrap().center_y();
        line = line.child(label(why, UI, t.text).wrap().min_w(0.0));
        if blocked == Some(Block::Moved) {
            let load = small_button(t, t!("review.load-newer"), Tone::Primary).key("review-load");
            line = line.child(load.on_press(|s: &mut State, tx: &mut Tx| s.load_newer(tx)));
        }
        bar = bar.child(line);
    }
    if matches!(blocked, Some(Block::Closed | Block::NotTheirs)) {
        return bar;
    }
    let field = bare_field(t, "review-text", t!("review.text"), &page.draft.text)
        .w_full()
        .min_h(24.0)
        .max_h(120.0)
        .placeholder(t!("review.text-placeholder"), t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.detail.review.draft.text);
    let mut buttons = row().gap(8.0).flex_wrap().center_y();
    if !page.draft.notes.is_empty() {
        buttons = buttons.child(label(tn!("review.notes", page.draft.notes.len()), MINI, t.text_secondary));
    }
    // The keyboard has C; this is for everyone else.
    if page.row().and_then(|row| page.line(row)).is_some_and(|(_, line)| line.side().is_some()) {
        let write = small_button(t, t!("review.write-note"), Tone::Ghost).key("review-write-note");
        buttons = buttons.child(write.on_press(State::write_note));
    }
    let on = blocked.is_none() && !page.sending;
    let ask = button(t, t!("review.ask-for-changes"), Tone::Secondary, on)
        .key("review-ask")
        .on_press(|s: &mut State| s.decide(Verdict::ChangesRequested, false));
    let approve = button(t, t!("review.approve"), Tone::Primary, on)
        .key("review-approve")
        .on_press(|s: &mut State| s.decide(Verdict::Approved, false));
    let passed =
        |link: &&ExternalLink| matches!(link.ci_status, bento_api::CiStatus::Success | bento_api::CiStatus::None);
    let link = s.reviewed_link().filter(|link| crate::code::waits_for_merge(link)).filter(passed);
    let merge = link.map(|_| {
        button(t, t!("review.approve-and-merge"), Tone::Secondary, on)
            .key("review-approve-merge")
            .on_press(|s: &mut State| s.decide(Verdict::Approved, true))
    });
    bar.child(framed(field)).child(buttons.child(spacer()).child(ask).children(merge).child(approve))
}
