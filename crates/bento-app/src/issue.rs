//! The page of an issue: its title, description and properties, and what happened to it.

use bento_api::{
    Action, Activity, ActivityPage, Cycle, FieldChange, Issue, IssueChange, IssueField, LinkState, Priority,
    RelationKind, TeamPerson, Verdict, rules,
};
use rune::{Autofill, El, LiveRegion, ScrollSpec, TextEdit, Tx, col, el, icon, row, text_input};
use rune_kit::{Menu, MenuItem, MenuState};

use crate::blocks::{self, Editing};
use crate::client::{Body, Failure};
use crate::comments::{self, Thread};
use crate::compose::{NOBODY, PRIORITIES, estimate};
use crate::cycles::Cycles;
use crate::drafts::Place;
use crate::icons;
use crate::issues::{Issues, priority_key, priority_name};
use crate::labels::{self, LabelBook};
use crate::list::{day, priority_icon, state_icon};
use crate::occurrences::task_name;
use crate::preference;
use crate::presence::{people, viewers};
use crate::projects::Projects;
use crate::route::Route;
use crate::state::{State, request};
use crate::theme::{GUTTER, MINI, MINI_MEDIUM, SECTION, TAG, TITLE, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{Tone, icon_button, label, link, notice, opens_on, small_button, small_photo, team_mark, tile};

pub const PAGE: &str = "issue-page";
const PADDING: f32 = 24.0;
const GAP: f32 = 12.0;
/// The properties go beside the text from this width of window on, and above it under it.
const WIDE: f32 = 1040.0;
const ASIDE: f32 = 280.0;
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
    /// What was typed in a field and cannot be saved, said beside it until it is typed again.
    field_error: Option<(IssueField, String)>,
    /// The block of the description that is open.
    pub editing: Option<Editing>,
    team_menu: MenuState,
    state_menu: MenuState,
    priority_menu: MenuState,
    assignee_menu: MenuState,
    more_menu: MenuState,
    label_menu: MenuState,
    project_menu: MenuState,
    milestone_menu: MenuState,
    cycle_menu: MenuState,
    /// Whether they hear of what happens to it; `None` until the server answers.
    pub subscribed: Option<bool>,
    pub links: crate::links::Links,
    pub criteria: crate::criteria::Criteria,
    pub attachments: crate::attachments::Attachments,
    pub code: crate::code::Code,
    /// People or issues offered for the word typed at the caret.
    pub suggest: Option<crate::refs::Suggest>,
    pub sessions: crate::sessions::Sessions,
    /// What extensions add to it and to its sessions.
    pub actions: Vec<bento_api::ObjectAction>,
    /// What its recurring task made before it; `None` until the server answers.
    pub occurrences: Option<Vec<Issue>>,
    pub assist: crate::assist::Assist,
    pub review: crate::review::Reviewing,
}

impl Detail {
    pub fn issue(&self) -> Option<&Issue> {
        self.issue.as_ref()
    }

    /// The agents of its team.
    pub fn agents(&self) -> impl Iterator<Item = &TeamPerson> {
        self.people.iter().filter(|person| person.user.is_none())
    }

    /// The agents of its team that `issues` says they may start.
    pub fn startable<'a>(&'a self, issues: &'a crate::issues::Issues) -> impl Iterator<Item = &'a TeamPerson> {
        self.agents().filter(|person| issues.assignable(person))
    }

    /// The people of its team, not its agents.
    pub fn persons(&self) -> impl Iterator<Item = &TeamPerson> {
        self.people.iter().filter(|person| person.user.is_some())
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
                    if let Route::Review { .. } = s.route {
                        s.load_links();
                        s.load_sessions();
                        return s.load_reviews();
                    }
                    s.load_activity(None);
                    s.load_comments();
                    s.load_subscription();
                    s.load_links();
                    s.load_sessions();
                    s.load_runners();
                    s.load_occurrences();
                    s.load_assist();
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
                    if let Route::Issue { .. } = s.route {
                        let last = s.detail.activity.last().map(|known| known.id.clone());
                        s.load_activity(last);
                    }
                    s.load_links();
                }
                Err(failure) if failure.status == 401 => s.sign_out(tx),
                Err(failure) if failure.status == 404 => s.show(Route::NotFound, tx),
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    /// Shows what the server has. What is being typed stays.
    pub(crate) fn show_issue(&mut self, mut issue: Issue, tx: &mut Tx) {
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
        let route = self.issue_route(&issue).map(|route| match (&self.route, route) {
            (Route::Review { url, .. }, Route::Issue { workspace, identifier }) => {
                Route::Review { workspace, identifier, url: url.clone() }
            }
            (_, route) => route,
        });
        if let Some(route) = route.filter(|route| old.is_none() || *route != self.route) {
            preference::follow(tx.replace_url(&route.url()));
            self.route = route;
        }
        tx.set_title(format!("{} {} · Bento", issue.identifier, issue.title));
        if let Some(project) =
            issue.project.as_ref().filter(|_| old.as_ref().is_none_or(|old| old.project != issue.project))
        {
            self.load_milestones(project);
            if self.projects.list.is_none() {
                self.load_projects();
            }
        }
        // The name of its cycle.
        if issue.cycle.is_some() && old.as_ref().is_none_or(|old| old.cycle != issue.cycle) {
            self.know_cycles(&issue.team.clone());
        }
        if old.is_none_or(|old| old.team != issue.team) {
            self.detail.people.clear();
            self.load_team(issue.team);
        }
        self.load_issue_actions();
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

    /// S, P, A and L on an issue's page open its status, priority, assignee or labels menu, as in Linear.
    pub fn open_property(&mut self, key: &str, tx: &mut Tx) -> bool {
        let Some(issue) = self.detail.issue().filter(|issue| self.may_edit(issue)) else { return false };
        // The item the menu opens on, as `opens_on` gives it.
        let first = match key {
            "s" => format!("issue-state-{}", issue.state),
            "p" => format!("issue-priority-{}", priority_key(issue.priority)),
            "a" => format!("issue-assignee-{}", issue.assignee.as_deref().unwrap_or(NOBODY)),
            "l" => self
                .labels
                .for_team(&issue.team)
                .next()
                .map_or_else(|| "issue-labels-none".to_owned(), |label| format!("issue-labels-{}", label.id)),
            _ => return false,
        };
        let menu = match key {
            "s" => &mut self.detail.state_menu,
            "p" => &mut self.detail.priority_menu,
            "a" => &mut self.detail.assignee_menu,
            _ => &mut self.detail.label_menu,
        };
        menu.open();
        tx.focus_when_shown(first, true);
        true
    }

    /// Only the members of its team change an issue, and not in the trash.
    pub fn may_edit(&self, issue: &Issue) -> bool {
        issue.trashed_at.is_none() && self.own_teams().any(|team| team.id == issue.team)
    }

    /// Saves what was typed in a field, if it is new.
    fn save_field(&mut self, field: IssueField) {
        if self.detail.field_error.as_ref().is_some_and(|(about, _)| *about == field) {
            self.detail.field_error = None;
        }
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
                Err(message) => return self.refuse_field(field, message),
            },
            IssueField::DueDate => change.due_date = Some(Some(text).filter(|day| !day.is_empty())),
            _ if rules::valid_title(&text) => change.title = Some(text),
            _ => return self.refuse_field(field, rules::TITLE_INVALID),
        }
        self.save(&change);
    }

    /// Keeps the error beside its field, and has it read at once: it may come as the focus leaves the field.
    fn refuse_field(&mut self, field: IssueField, message: &str) {
        self.detail.field_error = Some((field, message.to_owned()));
        self.say(message.to_owned(), LiveRegion::Assertive);
    }

    /// Closes the page. What was typed is not lost.
    pub fn leave_issue(&mut self, tx: &mut Tx) {
        if self.account().is_some() {
            for field in [IssueField::Title, IssueField::Estimate, IssueField::DueDate] {
                self.save_field(field);
            }
            self.close_block(false, tx);
        }
        self.review_drafts.extend(self.detail.review.take_draft());
        if let Some(id) = self.detail.issue().map(|issue| issue.id.clone()) {
            self.leave_document(&id);
        }
        self.detail = Detail { asked: self.detail.asked.wrapping_add(1), ..Detail::default() };
    }

    /// Puts it in the trash, from its ··· menu. It can be taken out of it for 30 days.
    fn trash_issue(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let path = format!("{workspace}/issues/{}", issue.id);
        self.change(request("DELETE", &path, Body::None), |s, trashed: Result<Issue, Failure>, tx| match trashed {
            Ok(issue) => {
                s.issues.merge(issue.clone());
                s.refresh_issues();
                s.show_issue(issue, tx);
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    pub fn save(&mut self, change: &IssueChange) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        if self.detail.sent.as_ref() == Some(change) {
            return;
        }
        let (id, sent) = (issue.id.clone(), change.clone());
        let path = format!("{workspace}/issues/{id}");
        let asked = self.detail.asked;
        self.detail.sent = Some(change.clone());
        let before = self.show_change(&id, change);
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
                        s.load_links();
                    }
                }
                Err(failure) => s.refused(&id, before.as_ref(), &sent, failure, tx),
            }
        });
    }
}

pub fn view(s: &State, t: &Theme, window: (f32, f32), narrow: bool, layer: &mut Vec<El>) -> El {
    let Some(issue) = s.detail.issue() else {
        let body = match s.issues.error.as_ref().or(s.teams.error.as_ref()) {
            Some(error) => failed(t, error, State::retry_issues),
            None => col().child(label(t!("issue.loading"), UI, t.text_secondary).role("status")),
        };
        return col().child(body.key(PAGE).grow(1.0).center().gap(GAP).px(PADDING));
    };
    let wide = window.0 >= WIDE;
    let aside = if s.folded[2] { 44.0 } else { ASIDE };
    let room = crate::ui::main_width(window) - PADDING * 2.0 - if wide { aside + GUTTER } else { 0.0 };
    let editable = s.may_edit(issue);
    let mut properties = Some(properties(s, t, issue, editable, layer));

    let mut content = col().key("issue-text").w(TEXT.min(room)).gap(16.0);
    if let Some(message) = &s.notice {
        content = content.child(notice(t, message).mb(0.0));
    }
    if let Some(error) = &s.issues.error {
        content = content.child(failed(t, error, State::retry_issues).key("issue-error").items_start().gap(8.0));
    }
    if issue.trashed_at.is_some() {
        content = content.child(label(t!("issue.in-trash"), UI, t.text_secondary).key("trashed"));
    }
    content = content
        .children(crate::links::parent(s, t, editable))
        .child(title(s, t, issue, editable))
        .children(crate::assist::view(s, t, editable));
    if !wide {
        // No room beside the text: the properties go above it.
        let lines = col()
            .key("properties")
            .role("group")
            .label(t!("issue.properties"))
            .children(properties.take().unwrap_or_default());
        content = content.child(lines);
    }
    let content = content
        .child(blocks::view(s, t, &issue.id, issue.description.as_deref().unwrap_or_default(), editable))
        .children(crate::criteria::view(s, t, issue.description.as_deref().unwrap_or_default(), editable))
        .child(crate::links::view(s, t, issue, editable, layer))
        .children(crate::code::view(s, t))
        .children(crate::pages::view(s, t))
        .children(crate::occurrences::view(s, t, issue))
        .child(crate::attachments::view(s, t, editable))
        .children(crate::sessions::view(s, t, editable, layer))
        .child(activity(s, t, editable));
    let mut text = col()
        .key(PAGE)
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .h_full()
        .scroll(ScrollSpec { stick_bottom: false })
        // The arrows scroll it, and opening an issue brings the keyboard here.
        .focusable(true)
        .role("region")
        .label(format!("{} {}", issue.identifier, issue.title))
        .child(row().w_full().justify_center().px(PADDING).pt(PADDING).pb(64.0).child(content));
    if editable {
        text = text
            .on_drop_file_handles(|s: &mut State, files: &[rune::FileHandle], _: &mut Tx| {
                s.detail.attachments.dropping = false;
                s.attach(files.iter().cloned(), None);
            })
            .on_drop_hover_within(|s: &mut State, over: bool, _: &mut Tx| s.detail.attachments.dropping = over);
    }
    // The page is a box: its head, its text and its properties are three compartments on the lacquer.
    crate::ui::open_box();
    let text = tile(t).grow(1.0).min_w(0.0).h_full().child(text);
    let mut body = row().key("issue-body").grow(1.0).min_h(0.0).w_full().gap(GUTTER).child(text);
    if wide {
        // The properties have a compartment of their own on the right, which folds to a strip.
        let open = !s.folded[2];
        let name = if open { t!("issue.hide-properties") } else { t!("issue.show-properties") };
        let fold = icon_button(t, if open { &icons::CHEVRON_RIGHT } else { &icons::CHEVRON_LEFT }, name)
            .key("fold-properties")
            .expanded(open)
            .help(name)
            .hover_fill(t.tertiary_hover)
            .on_press(|s: &mut State| s.fold(2));
        let aside = if open {
            let title = label(t!("issue.properties"), MINI_MEDIUM, t.text_secondary).grow(1.0).a11y_hidden();
            col()
                .key("properties")
                .h_full()
                .scroll(ScrollSpec { stick_bottom: false })
                .px(12.0)
                .pt(8.0)
                .gap(2.0)
                .role("group")
                .label(t!("issue.properties"))
                .child(row().pl(8.0).pb(4.0).center_y().child(title).child(fold))
                .children(properties.unwrap_or_default())
        } else {
            col().items_center().pt(8.0).child(fold)
        };
        // A tray beside the text: a tone under it, as the lid of a group is under its lines.
        body = body.child(tile(t).fill(t.sub).w(if open { ASIDE } else { 44.0 }).h_full().child(aside));
    }
    let edge = if crate::ui::compact() { GUTTER } else { 0.0 };
    col()
        .h_full()
        .px(edge)
        .pt(edge)
        .gap(GUTTER)
        .child(tile(t).child(header(s, t, issue, narrow, editable, layer)))
        .child(body)
}

fn failed(t: &Theme, error: &str, retry: fn(&mut State, &mut Tx)) -> El {
    let words = label(error.to_owned(), UI, t.danger_text).wrap().role("alert");
    col().child(words).child(small_button(t, t!("issue.try-again"), Tone::Secondary).key("retry").on_press(retry))
}

/// The address of a page, as it is shared.
#[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
pub fn address(s: &State, route: &Route) -> String {
    #[cfg(target_arch = "wasm32")]
    let origin = preference::origin();
    #[cfg(not(target_arch = "wasm32"))]
    let origin = crate::client::server_url(&s.client.session.server).unwrap_or_default();
    format!("{origin}{}", route.url())
}

/// The team and the issue, who else is here, the arrows to the issues around it in the list, and its actions.
fn header(s: &State, t: &Theme, issue: &Issue, narrow: bool, editable: bool, layer: &mut Vec<El>) -> El {
    let mut header = row().key("issue-header").h(44.0).px(16.0).gap(8.0).center_y();
    let team = s.teams.list.iter().flatten().find(|team| team.id == issue.team);
    if let (Some(team), Route::Issue { workspace, .. }) = (team, &s.route) {
        let to = Route::TeamIssues { workspace: workspace.clone(), key: team.key.clone() };
        let name = row().h(24.0).gap(8.0).center_y().min_w(0.0).label(team.name.clone()).key("issue-team");
        let name = name
            .child(team_mark(&team.key, 16.0))
            .child(label(team.name.clone(), UI_MEDIUM, t.text_secondary).truncate());
        header = header.child(link(name, to)).child(crate::ui::chevron(t));
    }
    let name = label(issue.identifier.clone(), TAG, t.text).role("heading").level(1);
    let others = s.documents.get(&issue.id).map(viewers).unwrap_or_default();
    let others = people(s, t, "issue-viewers", &others, t!("issue.here-too"), !narrow);
    header = header.child(name).child(crate::ui::favorite_button(s, t)).child(el().grow(1.0)).children(others);
    let button =
        |glyph, name: &str, key: &str| icon_button(t, glyph, name).key(key.to_owned()).hover_fill(t.tertiary_hover);
    if let Some((at, of, before, after)) = s.issues.around(&issue.id) {
        let arrow = |glyph, name, key, to: Option<Route>| match to {
            Some(to) => link(button(glyph, name, key), to),
            None => button(glyph, name, key).disabled(true).layer_opacity(0.4),
        };
        let before = before.and_then(|issue| s.issue_route(issue));
        let after = after.and_then(|issue| s.issue_route(issue));
        header = header
            .child(label(format!("{at} / {of}"), MINI, t.text_secondary).key("issue-place").mr(4.0))
            .child(
                arrow(&icons::CHEVRON_UP, t!("issue.previous"), "issue-previous", before)
                    .help(t!("issue.previous-help")),
            )
            .child(arrow(&icons::CHEVRON_DOWN, t!("issue.next"), "issue-next", after).help(t!("issue.next-help")));
    }
    let here = s.issue_route(issue).map(|route| address(s, &route)).unwrap_or_default();
    let copy = here.clone();
    header = header.child(button(&icons::LINK, t!("issue.copy-link"), "issue-copy-link").on_press(
        move |s: &mut State, tx: &mut Tx| {
            tx.copy(copy.clone());
            s.done(t!("issue.link-copied"));
        },
    ));
    let identifier = issue.identifier.clone();
    let mut more = crate::ui::menu("issue-more")
        .label(t!("issue.actions"))
        .gutter(4.0)
        .min_width(200.0)
        .open_state(&s.detail.more_menu, |s: &mut State| &mut s.detail.more_menu)
        .item(MenuItem::new(t!("issue.copy-id")).key("issue-copy-id").on_select_tx(
            move |s: &mut State, tx: &mut Tx| {
                tx.copy(identifier.clone());
                s.done(t!("issue.id-copied"));
            },
        ))
        .item(MenuItem::new(t!("issue.copy-link")).key("issue-more-copy-link").on_select_tx(
            move |s: &mut State, tx: &mut Tx| {
                tx.copy(here.clone());
                s.done(t!("issue.link-copied"));
            },
        ));
    more = crate::actions::in_menu(more, &s.detail.actions, &issue.id);
    if let Some(on) = s.detail.subscribed {
        let (name, key) = if on {
            (t!("issue.unsubscribe"), "issue-unsubscribe")
        } else {
            (t!("issue.subscribe"), "issue-subscribe")
        };
        let item = MenuItem::new(name).key(key).icon(&icons::INBOX);
        more = more.separator().item(item.on_select(move |s: &mut State| s.subscribe(!on)));
    }
    if issue.trashed_at.is_none() {
        let remind = MenuItem::new(t!("issue.remind-me")).key("issue-remind").icon(&icons::SNOOZE).shortcut("⇧ H");
        more = more.item(remind.on_select_tx(|s: &mut State, tx: &mut Tx| {
            s.remind_me(tx);
        }));
    }
    if editable {
        let trash = MenuItem::new(t!("issue.move-to-trash")).key("issue-trash").icon(&icons::TRASH).danger(true);
        more = more.separator().item(trash.on_select(|s: &mut State| s.trash_issue()));
    }
    header.child(more.trigger(button(&icons::MORE, t!("issue.actions"), "issue-more-button")).build(&t.kit, layer))
}

/// The error of a field of the page, if it has one.
fn field_error(s: &State, field: IssueField) -> Option<&str> {
    s.detail.field_error.as_ref().filter(|(about, _)| *about == field).map(|(_, message)| message.as_str())
}

/// A field that says what is wrong with it, to a reader and beside it.
fn checked(t: &Theme, field: El, key: &str, error: Option<&str>) -> (El, Option<El>) {
    let Some(error) = error else { return (field, None) };
    let words = label(error.to_owned(), MINI, t.danger_text).wrap().key(format!("{key}-error")).a11y_hidden();
    (field.invalid(true).description(error.to_owned()), Some(words))
}

fn title(s: &State, t: &Theme, issue: &Issue, editable: bool) -> El {
    if !editable {
        return label(issue.title.clone(), TITLE, t.title).wrap().key("issue-title").role("heading").level(2);
    }
    let input = text_input(&s.detail.title, TITLE)
        .key("issue-title")
        .label(t!("issue.title"))
        .required(true)
        .w_full()
        .py(4.0)
        .color(t.title)
        .caret_color(t.title)
        .radius(radius::SMALL)
        .max_len(255)
        .autofill(Autofill::Off)
        .on_edit(|s: &mut State| &mut s.detail.title)
        .on_submit(|s: &mut State, _: &mut Tx| s.save_field(IssueField::Title))
        .on_focus_change(|s: &mut State, on, _: &mut Tx| {
            if !on {
                s.save_field(IssueField::Title);
            }
        });
    let (input, error) = checked(t, input, "issue-title", field_error(s, IssueField::Title));
    match error {
        Some(error) => col().w_full().gap(4.0).child(input).child(error),
        None => input,
    }
}

/// A property: its icon and its value, a ghost button as in Linear. `set` is false for an empty one.
fn property(t: &Theme, mark: El, value: impl Into<String>, set: bool) -> El {
    row()
        .h(32.0)
        .w_full()
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(radius::CONTROL)
        .hover_fill(t.tertiary_hover)
        .focus_ring(1.0, -1.0, t.focus)
        .child(mark)
        .child(label(value, UI, if set { t.text } else { t.text_secondary }).truncate().grow(1.0).min_w(0.0))
}

/// A property which opens its menu. Out of sight of the icon, "Ada" does not say what it is of the issue.
fn choice(t: &Theme, what: &str, mark: El, value: impl Into<String>, set: bool) -> El {
    let value = value.into();
    let name = t!("issue.property", what = what, value = value);
    property(t, mark, value, set).label(name)
}

/// Their photo, or the agent mark for a member that is a program.
fn person_mark(s: &State, t: &Theme, person: &TeamPerson) -> El {
    if person.user.is_none() {
        return glyph(t, &icons::AGENT).label(t!("issue.agent"));
    }
    small_photo(&person.name, person.avatar.as_deref().and_then(|path| s.images.get(path)))
}

fn glyph(t: &Theme, glyph: &'static rune::Icon) -> El {
    icon(glyph, 16.0).color(t.text_secondary).a11y_hidden()
}

fn menu(key: &str, name: &str, current: String, state: &MenuState, access: fn(&mut State) -> &mut MenuState) -> Menu {
    opens_on(key, current).label(name).gutter(4.0).min_width(220.0).open_state(state, access)
}

fn properties(s: &State, t: &Theme, issue: &Issue, editable: bool, layer: &mut Vec<El>) -> Vec<El> {
    let page = &s.detail;
    let state = s.issues.state(issue);
    let state_mark =
        state.map_or_else(|| glyph(t, &icons::STATE_BACKLOG), |state| state_icon(t, state.category, &state.color));
    let state_name = state.map(|state| state.name.clone()).unwrap_or_default();
    let person = issue.assignee.as_deref().and_then(|id| page.people.iter().find(|person| person.id == id));
    let assignee_mark = match person {
        Some(person) => person_mark(s, t, person),
        None => glyph(t, &icons::NOBODY),
    };
    let assignee = s.issues.person_name(issue.assignee.as_deref());
    let team = s.teams.list.iter().flatten().find(|team| team.id == issue.team);
    let team_name = team.map(|team| team.name.clone()).unwrap_or_default();
    let mark = team_mark(team.map(|team| team.key.as_str()).unwrap_or_default(), 16.0);
    let priority = (priority_icon(t, issue.priority), priority_name(issue.priority), issue.priority != Priority::None);
    let held: Vec<&bento_api::Label> = issue.labels.iter().filter_map(|id| s.labels.get(id)).collect();
    if !editable {
        let due = issue.due_date.as_deref().map_or_else(|| t!("issue.no-due-date").to_owned(), day);
        let estimate = issue
            .estimate
            .map_or_else(|| t!("issue.no-estimate").to_owned(), |estimate| tn!("issue.points", usize::from(estimate)));
        return vec![
            property(t, state_mark, state_name, true).key("issue-state").hover_fill(rune::Color::TRANSPARENT),
            property(t, priority.0, priority.1, priority.2).key("issue-priority"),
            property(t, assignee_mark, assignee, issue.assignee.is_some()).key("issue-assignee"),
            property(t, mark, team_name, true).key("issue-team-name"),
            property(t, glyph(t, &icons::CALENDAR), due, issue.due_date.is_some()).key("issue-due-date"),
            property(t, glyph(t, &icons::ESTIMATE), estimate, issue.estimate.is_some()).key("issue-estimate"),
        ]
        .into_iter()
        .map(|line| line.hover_fill(rune::Color::TRANSPARENT))
        .chain([labels_line(t, &held, None).key("issue-labels")])
        .chain(cycle_line(s, t, issue))
        .chain(project_lines(s, t, issue))
        .collect();
    }
    let change = |change: IssueChange| move |s: &mut State| s.save(&change);

    let states =
        menu("issue-state", t!("common.status"), format!("issue-state-{}", issue.state), &page.state_menu, |s| {
            &mut s.detail.state_menu
        });
    let states = s.issues.states_of(&issue.team).iter().fold(states, |menu, state| {
        let item = MenuItem::new(state.name.clone()).key(format!("issue-state-{}", state.id));
        let item = item.lead(state_icon(t, state.category, &state.color)).checked(state.id == issue.state);
        menu.item(item.on_select(change(IssueChange { state: Some(state.id.clone()), ..IssueChange::default() })))
    });

    let key = |p: Priority| format!("issue-priority-{}", priority_key(p));
    let priorities = menu("issue-priority", t!("common.priority"), key(issue.priority), &page.priority_menu, |s| {
        &mut s.detail.priority_menu
    });
    let priorities = PRIORITIES.into_iter().fold(priorities, |menu, p| {
        let item = MenuItem::new(priority_name(p)).key(key(p)).lead(priority_icon(t, p)).checked(p == issue.priority);
        menu.item(item.on_select(change(IssueChange { priority: Some(p), ..IssueChange::default() })))
    });

    let current = issue.assignee.as_deref().unwrap_or(NOBODY);
    let people =
        menu("issue-assignee", t!("common.assignee"), format!("issue-assignee-{current}"), &page.assignee_menu, |s| {
            &mut s.detail.assignee_menu
        });
    let nobody =
        MenuItem::new(t!("issue.no-assignee")).key(format!("issue-assignee-{NOBODY}")).lead(glyph(t, &icons::NOBODY));
    let nobody = nobody.checked(issue.assignee.is_none());
    let people = people.item(nobody.on_select(change(IssueChange { assignee: Some(None), ..IssueChange::default() })));
    // The agent it has stays, so the menu says who it is.
    let offered = |person: &&TeamPerson| s.issues.assignable(person) || issue.assignee.as_ref() == Some(&person.id);
    let people = page.people.iter().filter(offered).fold(people, |menu, person| {
        let item = MenuItem::new(person.name.clone())
            .key(format!("issue-assignee-{}", person.id))
            .lead(person_mark(s, t, person));
        let item = item.checked(issue.assignee.as_deref() == Some(person.id.as_str()));
        menu.item(
            item.on_select(change(IssueChange { assignee: Some(Some(person.id.clone())), ..IssueChange::default() })),
        )
    });

    let teams = menu("issue-move", t!("common.team"), format!("issue-move-{}", issue.team), &page.team_menu, |s| {
        &mut s.detail.team_menu
    });
    let teams = s.own_teams().fold(teams, |menu, team| {
        let item =
            MenuItem::new(team.name.clone()).key(format!("issue-move-{}", team.id)).lead(team_mark(&team.key, 16.0));
        let item = item.checked(team.id == issue.team);
        menu.item(item.on_select(change(IssueChange { team: Some(team.id.clone()), ..IssueChange::default() })))
    });

    let typed = |glyph_of: &'static rune::Icon, key: &str, name: &str, value: &TextEdit, field: IssueField| {
        let input = text_input(value, UI)
            .single_line()
            .key(key.to_owned())
            .label(name)
            .grow(1.0)
            .min_w(0.0)
            .py(4.0)
            .autofill(Autofill::Off)
            .color(t.text)
            .caret_color(t.text)
            .placeholder(t!("common.none"), t.text_secondary)
            .on_submit(move |s: &mut State, _: &mut Tx| s.save_field(field))
            .on_focus_change(move |s: &mut State, on, _: &mut Tx| {
                if !on {
                    s.save_field(field);
                }
            });
        (
            input,
            row()
                .h(32.0)
                .w_full()
                .px(8.0)
                .gap(10.0)
                .center_y()
                .radius(radius::CONTROL)
                .hover_fill(t.tertiary_hover)
                .child(glyph(t, glyph_of))
                .child(label(name, UI, t.text_secondary).a11y_hidden()),
        )
    };
    let (due, due_row) =
        typed(&icons::CALENDAR, "issue-due-date", t!("issue.due-date"), &page.due_date, IssueField::DueDate);
    let due = due.max_len(10).description(t!("issue.due-date-help")).on_edit(|s: &mut State| &mut s.detail.due_date);
    let (due, due_error) = checked(t, due, "issue-due-date", field_error(s, IssueField::DueDate));
    let (estimate, estimate_row) =
        typed(&icons::ESTIMATE, "issue-estimate", t!("issue.estimate"), &page.estimate, IssueField::Estimate);
    let estimate = estimate.max_len(3).on_edit(|s: &mut State| &mut s.detail.estimate);
    let (estimate, estimate_error) = checked(t, estimate, "issue-estimate", field_error(s, IssueField::Estimate));
    let error_line = |error: Option<El>| error.map(|error| error.px(8.0));
    let label_key = |id: &str| format!("issue-labels-{id}");
    let first =
        s.labels.for_team(&issue.team).next().map_or_else(|| "issue-labels-none".to_owned(), |l| label_key(&l.id));
    let choices = menu("issue-labels-menu", t!("common.labels"), first, &page.label_menu, |s| &mut s.detail.label_menu);
    let choices = s.labels.for_team(&issue.team).fold(choices, |menu, label_| {
        let id = label_.id.clone();
        let dot = row().size(16.0, 16.0).center().child(labels::dot(&label_.color));
        let item = MenuItem::new(label_.name.clone()).key(label_key(&id)).lead(dot);
        let item = item.checked(issue.labels.contains(&id)).close_on_select(false);
        menu.item(item.on_select(move |s: &mut State| {
            let Some(issue) = s.detail.issue() else { return };
            let labels = if issue.labels.contains(&id) {
                issue.labels.iter().filter(|held| **held != id).cloned().collect()
            } else {
                labels::add(&s.labels, &issue.labels, &id)
            };
            s.save(&IssueChange { labels: Some(labels), ..IssueChange::default() });
        }))
    });
    let trigger = property(
        t,
        glyph(t, &icons::LABEL),
        if held.is_empty() { t!("issue.add-label") } else { t!("common.labels") },
        false,
    );
    let labels = col().w_full().gap(4.0).child(choices.trigger(trigger.key("issue-label-add")).build(&t.kit, layer));
    let labels =
        if held.is_empty() { labels } else { labels.child(labels_line(t, &held, Some(&issue.labels)).px(8.0)) };
    vec![
        states.trigger(choice(t, t!("common.status"), state_mark, state_name, true)).build(&t.kit, layer),
        priorities.trigger(choice(t, t!("common.priority"), priority.0, priority.1, priority.2)).build(&t.kit, layer),
        people
            .trigger(choice(t, t!("common.assignee"), assignee_mark, assignee, issue.assignee.is_some()))
            .build(&t.kit, layer),
        teams.trigger(choice(t, t!("common.team"), mark, team_name, true)).build(&t.kit, layer),
        due_row.focus_within_ring(1.0, -1.0, t.focus).child(due),
    ]
    .into_iter()
    .chain(error_line(due_error))
    .chain([estimate_row.focus_within_ring(1.0, -1.0, t.focus).child(estimate)])
    .chain(error_line(estimate_error))
    .chain([labels.key("issue-labels")])
    .chain(cycle_menu(s, t, issue, layer))
    .chain(project_menus(s, t, issue, layer))
    .chain(crate::occurrences::property(s, t, issue))
    .collect()
}

/// Its cycle: its name and dates, or that it is in none.
fn cycle_shown(s: &State, t: &Theme, issue: &Issue) -> (El, String, bool) {
    let cycle = issue.cycle.as_deref().and_then(|id| s.cycles.get(id));
    match cycle {
        Some(cycle) => (crate::cycles::mark(t, cycle.state), cycle.title(), true),
        None if issue.cycle.is_some() => (glyph(t, &icons::CYCLE), t!("issue.a-cycle").to_owned(), true),
        None => (glyph(t, &icons::CYCLE), t!("issue.add-to-cycle").to_owned(), false),
    }
}

/// Whether its team works in cycles, or it is in one still.
fn shows_cycle(s: &State, issue: &Issue) -> bool {
    issue.cycle.is_some() || s.teams.list.iter().flatten().any(|team| team.id == issue.team && team.cycles)
}

/// A way to its cycle's page, under the property.
fn open_cycle(s: &State, t: &Theme, issue: &Issue) -> Option<El> {
    let cycle = s.cycles.get(issue.cycle.as_deref()?)?;
    let route = s.cycle_route(cycle)?;
    let words = format!(
        "{} · {}",
        crate::cycles::dates(cycle),
        match cycle.state {
            bento_api::CycleState::Past => t!("issue.cycle-completed").to_owned(),
            bento_api::CycleState::Current => crate::cycles::days_left(cycle.days_left),
            bento_api::CycleState::Upcoming => t!("issue.cycle-upcoming").to_owned(),
        }
    );
    let line = row()
        .key("issue-open-cycle")
        .h(24.0)
        .pl(34.0)
        .gap(4.0)
        .center_y()
        .radius(radius::CONTROL)
        .label(t!("issue.open-cycle", name = cycle.title()))
        .hover_fill(t.tertiary_hover)
        .focus_ring(1.0, -1.0, t.focus)
        .child(label(words, MINI, t.text_secondary))
        .child(icon(&icons::CHEVRON_RIGHT, 12.0).color(t.text_secondary).a11y_hidden());
    Some(link(line, route))
}

/// Read only.
fn cycle_line(s: &State, t: &Theme, issue: &Issue) -> Vec<El> {
    if issue.cycle.is_none() {
        return Vec::new();
    }
    let (mark, name, set) = cycle_shown(s, t, issue);
    let mut lines = vec![property(t, mark, name, set).key("issue-cycle").hover_fill(rune::Color::TRANSPARENT)];
    lines.extend(open_cycle(s, t, issue));
    lines
}

/// The cycles it can go in: the one that runs and those to come of its team, read when the menu opens.
fn cycle_menu(s: &State, t: &Theme, issue: &Issue, layer: &mut Vec<El>) -> Vec<El> {
    if !shows_cycle(s, issue) {
        return Vec::new();
    }
    let change = |change: IssueChange| move |s: &mut State| s.save(&change);
    let current = issue.cycle.as_deref().unwrap_or(NOBODY);
    let team = issue.team.clone();
    let menu = menu("issue-cycle", t!("issue.cycle"), format!("issue-cycle-{current}"), &s.detail.cycle_menu, |s| {
        &mut s.detail.cycle_menu
    })
    .on_toggle(move |s: &mut State| s.know_cycles(&team));
    let none = MenuItem::new(t!("issue.no-cycle")).key(format!("issue-cycle-{NOBODY}")).lead(glyph(t, &icons::CYCLE));
    let none = none.checked(issue.cycle.is_none());
    let menu = menu.item(none.on_select(change(IssueChange { cycle: Some(None), ..IssueChange::default() })));
    let menu = s.cycles.open_of(&issue.team).fold(menu, |menu, cycle| {
        let words = match cycle.state {
            bento_api::CycleState::Current => t!("issue.cycle-current", name = cycle.title()),
            _ => format!("{}  ·  {}", cycle.title(), crate::cycles::dates(cycle)),
        };
        let item = MenuItem::new(words)
            .key(format!("issue-cycle-{}", cycle.id))
            .lead(crate::cycles::mark(t, cycle.state))
            .checked(issue.cycle.as_deref() == Some(cycle.id.as_str()));
        menu.item(item.on_select(change(IssueChange { cycle: Some(Some(cycle.id.clone())), ..IssueChange::default() })))
    });
    let (mark, name, set) = cycle_shown(s, t, issue);
    let mut lines =
        vec![menu.trigger(choice(t, t!("issue.cycle"), mark, name, set).key("issue-cycle")).build(&t.kit, layer)];
    lines.extend(open_cycle(s, t, issue));
    lines
}

fn project_mark(s: &State, t: &Theme, issue: &Issue) -> (El, String, bool) {
    match issue.project.as_deref().and_then(|id| s.projects.get(id)) {
        Some(project) => (crate::projects::mark(t, &project.color, 16.0), project.name.clone(), true),
        None if issue.project.is_some() => (glyph(t, &icons::PROJECTS), t!("issue.a-project").to_owned(), true),
        None => (glyph(t, &icons::PROJECTS), t!("issue.add-to-project").to_owned(), false),
    }
}

fn milestone_name(s: &State, issue: &Issue) -> Option<String> {
    let id = issue.milestone.as_deref()?;
    Some(s.projects.milestone(id).map_or_else(|| t!("issue.a-milestone").to_owned(), |m| m.name.clone()))
}

/// A way to its project's page, under the property.
fn open_project(s: &State, t: &Theme, issue: &Issue) -> Option<El> {
    let route = s.project_route(issue.project.as_deref()?, false)?;
    let line = row()
        .key("issue-open-project")
        .h(24.0)
        .pl(34.0)
        .gap(4.0)
        .center_y()
        .radius(radius::CONTROL)
        .label(t!("issue.open-project"))
        .hover_fill(t.tertiary_hover)
        .focus_ring(1.0, -1.0, t.focus)
        .child(label(t!("issue.open-project"), MINI, t.text_secondary))
        .child(icon(&icons::CHEVRON_RIGHT, 12.0).color(t.text_secondary).a11y_hidden());
    Some(link(line, route))
}

/// Read only: its project, and its milestone in it.
fn project_lines(s: &State, t: &Theme, issue: &Issue) -> Vec<El> {
    let (mark, name, set) = project_mark(s, t, issue);
    let still = |line: El| line.hover_fill(rune::Color::TRANSPARENT);
    let mut lines = vec![still(
        property(t, mark, if set { name } else { t!("issue.no-project").into() }, set).key("issue-project"),
    )];
    lines.extend(open_project(s, t, issue));
    if let Some(milestone) = milestone_name(s, issue) {
        lines.push(still(property(t, glyph(t, &icons::MILESTONE), milestone, true).key("issue-milestone")));
    }
    lines
}

fn project_menus(s: &State, t: &Theme, issue: &Issue, layer: &mut Vec<El>) -> Vec<El> {
    let page = &s.detail;
    let change = |change: IssueChange| move |s: &mut State| s.save(&change);
    let current = issue.project.as_deref().unwrap_or(NOBODY);
    let projects =
        menu("issue-project", t!("common.project"), format!("issue-project-{current}"), &page.project_menu, |s| {
            &mut s.detail.project_menu
        })
        .on_toggle(State::know_projects);
    let none =
        MenuItem::new(t!("issue.no-project")).key(format!("issue-project-{NOBODY}")).lead(glyph(t, &icons::PROJECTS));
    let none = none.checked(issue.project.is_none());
    let projects = projects.item(none.on_select(change(IssueChange { project: Some(None), ..IssueChange::default() })));
    let projects = s.projects.list.iter().flatten().fold(projects, |menu, project| {
        let item = MenuItem::new(project.name.clone())
            .key(format!("issue-project-{}", project.id))
            .lead(crate::projects::mark(t, &project.color, 16.0))
            .checked(issue.project.as_deref() == Some(project.id.as_str()));
        let to = IssueChange { project: Some(Some(project.id.clone())), ..IssueChange::default() };
        menu.item(item.on_select(change(to)))
    });
    let (mark, name, set) = project_mark(s, t, issue);
    let mut lines = vec![
        projects.trigger(choice(t, t!("common.project"), mark, name, set).key("issue-project")).build(&t.kit, layer),
    ];
    lines.extend(open_project(s, t, issue));
    let Some(project) = issue.project.as_deref() else { return lines };
    let current = issue.milestone.as_deref().unwrap_or(NOBODY);
    let milestones = menu(
        "issue-milestone",
        t!("issue.milestone"),
        format!("issue-milestone-{current}"),
        &page.milestone_menu,
        |s| &mut s.detail.milestone_menu,
    );
    let none = MenuItem::new(t!("issue.no-milestone"))
        .key(format!("issue-milestone-{NOBODY}"))
        .lead(glyph(t, &icons::MILESTONE));
    let none = none.checked(issue.milestone.is_none());
    let milestones =
        milestones.item(none.on_select(change(IssueChange { milestone: Some(None), ..IssueChange::default() })));
    let milestones = s.projects.milestones_of(project).iter().fold(milestones, |menu, m| {
        let item = MenuItem::new(m.name.clone())
            .key(format!("issue-milestone-{}", m.id))
            .lead(glyph(t, &icons::MILESTONE))
            .checked(issue.milestone.as_deref() == Some(m.id.as_str()));
        menu.item(item.on_select(change(IssueChange { milestone: Some(Some(m.id.clone())), ..IssueChange::default() })))
    });
    let name = milestone_name(s, issue);
    let trigger = choice(
        t,
        t!("issue.milestone"),
        glyph(t, &icons::MILESTONE),
        name.clone().unwrap_or(t!("issue.add-to-milestone").into()),
        name.is_some(),
    );
    lines.push(milestones.trigger(trigger.key("issue-milestone")).build(&t.kit, layer));
    lines
}

/// The labels of an issue. With what it holds, each one is a button that takes it off.
fn labels_line(t: &Theme, held: &[&bento_api::Label], removable: Option<&[String]>) -> El {
    let mut line = row().w_full().flex_wrap().gap(6.0).role("list").label(t!("common.labels"));
    if held.is_empty() {
        return property(t, glyph(t, &icons::LABEL), t!("issue.no-labels"), false).hover_fill(rune::Color::TRANSPARENT);
    }
    for label_ in held {
        let chip = labels::chip(t, label_).role("listitem");
        let Some(all) = removable else {
            line = line.child(chip);
            continue;
        };
        let left: Vec<String> = all.iter().filter(|id| **id != label_.id).cloned().collect();
        let chip = chip
            .key(format!("issue-label-{}", label_.id))
            .role("button")
            .label(t!("issue.remove-label", name = label_.name))
            .h(24.0)
            .focusable(true)
            .hover_border(t.border_solid_hover)
            .focus_ring(1.0, 0.0, t.focus)
            .on_press(move |s: &mut State| {
                s.save(&IssueChange { labels: Some(left.clone()), ..IssueChange::default() })
            });
        line = line.child(chip);
    }
    line
}

/// What happened to it and what people said, in the order it came, then the box to comment.
fn activity(s: &State, t: &Theme, member: bool) -> El {
    let mut entries: Vec<(&str, El)> = Vec::new();
    // `key`: what it is of, once in the list. `actor`: a member, or the name of what did it.
    let line = |key: String, actor: Result<&str, String>, words: String, at: &str| {
        let person = actor.as_deref().ok().and_then(|member| s.issues.person(member));
        let photo = person.and_then(|person| s.images.get(person.avatar.as_deref()?));
        let who = match &actor {
            Ok(member) => s.issues.person_name(Some(member)),
            Err(name) => name.clone(),
        };
        let name = label(who.clone(), MINI_MEDIUM, t.text);
        row()
            .key(format!("activity-{key}"))
            .gap(8.0)
            .px(12.0)
            .items_start()
            .role("listitem")
            .child(small_photo(&who, photo))
            .child(match actor {
                Ok(member) => comments::author(s, name, format!("actor-{key}"), member, &who),
                Err(_) => name,
            })
            .child(
                label(t!("issue.activity-line", words = words, at = moment(at)), MINI, t.text_secondary)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            )
    };
    for activity in &s.detail.activity {
        let actor = activity.actor.as_deref().ok_or_else(|| no_one(s, activity));
        for (at, words) in sentences(&s.issues, &s.labels, &s.projects, &s.cycles, activity).into_iter().enumerate() {
            entries.push((&activity.at, line(format!("{}-{at}", activity.id), actor.clone(), words, &activity.at)));
        }
    }
    for (key, who, words, at) in decisions(s) {
        entries.push((at, line(key, who, words, at)));
    }
    let thread = &s.detail.thread;
    for top in thread.list.iter().filter(|comment| comment.parent.is_none()) {
        entries.push((&top.created_at, comments::card(s, t, top, member)));
    }
    // The same moment written twice: the activity first, as it was before.
    entries.sort_by(|a, b| a.0.cmp(b.0));
    // Every issue has at least its creation: its line is kept until it comes, so the comment box does not jump.
    let waiting = s.detail.activity.is_empty() && s.detail.activity_error.is_none();
    let waiting = waiting.then(|| el().key("activity-waiting").h(18.0).a11y_hidden());
    let heading = label(t!("issue.activity"), SECTION, t.title).role("heading").level(2);
    let lines = col()
        .key("comments")
        .gap(16.0)
        .role("list")
        .label(t!("issue.activity"))
        .children(waiting)
        .children(entries.into_iter().map(|(_, line)| line));
    let heading = row().gap(8.0).center_y().child(heading).child(rune::spacer());
    let heading = heading.children(crate::drafts::button(s, t, Place::Discussion));
    let section = col().key("activity").mt(24.0).gap(16.0).child(heading);
    let section = section.children(crate::drafts::panel(s, t, &Place::Discussion)).child(lines);
    let section = match &s.detail.activity_error {
        Some(error) => {
            let retry = |s: &mut State, _: &mut Tx| {
                let last = s.detail.activity.last().map(|known| known.id.clone());
                s.load_activity(last);
            };
            section.child(failed(t, error, retry).key("activity-error").items_start().gap(8.0))
        }
        None => section,
    };
    section.child(comments::composer(s, t, member))
}

/// The member who decided, or the rule that did in their place and who wrote it.
fn decider<'a>(s: &State, by: Option<&'a str>, rule: Option<&bento_api::RuleSignature>) -> Result<&'a str, String> {
    match (by, rule) {
        (None, Some(rule)) => Err(signed(s, rule)),
        (by, _) => by.ok_or_else(|| t!("issues.someone-who-left").to_owned()),
    }
}

/// `The rule "Docs", written by Alice`: never as if a person had looked.
pub(crate) fn signed(s: &State, rule: &bento_api::RuleSignature) -> String {
    t!("rules.signed", name = rule.name, who = s.issues.person_name(Some(&rule.author)))
}

/// What people decided on its merge requests, and the application they did it through, or a rule in their place, with
/// who wrote it: `(key, who, words, at)`.
pub(crate) fn decisions(s: &State) -> Vec<(String, Result<&str, String>, String, &str)> {
    let through = |words: String, via: &Option<String>| match via {
        Some(via) => t!("issue.through", words = words, via = via),
        None => words,
    };
    let short = |sha: &str| sha.get(..7).unwrap_or(sha).to_owned();
    let reviews = s.detail.review.reviews.iter().flatten().map(|review| {
        let words = match review.verdict {
            Verdict::Approved => t!("issue.did-approve", sha = short(&review.head)),
            Verdict::ChangesRequested => t!("issue.did-ask-for-changes", sha = short(&review.head)),
        };
        let who = decider(s, review.author.as_deref(), review.rule.as_ref());
        (review.id.clone(), who, through(words, &review.via), review.created_at.as_str())
    });
    let merges = s.detail.code.list.iter().filter_map(|link| {
        let merge = link.merge.as_ref()?;
        let words = through(t!("issue.did-ask-to-merge", sha = short(&merge.head)), &merge.via);
        let who = decider(s, merge.by.as_deref(), merge.rule.as_ref());
        Some((format!("merge-{}", link.url), who, words, merge.at.as_str()))
    });
    reviews.chain(merges).collect()
}

/// `2026-12-31T08:05:00.000Z` → `Dec 31, 2026, 08:05 UTC`.
pub fn moment(at: &str) -> String {
    match (at.get(..10), at.get(11..16)) {
        (Some(date), Some(time)) => t!("issue.moment", day = day(date), time = time),
        _ => at.to_owned(),
    }
}

/// Who did what no member did: the recurring task that created the issue on its schedule, or Bento.
pub(crate) fn no_one(s: &State, activity: &Activity) -> String {
    let issue = s.detail.issue().filter(|issue| activity.action == Action::Created && issue.creator.is_none());
    issue
        .and_then(|issue| issue.recurring_task.as_deref())
        .map_or_else(|| "Bento".to_owned(), |task| task_name(s, task))
}

/// What the person did, to read after their name.
fn sentences(
    list: &Issues,
    book: &LabelBook,
    projects: &Projects,
    cycles: &Cycles,
    activity: &Activity,
) -> Vec<String> {
    match activity.action {
        Action::Created => vec![t!("issue.did-create").to_owned()],
        Action::Trashed => vec![t!("issue.did-trash").to_owned()],
        Action::Restored => vec![t!("issue.did-restore").to_owned()],
        Action::Updated => activity
            .changes
            .iter()
            .flat_map(|change| match change.field {
                IssueField::Labels => labeled(book, change),
                _ => sentence(list, projects, cycles, change).into_iter().collect(),
            })
            .map(|words| followed(words, activity.pull_request.as_ref()))
            .collect(),
    }
}

/// Says which pull request did it, when one did.
fn followed(words: String, by: Option<&bento_api::MovedBy>) -> String {
    let Some(by) = by else { return words };
    let name = by.title.as_ref().map_or_else(|| by.url.clone(), |title| t!("issue.quoted", value = title));
    match by.state {
        LinkState::Draft => t!("issue.followed-draft", words = words, name = name),
        LinkState::Merged => t!("issue.followed-merged", words = words, name = name),
        LinkState::Open | LinkState::Closed => t!("issue.followed-open", words = words, name = name),
    }
}

fn sentence(list: &Issues, projects: &Projects, cycles: &Cycles, change: &FieldChange) -> Option<String> {
    let name = match change.field {
        // The identifier tells it.
        IssueField::Team => return None,
        IssueField::Identifier => {
            return Some(t!("issue.did-move", before = change.before.as_ref()?, after = change.after.as_ref()?));
        }
        IssueField::Description => return Some(t!("issue.did-describe").to_owned()),
        IssueField::Criteria => return Some(t!("issue.did-change-criteria").to_owned()),
        // The text is on the card of its run.
        IssueField::Instructions => return Some(t!("issue.did-instruct").to_owned()),
        IssueField::Attachments => {
            return match (&change.before, &change.after) {
                (_, Some(name)) => Some(t!("issue.did-attach", name = name)),
                (Some(name), None) => Some(t!("issue.did-delete-attachment", name = name)),
                (None, None) => None,
            };
        }
        IssueField::Labels => return None,
        IssueField::Triage => {
            return Some(
                if change.after.as_deref() == Some("true") { t!("issue.did-triage") } else { t!("issue.did-accept") }
                    .to_owned(),
            );
        }
        IssueField::Parent => t!("issue.field-parent"),
        IssueField::Blocks
        | IssueField::BlockedBy
        | IssueField::Relates
        | IssueField::Duplicates
        | IssueField::DuplicatedBy => return related(change),
        IssueField::Title => t!("issue.field-title"),
        IssueField::State => t!("issue.field-status"),
        IssueField::Priority => t!("issue.field-priority"),
        IssueField::Estimate => t!("issue.field-estimate"),
        IssueField::DueDate => t!("issue.field-due-date"),
        IssueField::Assignee => t!("issue.field-assignee"),
        IssueField::Project => t!("issue.field-project"),
        IssueField::Milestone => t!("issue.field-milestone"),
        IssueField::Cycle => t!("issue.field-cycle"),
    };
    let shown = |value: &Option<String>| {
        let value = value.as_deref()?;
        match change.field {
            IssueField::Title => Some(t!("issue.quoted", value = value)),
            IssueField::State => Some(list.state_name(value).unwrap_or(t!("issue.another-status")).to_owned()),
            IssueField::Priority => PRIORITIES
                .into_iter()
                .filter(|priority| *priority != Priority::None)
                .find(|priority| priority_key(*priority).eq_ignore_ascii_case(value))
                .map(|priority| priority_name(priority).to_owned()),
            IssueField::DueDate => Some(day(value)),
            IssueField::Assignee => Some(list.person_name(Some(value))),
            IssueField::Project => {
                Some(projects.get(value).map_or(t!("issue.deleted-project").to_owned(), |p| p.name.clone()))
            }
            IssueField::Milestone => Some(
                projects
                    .milestone(value)
                    .map_or(t!("issue.another-milestone").to_owned(), |m| t!("issue.quoted", value = m.name)),
            ),
            IssueField::Cycle => Some(cycles.get(value).map_or(t!("issue.another-cycle").to_owned(), Cycle::title)),
            _ => Some(value.to_owned()),
        }
    };
    match (shown(&change.before), shown(&change.after)) {
        // Moving takes the state of the same name in the other team.
        (before, after) if before == after => None,
        (Some(before), Some(after)) => Some(t!("issue.did-change", field = name, before = before, after = after)),
        (None, Some(after)) => Some(t!("issue.did-set", field = name, after = after)),
        (_, None) => Some(t!("issue.did-remove", field = name)),
    }
}

/// A relation added or taken off: one of the two values is the identifier of the other issue.
fn related(change: &FieldChange) -> Option<String> {
    let kind = match change.field {
        IssueField::Blocks => RelationKind::Blocks,
        IssueField::BlockedBy => RelationKind::BlockedBy,
        IssueField::Relates => RelationKind::Relates,
        IssueField::Duplicates => RelationKind::Duplicates,
        _ => RelationKind::DuplicatedBy,
    };
    let kind = crate::links::phrase(kind);
    match (&change.before, &change.after) {
        (_, Some(other)) => Some(t!("issue.did-relate", kind = kind, other = other)),
        (Some(other), None) => Some(t!("issue.did-unrelate", kind = kind, other = other)),
        (None, None) => None,
    }
}

/// What was added and taken off, one sentence each. A label deleted since is not named.
fn labeled(book: &LabelBook, change: &FieldChange) -> Vec<String> {
    let ids = |value: &Option<String>| -> Vec<String> {
        value.as_deref().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default()
    };
    let (before, after) = (ids(&change.before), ids(&change.after));
    let name = |id: &String| {
        book.get(id)
            .map_or_else(|| t!("issue.deleted-label").to_owned(), |label| t!("issue.quoted", value = label.name))
    };
    let added = after.iter().filter(|id| !before.contains(id)).map(|id| t!("issue.did-add-label", name = name(id)));
    let removed =
        before.iter().filter(|id| !after.contains(id)).map(|id| t!("issue.did-remove-label", name = name(id)));
    added.chain(removed).collect()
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
            sentence(
                &list,
                &Projects::default(),
                &Cycles::default(),
                &FieldChange { field, before: value(before), after: value(after) },
            )
            .unwrap_or_default()
        };
        assert_eq!(said(IssueField::Title, "A", "B"), "changed the title from “A” to “B”");
        assert_eq!(said(IssueField::State, "eng-todo", "eng-done"), "changed the status from Todo to Done");
        let by = |state| bento_api::MovedBy { url: "https://g.it/1".into(), title: Some("Fix it".into()), state };
        let moved = said(IssueField::State, "eng-todo", "eng-done");
        assert_eq!(
            followed(moved.clone(), Some(&by(LinkState::Merged))),
            "changed the status from Todo to Done: pull request “Fix it” was merged"
        );
        let untitled = bento_api::MovedBy { title: None, ..by(LinkState::Draft) };
        assert!(followed(moved.clone(), Some(&untitled)).ends_with(": pull request https://g.it/1 is a draft"));
        assert_eq!(followed(moved.clone(), None), moved);
        assert_eq!(said(IssueField::State, "eng-todo", "ops-todo"), "");
        assert_eq!(said(IssueField::State, "hidden", "ops-todo"), "changed the status from another status to Todo");
        assert_eq!(said(IssueField::Priority, "none", "high"), "set the priority to High");
        assert_eq!(said(IssueField::Priority, "high", "none"), "removed the priority");
        assert_eq!(said(IssueField::Assignee, "", "m1"), "set the assignee to Zoe");
        assert_eq!(said(IssueField::DueDate, "2026-12-31", ""), "removed the due date");
        assert_eq!(said(IssueField::Identifier, "ENG-1", "OPS-2"), "moved the issue from ENG-1 to OPS-2");
        assert_eq!(said(IssueField::Team, "eng", "ops"), "");
        assert_eq!(said(IssueField::Parent, "", "ENG-1"), "set the parent to ENG-1");
        assert_eq!(said(IssueField::BlockedBy, "", "ENG-2"), "marked it as blocked by ENG-2");
        assert_eq!(said(IssueField::Duplicates, "ENG-3", ""), "unmarked it as a duplicate of ENG-3");
        assert_eq!(moment("2026-12-31T08:05:00.000Z"), "Dec 31, 2026, 08:05 UTC");
    }
}
