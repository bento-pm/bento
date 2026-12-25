//! What helps a team sort an issue (#166): the triage queue it waits in, its deadline, and what AI suggests about it.

use bento_api::{
    AiMode, Issue, IssueChange, NewRelation, Priority, RelationKind, StateCategory, Suggestion, SuggestionStatus,
    TeamFlow, WorkspaceAi,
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
    /// How the issue's team makes suggestions: its own choice, else the workspace's. `None` until both answer.
    team_ai: Option<Option<AiMode>>,
    workspace_ai: Option<AiMode>,
}

impl Assist {
    /// AI is on for the issue's team.
    fn on(&self) -> bool {
        match (self.team_ai, self.workspace_ai) {
            (Some(Some(mode)), _) | (Some(None), Some(mode)) => mode != AiMode::Off,
            _ => false,
        }
    }
}

impl State {
    /// The suggestion about the open issue, and whether its team may ask for one.
    pub fn load_assist(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let (id, team) = (issue.id.clone(), issue.team.clone());
        let here = id.clone();
        self.get(&format!("{workspace}/teams/{team}/flow"), move |s, flow: Result<TeamFlow, Failure>, _| {
            if s.detail.issue().is_some_and(|issue| issue.id == here) {
                s.detail.assist.team_ai = Some(flow.ok().and_then(|flow| flow.ai));
            }
        });
        let here = id;
        self.get(&format!("{workspace}/ai"), move |s, ai: Result<WorkspaceAi, Failure>, _| {
            if s.detail.issue().is_some_and(|issue| issue.id == here) {
                s.detail.assist.workspace_ai = Some(ai.map_or(AiMode::Off, |ai| ai.mode));
            }
        });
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

    /// Takes what the suggestion says the issue lacks: its priority, its labels, its assignee. The labels add up.
    fn apply_suggestion(&mut self) {
        let (Some(issue), Some(Some(suggestion))) = (self.detail.issue(), &self.detail.assist.suggestion) else {
            return;
        };
        let mut change = IssueChange::default();
        if let Some(priority) = suggestion.priority.filter(|priority| *priority != issue.priority) {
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
        if change != IssueChange::default() {
            self.save(&change);
        }
        self.dismiss_suggestion();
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
            return self.fail("This team has no canceled state to decline into.");
        };
        self.save(&IssueChange { triage: Some(false), state: Some(canceled), ..IssueChange::default() });
    }
}

fn button(t: &Theme, name: &str, key: &str, tone: Tone, then: fn(&mut State)) -> El {
    small_button(t, name, tone).key(key.to_owned()).on_press(move |s: &mut State| then(s))
}

fn panel(t: &Theme, key: &str) -> El {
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
        let words = "Waiting in triage: someone outside the team filed it. Accept it to work on it.";
        let mut line = row().gap(8.0).center_y().child(label(words, UI, t.text).wrap().grow(1.0).min_w(0.0));
        if editable {
            line = line.child(button(t, "Accept", "triage-accept", Tone::Primary, State::accept)).child(button(
                t,
                "Decline",
                "triage-decline",
                Tone::Secondary,
                State::decline,
            ));
        }
        parts.push(panel(t, "triage").role("status").child(line));
    }
    let open = issue.completed_at.is_none() && issue.canceled_at.is_none();
    if let Some(due) = issue.sla_due_at.as_deref().filter(|_| open) {
        let words = format!("Deadline for its priority: {}", moment(due));
        parts.push(label(words, MINI, t.text_secondary).key("sla-due"));
    }
    parts.extend(suggestion(s, t, editable));
    (!parts.is_empty()).then(|| col().key("assist").w_full().gap(8.0).children(parts))
}

fn suggestion(s: &State, t: &Theme, editable: bool) -> Option<El> {
    let assist = &s.detail.assist;
    let found = assist.suggestion.as_ref()?.as_ref();
    let Some(found) = found else {
        if !(editable && assist.on()) {
            return None;
        }
        return Some(row().key("ai").child(button(t, "Ask AI to sort it", "ai-ask", Tone::Secondary, State::ask_ai)));
    };
    let heading = label("AI suggestion", SECTION, t.title).role("heading").level(2);
    let mut box_ = panel(t, "ai").child(heading);
    let mut actions = row().key("ai-actions").gap(8.0);
    match found.status {
        SuggestionStatus::Pending => {
            let who =
                if found.via == AiMode::Agent { "The agent is reading it…" } else { "The model is reading it…" };
            box_ = box_.child(label(who, UI, t.text_secondary).role("status"));
        }
        SuggestionStatus::Failed => {
            let why = found.error.clone().unwrap_or_else(|| "The agent's session ended without an answer.".into());
            box_ = box_.child(label(format!("No suggestion: {why}"), UI, t.danger_text).wrap().role("alert"));
            if editable {
                actions = actions.child(button(t, "Ask again", "ai-again", Tone::Secondary, State::ask_ai));
            }
        }
        SuggestionStatus::Ready => {
            box_ = box_.children(answer(s, t, found, editable));
            let takes = found.priority.is_some_and(|p| p != Priority::None)
                || !found.labels.is_empty()
                || found.assignee.is_some();
            if editable && takes {
                actions = actions.child(button(t, "Apply", "ai-apply", Tone::Primary, State::apply_suggestion));
            }
        }
    }
    if editable && found.status != SuggestionStatus::Pending {
        actions = actions.child(button(t, "Dismiss", "ai-dismiss", Tone::Ghost, State::dismiss_suggestion));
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
        properties.push(format!("priority {}", priority_name(priority).to_lowercase()));
    }
    let names: Vec<String> =
        found.labels.iter().filter_map(|id| s.labels.get(id)).map(|label| label.name.clone()).collect();
    if !names.is_empty() {
        properties.push(format!("labels {}", names.join(", ")));
    }
    if let Some(assignee) = &found.assignee {
        properties.push(format!("assignee {}", s.issues.person_name(Some(assignee))));
    }
    if !properties.is_empty() {
        let words = format!("Suggests {}.", properties.join(", "));
        lines.push(label(words, UI, t.text_secondary).wrap().key("ai-properties"));
    }
    for (at, id) in found.duplicates.iter().enumerate() {
        let name = s
            .issues
            .known_one(id)
            .map_or_else(|| "another issue".to_owned(), |other| format!("{} {}", other.identifier, other.title));
        let mut line = row()
            .key(format!("ai-duplicate-{at}"))
            .gap(8.0)
            .center_y()
            .child(label(format!("May duplicate {name}"), UI_MEDIUM, t.text).truncate().grow(1.0).min_w(0.0));
        if editable {
            let of = id.clone();
            let mark = small_button(t, "Mark as duplicate", Tone::Secondary).key(format!("ai-mark-duplicate-{at}"));
            line = line.child(mark.on_press(move |s: &mut State| s.mark_duplicate(of.clone())));
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(label("Nothing to suggest.", UI, t.text_secondary));
    }
    lines
}
