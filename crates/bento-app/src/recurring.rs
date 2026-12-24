//! The recurring tasks of a team, in its settings (#154): issues that come back on a schedule, once per project.

use bento_api::{
    IssueTemplate, NewRecurringTask, Priority, RecurringTask, RecurringTaskChange, RecurringTaskFollow,
    RecurringTaskRun, RecurringTaskSubscription, RunIssue, RunTrigger, Schedule, TeamPerson, rules,
};
use rune::{Autofill, El, LiveRegion, TextEdit, Tx, col, row};
use rune_kit::SelectOption;

use crate::client::{Body, Failure};
use crate::issues::priority_name;
use crate::route::{Route, encode};
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, UI, UI_MEDIUM, radius};
use crate::ui::{
    Tone, area_field, button, card, field, label, link, pill, section, select_look, setting, small_button, tick,
};
use crate::webhooks::moment;

const NOBODY: &str = "nobody";
/// How one follows a task: not at all, its auto-closes only, or each issue it creates too.
const FOLLOWS: [(&str, &str); 3] =
    [("none", "Not following"), ("closes", "Auto-closes only"), ("every", "Every occurrence")];
const PRIORITIES: [Priority; 5] = [Priority::None, Priority::Urgent, Priority::High, Priority::Medium, Priority::Low];

#[derive(Default)]
pub struct Recurring {
    /// `None` until the server answers.
    list: Option<Vec<RecurringTask>>,
    /// The members of the team, who may be assigned.
    people: Vec<TeamPerson>,
    form: Option<Form>,
    /// The one whose Delete was pressed, waiting for a second press.
    deleting: Option<String>,
    /// The task whose runs are shown, and them once they come.
    history: Option<(String, Option<Vec<RecurringTaskRun>>)>,
    /// Of the tasks they follow, whether they follow its every issue too.
    every: std::collections::HashMap<String, bool>,
}

/// A task being written: a new one, or one being changed.
#[derive(Default)]
struct Form {
    /// Id of the task changed.
    editing: Option<String>,
    name: TextEdit,
    title: TextEdit,
    description: TextEdit,
    cron: TextEdit,
    time_zone: TextEdit,
    priority: Priority,
    /// Id of a membership.
    assignee: Option<String>,
    /// Kept as they are: the issue form picks none either.
    labels: Vec<String>,
    /// Ids of projects. Empty: all of the team's.
    projects: Vec<String>,
    /// What the server says of the schedule as typed: its next runs, or why it is not one.
    preview: Option<Result<Vec<String>, String>>,
}

impl Form {
    fn blank() -> Self {
        Self { cron: TextEdit::new("0 9 * * 1"), time_zone: TextEdit::new("UTC"), ..Self::default() }
    }

    fn of(task: &RecurringTask) -> Self {
        let template = &task.template;
        Self {
            editing: Some(task.id.clone()),
            name: TextEdit::new(task.name.clone()),
            title: TextEdit::new(template.title.clone()),
            description: TextEdit::new(template.description.clone()),
            cron: TextEdit::new(task.schedule.cron.clone()),
            time_zone: TextEdit::new(task.schedule.time_zone.clone()),
            priority: template.priority,
            assignee: template.assignee.clone(),
            labels: template.labels.clone(),
            projects: task.projects.clone(),
            preview: Some(Ok(task.next_runs.clone())),
        }
    }

    fn schedule(&self) -> Schedule {
        Schedule { cron: self.cron.text.trim().to_owned(), time_zone: self.time_zone.text.trim().to_owned() }
    }

    /// What the server would refuse is refused here first, when it is simple to tell.
    fn task(&self) -> Result<NewRecurringTask, &'static str> {
        let (name, title) = (self.name.text.trim().to_owned(), self.title.text.trim().to_owned());
        if !rules::valid_title(&name) || !rules::valid_title(&title) {
            return Err(rules::TITLE_INVALID);
        }
        Ok(NewRecurringTask {
            name,
            projects: self.projects.clone(),
            template: IssueTemplate {
                title,
                description: self.description.text.trim().to_owned(),
                labels: self.labels.clone(),
                priority: self.priority,
                assignee: self.assignee.clone(),
            },
            schedule: self.schedule(),
            paused: false,
            subscribers: None,
        })
    }
}

/// A short description of the common crons, such as `Every Monday at 09:00`; `None` for the others.
pub fn schedule_words(cron: &str) -> Option<String> {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    let fields: Vec<&str> = cron.split_whitespace().collect();
    let [minute, hour, day, month, weekday] = fields.as_slice() else { return None };
    let number = |text: &str, max: u32| text.parse::<u32>().ok().filter(|n| *n <= max);
    if *month != "*" {
        return None;
    }
    if let Some(every) = minute.strip_prefix("*/").and_then(|n| number(n, 59))
        && [*hour, *day, *weekday] == ["*", "*", "*"]
    {
        return Some(format!("Every {every} minutes"));
    }
    let minute = number(minute, 59)?;
    if *hour == "*" && [*day, *weekday] == ["*", "*"] {
        return Some(format!("Every hour at :{minute:02}"));
    }
    let at = format!("at {:02}:{minute:02}", number(hour, 23)?);
    match (*day, *weekday) {
        ("*", "*") => Some(format!("Every day {at}")),
        ("*", "1-5") => Some(format!("Every weekday {at}")),
        ("*", weekday) => {
            let name = DAYS.get(usize::try_from(number(weekday, 7)? % 7).ok()?)?;
            Some(format!("Every {name} {at}"))
        }
        (day, "*") => Some(format!("Monthly on day {} {at}", number(day, 31).filter(|d| *d > 0)?)),
        _ => None,
    }
}

/// `Every Monday at 09:00, Europe/Paris`, or the cron when there are no words for it.
fn schedule_line(schedule: &Schedule) -> String {
    let words = schedule_words(&schedule.cron).unwrap_or_else(|| format!("Cron {}", schedule.cron));
    format!("{words}, {}", schedule.time_zone)
}

fn person_name(people: &[TeamPerson], id: &str) -> String {
    people.iter().find(|p| p.id == id).map_or_else(|| "someone".to_owned(), |p| p.name.clone())
}

/// The line under its name: when it runs, next, and for whom.
fn details(task: &RecurringTask, people: &[TeamPerson]) -> String {
    let mut details = vec![schedule_line(&task.schedule)];
    if let Some(next) = &task.next_run_at {
        details.push(format!("Next run {}", moment(next)));
    }
    if let Some(assignee) = &task.template.assignee {
        details.push(format!("Assigned to {}", person_name(people, assignee)));
    }
    details.join(" · ")
}

/// `Created ENG-12 and ENG-13, skipped 1 project with an open issue.`
fn run_summary(run: &RecurringTaskRun) -> String {
    let named = |issues: &[RunIssue]| {
        issues.iter().map(|i| i.identifier.clone().unwrap_or_else(|| "an issue".into())).collect::<Vec<_>>()
    };
    let created = match named(&run.created).as_slice() {
        [] => "Created no issue".to_owned(),
        [one] => format!("Created {one}"),
        [rest @ .., last] => format!("Created {} and {last}", rest.join(", ")),
    };
    match run.skipped.len() {
        0 => format!("{created}."),
        1 => format!("{created}, skipped 1 project whose last issue is still open."),
        n => format!("{created}, skipped {n} projects whose last issue is still open."),
    }
}

impl State {
    fn recurring_team(&self) -> Option<&str> {
        let Route::RecurringTasks(team) = &self.route else { return None };
        Some(team)
    }

    fn recurring_path(&self) -> Option<String> {
        Some(format!("{}/teams/{}/recurring-tasks", self.workspace_path()?, self.recurring_team()?))
    }

    pub fn open_recurring(&mut self) {
        self.recurring = Recurring::default();
        let (Some(path), Some(workspace), Some(team)) =
            (self.recurring_path(), self.workspace_path(), self.recurring_team().map(str::to_owned))
        else {
            return;
        };
        self.know_projects();
        let asked = path.clone();
        self.get(&path, move |s, list: Result<Vec<RecurringTask>, Failure>, _| {
            if s.recurring_path() == Some(asked) {
                s.got_tasks(list);
            }
        });
        let asked = path;
        self.get(
            &format!("{workspace}/teams/{team}/members"),
            move |s, people: Result<Vec<TeamPerson>, Failure>, _| {
                if s.recurring_path() == Some(asked) {
                    match people {
                        Ok(people) => s.recurring.people = people.into_iter().filter(|p| p.joined).collect(),
                        Err(failure) => s.fail(failure.message),
                    }
                }
            },
        );
    }

    fn got_tasks(&mut self, list: Result<Vec<RecurringTask>, Failure>) {
        match list {
            Ok(list) => {
                let me = self.account().and_then(|a| a.current()).map(|w| w.member.clone());
                let followed: Vec<String> = list
                    .iter()
                    .filter(|task| me.as_ref().is_some_and(|me| task.subscribers.contains(me)))
                    .map(|task| task.id.clone())
                    .collect();
                self.recurring.list = Some(list);
                // Only the tasks they follow have a choice to read.
                for id in followed {
                    self.read_follow(id);
                }
            }
            Err(failure) => self.fail(failure.message),
        }
    }

    fn read_follow(&mut self, id: String) {
        let Some(path) = self.recurring_path() else { return };
        let asked = Some(path.clone());
        self.get(&format!("{path}/{id}/subscription"), move |s, got: Result<RecurringTaskSubscription, Failure>, _| {
            if s.recurring_path() == asked
                && let Ok(got) = got
            {
                s.recurring.every.insert(id.clone(), got.occurrences);
            }
        });
    }

    /// They follow it for themselves, as one of `FOLLOWS` says.
    pub(crate) fn follow_task(&mut self, id: &str, how: &str) {
        let (Some(path), Some(me)) =
            (self.recurring_path(), self.account().and_then(|a| a.current()).map(|w| w.member.clone()))
        else {
            return;
        };
        let url = format!("{path}/{id}/subscription");
        let req = match how {
            "none" => request("DELETE", &url, Body::None),
            how => request("PUT", &url, Body::json(&RecurringTaskFollow { occurrences: how == "every" })),
        };
        let (asked, id) = (Some(path), id.to_owned());
        self.change(req, move |s, got: Result<RecurringTaskSubscription, Failure>, _| {
            if s.recurring_path() != asked {
                return;
            }
            match got {
                Ok(got) => {
                    s.recurring.every.insert(id.clone(), got.occurrences);
                    if let Some(task) = s.recurring.list.iter_mut().flatten().find(|task| task.id == id) {
                        task.subscribers.retain(|member| *member != me);
                        if got.subscribed {
                            task.subscribers.push(me.clone());
                        }
                    }
                    s.done(match (got.subscribed, got.occurrences) {
                        (false, _) => "You no longer follow this task.",
                        (true, false) => "You hear when one of its issues closes by itself.",
                        (true, true) => "You follow every issue it creates, from the next one.",
                    });
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn new_task(&mut self, tx: &mut Tx) {
        self.recurring.form = Some(Form::blank());
        self.preview_schedule();
        tx.focus_when_shown("task-name", true);
    }

    fn edit_task(&mut self, id: &str, tx: &mut Tx) {
        let task = self.recurring.list.iter().flatten().find(|task| task.id == id);
        self.recurring.form = task.map(Form::of);
        tx.focus_when_shown("task-name", true);
    }

    /// Asks the server for the next runs of the schedule as typed; an answer to an older one is dropped.
    fn preview_schedule(&mut self) {
        let (Some(path), Some(form)) = (self.recurring_path(), &self.recurring.form) else { return };
        let asked = form.schedule();
        let query = format!("cron={}&time_zone={}", encode(&asked.cron), encode(&asked.time_zone));
        self.get(&format!("{path}/next-runs?{query}"), move |s, runs: Result<Vec<String>, Failure>, _| {
            let Some(form) = &mut s.recurring.form else { return };
            if form.schedule() == asked {
                form.preview = Some(runs.map_err(|failure| failure.message));
            }
        });
    }

    fn save_task(&mut self, tx: &mut Tx) {
        let (Some(path), Some(form)) = (self.recurring_path(), &self.recurring.form) else { return };
        let task = match form.task() {
            Ok(task) => task,
            Err(message) => {
                tx.focus_when_shown(if form.name.text.trim().is_empty() { "task-name" } else { "task-title" }, true);
                return self.fail(message);
            }
        };
        let (method, path, body) = match &form.editing {
            Some(id) => {
                let change = RecurringTaskChange {
                    name: Some(task.name),
                    projects: Some(task.projects),
                    template: Some(task.template),
                    schedule: Some(task.schedule),
                    ..RecurringTaskChange::default()
                };
                ("PATCH", format!("{path}/{id}"), Body::json(&change))
            }
            None => ("POST", path.clone(), Body::json(&task)),
        };
        let asked = self.recurring_path();
        self.change(request(method, &path, body), move |s, saved: Result<RecurringTask, Failure>, _| {
            if s.recurring_path() != asked {
                return;
            }
            match saved {
                Ok(saved) => {
                    let list = s.recurring.list.get_or_insert_with(Vec::new);
                    match list.iter_mut().find(|task| task.id == saved.id) {
                        Some(task) => *task = saved,
                        None => list.push(saved),
                    }
                    list.sort_by(|a, b| a.name.cmp(&b.name));
                    s.recurring.form = None;
                    s.done("Recurring task saved.");
                }
                // Said next to the schedule.
                Err(failure) if failure.status == 422 && is_about_schedule(&failure.message) => {
                    if let Some(form) = &mut s.recurring.form {
                        form.preview = Some(Err(failure.message));
                    }
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn set_paused(&mut self, id: &str, paused: bool) {
        let Some(path) = self.recurring_path() else { return };
        let change = RecurringTaskChange { paused: Some(paused), ..RecurringTaskChange::default() };
        let asked = Some(path.clone());
        let then = move |s: &mut State, saved: Result<RecurringTask, Failure>, _: &mut Tx| {
            if s.recurring_path() != asked {
                return;
            }
            match saved {
                Ok(saved) => {
                    s.done(if saved.paused { "Paused: it runs no more." } else { "Resumed: it runs from now on." });
                    let task = s.recurring.list.iter_mut().flatten().find(|task| task.id == saved.id);
                    if let Some(task) = task {
                        *task = saved;
                    }
                }
                Err(failure) => s.fail(failure.message),
            }
        };
        self.change(request("PATCH", &format!("{path}/{id}"), Body::json(&change)), then);
    }

    fn ask_to_delete_task(&mut self, id: &str, tx: &mut Tx) {
        self.recurring.deleting = Some(id.to_owned());
        tx.focus_when_shown(format!("confirm-delete-task-{id}"), true);
    }

    fn delete_task(&mut self, id: &str) {
        let Some(path) = self.recurring_path() else { return };
        self.recurring.deleting = None;
        let (asked, deleted) = (Some(path.clone()), id.to_owned());
        let then = move |s: &mut State, left: Result<Vec<RecurringTask>, Failure>, _: &mut Tx| {
            if s.recurring_path() != asked {
                return;
            }
            let ok = left.is_ok();
            s.got_tasks(left);
            if ok {
                s.recurring.history.take_if(|(open, _)| *open == deleted);
                s.recurring.form.take_if(|form| form.editing.as_ref() == Some(&deleted));
                s.done("Recurring task deleted. The issues it made stay.");
            }
        };
        self.change(request("DELETE", &format!("{path}/{id}"), Body::None), then);
    }

    /// Fires it now; its history opens with this run on top.
    fn run_task(&mut self, id: &str) {
        let Some(path) = self.recurring_path() else { return };
        let (asked, ran) = (Some(path.clone()), id.to_owned());
        let then = move |s: &mut State, run: Result<RecurringTaskRun, Failure>, _: &mut Tx| {
            if s.recurring_path() != asked {
                return;
            }
            match run {
                Ok(run) => {
                    s.done(run_summary(&run));
                    match &mut s.recurring.history {
                        Some((open, Some(runs))) if *open == ran => runs.insert(0, run),
                        _ => s.show_runs(&ran),
                    }
                }
                Err(failure) => s.fail(failure.message),
            }
        };
        self.change(request("POST", &format!("{path}/{id}/run"), Body::None), then);
    }

    fn toggle_runs(&mut self, id: &str) {
        if self.recurring.history.take_if(|(open, _)| open == id).is_none() {
            self.show_runs(id);
        }
    }

    fn show_runs(&mut self, id: &str) {
        let Some(path) = self.recurring_path() else { return };
        self.recurring.history = Some((id.to_owned(), None));
        let asked = id.to_owned();
        self.get(&format!("{path}/{id}/runs"), move |s, runs: Result<Vec<RecurringTaskRun>, Failure>, _| match runs {
            Ok(runs) => {
                if let Some((open, shown)) = &mut s.recurring.history
                    && *open == asked
                {
                    *shown = Some(runs);
                }
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    fn toggle_task_project(&mut self, id: &str) {
        let Some(form) = &mut self.recurring.form else { return };
        if let Some(at) = form.projects.iter().position(|project| project == id) {
            form.projects.remove(at);
        } else {
            form.projects.push(id.to_owned());
        }
    }
}

#[cfg(test)]
impl State {
    pub fn recurring_line(&self, id: &str) -> String {
        let task = self.recurring.list.iter().flatten().find(|task| task.id == id);
        task.map(|task| details(task, &self.recurring.people)).unwrap_or_default()
    }

    /// Name, issue title, cron and time zone, as if typed.
    pub fn type_task(&mut self, [name, title, cron, zone]: [&str; 4], _: &mut Tx) {
        if let Some(form) = &mut self.recurring.form {
            (form.name, form.title) = (TextEdit::new(name), TextEdit::new(title));
            (form.cron, form.time_zone) = (TextEdit::new(cron), TextEdit::new(zone));
        }
        self.preview_schedule();
    }
}

/// What the domain says of a cron or a time zone it does not take.
fn is_about_schedule(message: &str) -> bool {
    ["cron", "time zone", "schedule"].iter().any(|word| message.contains(word))
}

impl Page<'_> {
    pub fn recurring_tasks(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let Route::RecurringTasks(team_id) = &s.route else { return col() };
        let Some(team) = s.teams.list.iter().flatten().find(|team| team.id == *team_id) else {
            return col().child(label("Loading the team…", UI, t.text_secondary).role("status"));
        };
        let workspace = self.account.current();
        let may_change =
            workspace.is_some_and(|w| !w.is_guest()) && (team.joined || workspace.is_some_and(|w| w.is_admin()));
        let intro = format!(
            "Issues that come back on a schedule in the projects of {}: one per project each time, unless the last \
             one there is still open. Assigned to an agent, each one opens a session.",
            team.name
        );
        let mut page = col().child(label(intro, UI, t.text_secondary).wrap().mb(24.0));
        if may_change {
            if s.recurring.form.is_some() {
                page = page.child(self.task_form(team_id));
            } else {
                let new = button(t, "New recurring task", Tone::Primary, true)
                    .key("new-task")
                    .on_press(|s: &mut State, tx: &mut Tx| s.new_task(tx));
                page = page.child(row().child(new));
            }
        }
        let Some(list) = &s.recurring.list else {
            return page.child(label("Loading the recurring tasks…", UI, t.text_secondary).mt(24.0).role("status"));
        };
        page = page.child(section(t, "Recurring tasks", false));
        if list.is_empty() {
            return page.child(label("This team has no recurring task yet.", UI, t.text_secondary).key("no-tasks"));
        }
        let mut rows = Vec::new();
        for task in list {
            rows.push(self.task_row(task, may_change));
            if let Some((open, shown)) = &s.recurring.history
                && *open == task.id
            {
                rows.push(self.runs(shown.as_deref()));
            }
        }
        page.child(card(t, rows))
    }

    fn person_name(&self, id: &str) -> String {
        person_name(&self.s.recurring.people, id)
    }

    fn task_row(&mut self, task: &RecurringTask, may_change: bool) -> El {
        let (s, t) = (self.s, self.t);
        let details = details(task, &s.recurring.people);
        let mut name = row().gap(8.0).center_y().child(label(task.name.clone(), UI_MEDIUM, t.text).truncate());
        if task.paused {
            name = name.child(pill(t, "Paused"));
        }
        let words =
            col().grow(1.0).min_w(0.0).gap(2.0).child(name).child(label(details, MINI, t.text_secondary).wrap());
        let line = row()
            .key(format!("task-{}", task.id))
            .w_full()
            .min_h(60.0)
            .py(10.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(words);
        let shown = s.recurring.history.as_ref().is_some_and(|(open, _)| *open == task.id);
        let id = task.id.clone();
        let word = if shown { "Hide runs" } else { "Runs" };
        let history = small_button(t, word, Tone::Ghost)
            .key(format!("task-runs-{id}"))
            .label(format!("{word} of {}", task.name))
            .on_press(move |s: &mut State| s.toggle_runs(&id));
        let line = line.child(self.follow(task)).child(history);
        if !may_change {
            return line;
        }
        let action = |word: &str, key: &str| {
            small_button(t, word, Tone::Ghost).key(format!("{key}-{}", task.id)).label(format!("{word} {}", task.name))
        };
        if s.recurring.deleting.as_deref() == Some(task.id.as_str()) {
            let cancel = small_button(t, "Cancel", Tone::Ghost)
                .key(format!("cancel-delete-task-{}", task.id))
                .on_press(|s: &mut State| s.recurring.deleting = None);
            let id = task.id.clone();
            let confirm = small_button(t, "Delete", Tone::Danger)
                .key(format!("confirm-delete-task-{id}"))
                .label(format!("Delete {}: its issues stay", task.name));
            let confirm = pressable(confirm, s.busy, move |b| b.on_press(move |s: &mut State| s.delete_task(&id)));
            return line.child(cancel).child(confirm);
        }
        let (run, pause, edit, delete) = (task.id.clone(), task.id.clone(), task.id.clone(), task.id.clone());
        let paused = !task.paused;
        let busy = s.busy;
        line.child(pressable(action("Run now", "run-task"), busy, move |b| {
            b.on_press(move |s: &mut State| s.run_task(&run))
        }))
        .child(pressable(action(if task.paused { "Resume" } else { "Pause" }, "pause-task"), busy, move |b| {
            b.on_press(move |s: &mut State| s.set_paused(&pause, paused))
        }))
        .child(pressable(action("Edit", "edit-task"), busy, move |b| {
            b.on_press(move |s: &mut State, tx: &mut Tx| s.edit_task(&edit, tx))
        }))
        .child(pressable(action("Delete", "delete-task"), busy, move |b| {
            b.on_press(move |s: &mut State, tx: &mut Tx| s.ask_to_delete_task(&delete, tx))
        }))
    }

    /// How they follow it, for themselves.
    fn follow(&mut self, task: &RecurringTask) -> El {
        let (s, t) = (self.s, self.t);
        let mine = self.account.current().is_some_and(|w| task.subscribers.contains(&w.member));
        let current = match (mine, s.recurring.every.get(&task.id)) {
            (false, _) => "none",
            (true, Some(true)) => "every",
            (true, _) => "closes",
        };
        let options = FOLLOWS.map(|(id, name)| SelectOption::new(id, name));
        let id = task.id.clone();
        let select = self
            .select(&format!("task-follow-{}", task.id), &format!("Follow {}", task.name), &options, current, s.busy)
            .width(170.0)
            .on_choose(move |s: &mut State, how, _: &mut Tx| s.follow_task(&id, how))
            .build(&t.kit, self.layer);
        select_look(t, select)
    }

    fn project_name(&self, id: &str) -> String {
        self.s.projects.get(id).map_or_else(|| "A project".to_owned(), |project| project.name.clone())
    }

    fn runs(&self, shown: Option<&[RecurringTaskRun]>) -> El {
        let t = self.t;
        let list = col().w_full().px(16.0).pb(12.0).gap(10.0).role("list").label("Runs");
        let Some(shown) = shown else {
            return list.child(label("Loading the runs…", MINI, t.text_secondary).role("status"));
        };
        if shown.is_empty() {
            return list.child(label("It has not run yet.", MINI, t.text_secondary));
        }
        let workspace = self.account.current().map(|w| w.url_key.clone());
        shown.iter().enumerate().fold(list, |list, (at, run)| {
            let why = match run.trigger {
                RunTrigger::Schedule => "On schedule".to_owned(),
                RunTrigger::RunNow => {
                    format!(
                        "Run now by {}",
                        run.by.as_deref().map_or_else(|| "someone".into(), |m| self.person_name(m))
                    )
                }
            };
            let mut item = col().key(format!("run-{at}")).gap(4.0).role("listitem").child(label(
                format!("{} · {why}", moment(&run.at)),
                UI,
                t.text,
            ));
            for issue in &run.created {
                let line = label(words_of(issue), MINI, t.text_secondary).truncate();
                item = item.child(match (&workspace, &issue.identifier) {
                    (Some(workspace), Some(identifier)) => link(
                        row()
                            .h(24.0)
                            .center_y()
                            .radius(radius::CONTROL)
                            .hover_fill(t.translucent)
                            .label(words_of(issue))
                            .child(line),
                        Route::Issue { workspace: workspace.clone(), identifier: identifier.clone() },
                    ),
                    _ => line,
                });
            }
            for issue in &run.skipped {
                let open = issue.identifier.as_deref().unwrap_or("its last issue");
                let words = format!("Skipped {}: {open} is still open", self.project_name(&issue.project));
                item = item.child(label(words, MINI, t.text_secondary).wrap());
            }
            if run.created.is_empty() && run.skipped.is_empty() {
                item = item.child(label("No project to run in.", MINI, t.text_secondary));
            }
            list.child(item)
        })
    }

    fn task_form(&mut self, team: &str) -> El {
        let (s, t, narrow, width) = (self.s, self.t, self.narrow(), self.control_width());
        let Some(form) = &s.recurring.form else { return col() };
        let edit = |key: &str, name: &str, value: &TextEdit| {
            field(t, key, name, value).w(width).autofill(Autofill::Off).on_submit(State::save_task)
        };
        let help = "Shown in this list only.";
        let name = edit("task-name", "Name", &form.name)
            .max_len(255)
            .required(true)
            .description(help)
            .on_edit_opt(|s: &mut State| s.recurring.form.as_mut().map(|f| &mut f.name));
        let name = setting(t, "Name", help, name, narrow);
        let help = "The title of each issue.";
        let title = edit("task-title", "Issue title", &form.title)
            .max_len(255)
            .required(true)
            .description(help)
            .on_edit_opt(|s: &mut State| s.recurring.form.as_mut().map(|f| &mut f.title));
        let title = setting(t, "Issue title", help, title, narrow);
        let help = "In Markdown.";
        let description = area_field(t, "task-description", "Issue description", &form.description)
            .w(width)
            .max_len(40_000)
            .description(help)
            .on_edit_opt(|s: &mut State| s.recurring.form.as_mut().map(|f| &mut f.description));
        let description = setting(t, "Issue description", help, description, narrow);

        let options = PRIORITIES.map(|p| SelectOption::new(priority_id(p), priority_name(p)));
        let priority = self
            .select("task-priority", "Priority", &options, priority_id(form.priority), false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                if let Some(form) = &mut s.recurring.form {
                    form.priority = PRIORITIES.into_iter().find(|p| priority_id(*p) == id).unwrap_or_default();
                }
            })
            .build(&t.kit, self.layer);
        let priority = setting(t, "Priority", "", select_look(t, priority), narrow);

        let mut people = vec![SelectOption::new(NOBODY, "Nobody")];
        people.extend(s.recurring.people.iter().map(|p| SelectOption::new(p.id.clone(), p.name.clone())));
        let help = "A member of the team. An agent opens a session on each issue.";
        let assignee = self
            .select("task-assignee", "Assignee", &people, form.assignee.as_deref().unwrap_or(NOBODY), false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                if let Some(form) = &mut s.recurring.form {
                    form.assignee = Some(id.to_owned()).filter(|id| id != NOBODY);
                }
            })
            .build(&t.kit, self.layer);
        let assignee = setting(t, "Assignee", help, select_look(t, assignee), narrow);

        let issue = [name, title, description, priority, assignee];
        col()
            .child(section(t, if form.editing.is_some() { "Change the task" } else { "New recurring task" }, true))
            .child(card(t, issue))
            .child(section(t, "Projects", false))
            .child(card(t, [self.task_projects(team, form)]))
            .child(section(t, "Schedule", false))
            .child(card(t, self.task_schedule(form)))
            .child(
                actions()
                    .child(
                        button(t, "Cancel", Tone::Ghost, true)
                            .key("task-cancel")
                            .on_press(|s: &mut State| s.recurring.form = None),
                    )
                    .child(self.submit(if form.editing.is_some() { "Save" } else { "Create task" }, State::save_task)),
            )
    }

    fn task_projects(&self, team: &str, form: &Form) -> El {
        let t = self.t;
        let check = |key: String, name: String, on: bool| {
            row()
                .key(key)
                .h(32.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .radius(radius::CONTROL)
                .hover_fill(t.translucent)
                .role("checkbox")
                .checked(on)
                .label(name.clone())
                .child(tick(t, on))
                .child(label(name, UI, t.text))
        };
        let all = check(
            "task-all-projects".into(),
            "All projects, those it joins later too".into(),
            form.projects.is_empty(),
        )
        .on_press(|s: &mut State| {
            if let Some(form) = &mut s.recurring.form {
                form.projects.clear();
            }
        });
        let projects = self.s.projects.list.iter().flatten().filter(|p| p.teams.iter().any(|of| of == team));
        let picked = projects.map(|project| {
            let id = project.id.clone();
            check(format!("task-project-{id}"), project.name.clone(), form.projects.contains(&id))
                .on_press(move |s: &mut State| s.toggle_task_project(&id))
        });
        col().w_full().py(8.0).px(8.0).role("group").label("Projects").child(all).children(picked)
    }

    fn task_schedule(&self, form: &Form) -> [El; 3] {
        let (t, narrow, width) = (self.t, self.narrow(), self.control_width());
        let error = form.preview.as_ref().and_then(|preview| preview.as_ref().err());
        let typed = |key: &str, name: &str, value: &TextEdit| {
            field(t, key, name, value)
                .w(width)
                .max_len(100)
                .required(true)
                .autofill(Autofill::Off)
                .invalid(error.is_some())
                .on_input_change(|s: &mut State, _: &mut Tx| s.preview_schedule())
                .on_submit(State::save_task)
        };
        let help = "5 fields: minute, hour, day of the month, month, day of the week. 0 9 * * 1 is Mondays at 9:00.";
        let cron = typed("task-cron", "Cron", &form.cron)
            .description(help)
            .on_edit_opt(|s: &mut State| s.recurring.form.as_mut().map(|f| &mut f.cron));
        let cron = setting(t, "Cron", help, cron, narrow);
        let help = "An IANA name, such as Europe/Paris or UTC.";
        let zone = typed("task-time-zone", "Time zone", &form.time_zone)
            .description(help)
            .on_edit_opt(|s: &mut State| s.recurring.form.as_mut().map(|f| &mut f.time_zone));
        let zone = setting(t, "Time zone", help, zone, narrow);
        let words = schedule_words(form.cron.text.trim());
        let preview = match &form.preview {
            None => col().child(label("Reading the schedule…", UI, t.text_secondary).role("status")),
            Some(Err(why)) => {
                col().child(label(why.clone(), UI, t.danger_text).wrap().role("alert").key("task-schedule-error"))
            }
            Some(Ok(runs)) => {
                let runs = runs.iter().map(|at| label(moment(at), UI, t.text).role("listitem"));
                col()
                    .gap(4.0)
                    .key("task-next-runs")
                    .child(label(words.unwrap_or_else(|| "Next runs".into()), UI_MEDIUM, t.text))
                    .child(col().gap(2.0).role("list").label("Next runs").children(runs))
            }
        };
        let preview = col().w_full().py(12.0).px(16.0).live_region(LiveRegion::Polite).child(preview);
        [cron, zone, preview]
    }
}

/// `Created ENG-12 Bump the dependencies`.
fn words_of(issue: &RunIssue) -> String {
    let identifier = issue.identifier.as_deref().unwrap_or("an issue since moved or deleted");
    format!("Created {identifier} {}", issue.title.as_deref().unwrap_or_default()).trim_end().to_owned()
}

/// A button waits while a change is on its way.
fn pressable(button: El, busy: bool, press: impl FnOnce(El) -> El) -> El {
    if busy { button.disabled(true) } else { press(button) }
}

fn priority_id(priority: Priority) -> &'static str {
    match priority {
        Priority::None => "none",
        Priority::Urgent => "urgent",
        Priority::High => "high",
        Priority::Medium => "medium",
        Priority::Low => "low",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_crons_are_said_in_words() {
        let said = |cron: &str| schedule_words(cron);
        assert_eq!(said("0 9 * * 1").as_deref(), Some("Every Monday at 09:00"));
        assert_eq!(said("30 18 * * 0").as_deref(), Some("Every Sunday at 18:30"));
        assert_eq!(said("0 9 * * 7").as_deref(), Some("Every Sunday at 09:00"));
        assert_eq!(said("0 9 * * 1-5").as_deref(), Some("Every weekday at 09:00"));
        assert_eq!(said("15 2 * * *").as_deref(), Some("Every day at 02:15"));
        assert_eq!(said("0 6 1 * *").as_deref(), Some("Monthly on day 1 at 06:00"));
        assert_eq!(said("5 * * * *").as_deref(), Some("Every hour at :05"));
        assert_eq!(said("*/15 * * * *").as_deref(), Some("Every 15 minutes"));
        for other in ["0 9 * 1 *", "0 9,17 * * *", "0 9 1 * 1", "0 9 * * MON", "61 9 * * *", "0 9 * *", ""] {
            assert_eq!(said(other), None, "{other}");
        }
        let schedule = Schedule { cron: "0 9 1,15 * *".into(), time_zone: "Europe/Paris".into() };
        assert_eq!(schedule_line(&schedule), "Cron 0 9 1,15 * *, Europe/Paris");
    }

    #[test]
    fn a_run_says_what_it_did() {
        let issue = |identifier: Option<&str>| RunIssue {
            project: "p".into(),
            issue: "i".into(),
            identifier: identifier.map(Into::into),
            title: None,
        };
        let mut run = RecurringTaskRun {
            at: "2026-12-28T08:00:00Z".into(),
            trigger: RunTrigger::RunNow,
            by: None,
            created: vec![issue(Some("ENG-12")), issue(Some("ENG-13")), issue(None)],
            skipped: vec![issue(Some("ENG-9"))],
        };
        assert_eq!(
            run_summary(&run),
            "Created ENG-12, ENG-13 and an issue, skipped 1 project whose last issue is still open."
        );
        run.created.truncate(1);
        run.skipped.clear();
        assert_eq!(run_summary(&run), "Created ENG-12.");
        run.created.clear();
        assert_eq!(run_summary(&run), "Created no issue.");
    }
}
