//! What was decided while an agent worked (#316): its choices with their reasons, and the answers people gave it.

use bento_api::{AgentSession, Decision};
use rune::{El, col};

use crate::state::State;
use crate::theme::{MINI, SECTION, Theme, UI, UI_MEDIUM};
use crate::ui::label;

/// Those of these runs, the first run first. `key` tells this list from another on the page.
pub fn view<'a>(
    s: &State,
    t: &Theme,
    key: &str,
    level: u32,
    runs: impl Iterator<Item = &'a AgentSession>,
) -> Option<El> {
    let lines: Vec<El> = runs.flat_map(|run| &run.decisions).map(|decision| line(s, t, decision)).collect();
    if lines.is_empty() {
        return None;
    }
    let (style, ink) = if level == 2 { (SECTION, t.title) } else { (UI_MEDIUM, t.text) };
    let heading = label(t!("decisions.title"), style, ink).role("heading").level(level);
    let list = col().gap(8.0).role("list").label(t!("decisions.title")).children(lines);
    Some(col().key(format!("decisions-{key}")).w_full().gap(4.0).child(heading).child(list))
}

fn line(s: &State, t: &Theme, decision: &Decision) -> El {
    let what = match &decision.answered_by {
        Some(who) => t!("decisions.answered", who = s.issues.person_name(Some(who)), answer = decision.what),
        None => decision.what.clone(),
    };
    let details = [
        decision.question.as_ref().map(|question| t!("decisions.asked", question = question)),
        decision.why.as_ref().map(|why| t!("decisions.why", why = why)),
        decision.instead_of.as_ref().map(|other| t!("decisions.instead-of", other = other)),
    ];
    let details = details.into_iter().flatten().map(|words| label(words, MINI, t.text_secondary).wrap());
    col().w_full().gap(2.0).role("listitem").child(label(what, UI, t.text).wrap()).children(details)
}
