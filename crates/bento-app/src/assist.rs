//! What helps a team sort an issue (#166): the triage queue it waits in, its deadline, and what AI suggests about it.

use bento_api::{
    AiMode, CriterionDraft, Issue, IssueChange, NewRelation, Priority, RelationKind, StateCategory, Suggestion,
    SuggestionStatus, rules,
};
use rune::{El, col, row};

use crate::client::{Body, Failure};
use crate::issue::moment;
use crate::issues::priority_name;
use crate::state::{State, request};
use crate::theme::{MINI, SECTION, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{Tone, label, small_button};

/// What the page knows of it besides the issue. Emptied with the page.
#[derive(Default)]
pub struct Assist {
    /// `None` until the server answers; `Some(None)` when none was asked, or it was dismissed.
    pub suggestion: Option<Option<Suggestion>>,
}

impl State {
    /// The suggestion about the open issue, and whether its team may ask for one.
    pub fn load_assist(&mut self) {
        let Some(team) = self.detail.issue().map(|issue| issue.team.clone()) else { return };
        self.load_ai(Some(&team));
        self.load_suggestion();
    }

    pub fn load_suggestion(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let id = issue.id.clone();
        let path = format!("{workspace}/issues/{id}/suggestion");
        self.get(&path, move |s, found: Result<Suggestion, Failure>, _| {
            if s.detail.issue().is_none_or(|issue| issue.id != id) {
                return;
            }
            match found {
                Ok(found) => {
                    s.load_duplicates(&found.duplicates);
                    s.detail.assist.suggestion = Some(Some(found));
                }
                Err(failure) if failure.status == 404 => s.detail.assist.suggestion = Some(None),
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    /// The issues it may duplicate, to name them. Five at most.
    fn load_duplicates(&mut self, ids: &[String]) {
        let Some(workspace) = self.workspace_path() else { return };
        let unknown: Vec<&String> = ids.iter().filter(|id| self.issues.known_one(id).is_none()).collect();
        for id in unknown {
            self.get(&format!("{workspace}/issues/{id}"), |s, found: Result<Issue, Failure>, _| {
                if let Ok(found) = found {
                    s.issues.put(found);
                }
            });
        }
    }

    fn ask_ai(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let id = issue.id.clone();
        let path = format!("{workspace}/issues/{id}/suggestion");
        self.change(request("POST", &path, Body::None), move |s, asked: Result<Suggestion, Failure>, _| match asked {
            Ok(asked) if s.detail.issue().is_some_and(|issue| issue.id == id) => {
                s.detail.assist.suggestion = Some(Some(asked));
            }
            Ok(_) => {}
            Err(failure) => s.fail(failure.message),
        });
    }

    fn dismiss_suggestion(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let id = issue.id.clone();
        let path = format!("{workspace}/issues/{id}/suggestion");
        self.detail.assist.suggestion = Some(None);
        // No body comes back.
        self.client.send(request("DELETE", &path, Body::None), move |s, gone, _| {
            if let Err(failure) = gone {
                s.fail(failure.message);
                s.load_suggestion();
            }
        });
    }

    /// What the suggestion says the issue lacks: its priority, its labels, its assignee. The labels add up.
    fn suggested_change(&self) -> IssueChange {
        let (Some(issue), Some(Some(suggestion))) = (self.detail.issue(), &self.detail.assist.suggestion) else {
            return IssueChange::default();
        };
        let mut change = IssueChange::default();
        if let Some(priority) = suggestion.priority.filter(|p| *p != Priority::None && *p != issue.priority) {
            change.priority = Some(priority);
        }
        let mut labels = issue.labels.clone();
        labels.extend(suggestion.labels.iter().filter(|id| !issue.labels.contains(id)).cloned());
        if labels != issue.labels {
            change.labels = Some(labels);
        }
        if let Some(assignee) = suggestion.assignee.clone().filter(|_| issue.assignee.is_none()) {
            change.assignee = Some(Some(assignee));
        }
        change
    }

    /// The criteria it suggests that the issue does not have. None until its own are known.
    fn suggested_criteria(&self) -> Vec<&String> {
        let (Some(own), Some(Some(suggestion))) = (&self.detail.criteria.list, &self.detail.assist.suggestion) else {
            return Vec::new();
        };
        let room = rules::CRITERIA_MAX.saturating_sub(own.len());
        suggestion.criteria.iter().filter(|text| own.iter().all(|c| c.text != **text)).take(room).collect()
    }

    fn apply_suggestion(&mut self) {
        let change = self.suggested_change();
        if change != IssueChange::default() {
            self.save(&change);
        }
        if self.suggested_criteria().is_empty() {
            self.dismiss_suggestion();
        }
    }

    /// Adds the criteria it suggests after those the issue has: agents are judged by them, so they are taken apart.
    fn take_criteria(&mut self) {
        let mut list = self.criterion_drafts();
        list.extend(self.suggested_criteria().into_iter().map(|text| CriterionDraft { id: None, text: text.clone() }));
        self.save_criteria(&list, |s, _| {
            let more = s.detail.assist.suggestion.iter().flatten().any(|found| !found.duplicates.is_empty());
            if !more && s.suggested_criteria().is_empty() && s.suggested_change() == IssueChange::default() {
                s.dismiss_suggestion();
            }
        });
    }

    /// Marks the open issue as a duplicate of another, as the suggestion says.
    fn mark_duplicate(&mut self, of: String) {
        self.relate(Some(NewRelation { kind: RelationKind::Duplicates, issue: of }), None);
    }

    /// Keeps it in the team: out of triage, where it is.
    fn accept(&mut self) {
        self.save(&IssueChange { triage: Some(false), ..IssueChange::default() });
    }

    /// Out of triage, canceled.
    fn decline(&mut self) {
        let Some(issue) = self.detail.issue() else { return };
        let canceled =
            self.issues.states_of(&issue.team).iter().find(|state| state.category == StateCategory::Canceled);
        let Some(canceled) = canceled.map(|state| state.id.clone()) else {
            return self.fail(t!("assist.no-canceled-state"));
        };
        self.save(&IssueChange { triage: Some(false), state: Some(canceled), ..IssueChange::default() });
    }
}

fn button(t: &Theme, name: &str, key: &str, tone: Tone, then: fn(&mut State)) -> El {
    small_button(t, name, tone).key(key.to_owned()).on_press(move |s: &mut State| then(s))
}

pub(crate) fn panel(t: &Theme, key: &str) -> El {
    col()
        .key(key.to_owned())
        .w_full()
        .gap(8.0)
        .px(12.0)
        .py(12.0)
        .radius(radius::CONTROL)
        .border(crate::theme::HAIRLINE, t.border)
}

/// Above its description: whether it waits in triage, its deadline, and what AI suggests about it.
pub fn view(s: &State, t: &Theme, editable: bool) -> Option<El> {
    let issue = s.detail.issue()?;
    let mut parts = Vec::new();
    if issue.triage {
        let words = t!("assist.triage");
        let mut line = row().gap(8.0).center_y().child(label(words, UI, t.text).wrap().grow(1.0).min_w(0.0));
        if editable {
            line = line
                .child(button(t, t!("assist.accept"), "triage-accept", Tone::Primary, State::accept))
                .child(button(t, t!("assist.decline"), "triage-decline", Tone::Secondary, State::decline));
        }
        parts.push(panel(t, "triage").role("status").child(line));
    }
    let open = issue.completed_at.is_none() && issue.canceled_at.is_none();
    if let Some(due) = issue.sla_due_at.as_deref().filter(|_| open) {
        let words = t!("assist.sla-due", moment = moment(due));
        parts.push(label(words, MINI, t.text_secondary).key("sla-due"));
    }
    parts.extend(suggestion(s, t, editable));
    (!parts.is_empty()).then(|| col().key("assist").w_full().gap(8.0).children(parts))
}

fn suggestion(s: &State, t: &Theme, editable: bool) -> Option<El> {
    let assist = &s.detail.assist;
    let found = assist.suggestion.as_ref()?.as_ref();
    let Some(found) = found else {
        if !editable || s.ai_mode(Some(&s.detail.issue()?.team)) == AiMode::Off {
            return None;
        }
        return Some(row().key("ai").child(button(t, t!("assist.ask-ai"), "ai-ask", Tone::Secondary, State::ask_ai)));
    };
    let heading = label(t!("assist.ai-suggestion"), SECTION, t.title).role("heading").level(2);
    let mut box_ = panel(t, "ai").child(heading);
    let mut actions = row().key("ai-actions").gap(8.0);
    match found.status {
        SuggestionStatus::Pending => {
            let who = if found.via == AiMode::Agent { t!("assist.agent-reading") } else { t!("assist.model-reading") };
            box_ = box_.child(label(who, UI, t.text_secondary).role("status"));
        }
        SuggestionStatus::Failed => {
            let why = found.error.clone().unwrap_or_else(|| t!("assist.session-ended").into());
            box_ = box_.child(label(t!("assist.no-suggestion", why = why), UI, t.danger_text).wrap().role("alert"));
            if editable {
                actions = actions.child(button(t, t!("assist.ask-again"), "ai-again", Tone::Secondary, State::ask_ai));
            }
        }
        SuggestionStatus::Ready => {
            box_ = box_.children(answer(s, t, found, editable));
            if editable && s.suggested_change() != IssueChange::default() {
                actions =
                    actions.child(button(t, t!("assist.apply"), "ai-apply", Tone::Primary, State::apply_suggestion));
            }
        }
    }
    if editable && found.status != SuggestionStatus::Pending {
        actions = actions.child(button(t, t!("assist.dismiss"), "ai-dismiss", Tone::Ghost, State::dismiss_suggestion));
    }
    Some(box_.child(actions))
}

/// What it suggests, and the buttons that take it.
fn answer(s: &State, t: &Theme, found: &Suggestion, editable: bool) -> Vec<El> {
    let mut lines = Vec::new();
    if let Some(summary) = &found.summary {
        lines.push(label(summary.clone(), UI, t.text).wrap().key("ai-summary"));
    }
    let mut properties = Vec::new();
    if let Some(priority) = found.priority.filter(|priority| *priority != Priority::None) {
        properties.push(t!("assist.suggest-priority", priority = priority_name(priority).to_lowercase()));
    }
    let names: Vec<String> =
        found.labels.iter().filter_map(|id| s.labels.get(id)).map(|label| label.name.clone()).collect();
    if !names.is_empty() {
        properties.push(t!("assist.suggest-labels", labels = names.join(", ")));
    }
    if let Some(assignee) = &found.assignee {
        properties.push(t!("assist.suggest-assignee", name = s.issues.person_name(Some(assignee))));
    }
    if !properties.is_empty() {
        let words = t!("assist.suggests", properties = properties.join(", "));
        lines.push(label(words, UI, t.text_secondary).wrap().key("ai-properties"));
    }
    let criteria = s.suggested_criteria();
    if !criteria.is_empty() {
        let each = criteria.iter().map(|text| label(format!("• {text}"), UI, t.text).wrap().role("listitem"));
        lines.push(label(t!("assist.criteria"), UI_MEDIUM, t.text));
        let name = t!("assist.criteria");
        lines.push(col().key("ai-criteria").gap(4.0).role("list").label(name).children(each));
        if editable {
            let add = button(t, t!("assist.add-criteria"), "ai-add-criteria", Tone::Secondary, State::take_criteria);
            lines.push(row().child(add));
        }
    }
    for (at, id) in found.duplicates.iter().enumerate() {
        let name = s.issues.known_one(id).map_or_else(
            || t!("assist.another-issue").to_owned(),
            |other| format!("{} {}", other.identifier, other.title),
        );
        let mut line =
            row().key(format!("ai-duplicate-{at}")).gap(8.0).center_y().child(
                label(t!("assist.may-duplicate", name = name), UI_MEDIUM, t.text).truncate().grow(1.0).min_w(0.0),
            );
        if editable {
            let of = id.clone();
            let mark =
                small_button(t, t!("assist.mark-duplicate"), Tone::Secondary).key(format!("ai-mark-duplicate-{at}"));
            line = line.child(mark.on_press(move |s: &mut State| s.mark_duplicate(of.clone())));
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(label(t!("assist.nothing"), UI, t.text_secondary));
    }
    lines
}
