//! The page of an issue: its title, description and properties, and what happened to it.

use bento_api::{
    Action, Activity, ActivityPage, FieldChange, Issue, IssueChange, IssueField, Priority, TeamPerson, rules,
};
use rune::{Autofill, El, ScrollSpec, TextEdit, Tx, col, el, row, text_input};
use rune_kit::{SelectOption, SelectState};

use crate::blocks::{self, Editing};
use crate::client::{Body, Failure};
use crate::comments::{self, Thread};
use crate::compose::{NOBODY, PRIORITIES, estimate, select};
use crate::issues::{Issues, priority_name};
use crate::list::day;
use crate::preference;
use crate::presence::{people, viewers};
use crate::route::Route;
use crate::state::{State, request};
use crate::theme::{HAIRLINE, SECTION, TITLE, Theme, UI, UI_MEDIUM};
use crate::ui::{
    Tone, field, label, link, locked_field, named, notice, select_look, sidebar_width, small_button, small_photo,
    team_mark,
};

pub const PAGE: &str = "issue-page";
const PADDING: f32 = 24.0;
const GAP: f32 = 12.0;
/// The properties go beside the text from this width of window on, and above it under it.
const WIDE: f32 = 1040.0;
const ASIDE: f32 = 240.0;
const TEXT: f32 = 720.0;

/// What is open. It is emptied each time an issue is opened.
#[derive(Default)]
pub struct Detail {
    /// Goes up each time an issue is asked for: the answers about an older one are ignored.
    asked: u64,
    pub issue: Option<Issue>,
    pub title: TextEdit,
    estimate: TextEdit,
    pub due_date: TextEdit,
    /// The members of its team.
    people: Vec<TeamPerson>,
    activity: Vec<Activity>,
    pub thread: Thread,
    activity_error: Option<String>,
    /// The change on its way: Return then leaving the field sends it once.
    sent: Option<IssueChange>,
    /// The block of the description that is open.
    pub editing: Option<Editing>,
    team_select: SelectState,
    state_select: SelectState,
    priority_select: SelectState,
    assignee_select: SelectState,
}

impl Detail {
    pub fn issue(&self) -> Option<&Issue> {
        self.issue.as_ref()
    }
}

fn text_of(issue: &Issue, field: IssueField) -> String {
    match field {
        IssueField::Estimate => issue.estimate.map(|estimate| estimate.to_string()).unwrap_or_default(),
        IssueField::DueDate => issue.due_date.clone().unwrap_or_default(),
        _ => issue.title.clone(),
    }
}

impl State {
    pub fn issue_route(&self, issue: &Issue) -> Option<Route> {
        let workspace = self.account()?.current()?.url_key.clone();
        Some(Route::Issue { workspace, identifier: issue.identifier.clone() })
    }

    /// Loads the issue the URL names.
    pub fn open_issue(&mut self, identifier: &str, tx: &mut Tx) {
        let Some(workspace) = self.workspace_path() else { return };
        let asked = self.detail.asked.wrapping_add(1);
        self.detail = Detail { asked, ..Detail::default() };
        self.issues.error = None;
        tx.focus_when_shown(PAGE, false);
        self.get(&format!("{workspace}/issues/{identifier}"), move |s, issue: Result<Issue, Failure>, tx| {
            if s.detail.asked != asked {
                return;
            }
            match issue {
                Ok(issue) => {
                    s.show_issue(issue, tx);
                    s.load_activity(None);
                    s.load_comments();
                }
                Err(failure) if failure.status == 401 => s.sign_out(tx),
                Err(failure) if failure.status == 404 => s.show(Route::NotFound, tx),
                Err(failure) => s.issues.error = Some(failure.message),
            }
        });
    }

    /// Reads the open issue again, after someone changed it. What is being typed stays.
    pub fn refresh_issue(&mut self) {
        let (Some(workspace), Some(open)) = (self.workspace_path(), self.detail.issue()) else { return };
        let asked = self.detail.asked;
        self.get(&format!("{workspace}/issues/{}", open.id), move |s, issue: Result<Issue, Failure>, tx| {
            if s.detail.asked != asked {
                return;
            }
            match issue {
                // Their own change may have been answered meanwhile.
                Ok(issue) if s.detail.issue().is_some_and(|open| open.updated_at > issue.updated_at) => {}
                Ok(issue) => {
                    s.issues.put(issue.clone());
                    s.refresh_issues();
                    s.show_issue(issue, tx);
                    let last = s.detail.activity.last().map(|known| known.id.clone());
                    s.load_activity(last);
                }
                Err(failure) if failure.status == 401 => s.sign_out(tx),
                Err(failure) if failure.status == 404 => s.show(Route::NotFound, tx),
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    /// Shows what the server has. What is being typed stays.
    fn show_issue(&mut self, mut issue: Issue, tx: &mut Tx) {
        self.open_document(&issue.id);
        // What is being written here may be ahead of the server.
        issue.description = self.written(&issue.id).or(issue.description);
        let page = &mut self.detail;
        let old = page.issue.replace(issue.clone());
        for (draft, field) in [
            (&mut page.title, IssueField::Title),
            (&mut page.estimate, IssueField::Estimate),
            (&mut page.due_date, IssueField::DueDate),
        ] {
            let saved = text_of(&issue, field);
            if draft.text != saved && old.as_ref().is_none_or(|old| draft.text == text_of(old, field)) {
                *draft = TextEdit::new(saved);
            }
        }
        // It moved since the link was made, or just now; or the link was typed in lower case.
        if let Some(route) = self.issue_route(&issue).filter(|route| old.is_none() || *route != self.route) {
            preference::follow(tx.replace_url(&route.url()));
            self.route = route;
        }
        tx.set_title(format!("{} {} · Bento", issue.identifier, issue.title));
        if old.is_none_or(|old| old.team != issue.team) {
            self.detail.people.clear();
            self.load_team(issue.team);
        }
    }

    /// The states and the members of its team.
    pub fn load_team(&mut self, team: String) {
        let Some(workspace) = self.workspace_path() else { return };
        self.load_states([team.clone()]);
        let asked = self.detail.asked;
        let path = format!("{workspace}/teams/{team}/members");
        self.get(&path, move |s, people: Result<Vec<TeamPerson>, Failure>, _| {
            if s.detail.asked != asked || s.detail.issue().is_none_or(|issue| issue.team != team) {
                return;
            }
            match people {
                Ok(people) => {
                    s.detail.people = people.iter().filter(|person| person.joined).cloned().collect();
                    s.know_people(people);
                }
                Err(failure) => s.issues.error = Some(failure.message),
            }
        });
    }

    /// Asks for what happened after the event `after`, then for the next page until the last.
    fn load_activity(&mut self, after: Option<String>) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let path = format!("{workspace}/issues/{}/activity", issue.id);
        let url = after.map_or_else(|| path.clone(), |after| format!("{path}?after={after}"));
        let asked = self.detail.asked;
        self.detail.activity_error = None;
        self.get(&url, move |s, page: Result<ActivityPage, Failure>, _| {
            if s.detail.asked != asked {
                return;
            }
            let page = match page {
                Ok(page) => page,
                Err(failure) => return s.detail.activity_error = Some(failure.message),
            };
            // Two changes in a row ask twice for the same events. Their ids sort as they happened.
            let last = s.detail.activity.last().map(|known| known.id.clone()).unwrap_or_default();
            s.detail.activity.extend(page.activity.into_iter().filter(|new| new.id > last));
            // The states of the teams it was in, when they may see them.
            let changes = s.detail.activity.iter().flat_map(|activity| &activity.changes);
            let teams = changes.filter(|change| change.field == IssueField::Team).flat_map(|c| [&c.before, &c.after]);
            let seen = |id: &&String| s.teams.list.iter().flatten().any(|team| team.id == **id);
            let teams: Vec<String> = teams.flatten().filter(seen).cloned().collect();
            s.load_states(teams);
            if page.next.is_some() {
                s.load_activity(page.next);
            }
        });
    }

    /// Only the members of its team change an issue, and not in the trash.
    fn may_edit(&self, issue: &Issue) -> bool {
        issue.trashed_at.is_none() && self.own_teams().any(|team| team.id == issue.team)
    }

    /// Saves what was typed in a field, if it is new.
    fn save_field(&mut self, field: IssueField) {
        let Some(issue) = self.detail.issue().filter(|issue| self.may_edit(issue)) else { return };
        let saved = text_of(issue, field);
        let draft = match field {
            IssueField::Estimate => &mut self.detail.estimate,
            IssueField::DueDate => &mut self.detail.due_date,
            _ => &mut self.detail.title,
        };
        let text = draft.text.replace(['\r', '\n'], " ").trim().to_owned();
        if draft.text != text {
            *draft = TextEdit::new(text.clone());
        }
        if text == saved {
            return;
        }
        let mut change = IssueChange::default();
        match field {
            IssueField::Estimate => match estimate(&text) {
                Ok(estimate) => change.estimate = Some(estimate),
                Err(message) => return self.fail(message),
            },
            IssueField::DueDate => change.due_date = Some(Some(text).filter(|day| !day.is_empty())),
            _ if rules::valid_title(&text) => change.title = Some(text),
            _ => return self.fail(rules::TITLE_INVALID),
        }
        self.save(&change);
    }

    /// Closes the page. What was typed is not lost.
    pub fn leave_issue(&mut self, tx: &mut Tx) {
        if self.account().is_some() {
            for field in [IssueField::Title, IssueField::Estimate, IssueField::DueDate] {
                self.save_field(field);
            }
            self.close_block(false, tx);
        }
        if let Some(id) = self.detail.issue().map(|issue| issue.id.clone()) {
            self.leave_document(&id);
        }
        self.detail = Detail { asked: self.detail.asked.wrapping_add(1), ..Detail::default() };
    }

    pub fn save(&mut self, change: &IssueChange) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        if self.detail.sent.as_ref() == Some(change) {
            return;
        }
        let path = format!("{workspace}/issues/{}", issue.id);
        let asked = self.detail.asked;
        self.detail.sent = Some(change.clone());
        self.change(request("PATCH", &path, Body::json(change)), move |s, saved: Result<Issue, Failure>, tx| {
            let here = s.detail.asked == asked;
            if here {
                s.detail.sent = None;
            }
            match saved {
                Ok(issue) => {
                    s.issues.merge(issue.clone());
                    s.refresh_issues();
                    if here {
                        s.notice = None;
                        // Someone else's change may have been read meanwhile.
                        if s.detail.issue().is_none_or(|open| open.updated_at <= issue.updated_at) {
                            s.show_issue(issue, tx);
                        }
                        let last = s.detail.activity.last().map(|known| known.id.clone());
                        s.load_activity(last);
                    }
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }
}

pub fn view(s: &State, t: &Theme, window: (f32, f32), narrow: bool, layer: &mut Vec<El>) -> El {
    let Some(issue) = s.detail.issue() else {
        let body = match s.issues.error.as_ref().or(s.teams.error.as_ref()) {
            Some(error) => failed(t, error, State::retry_issues),
            None => col().child(label("Loading the issue…", UI, t.text_secondary).role("status")),
        };
        return col().child(body.key(PAGE).grow(1.0).center().gap(GAP).px(PADDING));
    };
    let room = window.0 - sidebar_width(narrow) - 8.0 - PADDING * 2.0;
    let wide = window.0 >= WIDE;
    let text = if wide { TEXT.min(room - ASIDE - PADDING * 2.0) } else { TEXT.min(room) };
    let columns = if narrow { 1 } else { 2 };
    let column = match (wide, narrow) {
        (true, _) => ASIDE,
        (false, true) => text,
        (false, false) => (text - GAP) / 2.0,
    };
    let editable = s.may_edit(issue);
    let properties = properties(s, t, issue, editable, column, layer);

    let mut content = col().key("issue-text").w(text).gap(20.0);
    if let Some(message) = &s.notice {
        content = content.child(notice(t, message).mb(0.0));
    }
    if let Some(error) = &s.issues.error {
        content = content.child(failed(t, error, State::retry_issues).key("issue-error").items_start().gap(8.0));
    }
    if issue.trashed_at.is_some() {
        content = content.child(label("This issue is in the trash.", UI, t.text_secondary).key("trashed"));
    }
    content = content.child(title(s, t, issue, editable));
    if !wide {
        let mut properties = properties.into_iter();
        let mut lines = col().key("properties").gap(GAP).role("group").label("Properties");
        while properties.len() > 0 {
            lines = lines.child(row().gap(GAP).children(properties.by_ref().take(columns)));
        }
        content = content.child(lines).child(blocks::view(s, t, issue, editable));
        let content = content.child(comments::view(s, t, editable)).child(activity(s, t));
        return page(s, t, issue, narrow, content);
    }
    let content = content.child(blocks::view(s, t, issue, editable));
    let content = content.child(comments::view(s, t, editable)).child(activity(s, t));
    let aside = col().key("properties").w(ASIDE).gap(GAP).role("group").label("Properties").children(properties);
    page(s, t, issue, narrow, row().gap(PADDING * 2.0).items_start().child(content).child(aside))
}

fn failed(t: &Theme, error: &str, retry: fn(&mut State, &mut Tx)) -> El {
    let words = label(error.to_owned(), UI, t.danger_text).wrap().role("alert");
    col().child(words).child(small_button(t, "Try again", Tone::Secondary).key("retry").on_press(retry))
}

fn page(s: &State, t: &Theme, issue: &Issue, narrow: bool, content: El) -> El {
    let mut header = row().key("issue-header").h(44.0).px(16.0).gap(8.0).center_y();
    let team = s.teams.list.iter().flatten().find(|team| team.id == issue.team);
    if let (Some(team), Route::Issue { workspace, .. }) = (team, &s.route) {
        let to = Route::TeamIssues { workspace: workspace.clone(), key: team.key.clone() };
        let name = row().gap(8.0).center_y().min_w(0.0).label(team.name.clone()).key("issue-team");
        let name = name.child(team_mark()).child(label(team.name.clone(), UI_MEDIUM, t.text_secondary).truncate());
        header = header.child(link(name, to)).child(crate::ui::chevron(t));
    }
    let name = label(issue.identifier.clone(), UI_MEDIUM, t.text).role("heading").level(1);
    let others = s.documents.get(&issue.id).map(viewers).unwrap_or_default();
    let others = people(s, t, "issue-viewers", &others, "here too", !narrow);
    let body = col()
        .key(PAGE)
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec { stick_bottom: false })
        // The arrows scroll it, and opening an issue brings the keyboard here.
        .focusable(true)
        .role("region")
        .label(format!("{} {}", issue.identifier, issue.title))
        .child(row().w_full().justify_center().px(PADDING).pt(PADDING).pb(64.0).child(content));
    let header = header.child(name).child(el().grow(1.0)).children(others);
    col().child(header).child(el().key("header-line").h(HAIRLINE).fill(t.border)).child(body)
}

fn title(s: &State, t: &Theme, issue: &Issue, editable: bool) -> El {
    if !editable {
        return label(issue.title.clone(), TITLE, t.title).wrap().key("issue-title").role("heading").level(2);
    }
    text_input(&s.detail.title, TITLE)
        .key("issue-title")
        .label("Title")
        .w_full()
        .py(4.0)
        .color(t.title)
        .caret_color(t.title)
        .radius(4.0)
        .focus_within_ring(1.0, 4.0, t.accent)
        .max_len(255)
        .autofill(Autofill::Off)
        .on_edit(|s: &mut State| &mut s.detail.title)
        .on_submit(|s: &mut State, _: &mut Tx| s.save_field(IssueField::Title))
        .on_focus_change(|s: &mut State, on, _: &mut Tx| {
            if !on {
                s.save_field(IssueField::Title);
            }
        })
}

fn properties(s: &State, t: &Theme, issue: &Issue, editable: bool, width: f32, layer: &mut Vec<El>) -> Vec<El> {
    let page = &s.detail;
    let state = s.issues.state(issue).map(|state| state.name.clone()).unwrap_or_default();
    let assignee = s.issues.person_name(issue.assignee.as_deref());
    let team = s.teams.list.iter().flatten().find(|team| team.id == issue.team);
    if !editable {
        let due = issue.due_date.as_deref().map_or_else(|| "None".to_owned(), day);
        let estimate = issue.estimate.map_or_else(|| "None".to_owned(), |estimate| estimate.to_string());
        return [
            ("Team", "issue-team-name", team.map(|team| team.name.clone()).unwrap_or_default()),
            ("Status", "issue-state", state),
            ("Priority", "issue-priority", priority_name(issue.priority).to_owned()),
            ("Assignee", "issue-assignee", assignee),
            ("Due date", "issue-due-date", due),
            ("Estimate", "issue-estimate", estimate),
        ]
        .map(|(name, key, value)| named(t, name, locked_field(t, key, name, &value)).w(width))
        .into();
    }

    let teams = s.own_teams().map(|team| SelectOption::new(team.id.clone(), team.name.clone())).collect();
    let team = select("issue-move", "Team", teams, &issue.team, width)
        .open_state(&page.team_select, |s: &mut State| &mut s.detail.team_select)
        .on_choose(|s: &mut State, team: &str, _: &mut Tx| {
            s.save(&IssueChange { team: Some(team.to_owned()), ..IssueChange::default() });
        });

    let states = s.issues.states_of(&issue.team).iter();
    let states = states.map(|state| SelectOption::new(state.id.clone(), state.name.clone())).collect();
    let state = select("issue-state", "Status", states, &issue.state, width)
        .open_state(&page.state_select, |s: &mut State| &mut s.detail.state_select)
        .on_choose(|s: &mut State, state: &str, _: &mut Tx| {
            s.save(&IssueChange { state: Some(state.to_owned()), ..IssueChange::default() });
        });

    let options = PRIORITIES.map(|priority| SelectOption::new(priority_name(priority), priority_name(priority)));
    let priority = select("issue-priority", "Priority", options.into(), priority_name(issue.priority), width)
        .open_state(&page.priority_select, |s: &mut State| &mut s.detail.priority_select)
        .on_choose(|s: &mut State, name: &str, _: &mut Tx| {
            let priority = PRIORITIES.into_iter().find(|priority| priority_name(*priority) == name);
            s.save(&IssueChange { priority, ..IssueChange::default() });
        });

    let mut people = vec![SelectOption::new(NOBODY, "No assignee")];
    people.extend(page.people.iter().map(|person| SelectOption::new(person.id.clone(), person.name.clone())));
    // They may have left the team since.
    if let Some(member) = issue.assignee.as_ref().filter(|id| page.people.iter().all(|person| person.id != **id)) {
        people.push(SelectOption::new(member.clone(), assignee));
    }
    let current = issue.assignee.as_deref().unwrap_or(NOBODY);
    let assignee = select("issue-assignee", "Assignee", people, current, width)
        .open_state(&page.assignee_select, |s: &mut State| &mut s.detail.assignee_select)
        .on_choose(|s: &mut State, member: &str, _: &mut Tx| {
            let assignee = Some(member.to_owned()).filter(|member| member != NOBODY);
            s.save(&IssueChange { assignee: Some(assignee), ..IssueChange::default() });
        });

    let typed = |el: El, field: IssueField| {
        el.w_full()
            .autofill(Autofill::Off)
            .on_submit(move |s: &mut State, _: &mut Tx| s.save_field(field))
            .on_focus_change(move |s: &mut State, on, _: &mut Tx| {
                if !on {
                    s.save_field(field);
                }
            })
    };
    let due_date = field(t, "issue-due-date", "Due date", &page.due_date)
        .max_len(10)
        .placeholder("2026-12-31", t.text_tertiary)
        .description("Year, month and day, such as 2026-12-31.")
        .on_edit(|s: &mut State| &mut s.detail.due_date);
    let estimate = field(t, "issue-estimate", "Estimate", &page.estimate)
        .max_len(3)
        .on_edit(|s: &mut State| &mut s.detail.estimate);
    [
        ("Team", select_look(t, team.build(&t.kit, layer))),
        ("Status", select_look(t, state.build(&t.kit, layer))),
        ("Priority", select_look(t, priority.build(&t.kit, layer))),
        ("Assignee", select_look(t, assignee.build(&t.kit, layer))),
        ("Due date", typed(due_date, IssueField::DueDate)),
        ("Estimate", typed(estimate, IssueField::Estimate)),
    ]
    .map(|(name, control)| named(t, name, control).w(width))
    .into()
}

fn activity(s: &State, t: &Theme) -> El {
    let mut lines = col().key("activity-lines").gap(GAP).role("list").label("Activity");
    for activity in &s.detail.activity {
        let person = activity.actor.as_deref().and_then(|member| s.issues.person(member));
        let who = match &activity.actor {
            Some(member) => s.issues.person_name(Some(member)),
            None => "Bento".to_owned(),
        };
        let photo = person.and_then(|person| s.images.get(person.avatar.as_deref()?));
        for (at, words) in sentences(&s.issues, activity).into_iter().enumerate() {
            let words = format!("{who} {words} · {}", moment(&activity.at));
            let line = row().key(format!("activity-{}-{at}", activity.id)).gap(8.0).items_start().role("listitem");
            lines = lines.child(
                line.child(small_photo(&who, photo))
                    .child(label(words, UI, t.text_secondary).wrap().grow(1.0).min_w(0.0)),
            );
        }
    }
    let heading = label("Activity", SECTION, t.title).role("heading").level(2);
    let section = col().key("activity").mt(12.0).gap(GAP);
    let section = section.child(el().h(HAIRLINE).fill(t.border)).child(heading).child(lines);
    match &s.detail.activity_error {
        Some(error) => {
            let retry = |s: &mut State, _: &mut Tx| {
                let last = s.detail.activity.last().map(|known| known.id.clone());
                s.load_activity(last);
            };
            section.child(failed(t, error, retry).key("activity-error").items_start().gap(8.0))
        }
        None => section,
    }
}

/// `2026-12-31T08:05:00.000Z` → `Dec 31, 2026, 08:05 UTC`.
pub fn moment(at: &str) -> String {
    match (at.get(..10), at.get(11..16)) {
        (Some(date), Some(time)) => format!("{}, {time} UTC", day(date)),
        _ => at.to_owned(),
    }
}

/// What the person did, to read after their name.
fn sentences(list: &Issues, activity: &Activity) -> Vec<String> {
    match activity.action {
        Action::Created => vec!["created the issue".to_owned()],
        Action::Trashed => vec!["moved the issue to the trash".to_owned()],
        Action::Restored => vec!["took the issue out of the trash".to_owned()],
        Action::Updated => activity.changes.iter().filter_map(|change| sentence(list, change)).collect(),
    }
}

fn sentence(list: &Issues, change: &FieldChange) -> Option<String> {
    let name = match change.field {
        // The identifier tells it.
        IssueField::Team => return None,
        IssueField::Identifier => {
            return Some(format!("moved the issue from {} to {}", change.before.as_ref()?, change.after.as_ref()?));
        }
        IssueField::Description => return Some("changed the description".to_owned()),
        IssueField::Title => "title",
        IssueField::State => "status",
        IssueField::Priority => "priority",
        IssueField::Estimate => "estimate",
        IssueField::DueDate => "due date",
        IssueField::Assignee => "assignee",
    };
    let shown = |value: &Option<String>| {
        let value = value.as_deref()?;
        match change.field {
            IssueField::Title => Some(format!("“{value}”")),
            IssueField::State => Some(list.state_name(value).unwrap_or("another status").to_owned()),
            IssueField::Priority => PRIORITIES
                .into_iter()
                .filter(|priority| *priority != Priority::None)
                .find(|priority| priority_name(*priority).eq_ignore_ascii_case(value))
                .map(|priority| priority_name(priority).to_owned()),
            IssueField::DueDate => Some(day(value)),
            IssueField::Assignee => Some(list.person_name(Some(value))),
            _ => Some(value.to_owned()),
        }
    };
    match (shown(&change.before), shown(&change.after)) {
        // Moving takes the state of the same name in the other team.
        (before, after) if before == after => None,
        (Some(before), Some(after)) => Some(format!("changed the {name} from {before} to {after}")),
        (None, Some(after)) => Some(format!("set the {name} to {after}")),
        (_, None) => Some(format!("removed the {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issues::tests::list;

    #[test]
    fn the_activity_reads_as_sentences() {
        let list = list(Vec::new());
        let said = |field, before: &str, after: &str| {
            let value = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
            sentence(&list, &FieldChange { field, before: value(before), after: value(after) }).unwrap_or_default()
        };
        assert_eq!(said(IssueField::Title, "A", "B"), "changed the title from “A” to “B”");
        assert_eq!(said(IssueField::State, "eng-todo", "eng-done"), "changed the status from Todo to Done");
        assert_eq!(said(IssueField::State, "eng-todo", "ops-todo"), "");
        assert_eq!(said(IssueField::State, "hidden", "ops-todo"), "changed the status from another status to Todo");
        assert_eq!(said(IssueField::Priority, "none", "high"), "set the priority to High");
        assert_eq!(said(IssueField::Priority, "high", "none"), "removed the priority");
        assert_eq!(said(IssueField::Assignee, "", "m1"), "set the assignee to Zoe");
        assert_eq!(said(IssueField::DueDate, "2026-12-31", ""), "removed the due date");
        assert_eq!(said(IssueField::Identifier, "ENG-1", "OPS-2"), "moved the issue from ENG-1 to OPS-2");
        assert_eq!(said(IssueField::Team, "eng", "ops"), "");
        assert_eq!(moment("2026-12-31T08:05:00.000Z"), "Dec 31, 2026, 08:05 UTC");
    }
}
