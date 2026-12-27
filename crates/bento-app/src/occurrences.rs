//! What recurring tasks made: the name of the task an issue came from, and the issues it made before.

use bento_api::{Issue, IssuePage, RecurringTask};
use rune::{El, col, row};

use crate::client::Failure;
use crate::icons;
use crate::list::state_icon;
use crate::route::Route;
use crate::state::State;
use crate::theme::{MINI, SECTION, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{label, link};

/// How many of the previous occurrences the page shows.
const SHOWN: usize = 5;

impl State {
    /// Asks once for the recurring tasks of each of these teams, for their names.
    pub fn load_tasks(&mut self, teams: impl IntoIterator<Item = String>) {
        let Some(workspace) = self.workspace_path() else { return };
        for team in teams {
            if !self.issues.tasks_asked.insert(team.clone()) {
                continue;
            }
            let from = workspace.clone();
            let path = format!("{workspace}/teams/{team}/recurring-tasks");
            self.get(&path, move |s, tasks: Result<Vec<RecurringTask>, Failure>, _| {
                if s.workspace_path() != Some(from) {
                    return;
                }
                match tasks {
                    Ok(tasks) => s.issues.tasks.extend(tasks.into_iter().map(|task| (task.id, task.name))),
                    Err(failure) => {
                        s.issues.tasks_asked.remove(&team);
                        s.fail(failure.message);
                    }
                }
            });
        }
    }

    /// The issues its recurring task made before it, in its project, the last first.
    pub fn load_occurrences(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let Some(task) = issue.recurring_task.clone() else { return };
        let list = match &issue.project {
            Some(project) => format!("{workspace}/projects/{project}/issues"),
            None => format!("{workspace}/teams/{}/issues", issue.team),
        };
        let (id, team) = (issue.id.clone(), issue.team.clone());
        let path = format!("{list}?recurring_task={task}&before={id}");
        self.load_tasks([team]);
        self.get(&path, move |s, page: Result<IssuePage, Failure>, _| {
            if s.detail.issue().is_none_or(|issue| issue.id != id) {
                return;
            }
            match page {
                Ok(page) => {
                    let before: Vec<Issue> = page.issues.into_iter().take(SHOWN).collect();
                    s.load_states(before.iter().map(|issue| issue.team.clone()).collect::<Vec<_>>());
                    s.detail.occurrences = Some(before);
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }
}

/// The name of a recurring task, once its team's tasks are read.
pub fn task_name(s: &State, id: &str) -> String {
    s.issues.tasks.get(id).cloned().unwrap_or_else(|| t!("occurrences.a-recurring-task").to_owned())
}

/// Under its links: the task that made it, and what it made before in the project.
pub fn view(s: &State, t: &Theme, issue: &Issue) -> Option<El> {
    let task = issue.recurring_task.as_deref()?;
    let heading = row()
        .gap(8.0)
        .center_y()
        .child(label(t!("occurrences.previous"), SECTION, t.title).role("heading").level(2))
        .child(
            label(t!("occurrences.of-task", task = task_name(s, task)), MINI, t.text_secondary).truncate().min_w(0.0),
        );
    let section = col().key("occurrences").w_full().gap(8.0).child(heading);
    let body = match &s.detail.occurrences {
        None => label(t!("common.loading"), UI, t.text_secondary).role("status"),
        Some(before) if before.is_empty() => label(t!("occurrences.first"), UI, t.text_secondary),
        Some(before) => {
            before.iter().fold(col().gap(2.0).role("list").label(t!("occurrences.previous")), |list, other| {
                list.child(line(s, t, other))
            })
        }
    };
    Some(section.child(body))
}

/// An occurrence: its state, identifier and title, and a link to it.
fn line(s: &State, t: &Theme, issue: &Issue) -> El {
    let state = s.issues.state(issue);
    let mark = state.map_or_else(|| row().size(14.0, 14.0), |state| state_icon(t, state.category, &state.color));
    let state = state.map(|state| state.name.clone()).unwrap_or_default();
    let words = row()
        .gap(8.0)
        .center_y()
        .grow(1.0)
        .min_w(0.0)
        .h(24.0)
        .label(format!("{} {}, {state}", issue.identifier, issue.title))
        .child(mark)
        .child(label(issue.identifier.clone(), UI, t.text_secondary))
        .child(label(issue.title.clone(), UI_MEDIUM, t.text).truncate().grow(1.0).min_w(0.0))
        .child(label(state, MINI, t.text_secondary).a11y_hidden());
    let words = match s.issue_route(issue) {
        Some(route) => link(words, route),
        None => words,
    };
    let line = row().key(format!("occurrence-{}", issue.id)).h(32.0).px(8.0).center_y().radius(radius::CONTROL);
    line.role("listitem").hover_fill(t.tertiary_hover).child(words)
}

/// In the properties: the recurring task that made it.
pub fn property(s: &State, t: &Theme, issue: &Issue) -> Option<El> {
    let name = task_name(s, issue.recurring_task.as_deref()?);
    let mark = rune::icon(&icons::RECURRING, 16.0).color(t.text_secondary).a11y_hidden();
    let line = row().key("issue-recurring-task").h(32.0).w_full().px(8.0).gap(10.0).center_y();
    let line = line
        .radius(radius::CONTROL)
        .hover_fill(t.tertiary_hover)
        .label(t!("occurrences.recurring-task", name = name))
        .child(mark)
        .child(label(name, UI, t.text).truncate().grow(1.0).min_w(0.0));
    // A task is of the team of its issues: its page is the team's list of them.
    Some(link(line, Route::RecurringTasks(issue.team.clone())))
}
