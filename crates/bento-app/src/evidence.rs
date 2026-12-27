//! What an agent says of each criterion of its issue (#303), on the card of its run. It is its word: nothing here is
//! green, which is for what was checked elsewhere, such as the CI.

use bento_api::{AgentSession, Criterion, Evidence, EvidenceKind, EvidenceResult, SessionStatus};
use rune::{El, Tx, col, el, row};

use crate::blocks::markdown;
use crate::icons;
use crate::state::State;
use crate::theme::{CODE, MINI, SECTION, Theme, UI, UI_MEDIUM};
use crate::ui::{Tone, icon_button, label, pill, small_button};

fn result_name(result: EvidenceResult) -> &'static str {
    match result {
        EvidenceResult::Met => t!("evidence.met"),
        EvidenceResult::NotMet => t!("evidence.not-met"),
        EvidenceResult::NotChecked => t!("evidence.not-checked"),
    }
}

fn kind_name(kind: EvidenceKind) -> &'static str {
    match kind {
        EvidenceKind::Test => t!("evidence.test"),
        EvidenceKind::Capture => t!("evidence.capture"),
        EvidenceKind::Page => t!("evidence.page"),
        EvidenceKind::Output => t!("evidence.output"),
        EvidenceKind::Note => t!("evidence.note"),
    }
}

/// A capture that came with a run is shown there, not among the files of the issue.
pub fn holds(s: &State, attachment: &str) -> bool {
    let mut said = s.detail.sessions.list.iter().flat_map(|session| &session.evidence);
    said.any(|evidence| evidence.attachment.as_deref() == Some(attachment))
}

impl State {
    /// The files of proofs that came after those of the issue were read.
    pub fn load_proof_files(&mut self) {
        let known = &self.detail.attachments.list;
        let said = self.detail.sessions.list.iter().flat_map(|session| &session.evidence);
        let mut files = said.filter_map(|evidence| evidence.attachment.as_ref());
        if files.any(|id| !known.iter().any(|file| &file.id == id)) {
            self.load_attachments();
        }
    }

    fn toggle_proof(&mut self, key: &str) {
        let open = &mut self.detail.sessions.proofs;
        if !open.remove(key) {
            open.insert(key.to_owned());
        }
    }
}

/// The criteria, each with what the run says of it, then what it said of those taken off since. Nothing for a run that
/// says nothing, but the last one: once it succeeded, what it left unproved shows.
pub fn view(s: &State, t: &Theme, session: &AgentSession) -> Option<El> {
    let criteria = s.detail.criteria.list.as_deref()?;
    let last = s.detail.sessions.list.first().is_some_and(|first| first.id == session.id);
    let unproved = last && session.status == SessionStatus::Succeeded && !session.suggest && !criteria.is_empty();
    if session.evidence.is_empty() && !unproved {
        return None;
    }
    let about = |id: &str| session.evidence.iter().find(|evidence| evidence.criterion == id);
    let holds = |criterion: &&Criterion| {
        about(&criterion.id)
            .is_some_and(|e| e.result == EvidenceResult::Met && !e.outdated && e.wording == criterion.text)
    };
    let met = criteria.iter().filter(holds).count();
    let heading = row()
        .gap(8.0)
        .center_y()
        .child(label(t!("evidence.says-the-agent"), UI_MEDIUM, t.text).role("heading").level(3))
        .child(label(t!("evidence.met-of", met = met, all = criteria.len()), MINI, t.text_secondary));
    let asked = criteria.iter().map(|criterion| line(s, t, &session.id, Some(criterion), about(&criterion.id), false));
    let gone = session.evidence.iter().filter(|e| !criteria.iter().any(|criterion| criterion.id == e.criterion));
    let list = col().gap(2.0).role("list").label(t!("evidence.says-the-agent")).children(asked);
    let list = list.children(gone.map(|evidence| line(s, t, &session.id, None, Some(evidence), false)));
    Some(col().key(format!("proofs-{}", session.id)).w_full().gap(4.0).child(heading).child(list))
}

/// The criteria with the proofs of the run behind a merge request, open: those without a proof that holds come first.
pub fn beside(s: &State, t: &Theme, run: Option<&AgentSession>) -> Option<El> {
    let criteria = s.detail.criteria.list.as_deref().filter(|list| !list.is_empty())?;
    let about = |criterion: &Criterion| run?.evidence.iter().find(|evidence| evidence.criterion == criterion.id);
    let holds = |criterion: &Criterion| {
        about(criterion).is_some_and(|e| e.result == EvidenceResult::Met && !e.outdated && e.wording == criterion.text)
    };
    let mut sorted: Vec<&Criterion> = criteria.iter().collect();
    sorted.sort_by_key(|criterion| holds(criterion));
    let met = criteria.iter().filter(|criterion| holds(criterion)).count();
    let heading = row()
        .gap(8.0)
        .flex_wrap()
        .center_y()
        .child(label(t!("criteria.done-when"), SECTION, t.title).role("heading").level(2))
        .child(label(t!("attention.proved", proved = met, all = criteria.len()), MINI, t.text_secondary));
    let id = run.map_or("none", |run| run.id.as_str());
    let lines = sorted.into_iter().map(|criterion| line(s, t, id, Some(criterion), about(criterion), true));
    let list = col().gap(4.0).role("list").label(t!("criteria.done-when")).children(lines);
    Some(col().key("review-criteria").w_full().gap(8.0).child(heading).child(list))
}

/// One criterion, and its proof under it: on demand, or `always`.
fn line(s: &State, t: &Theme, run: &str, now: Option<&Criterion>, evidence: Option<&Evidence>, always: bool) -> El {
    let id = now.map(|c| &c.id).or(evidence.map(|e| &e.criterion)).map(String::as_str).unwrap_or_default();
    let key = format!("proof-{run}-{id}");
    let words = now.map(|c| &c.text).or(evidence.map(|e| &e.wording)).cloned().unwrap_or_default();
    let mut marks = Vec::new();
    if let Some(evidence) = evidence {
        match now {
            None => marks.push(t!("evidence.no-longer-asked")),
            Some(now) if now.text != evidence.wording => marks.push(t!("evidence.earlier-wording")),
            Some(_) => {}
        }
        if evidence.outdated {
            marks.push(t!("evidence.outdated"));
        }
    }
    let ink = match evidence.map(|e| e.result) {
        Some(EvidenceResult::NotMet) => t.danger,
        Some(EvidenceResult::Met) if marks.is_empty() => t.text,
        _ => t.border_solid,
    };
    let mut what = col().grow(1.0).min_w(0.0).gap(4.0).child(markdown(s, t, &format!("{key}-text"), &words));
    if !marks.is_empty() {
        what = what.child(row().gap(4.0).flex_wrap().children(marks.into_iter().map(|mark| pill(t, mark))));
    }
    let said = evidence.map_or(t!("evidence.none"), |e| result_name(e.result));
    let said = row()
        .w(112.0)
        .h(20.0)
        .gap(6.0)
        .center_y()
        .child(el().size(8.0, 8.0).radius(4.0).fill(ink).a11y_hidden())
        .child(label(said, MINI, t.text_secondary));
    let head = row().key(key.clone()).w_full().min_h(28.0).px(4.0).py(4.0).gap(8.0).items_start();
    let head = head.child(said).child(what);
    let item = col().w_full().role("listitem");
    let Some(evidence) = evidence else { return item.child(head) };
    if always {
        return item.child(head).child(details(s, t, now, evidence, &key));
    }
    let open = s.detail.sessions.proofs.contains(&key);
    let toggled = key.clone();
    let chevron = if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT };
    let toggle = icon_button(t, chevron, &t!("evidence.proof-of", text = words))
        .key(format!("{key}-toggle"))
        .size(24.0, 24.0)
        .hover_fill(t.tertiary_hover)
        .expanded(open)
        .on_press(move |s: &mut State| s.toggle_proof(&toggled));
    let item = item.child(head.child(toggle));
    if open { item.child(details(s, t, now, evidence, &key)) } else { item }
}

fn details(s: &State, t: &Theme, now: Option<&Criterion>, evidence: &Evidence, key: &str) -> El {
    let mut facts = vec![kind_name(evidence.kind).to_owned()];
    match &evidence.head {
        Some(sha) => facts.push(t!("code.at-commit", sha = sha.get(..7).unwrap_or(sha))),
        // Whoever has no merge request has no commit to tell.
        None if s.detail.code.list.iter().any(|link| link.head.is_some()) => {
            facts.push(t!("evidence.no-commit").to_owned());
        }
        None => {}
    }
    let mut part = col().key(format!("{key}-details")).w_full().pl(20.0).pb(8.0).gap(4.0);
    part = part.child(label(facts.join(" · "), MINI, t.text_secondary));
    if now.is_some_and(|now| now.text != evidence.wording) {
        part = part.child(label(t!("evidence.was", wording = evidence.wording), MINI, t.text_secondary).wrap());
    }
    let written = matches!(evidence.kind, EvidenceKind::Test | EvidenceKind::Output);
    part = part.child(label(evidence.text.clone(), if written { CODE } else { UI }, t.text).wrap());
    let file = s.detail.attachments.list.iter().find(|file| evidence.attachment.as_ref() == Some(&file.id));
    if file.is_some() {
        part = part.child(crate::attachments::files(s, t, &format!("{key}-files"), file, false));
    }
    if let Some(url) = evidence.url.clone() {
        let open = small_button(t, t!("evidence.open"), Tone::Secondary).key(format!("{key}-open"));
        part = part.child(row().child(open.on_press(move |s: &mut State, tx: &mut Tx| {
            if tx.open_url(&url).is_err() {
                s.fail(t!("evidence.open-failed"));
            }
        })));
    }
    part
}
