//! Where the code work of an issue stands (#186): its merge requests, forge issues and pipelines, with their CI. They
//! are written by an integration such as `bento-git`: without one, an issue has none, and nothing of this is shown.
//! A merge request's diff at its last push is an attachment of its link (#187): it reads without the forge.

use std::collections::BTreeSet;

use bento_api::{AskMerge, CiStatus, ExternalLink, LinkKind, LinkState, MergeState, Verdict};
use rune::{Color, El, Tx, col, el, row};

use crate::client::{Body, Failure};
use crate::route::Route;
use crate::state::{State, request};
use crate::theme::{CODE, MINI, SECTION, Theme, UI, hue};
use crate::ui::{Tone, label, small_button};

/// The external links of the open issue.
#[derive(Default)]
pub struct Code {
    pub list: Vec<ExternalLink>,
    /// The server answered.
    pub read: bool,
    /// The diff open under one of them.
    pub changes: Option<Changes>,
}

/// The diff of a link, as shown.
pub struct Changes {
    pub url: String,
    /// The attachment it was read from: a newer push brings another.
    pub attachment: String,
    /// None while it loads.
    pub diff: Option<Diff>,
    /// The files unfolded.
    pub open: BTreeSet<usize>,
}

/// The first line `bento-git` writes in a diff it kept the files of only.
const TOO_LARGE: &str = "bento: too large";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Diff {
    /// Only its files were kept.
    pub too_large: bool,
    pub files: Vec<DiffFile>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct DiffFile {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
    /// Its hunks, from the first `@@`.
    pub hunks: String,
}

/// Reads a unified diff in git's format, file by file.
pub fn parse(text: &str) -> Diff {
    let mut diff = Diff { too_large: text.starts_with(TOO_LARGE), files: Vec::new() };
    for line in text.lines() {
        if let Some(names) = line.strip_prefix("diff --git ") {
            // `a/old b/new`: the new name, which a rename gives.
            let path = names.rsplit_once(" b/").map_or(names, |(_, new)| new);
            diff.files.push(DiffFile { path: path.to_owned(), ..DiffFile::default() });
            continue;
        }
        let Some(file) = diff.files.last_mut() else { continue };
        if line.starts_with("Binary files ") {
            file.binary = true;
        } else if line.starts_with("@@") || !file.hunks.is_empty() {
            if line.starts_with('+') {
                file.added = file.added.saturating_add(1);
            } else if line.starts_with('-') {
                file.removed = file.removed.saturating_add(1);
            }
            file.hunks.push_str(line);
            file.hunks.push('\n');
        }
    }
    diff
}

/// The commit a diff was taken at, from the name `bento-git` gives its file: `diff-<sha>.diff`.
pub fn commit(name: &str) -> Option<&str> {
    let sha = name.strip_prefix("diff-")?.strip_suffix(".diff")?;
    (sha.len() >= 7 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then_some(sha)
}

impl Code {
    /// What is about code: pages have their own section (#210).
    pub fn code(&self) -> impl Iterator<Item = &ExternalLink> {
        self.list.iter().filter(|link| link.kind != LinkKind::Page)
    }
}

impl State {
    pub fn load_code(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let (path, id) = (format!("{workspace}/issues/{}/external_links", issue.id), issue.id.clone());
        self.get(&path, move |s, list: Result<Vec<ExternalLink>, Failure>, _| {
            if s.detail.issue().is_none_or(|issue| issue.id != id) {
                return;
            }
            match list {
                Ok(list) => {
                    s.detail.code.list = list;
                    s.detail.code.read = true;
                    s.begin_review();
                    s.reload_changes();
                    s.load_captures();
                    // An approved one can be merged from here.
                    if s.detail.code.list.iter().any(waits_for_merge) && !matches!(s.route, Route::Review { .. }) {
                        s.load_reviews();
                    }
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    /// Whether the commit it is at is approved.
    fn approved(&self, link: &ExternalLink) -> bool {
        let mut counts = self.detail.review.reviews.iter().flatten();
        let last = counts.find(|review| review.url == link.url && !review.outdated && !review.replaced);
        last.is_some_and(|review| review.verdict == Verdict::Approved)
    }

    pub fn ask_merge(&mut self, url: String, head: String) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let path = format!("{workspace}/issues/{}/external_links/merge", issue.id);
        let body = Body::json(&AskMerge { url, head });
        self.change(request("POST", &path, body), move |s, asked: Result<ExternalLink, Failure>, _| match asked {
            Ok(link) => {
                let shown = s.detail.code.list.iter_mut().find(|l| l.issue == link.issue && l.url == link.url);
                if let Some(shown) = shown {
                    *shown = link;
                }
                s.done(t!("code.merge-asked"));
            }
            Err(failure) => {
                s.load_code();
                s.fail(failure.message);
            }
        });
    }

    /// Shows the diff of the link under it, or folds it away.
    pub fn toggle_changes(&mut self, url: &str) {
        if self.detail.code.changes.as_ref().is_some_and(|open| open.url == url) {
            self.detail.code.changes = None;
            return;
        }
        let link = self.detail.code.list.iter().find(|link| link.url == url);
        let Some(attachment) = link.and_then(|link| link.attachment.clone()) else { return };
        self.detail.code.changes = Some(Changes { url: url.to_owned(), attachment, diff: None, open: BTreeSet::new() });
        self.load_changes();
    }

    /// A push brought a newer diff to the one open: it is read again.
    fn reload_changes(&mut self) {
        let Some(open) = &self.detail.code.changes else { return };
        let link = self.detail.code.list.iter().find(|link| link.url == open.url);
        match link.and_then(|link| link.attachment.clone()) {
            Some(newer) if newer != open.attachment => {
                if let Some(open) = &mut self.detail.code.changes {
                    (open.attachment, open.diff) = (newer, None);
                }
                self.load_changes();
            }
            Some(_) => {}
            None => self.detail.code.changes = None,
        }
    }

    fn load_changes(&mut self) {
        let (Some(workspace), Some(open)) = (self.workspace_path(), &self.detail.code.changes) else { return };
        let attachment = open.attachment.clone();
        let path = format!("{workspace}/attachments/{attachment}");
        self.client.send(request("GET", &path, Body::None), move |s, read, _| {
            let Some(open) = s.detail.code.changes.as_mut().filter(|open| open.attachment == attachment) else {
                return;
            };
            match read {
                Ok(bytes) => open.diff = Some(parse(&String::from_utf8_lossy(&bytes))),
                Err(failure) => {
                    s.detail.code.changes = None;
                    s.fail(failure.message);
                }
            }
        });
    }

    fn toggle_file(&mut self, n: usize) {
        if let Some(open) = &mut self.detail.code.changes
            && !open.open.remove(&n)
        {
            open.open.insert(n);
        }
    }
}

/// What people read of a CI status, and its color: the words carry it, the dot only repeats it.
pub fn ci(t: &Theme, status: CiStatus) -> Option<(&'static str, Color)> {
    let color = match status {
        CiStatus::None => return None,
        CiStatus::Pending | CiStatus::Canceled => t.text_tertiary,
        CiStatus::Running => Color::srgb(hue::STARTED),
        CiStatus::Success => t.success,
        CiStatus::Failure => t.danger,
    };
    Some((crate::issues::ci_name(status), color))
}

/// A dot and its words, such as "● CI failed".
pub fn badge(t: &Theme, status: CiStatus) -> Option<El> {
    let (words, color) = ci(t, status)?;
    Some(row().gap(4.0).center_y().child(el().size(8.0, 8.0).radius(4.0).fill(color).a11y_hidden()).child(label(
        words,
        MINI,
        t.text_secondary,
    )))
}

fn kind_name(kind: LinkKind) -> &'static str {
    match kind {
        LinkKind::MergeRequest => t!("code.merge-request"),
        LinkKind::Issue => t!("code.issue"),
        LinkKind::Pipeline => t!("code.pipeline"),
        LinkKind::Page => t!("code.page"),
    }
}

fn state_name(state: LinkState) -> &'static str {
    match state {
        LinkState::Open => t!("code.open"),
        LinkState::Draft => t!("code.draft"),
        LinkState::Merged => t!("code.merged"),
        LinkState::Closed => t!("code.closed"),
    }
}

/// An open merge request that Bento can have merged.
pub fn waits_for_merge(link: &ExternalLink) -> bool {
    link.mergeable && link.kind == LinkKind::MergeRequest && link.state == Some(LinkState::Open)
}

/// Where the merge of a merge request is, and the button that asks for it once it is approved.
pub fn merging(s: &State, t: &Theme, link: &ExternalLink, key: &str) -> Option<El> {
    if !matches!(link.state, Some(LinkState::Open | LinkState::Draft)) {
        return None;
    }
    let approved = s.approved(link);
    let state = link.merge.as_ref().map(|merge| merge.state);
    let words = link.merge.as_ref().and_then(|merge| match merge.state {
        MergeState::Asked => Some((t!("code.merging", who = s.issues.person_name(Some(&merge.by))), t.text_secondary)),
        MergeState::Refused => {
            Some((t!("code.merge-refused", why = merge.refusal.as_deref().unwrap_or_default()), t.danger_text))
        }
        // Approved since: there is nothing left to say of the one before.
        MergeState::Outdated => (!approved).then(|| (t!("code.merge-outdated").to_owned(), t.text_secondary)),
    });
    let own = s.detail.issue().is_some_and(|issue| s.may_edit(issue));
    let can = own && approved && waits_for_merge(link) && state != Some(MergeState::Asked);
    let button = can.then(|| link.head.clone()).flatten().map(|head| {
        let url = link.url.clone();
        let button = small_button(t, t!("code.merge"), Tone::Primary).key(format!("{key}-merge"));
        button.on_press(move |s: &mut State| s.ask_merge(url.clone(), head.clone()))
    });
    if words.is_none() && button.is_none() {
        return None;
    }
    let line = row().w_full().px(8.0).gap(8.0).center_y();
    let words = words.map(|(words, color)| label(words, MINI, color).wrap().min_w(0.0).shrink().role("status"));
    Some(line.children(words).children(button))
}

/// Narrower than this, its buttons go under the link.
const LINE: f32 = 280.0;

/// One link: what it is, its title, its state and CI. Pressing it opens the forge. A merge request with a diff has
/// a button that shows it below.
pub fn line(s: &State, t: &Theme, link: &ExternalLink, key: String) -> El {
    let review = crate::review::reviewable(link).then(|| s.account()?.current()).flatten().zip(s.detail.issue());
    let review = review.map(|(workspace, issue)| {
        let to = Route::Review {
            workspace: workspace.url_key.clone(),
            identifier: issue.identifier.clone(),
            url: link.url.clone(),
        };
        crate::ui::link(small_button(t, t!("route.review"), Tone::Secondary).key(format!("{key}-review")), to)
    });
    let Some(attachment) = &link.attachment else {
        let Some(review) = review else { return link_row(t, link, key) };
        let top = row().w_full().gap(4.0).flex_wrap().center_y();
        return top.child(link_row(t, link, key).grow(1.0).min_w(LINE)).child(review);
    };
    let open = s.detail.code.changes.as_ref().filter(|open| open.url == link.url);
    let url = link.url.clone();
    let toggle = small_button(t, t!("code.changes"), Tone::Ghost)
        .key(format!("{key}-changes"))
        .expanded(open.is_some())
        .on_press(move |s: &mut State| s.toggle_changes(&url));
    let top = row()
        .w_full()
        .gap(4.0)
        .flex_wrap()
        .center_y()
        .child(link_row(t, link, key.clone()).grow(1.0).min_w(LINE))
        .child(toggle)
        .children(review);
    let mut line = col().w_full().gap(4.0).child(top);
    if let Some(open) = open {
        let name = s.detail.attachments.list.iter().find(|file| &file.id == attachment).map(|f| f.file_name.as_str());
        line = line.child(changes(s, t, open, name.and_then(commit), &key));
    }
    line
}

/// The diff: what it was taken at, then each file with its counts, unfolded on demand. Its files are buttons, so
/// Tab goes from one to the next.
fn changes(s: &State, t: &Theme, open: &Changes, commit: Option<&str>, key: &str) -> El {
    let panel = col().key(format!("{key}-diff")).w_full().gap(2.0).pl(8.0);
    let Some(diff) = &open.diff else {
        return panel
            .child(label(t!("code.loading-changes"), MINI, t.text_secondary).live_region(rune::LiveRegion::Polite));
    };
    let (added, removed) =
        diff.files.iter().fold((0usize, 0usize), |(a, r), f| (a.saturating_add(f.added), r.saturating_add(f.removed)));
    let files = tn!("code.files", diff.files.len());
    let mut facts = vec![files];
    if !diff.too_large {
        facts.push(format!("+{added} −{removed}"));
    }
    if let Some(sha) = commit {
        facts.insert(0, t!("code.at-commit", sha = sha.get(..7).unwrap_or(sha)));
    }
    let mut panel = panel.child(label(facts.join(" · "), MINI, t.text_secondary));
    if diff.too_large {
        panel = panel.child(label(t!("code.too-large"), MINI, t.text_secondary).wrap());
    }
    for (n, file) in diff.files.iter().enumerate() {
        let unfolded = open.open.contains(&n);
        let counts = match (file.binary, diff.too_large) {
            (true, _) => t!("code.binary").to_owned(),
            (false, true) => String::new(),
            (false, false) => format!("+{} −{}", file.added, file.removed),
        };
        let mut head = row()
            .key(format!("{key}-file-{n}"))
            .w_full()
            .min_h(28.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(crate::theme::radius::SMALL)
            .child(label(file.path.clone(), CODE, t.text).grow(1.0).min_w(0.0).truncate())
            .child(label(counts, MINI, t.text_secondary));
        let shows = !file.binary && !diff.too_large && !file.hunks.is_empty();
        if shows {
            head = head
                .role("button")
                .focusable(true)
                .expanded(unfolded)
                .hover_fill(t.tertiary_hover)
                .on_press(move |s: &mut State| s.toggle_file(n));
        }
        panel = panel.child(head);
        if shows && unfolded {
            // A fence longer than any run of backticks in the diff.
            let fence = "`".repeat(
                file.hunks.split(|c| c != '`').map(str::len).max().unwrap_or_default().max(2).saturating_add(1),
            );
            let source = format!("{fence}diff\n{}{fence}\n", file.hunks);
            let key = format!("{key}-hunks-{n}");
            let drawn =
                s.prose.draw(t, &key, &source).unwrap_or_else(|| label(file.hunks.clone(), CODE, t.text).wrap());
            panel = panel.child(col().key(key).w_full().child(drawn));
        }
    }
    panel
}

fn link_row(t: &Theme, link: &ExternalLink, key: String) -> El {
    let title = link.title.clone().unwrap_or_else(|| link.url.clone());
    let facts: Vec<&str> = [Some(kind_name(link.kind)), link.state.map(state_name)].into_iter().flatten().collect();
    let url = link.url.clone();
    row()
        .key(key)
        .w_full()
        .min_h(32.0)
        .px(8.0)
        .gap(8.0)
        .flex_wrap()
        .center_y()
        .radius(crate::theme::radius::SMALL)
        .hover_fill(t.tertiary_hover)
        .role("link")
        .child(label(title, UI, t.text).grow(1.0).min_w(140.0).truncate())
        .child(label(facts.join(" · "), MINI, t.text_secondary))
        .children(badge(t, link.ci_status))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if tx.open_url(&url).is_err() {
                s.fail(t!("code.open-failed"));
            }
        })
}

/// The "Code" section of the issue page, when the issue has something there.
pub fn view(s: &State, t: &Theme) -> Option<El> {
    let shown = |(n, link): (usize, &ExternalLink)| {
        let key = format!("code-{n}");
        let merging = merging(s, t, link, &key);
        col().key(format!("{key}-line")).w_full().gap(4.0).child(line(s, t, link, key)).children(merging)
    };
    let lines: Vec<El> = s.detail.code.code().enumerate().map(shown).collect();
    if lines.is_empty() {
        return None;
    }
    let heading = label(t!("code.code"), SECTION, t.title).role("heading").level(2);
    let list = col().gap(2.0).role("list").label(t!("code.code")).children(lines);
    Some(col().key("code").w_full().gap(8.0).child(heading).child(list))
}
