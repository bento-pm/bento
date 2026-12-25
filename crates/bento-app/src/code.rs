//! Where the code work of an issue stands (#186): its merge requests, forge issues and pipelines, with their CI. They
//! are written by an integration such as `bento-git`: without one, an issue has none, and nothing of this is shown.

use bento_api::{CiStatus, ExternalLink, LinkKind, LinkState};
use rune::{Color, El, Tx, col, el, row};

use crate::client::Failure;
use crate::state::State;
use crate::theme::{MINI, SECTION, Theme, UI, hue};
use crate::ui::label;

/// The external links of the open issue.
#[derive(Default)]
pub struct Code {
    pub list: Vec<ExternalLink>,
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
                Ok(list) => s.detail.code.list = list,
                Err(failure) => s.fail(failure.message),
            }
        });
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
        LinkKind::MergeRequest => "Merge request",
        LinkKind::Issue => "Issue",
        LinkKind::Pipeline => "Pipeline",
        LinkKind::Page => "Page",
    }
}

fn state_name(state: LinkState) -> &'static str {
    match state {
        LinkState::Open => "Open",
        LinkState::Draft => "Draft",
        LinkState::Merged => "Merged",
        LinkState::Closed => "Closed",
    }
}

/// One link: what it is, its title, its state and CI. Pressing it opens the forge.
pub fn line(t: &Theme, link: &ExternalLink, key: String) -> El {
    let title = link.title.clone().unwrap_or_else(|| link.url.clone());
    let facts: Vec<&str> = [Some(kind_name(link.kind)), link.state.map(state_name)].into_iter().flatten().collect();
    let url = link.url.clone();
    row()
        .key(key)
        .w_full()
        .min_h(32.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(crate::theme::radius::SMALL)
        .hover_fill(t.tertiary_hover)
        .role("link")
        .child(label(title, UI, t.text).grow(1.0).min_w(0.0).truncate())
        .child(label(facts.join(" · "), MINI, t.text_secondary))
        .children(badge(t, link.ci_status))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if tx.open_url(&url).is_err() {
                s.fail("The link could not be opened.");
            }
        })
}

/// The "Code" section of the issue page, when the issue has something there.
pub fn view(s: &State, t: &Theme) -> Option<El> {
    let lines: Vec<El> = s.detail.code.code().enumerate().map(|(n, link)| line(t, link, format!("code-{n}"))).collect();
    if lines.is_empty() {
        return None;
    }
    let heading = label("Code", SECTION, t.title).role("heading").level(2);
    let list = col().gap(2.0).role("list").label("Code").children(lines);
    Some(col().key("code").w_full().gap(8.0).child(heading).child(list))
}
