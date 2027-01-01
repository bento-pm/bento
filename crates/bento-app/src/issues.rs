//! The issues of a team or of the signed-in person: loading, grouping, sorting and filtering them.
//! `list.rs` draws them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use bento_api::{Account, CurrentWorkspace, IssueGrouping, IssueOrdering, IssueTab, StateName, ViewFilter};
use bento_api::{Issue, IssueChange, IssuePage, Priority, StateCategory, Team, TeamPerson, WorkflowState};
use rune::{Key, KeyEvent, TextEdit, Tx};
use rune_kit::MenuState;

use crate::client::{Body, Failure};
use crate::route::{PersonTab, Route};
use crate::state::{State, request};

/// How far Page Up and Page Down go.
const PAGE: usize = 10;
/// The `recurring_task` of a view's filter for the issues of any recurring task.
const ANY_TASK: &str = "any";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Scope {
    Team(String),
    /// A saved view, by its id, over the issues of its team.
    View(String, String),
    Assigned,
    Created,
    /// The issues of a project, of the teams they see.
    Project(String),
    /// The issues of a cycle, by its id.
    Cycle(String),
    /// The issues of a member, by the id of their membership.
    Member(String, PersonTab),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupBy {
    #[default]
    State,
    Priority,
    Assignee,
    Nothing,
    /// Offered only once a forge integration gave issues a CI status.
    Ci,
    Project,
    Cycle,
    /// By the first label an issue holds.
    Label,
}

impl GroupBy {
    pub fn all() -> [(Self, &'static str); 8] {
        [
            (Self::State, t!("common.status")),
            (Self::Priority, t!("common.priority")),
            (Self::Assignee, t!("common.assignee")),
            (Self::Project, t!("common.project")),
            (Self::Cycle, t!("issues.cycle")),
            (Self::Label, t!("issues.label")),
            (Self::Ci, t!("issues.ci")),
            (Self::Nothing, t!("issues.no-grouping")),
        ]
    }

    /// As this device keeps it.
    pub fn id(self) -> &'static str {
        match self {
            Self::State => "state",
            Self::Priority => "priority",
            Self::Assignee => "assignee",
            Self::Nothing => "none",
            Self::Ci => "ci",
            Self::Project => "project",
            Self::Cycle => "cycle",
            Self::Label => "label",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::all().into_iter().map(|(by, _)| by).find(|by| by.id() == id)
    }

    /// As a saved view keeps it.
    fn saved(self) -> IssueGrouping {
        match self {
            Self::State => IssueGrouping::State,
            Self::Priority => IssueGrouping::Priority,
            Self::Assignee => IssueGrouping::Assignee,
            Self::Nothing => IssueGrouping::None,
            Self::Ci => IssueGrouping::Ci,
            Self::Project => IssueGrouping::Project,
            Self::Cycle => IssueGrouping::Cycle,
            Self::Label => IssueGrouping::Label,
        }
    }

    fn of_saved(saved: IssueGrouping) -> Self {
        match saved {
            IssueGrouping::State => Self::State,
            IssueGrouping::Priority => Self::Priority,
            IssueGrouping::Assignee => Self::Assignee,
            IssueGrouping::None => Self::Nothing,
            IssueGrouping::Ci => Self::Ci,
            IssueGrouping::Project => Self::Project,
            IssueGrouping::Cycle => Self::Cycle,
            IssueGrouping::Label => Self::Label,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortBy {
    #[default]
    Priority,
    Created,
    Updated,
    DueDate,
}

impl SortBy {
    pub fn all() -> [(Self, &'static str); 4] {
        [
            (Self::Priority, t!("common.priority")),
            (Self::Created, t!("issues.last-created")),
            (Self::Updated, t!("issues.last-updated")),
            (Self::DueDate, t!("issues.due-date")),
        ]
    }
}

/// The tabs of a team's list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    All,
    /// Started or not yet.
    Active,
    Backlog,
    /// What people outside the team filed, until a member takes it in.
    Triage,
}

impl View {
    pub fn all() -> [(Self, &'static str); 4] {
        [
            (Self::All, t!("issues.all-issues")),
            (Self::Active, t!("issues.active")),
            (Self::Backlog, t!("issues.backlog")),
            (Self::Triage, t!("issues.triage")),
        ]
    }

    fn shows(self, category: StateCategory) -> bool {
        match self {
            Self::All | Self::Triage => true,
            Self::Active => matches!(category, StateCategory::Started | StateCategory::Unstarted),
            Self::Backlog => category == StateCategory::Backlog,
        }
    }
}

/// What the lines of the list show, besides the title.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Column {
    Id,
    Status,
    Priority,
    Assignee,
    DueDate,
    Created,
    Labels,
}

impl Column {
    pub fn all() -> [(Self, &'static str); 7] {
        [
            (Self::Id, t!("issues.id")),
            (Self::Status, t!("common.status")),
            (Self::Priority, t!("common.priority")),
            (Self::Assignee, t!("common.assignee")),
            (Self::DueDate, t!("issues.due-date")),
            (Self::Labels, t!("common.labels")),
            (Self::Created, t!("issues.created")),
        ]
    }
}

/// What an issue has that groups and filters tell apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trait {
    State {
        category: StateCategory,
        name: String,
        color: String,
    },
    Priority(Priority),
    /// Id of a membership.
    Assignee(Option<String>),
    Ci(bento_api::CiStatus),
    /// Ids of a project, of a cycle and of a label: `None` for the issues that have none.
    Project(Option<String>),
    Cycle(Option<String>),
    Label(Option<String>),
}

impl Trait {
    /// Two teams may have the same state: it is one group.
    pub fn key(&self) -> String {
        match self {
            Self::State { category, name, .. } => format!("state-{}-{name}", category_rank(*category)),
            Self::Priority(priority) => format!("priority-{}", priority_rank(*priority)),
            Self::Assignee(member) => format!("assignee-{}", member.as_deref().unwrap_or("none")),
            Self::Ci(status) => format!("ci-{}", ci_rank(*status)),
            Self::Project(id) => format!("project-{}", id.as_deref().unwrap_or("none")),
            Self::Cycle(id) => format!("cycle-{}", id.as_deref().unwrap_or("none")),
            Self::Label(id) => format!("label-{}", id.as_deref().unwrap_or("none")),
        }
    }
}

/// What is under way first, what is over last.
fn category_rank(category: StateCategory) -> usize {
    match category {
        StateCategory::Started => 0,
        StateCategory::Unstarted => 1,
        StateCategory::Backlog => 2,
        StateCategory::Completed => 3,
        StateCategory::Canceled => 4,
    }
}

/// What needs looking at first.
fn ci_rank(status: bento_api::CiStatus) -> usize {
    use bento_api::CiStatus;
    match status {
        CiStatus::Failure => 0,
        CiStatus::Canceled => 1,
        CiStatus::Running => 2,
        CiStatus::Pending => 3,
        CiStatus::Success => 4,
        CiStatus::None => 5,
    }
}

pub fn ci_name(status: bento_api::CiStatus) -> &'static str {
    use bento_api::CiStatus;
    match status {
        CiStatus::None => t!("issues.ci-none"),
        CiStatus::Pending => t!("issues.ci-pending"),
        CiStatus::Running => t!("issues.ci-running"),
        CiStatus::Success => t!("issues.ci-passed"),
        CiStatus::Failure => t!("issues.ci-failed"),
        CiStatus::Canceled => t!("issues.ci-canceled"),
    }
}

fn priority_rank(priority: Priority) -> usize {
    match priority {
        Priority::Urgent => 0,
        Priority::High => 1,
        Priority::Medium => 2,
        Priority::Low => 3,
        Priority::None => 4,
    }
}

pub fn priority_name(priority: Priority) -> &'static str {
    match priority {
        Priority::Urgent => t!("issues.urgent"),
        Priority::High => t!("issues.high"),
        Priority::Medium => t!("issues.medium"),
        Priority::Low => t!("issues.low"),
        Priority::None => t!("issues.no-priority"),
    }
}

/// The name of a priority in keys and on the wire, whatever the language.
pub fn priority_key(priority: Priority) -> &'static str {
    match priority {
        Priority::Urgent => "urgent",
        Priority::High => "high",
        Priority::Medium => "medium",
        Priority::Low => "low",
        Priority::None => "no-priority",
    }
}

/// A line of the list.
pub struct Row {
    pub key: String,
    pub content: Content,
}

pub enum Content {
    Group {
        of: Trait,
        count: usize,
    },
    /// A group inside a group.
    Sub {
        of: Trait,
        count: usize,
    },
    /// Where the issue is in `Issues::all`.
    Issue(usize),
}

#[derive(Default)]
pub struct Issues {
    scope: Option<Scope>,
    /// In a project, only the issues of this milestone.
    pub milestone: Option<String>,
    /// Goes up each time a list is asked for: the pages of an older one are ignored.
    asked: u64,
    /// Every issue read in this workspace, by id, without its description.
    known: HashMap<String, Rc<Issue>>,
    /// The lists that are whole in `known`. The changes keep them so, once connected.
    whole: HashSet<Scope>,
    /// The issues the server still has in the list on its way.
    seen: HashSet<String>,
    /// Where the member of a profile is mentioned, as the server found them: nothing here tells it.
    mentioned: HashSet<String>,
    /// Gone while lists were on their way, which may still hold them.
    gone: HashSet<String>,
    /// Their membership in the workspace.
    me: String,
    /// Those of `scope`, the last created first.
    all: Vec<Rc<Issue>>,
    /// More pages are on their way.
    pub loading: bool,
    pub error: Option<String>,
    /// By team.
    states: HashMap<String, Vec<WorkflowState>>,
    states_asked: HashSet<String>,
    /// The people of the workspace, by membership.
    people: HashMap<String, TeamPerson>,
    /// The agents they may start (ADR-0016); `None` until the server answers, when pickers offer them all.
    startable: Option<Vec<String>>,
    pub group: GroupBy,
    pub sort: SortBy,
    pub view: View,
    /// What the lines leave out.
    pub hidden: BTreeSet<Column>,
    /// Done and canceled issues are left out.
    pub hide_closed: bool,
    /// What is typed at the top of the filter menu.
    pub filter_query: TextEdit,
    /// Ids of the issues checked, to change them together.
    pub checked: BTreeSet<String>,
    pub bulk_state_menu: MenuState,
    pub bulk_priority_menu: MenuState,
    pub bulk_assignee_menu: MenuState,
    /// The traits to keep by their keys, by kind. An issue must have one of each kind named.
    wanted: BTreeMap<&'static str, BTreeMap<String, Trait>>,
    /// Ids of labels: an issue must hold one of them, if any.
    pub labels_wanted: BTreeSet<String>,
    /// Only what recurring tasks made: `Some(None)` any of them, `Some(Some(id))` that one.
    pub task_wanted: Option<Option<String>>,
    /// Names of recurring tasks, by id.
    pub tasks: HashMap<String, String>,
    /// The teams whose recurring tasks were asked for.
    pub tasks_asked: HashSet<String>,
    pub rows: Vec<Row>,
    /// Goes up when `rows` change.
    pub revision: u64,
    /// Id of the issue the keyboard is on.
    selected: Option<String>,
    /// The keyboard moved in the list since it took the focus: its line shows.
    pub keyboard: bool,
    pub filter_menu: MenuState,
    pub display_menu: MenuState,
    /// Columns instead of lines.
    pub board: bool,
    /// The order chosen, upside down. Kept on this device, as the next two, but in a saved view, which has its own.
    pub reverse: bool,
    /// By status, the states no issue is in show too.
    pub empty_groups: bool,
    /// What the issues of a group are gathered by again.
    pub sub: Option<GroupBy>,
    /// The issue the keyboard is on shows beside the list, without leaving it.
    pub peek: bool,
    /// How many issues the filters leave, those of the folded groups too.
    pub left: usize,
    /// Keys of the groups whose issues are hidden.
    pub folded: HashSet<String>,
    /// Key of the column a card is dragged over.
    pub drop_on: Option<String>,
}

impl Issues {
    /// With what this device keeps of how lists are shown.
    pub fn kept() -> Self {
        let mut list = Self::default();
        list.take_kept();
        list
    }

    fn take_kept(&mut self) {
        self.reverse = crate::preference::on("list-reverse", false);
        self.empty_groups = crate::preference::on("list-empty-groups", false);
        self.sub = crate::preference::get("list-sub").and_then(|id| GroupBy::parse(&id));
    }

    /// What is changed in a saved view is saved in it, not on this device.
    fn in_view(&self) -> bool {
        matches!(self.scope, Some(Scope::View(..)))
    }

    pub fn issue(&self, at: usize) -> Option<&Issue> {
        self.all.get(at).map(Rc::as_ref)
    }

    /// The last version read of an issue.
    pub fn read(&self, id: &str) -> Option<&Issue> {
        self.known.get(id).map(Rc::as_ref)
    }

    pub fn shared(&self, at: usize) -> Option<Rc<Issue>> {
        self.all.get(at).cloned()
    }

    pub fn all_issues(&self) -> impl Iterator<Item = &Issue> {
        self.all.iter().map(Rc::as_ref)
    }

    /// Whether the view and "show closed" keep issues in this state.
    pub fn shows_state(&self, state: &WorkflowState) -> bool {
        let closed = matches!(state.category, StateCategory::Completed | StateCategory::Canceled);
        self.view.shows(state.category) && !(self.hide_closed && closed)
    }

    /// What moves an issue to a group: the state of its own team with the name of the group.
    pub fn change_to(&self, issue: &Issue, to: &Trait) -> Option<IssueChange> {
        let state = match to {
            Trait::State { name, .. } => self.states_of(&issue.team).iter().find(|state| state.name == *name),
            _ => None,
        };
        crate::board::change(issue, to, state.map(|state| state.id.clone()))
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// Nothing to draw yet: no page came, or not the states that go with it.
    pub fn waiting(&self) -> bool {
        if self.all.is_empty() { self.loading } else { !self.all.iter().any(|issue| self.placed(issue)) }
    }

    /// Its states are there: without them, there is no telling where it goes.
    fn placed(&self, issue: &Issue) -> bool {
        self.states.contains_key(&issue.team)
    }

    fn belongs(&self, issue: &Issue) -> bool {
        let here = match &self.scope {
            Some(Scope::Team(team) | Scope::View(_, team)) => *team == issue.team,
            Some(Scope::Assigned) => issue.assignee.as_ref() == Some(&self.me),
            Some(Scope::Created) => issue.creator.as_ref() == Some(&self.me),
            Some(Scope::Project(project)) => {
                issue.project.as_ref() == Some(project)
                    && self.milestone.as_ref().is_none_or(|only| issue.milestone.as_ref() == Some(only))
            }
            Some(Scope::Cycle(cycle)) => issue.cycle.as_ref() == Some(cycle),
            Some(Scope::Member(member, PersonTab::Assigned)) => issue.assignee.as_ref() == Some(member),
            Some(Scope::Member(member, PersonTab::Created)) => issue.creator.as_ref() == Some(member),
            Some(Scope::Member(_, PersonTab::Mentioned)) => self.mentioned.contains(&issue.id),
            None => false,
        };
        here && issue.trashed_at.is_none()
    }

    /// Takes the last version of an issue.
    /// What is known of one issue, in a list or not.
    pub fn known_one(&self, id: &str) -> Option<&Issue> {
        self.known.get(id).map(Rc::as_ref)
    }

    pub fn put(&mut self, issue: Issue) {
        self.gone.remove(&issue.id);
        self.seen.insert(issue.id.clone());
        let issue = Issue { description: None, description_version: None, ..issue };
        self.known.insert(issue.id.clone(), Rc::new(issue));
    }

    /// Takes an issue read from the server, unless a change told more since.
    pub fn merge(&mut self, issue: Issue) {
        let newer = self.known.get(&issue.id).is_some_and(|known| known.updated_at > issue.updated_at);
        if newer {
            self.seen.insert(issue.id);
        } else if !self.gone.contains(&issue.id) {
            self.put(issue);
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.known.remove(id);
        self.gone.insert(id.to_owned());
    }

    /// Changes were missed: what is known is only good until it is read again.
    pub fn forget(&mut self) {
        // The pages on their way are from before too.
        self.asked = self.asked.wrapping_add(1);
        self.whole.clear();
        self.gone.clear();
        self.states_asked.clear();
        self.tasks_asked.clear();
    }

    /// Drops the issues of the teams that are out of their sight.
    pub fn keep_teams(&mut self, teams: &[Team]) {
        self.known.retain(|_, issue| teams.iter().any(|team| team.id == issue.team));
        self.gather_all();
    }

    /// Shows the issues of one milestone of the project, or all of them again.
    pub fn only_milestone(&mut self, milestone: Option<String>) {
        if self.milestone != milestone {
            self.milestone = milestone;
            self.gather_all();
        }
    }

    /// Makes the list again from what is known.
    fn gather_all(&mut self) {
        let mut all: Vec<_> = self.known.values().filter(|issue| self.belongs(issue)).cloned().collect();
        // Ids go up with time. Those of the tests are not all of the same length.
        all.sort_by(|a, b| (b.id.len(), &b.id).cmp(&(a.id.len(), &a.id)));
        self.all = all;
        self.arrange();
    }

    pub fn states_of(&self, team: &str) -> &[WorkflowState] {
        self.states.get(team).map(Vec::as_slice).unwrap_or_default()
    }

    /// Takes the states of a team as they are now. A filter on one that was renamed follows it.
    pub fn put_states(&mut self, team: String, states: Vec<WorkflowState>) {
        let named = |state: &WorkflowState| Trait::State {
            category: state.category,
            name: state.name.clone(),
            color: state.color.clone(),
        };
        let old = self.states.insert(team, states.clone()).unwrap_or_default();
        for (old, new) in old.iter().filter_map(|old| Some((old, states.iter().find(|new| new.id == old.id)?))) {
            let (was, is) = (named(old), named(new));
            if was.key() == is.key() || !self.wants(&was) {
                continue;
            }
            let others = self.states.values().flatten().any(|state| named(state).key() == was.key());
            let keys = self.wanted.entry(kind(&was)).or_default();
            if !others {
                keys.remove(&was.key());
            }
            keys.insert(is.key(), is);
        }
        self.arrange();
    }

    pub fn person(&self, member: &str) -> Option<&TeamPerson> {
        self.people.get(member)
    }

    pub fn person_name(&self, member: Option<&str>) -> String {
        let Some(member) = member else { return t!("issues.no-assignee").to_owned() };
        self.person(member).map_or_else(|| t!("issues.someone-who-left").to_owned(), |person| person.name.clone())
    }

    /// Everyone of the workspace, by name.
    /// Whether pickers offer them as an assignee: a person, or an agent they may start.
    pub fn assignable(&self, person: &TeamPerson) -> bool {
        person.user.is_some() || self.startable.as_ref().is_none_or(|ids| ids.contains(&person.id))
    }

    pub fn people(&self) -> Vec<&TeamPerson> {
        let mut all: Vec<_> = self.people.values().collect();
        all.sort_by_key(|person| person.name.to_lowercase());
        all
    }

    pub fn name_of(&self, of: &Trait) -> String {
        match of {
            Trait::State { name, .. } => name.clone(),
            Trait::Priority(priority) => priority_name(*priority).to_owned(),
            Trait::Assignee(member) => self.person_name(member.as_deref()),
            Trait::Ci(status) => ci_name(*status).to_owned(),
            // Their names are the workspace's, which `list::group_name` reads: here, only what sorts them.
            Trait::Project(id) | Trait::Cycle(id) | Trait::Label(id) => id.clone().unwrap_or_default(),
        }
    }

    /// Whether a forge integration gave any issue a CI status: without, nothing about CI is offered.
    pub fn has_ci(&self) -> bool {
        self.group == GroupBy::Ci
            || self.wanted.contains_key("ci")
            || self.all.iter().any(|issue| issue.ci_status != bento_api::CiStatus::None)
    }

    pub fn state(&self, issue: &Issue) -> Option<&WorkflowState> {
        self.states.get(&issue.team)?.iter().find(|state| state.id == issue.state)
    }

    pub fn state_name(&self, id: &str) -> Option<&str> {
        self.states.values().flatten().find(|state| state.id == id).map(|state| state.name.as_str())
    }

    fn trait_of(&self, issue: &Issue, by: GroupBy) -> Option<Trait> {
        match by {
            GroupBy::State => self.state(issue).map(|state| Trait::State {
                category: state.category,
                name: state.name.clone(),
                color: state.color.clone(),
            }),
            GroupBy::Priority => Some(Trait::Priority(issue.priority)),
            GroupBy::Assignee => Some(Trait::Assignee(issue.assignee.clone())),
            GroupBy::Ci => Some(Trait::Ci(issue.ci_status)),
            GroupBy::Project => Some(Trait::Project(issue.project.clone())),
            GroupBy::Cycle => Some(Trait::Cycle(issue.cycle.clone())),
            GroupBy::Label => Some(Trait::Label(issue.labels.first().cloned())),
            GroupBy::Nothing => None,
        }
    }

    /// Where a trait goes among those of its kind.
    fn rank(&self, issue: &Issue, of: &Trait) -> (usize, usize, String) {
        match of {
            Trait::State { category, name, .. } => {
                let states = self.states.get(&issue.team);
                let place = states.and_then(|states| states.iter().position(|state| state.id == issue.state));
                (category_rank(*category), place.unwrap_or_default(), name.clone())
            }
            Trait::Priority(priority) => (priority_rank(*priority), 0, String::new()),
            Trait::Assignee(member) => {
                (usize::from(member.is_none()), 0, self.person_name(member.as_deref()).to_lowercase())
            }
            Trait::Ci(status) => (ci_rank(*status), 0, String::new()),
            // ponytail: in the order of their ids, the issues with none last; by name once it matters.
            Trait::Project(id) | Trait::Cycle(id) | Trait::Label(id) => {
                (usize::from(id.is_none()), 0, id.clone().unwrap_or_default())
            }
        }
    }

    /// Gathers the issues by a trait, in order.
    fn gather(&self, issues: &[usize], by: GroupBy) -> Vec<(Option<Trait>, Vec<usize>)> {
        self.gather_with(issues, by, false)
    }

    /// The states of the teams listed, each with where it goes, for the groups that have no issue.
    fn every_state(&self) -> Vec<((usize, usize, String), Trait)> {
        let teams: HashSet<&str> = self.all.iter().map(|issue| issue.team.as_str()).collect();
        let states = teams.into_iter().flat_map(|team| self.states_of(team).iter().enumerate());
        let open = |state: &&WorkflowState| {
            !(self.hide_closed && matches!(state.category, StateCategory::Completed | StateCategory::Canceled))
        };
        states
            .filter(|(_, state)| open(state))
            .map(|(place, state)| {
                let of =
                    Trait::State { category: state.category, name: state.name.clone(), color: state.color.clone() };
                ((category_rank(state.category), place, state.name.clone()), of)
            })
            .collect()
    }

    fn gather_with(&self, issues: &[usize], by: GroupBy, empty: bool) -> Vec<(Option<Trait>, Vec<usize>)> {
        let mut groups = BTreeMap::new();
        if empty && by == GroupBy::State {
            for (rank, of) in self.every_state() {
                groups.entry(Some(of.key())).or_insert_with(|| (rank, Some(of), Vec::new()));
            }
        }
        for &at in issues {
            let Some(issue) = self.issue(at) else { continue };
            let of = self.trait_of(issue, by);
            let rank = of.as_ref().map(|of| self.rank(issue, of)).unwrap_or_default();
            let key = of.as_ref().map(Trait::key);
            let (best, _, members) = groups.entry(key).or_insert_with(|| (rank.clone(), of, Vec::new()));
            *best = rank.min(best.clone());
            members.push(at);
        }
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_by(|(a_key, (a, ..)), (b_key, (b, ..))| (a, a_key).cmp(&(b, b_key)));
        groups.into_iter().map(|(_, (_, of, members))| (of, members)).collect()
    }

    /// What the filter menu offers: what the issues have.
    pub fn choices(&self, by: GroupBy) -> Vec<Trait> {
        let all: Vec<usize> = (0..self.all.len()).collect();
        self.gather(&all, by).into_iter().filter_map(|(of, _)| of).collect()
    }

    pub fn wants(&self, of: &Trait) -> bool {
        self.wanted.get(kind(of)).is_some_and(|keys| keys.contains_key(&of.key()))
    }

    pub fn filtered(&self) -> bool {
        !self.wanted.is_empty() || !self.labels_wanted.is_empty() || self.task_wanted.is_some()
    }

    /// The recurring tasks that made the issues, for the filter menu.
    pub fn tasks_held(&self) -> BTreeSet<&str> {
        self.all.iter().filter_map(|issue| issue.recurring_task.as_deref()).collect()
    }

    /// Keeps what this task made, or any (`None`); picked again, keeps everything.
    pub fn toggle_task(&mut self, task: Option<String>) {
        self.task_wanted = if self.task_wanted.as_ref() == Some(&task) { None } else { Some(task) };
        self.arrange();
    }

    /// The labels the issues hold, for the filter menu.
    pub fn labels_held(&self) -> BTreeSet<&str> {
        self.all.iter().flat_map(|issue| issue.labels.iter().map(String::as_str)).collect()
    }

    pub fn toggle_label(&mut self, id: &str) {
        if !self.labels_wanted.remove(id) {
            self.labels_wanted.insert(id.to_owned());
        }
        self.arrange();
    }

    /// A team's tabs keep what waits in triage to the triage tab; other lists show it as any issue.
    fn in_tab(&self, issue: &Issue) -> bool {
        let team = matches!(self.scope, Some(Scope::Team(_) | Scope::View(..)));
        !team || issue.triage == (self.view == View::Triage)
    }

    /// How many wait in triage, in a team's list.
    pub fn in_triage(&self) -> usize {
        self.all.iter().filter(|issue| issue.triage).count()
    }

    fn keeps(&self, issue: &Issue) -> bool {
        if !self.in_tab(issue) {
            return false;
        }
        let shown = |state: &WorkflowState| self.shows_state(state);
        if !self.state(issue).is_none_or(shown) {
            return false;
        }
        if !self.labels_wanted.is_empty() && !issue.labels.iter().any(|id| self.labels_wanted.contains(id)) {
            return false;
        }
        let made = match &self.task_wanted {
            None => true,
            Some(None) => issue.recurring_task.is_some(),
            Some(task) => issue.recurring_task == *task,
        };
        if !made {
            return false;
        }
        [GroupBy::State, GroupBy::Priority, GroupBy::Assignee].into_iter().all(|by| {
            let Some(of) = self.trait_of(issue, by) else { return true };
            self.wanted.get(kind(&of)).is_none_or(|keys| keys.contains_key(&of.key()))
        })
    }

    pub fn toggle(&mut self, of: &Trait) {
        let keys = self.wanted.entry(kind(of)).or_default();
        if keys.remove(&of.key()).is_none() {
            keys.insert(of.key(), of.clone());
        }
        self.wanted.retain(|_, keys| !keys.is_empty());
        self.arrange();
    }

    /// What the filter keeps, kind by kind, for the chips under the toolbar.
    pub fn wanted_traits(&self) -> impl Iterator<Item = &Trait> {
        self.wanted.values().flat_map(BTreeMap::values)
    }

    pub fn clear_filters(&mut self) {
        self.wanted.clear();
        self.labels_wanted.clear();
        self.task_wanted = None;
        self.arrange();
    }

    /// What the filter and display menus hold, to save as a view.
    pub fn filter(&self) -> ViewFilter {
        let mut filter = ViewFilter {
            labels: self.labels_wanted.iter().cloned().collect(),
            recurring_task: self.task_wanted.clone().map(|task| task.unwrap_or_else(|| ANY_TASK.to_owned())),
            tab: match self.view {
                View::All => IssueTab::All,
                View::Active => IssueTab::Active,
                View::Backlog => IssueTab::Backlog,
                View::Triage => IssueTab::Triage,
            },
            hide_closed: self.hide_closed,
            group: self.group.saved(),
            sub_group: self.sub.map(GroupBy::saved),
            reverse: self.reverse,
            empty_groups: self.empty_groups,
            order: match self.sort {
                SortBy::Priority => IssueOrdering::Priority,
                SortBy::Created => IssueOrdering::Created,
                SortBy::Updated => IssueOrdering::Updated,
                SortBy::DueDate => IssueOrdering::DueDate,
            },
            board: self.board,
            ..ViewFilter::default()
        };
        for of in self.wanted.values().flat_map(BTreeMap::values) {
            match of {
                Trait::State { category, name, .. } => {
                    filter.states.push(StateName { category: *category, name: name.clone() });
                }
                Trait::Priority(priority) => filter.priorities.push(*priority),
                Trait::Assignee(member) => filter.assignees.push(member.clone()),
                Trait::Ci(status) => filter.ci.push(*status),
                // The filter menu does not offer them.
                Trait::Project(_) | Trait::Cycle(_) | Trait::Label(_) => {}
            }
        }
        filter.tidy()
    }

    /// Puts the menus as a saved view has them.
    pub fn apply(&mut self, filter: &ViewFilter) {
        let states = filter.states.iter().map(|state| Trait::State {
            category: state.category,
            name: state.name.clone(),
            color: String::new(),
        });
        let priorities = filter.priorities.iter().map(|priority| Trait::Priority(*priority));
        let assignees = filter.assignees.iter().map(|member| Trait::Assignee(member.clone()));
        let ci = filter.ci.iter().map(|status| Trait::Ci(*status));
        self.wanted.clear();
        for of in states.chain(priorities).chain(assignees).chain(ci) {
            self.wanted.entry(kind(&of)).or_default().insert(of.key(), of);
        }
        self.labels_wanted = filter.labels.iter().cloned().collect();
        self.task_wanted =
            filter.recurring_task.as_ref().map(|task| Some(task.clone()).filter(|task| task != ANY_TASK));
        self.view = match filter.tab {
            IssueTab::All => View::All,
            IssueTab::Active => View::Active,
            IssueTab::Backlog => View::Backlog,
            IssueTab::Triage => View::Triage,
        };
        self.hide_closed = filter.hide_closed;
        self.group = GroupBy::of_saved(filter.group);
        self.sub = filter.sub_group.map(GroupBy::of_saved);
        self.reverse = filter.reverse;
        self.empty_groups = filter.empty_groups;
        self.sort = match filter.order {
            IssueOrdering::Priority => SortBy::Priority,
            IssueOrdering::Created => SortBy::Created,
            IssueOrdering::Updated => SortBy::Updated,
            IssueOrdering::DueDate => SortBy::DueDate,
        };
        self.board = filter.board;
        self.arrange();
    }

    pub fn show_view(&mut self, view: View) {
        self.view = view;
        self.arrange();
    }

    pub fn toggle_column(&mut self, column: Column) {
        if !self.hidden.remove(&column) {
            self.hidden.insert(column);
        }
    }

    pub fn toggle_closed(&mut self) {
        self.hide_closed = !self.hide_closed;
        self.arrange();
    }

    pub fn toggle_check(&mut self, id: &str) {
        if !self.checked.remove(id) {
            self.checked.insert(id.to_owned());
        }
    }

    /// The checked issues, in the order of the list.
    pub fn checked_issues(&self) -> impl Iterator<Item = &Issue> {
        self.all.iter().map(Rc::as_ref).filter(|issue| self.checked.contains(&issue.id))
    }

    pub fn group_by(&mut self, by: GroupBy) {
        self.group = by;
        self.arrange();
    }

    pub fn sort_by(&mut self, by: SortBy) {
        self.sort = by;
        self.arrange();
    }

    /// Gathers the issues of each group again, or no more (`None`).
    pub fn sub_group_by(&mut self, by: Option<GroupBy>) {
        self.sub = by;
        if !self.in_view() {
            crate::preference::set("list-sub", by.map_or("none", GroupBy::id));
        }
        self.arrange();
    }

    /// Hides the issues of a group, or shows them again.
    pub fn fold(&mut self, group: &str) {
        if !self.folded.remove(group) {
            self.folded.insert(group.to_owned());
        }
        self.arrange();
    }

    /// The key of the group the keyboard's line is in.
    fn group_of_selected(&self) -> Option<String> {
        let selected = self.selected_row()?;
        let mut group = None;
        for row in &self.rows {
            match &row.content {
                Content::Group { of, .. } => group = Some(of.key()),
                Content::Issue(_) if row.key == selected => return group,
                _ => {}
            }
        }
        None
    }

    pub fn toggle_reverse(&mut self) {
        self.reverse = !self.reverse;
        if !self.in_view() {
            crate::preference::set_on("list-reverse", self.reverse);
        }
        self.arrange();
    }

    pub fn toggle_empty_groups(&mut self) {
        self.empty_groups = !self.empty_groups;
        if !self.in_view() {
            crate::preference::set_on("list-empty-groups", self.empty_groups);
        }
        self.arrange();
    }

    /// Makes the rows again, after anything they depend on changed.
    fn arrange(&mut self) {
        let mut kept: Vec<usize> = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, issue)| self.placed(issue) && self.keeps(issue))
            .map(|(at, _)| at)
            .collect();
        // The server sends the last created first, and the sort keeps that order among equals.
        // Dates are all in the same format: their text sorts as they do.
        match self.sort {
            SortBy::Created => {}
            SortBy::Priority => kept.sort_by_key(|&at| self.issue(at).map(|issue| priority_rank(issue.priority))),
            SortBy::Updated => {
                kept.sort_by(|&a, &b| self.issue(b).map(|i| &i.updated_at).cmp(&self.issue(a).map(|i| &i.updated_at)));
            }
            SortBy::DueDate => kept.sort_by_key(|&at| {
                let due = self.issue(at).and_then(|issue| issue.due_date.clone());
                (due.is_none(), due)
            }),
        }
        if self.reverse {
            kept.reverse();
        }
        self.left = kept.len();
        let mut rows = Vec::with_capacity(kept.len());
        for (of, members) in self.gather_with(&kept, self.group, self.empty_groups) {
            let group = of.as_ref().map(Trait::key).unwrap_or_default();
            if let Some(of) = of {
                rows.push(Row { key: format!("group-{group}"), content: Content::Group { of, count: members.len() } });
            }
            if self.folded.contains(&group) {
                continue;
            }
            let lines = |members: Vec<usize>| {
                members.into_iter().filter_map(|at| {
                    let key = row_key(&self.issue(at)?.id);
                    Some(Row { key, content: Content::Issue(at) })
                })
            };
            match self.sub.filter(|sub| *sub != self.group && *sub != GroupBy::Nothing) {
                Some(sub) => {
                    for (of, members) in self.gather(&members, sub) {
                        if let Some(of) = of {
                            let key = format!("sub-{group}-{}", of.key());
                            rows.push(Row { key, content: Content::Sub { of, count: members.len() } });
                        }
                        rows.extend(lines(members));
                    }
                }
                None => rows.extend(lines(members)),
            }
        }
        self.rows = rows;
        // What left the list can no longer be changed from it.
        let shown: HashSet<String> = self.order().map(str::to_owned).collect();
        self.checked.retain(|id| shown.contains(id));
        self.revision = self.revision.wrapping_add(1);
        if self.place().is_none() {
            self.selected = None;
        }
    }

    /// Ids of the issues on screen, from top to bottom.
    pub fn order(&self) -> impl Iterator<Item = &str> {
        self.rows.iter().filter_map(|row| match row.content {
            Content::Issue(at) => self.issue(at).map(|issue| issue.id.as_str()),
            Content::Group { .. } | Content::Sub { .. } => None,
        })
    }

    /// Where an issue is in the list, how many there are, and the ones before and after it: for its page's arrows.
    pub fn around(&self, id: &str) -> Option<(usize, usize, Option<&Issue>, Option<&Issue>)> {
        let order: Vec<&str> = self.order().collect();
        let at = order.iter().position(|known| *known == id)?;
        let find = |at: Option<usize>| {
            let id = at.and_then(|at| order.get(at))?;
            self.all.iter().find(|issue| issue.id == *id).map(Rc::as_ref)
        };
        let next = at.saturating_add(1);
        Some((next, order.len(), find(at.checked_sub(1)), find(Some(next))))
    }

    fn place(&self) -> Option<usize> {
        let selected = self.selected.as_deref()?;
        self.order().position(|id| id == selected)
    }

    /// The issue shown beside the list.
    pub fn peeked(&self) -> Option<&Issue> {
        let selected = self.selected.as_deref().filter(|_| self.peek)?;
        self.all.iter().find(|issue| issue.id == selected).map(|issue| &**issue)
    }

    pub fn selected_row(&self) -> Option<String> {
        self.selected.as_deref().map(row_key)
    }

    pub fn select(&mut self, id: &str) {
        self.selected = Some(id.to_owned());
    }

    /// The whole list came: what the server no longer has in it is gone.
    fn finish(&mut self) {
        let mut known = std::mem::take(&mut self.known);
        known.retain(|id, issue| self.seen.contains(id) || !self.belongs(issue));
        self.known = known;
        // The changes that come live do not say who is mentioned: that list is read again each time.
        let followed = self.scope.clone().filter(|scope| !matches!(scope, Scope::Member(_, PersonTab::Mentioned)));
        self.whole.extend(followed);
    }

    /// Keeps the issue the keyboard was on, or starts with the first.
    /// Every issue read in this workspace, the last created first.
    pub fn known(&self) -> impl Iterator<Item = &Issue> {
        let mut all: Vec<&Issue> = self.known.values().map(Rc::as_ref).collect();
        all.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        all.into_iter()
    }

    pub fn focused(&mut self) {
        if self.selected.is_none() {
            let first = self.order().next().map(str::to_owned);
            self.selected = first;
        }
    }

    /// Moves in the list, from the keyboard. Other keys are left to the rest of the window.
    /// S, P and A in a list open the status, priority or assignee menu of the checked issues, or of the one the
    /// keyboard is on, which gets checked.
    /// Gives the item to focus in it.
    pub fn open_bulk(&mut self, key: &str) -> Option<String> {
        if !matches!(key, "s" | "p" | "a") {
            return None;
        }
        if self.checked.is_empty() {
            let id = self.selected.clone()?;
            self.toggle_check(&id);
        }
        let (menu, first) = match key {
            "s" => {
                // Offered when the checked issues are all of one team.
                let teams: Vec<String> = self.checked_issues().map(|issue| issue.team.clone()).collect();
                let team = teams.first().filter(|team| teams.iter().all(|other| other == *team))?;
                let first = self.states_of(team).first().map(|state| format!("bulk-state-{}", state.id))?;
                (&mut self.bulk_state_menu, first)
            }
            "p" => (&mut self.bulk_priority_menu, "bulk-priority-no-priority".to_owned()),
            _ => (&mut self.bulk_assignee_menu, format!("bulk-{}", Trait::Assignee(None).key())),
        };
        menu.open();
        Some(first)
    }

    pub fn key(&mut self, event: &KeyEvent) -> bool {
        if event.mods.cmd || event.mods.alt || event.mods.ctrl || event.mods.logo {
            return false;
        }
        if event.key == Key::Escape && self.peek {
            self.peek = false;
            return true;
        }
        if event.key == Key::Escape && !self.checked.is_empty() {
            self.checked.clear();
            return true;
        }
        // Space shows the issue of the keyboard's line beside the list, and hides it again.
        if matches!(&event.key, Key::Text(text) if text == " ") {
            self.peek = !self.peek && self.selected.is_some();
            self.keyboard = true;
            return true;
        }
        // T folds the group the keyboard is in; with no line chosen, it unfolds them all.
        if matches!(&event.key, Key::Text(text) if text == "t") {
            match self.group_of_selected() {
                Some(group) => self.fold(&group),
                None => {
                    self.folded.clear();
                    self.arrange();
                }
            }
            return true;
        }
        if matches!(&event.key, Key::Text(text) if text == "x") {
            if let Some(id) = self.selected.clone() {
                self.toggle_check(&id);
            }
            return true;
        }
        let last = self.order().count().saturating_sub(1);
        let place = self.place();
        let to = match &event.key {
            Key::Home => 0,
            Key::End => last,
            Key::Down => place.map_or(0, |at| at.saturating_add(1)),
            Key::Up => place.map_or(0, |at| at.saturating_sub(1)),
            Key::PageDown => place.map_or(0, |at| at.saturating_add(PAGE)),
            Key::PageUp => place.map_or(0, |at| at.saturating_sub(PAGE)),
            Key::Text(text) if text == "j" => place.map_or(0, |at| at.saturating_add(1)),
            Key::Text(text) if text == "k" => place.map_or(0, |at| at.saturating_sub(1)),
            _ => return false,
        };
        let next = self.order().nth(to.min(last)).map(str::to_owned);
        self.selected = next;
        self.keyboard = true;
        true
    }
}

fn kind(of: &Trait) -> &'static str {
    match of {
        Trait::State { .. } => "state",
        Trait::Priority(_) => "priority",
        Trait::Assignee(_) => "assignee",
        Trait::Ci(_) => "ci",
        Trait::Project(_) => "project",
        Trait::Cycle(_) => "cycle",
        Trait::Label(_) => "label",
    }
}

pub fn row_key(issue: &str) -> String {
    format!("issue-{issue}")
}

impl State {
    /// The team whose issues are open, or the one of the open issue.
    pub fn listed_team(&self) -> Option<&Team> {
        let mut teams = self.teams.list.as_ref()?.iter();
        match &self.route {
            Route::TeamIssues { key, .. }
            | Route::Cycles { key, .. }
            | Route::Cycle { key, .. }
            | Route::Insights { key, .. } => teams.find(|team| team.key == *key),
            Route::Issue { .. } => teams.find(|team| self.detail.issue().is_some_and(|issue| issue.team == team.id)),
            Route::View { .. } => teams.find(|team| self.open_view().is_some_and(|view| view.team == team.id)),
            _ => None,
        }
    }

    /// Opens the issue the keyboard is on.
    pub fn open_selected(&mut self, tx: &mut Tx) {
        let selected = self.issues.all.iter().find(|issue| Some(&issue.id) == self.issues.selected.as_ref());
        if let Some(route) = selected.and_then(|issue| self.issue_route(issue)) {
            self.go(route, tx);
        }
    }

    /// Loads the list or the issue the URL names. Without the teams yet, `follow_workspace` calls it again.
    pub fn open_issues(&mut self, tx: &mut Tx) {
        self.issues.filter_menu.close();
        self.issues.display_menu.close();
        if self.visit_workspace() || self.teams.list.is_none() {
            return;
        }
        let scope = match &self.route {
            Route::Issues => Scope::Assigned,
            Route::CreatedIssues => Scope::Created,
            Route::TeamIssues { .. } => match self.listed_team() {
                Some(team) => Scope::Team(team.id.clone()),
                None => return self.show(Route::NotFound, tx),
            },
            Route::View { id, .. } => {
                // They come with the teams: then `load_views` opens it.
                let Some(views) = &self.views.list else { return };
                match views.iter().find(|view| view.id == *id) {
                    Some(view) => Scope::View(view.id.clone(), view.team.clone()),
                    None => return self.show(Route::NotFound, tx),
                }
            }
            Route::Issue { identifier, .. } | Route::Review { identifier, .. } => {
                return self.open_issue(&identifier.clone(), tx);
            }
            Route::Project { id, issues: true, .. } => Scope::Project(id.clone()),
            Route::Person { member, tab, .. } => {
                let scope = Scope::Member(member.clone(), *tab);
                self.open_person(member.clone());
                scope
            }
            Route::Cycles { .. } | Route::Cycle { .. } => {
                let Some(team) = self.listed_team().map(|team| team.id.clone()) else {
                    return self.show(Route::NotFound, tx);
                };
                if matches!(self.route, Route::Cycles { .. }) || self.cycles.of(&team).is_none() {
                    return self.load_cycles(&team);
                }
                self.fill_cycle_name();
                let Some(cycle) = self.open_cycle().map(|cycle| cycle.id.clone()) else {
                    return self.show(Route::NotFound, tx);
                };
                self.load_burnup(&cycle);
                self.load_ai(Some(&team));
                Scope::Cycle(cycle)
            }
            Route::Insights { .. } => {
                match self.listed_team().cloned() {
                    Some(team) => self.load_insights(&team),
                    None => self.show(Route::NotFound, tx),
                }
                return;
            }
            _ => return,
        };
        let Some(workspace) = self.workspace_path() else { return };
        let me = self.account().and_then(|account| account.current()).map(|w| w.member.clone());
        let saved = self.open_view().map(|view| view.filter.clone());
        let list = &mut self.issues;
        list.me = me.unwrap_or_default();
        list.asked = list.asked.wrapping_add(1);
        list.error = None;
        if list.scope.as_ref() != Some(&scope) {
            let left_view = list.in_view();
            list.scope = Some(scope.clone());
            list.mentioned.clear();
            list.wanted.clear();
            list.labels_wanted.clear();
            list.view = View::All;
            list.checked.clear();
            list.selected = None;
            match (&scope, saved) {
                (Scope::View(..), Some(saved)) => list.apply(&saved),
                _ if left_view => list.take_kept(),
                _ => {}
            }
        }
        list.loading = !(self.live.on && list.whole.contains(&scope));
        list.seen.clear();
        self.refresh_issues();
        self.name_groups();
        if !self.issues.loading {
            return;
        }
        let path = match &scope {
            Scope::Team(team) | Scope::View(_, team) => format!("{workspace}/teams/{team}/issues?"),
            Scope::Assigned => format!("{workspace}/my-issues?role=assignee&"),
            Scope::Created => format!("{workspace}/my-issues?role=creator&"),
            Scope::Project(project) => format!("{workspace}/projects/{project}/issues?"),
            Scope::Cycle(cycle) => format!("{workspace}/cycles/{cycle}/issues?"),
            Scope::Member(member, tab) => format!("{workspace}/members/{member}/issues?role={}&", tab.role()),
        };
        self.load_page(path, None);
        self.load_people();
    }

    /// Reads the projects or the cycles the groups of the list are named after, unless they are known.
    pub fn name_groups(&mut self) {
        let by = [Some(self.issues.group), self.issues.sub];
        if by.contains(&Some(GroupBy::Project)) {
            self.know_projects();
        }
        if by.contains(&Some(GroupBy::Cycle))
            && let Some(team) = self.listed_team().map(|team| team.id.clone())
        {
            self.know_cycles(&team);
        }
    }

    /// After a failure: the teams first when they are what failed.
    pub fn retry_issues(&mut self, tx: &mut Tx) {
        self.issues.error = None;
        if self.teams.error.is_some() { self.load_teams() } else { self.open_issues(tx) }
    }

    /// A link to another workspace of theirs opens it first. Says whether it does.
    fn visit_workspace(&mut self) -> bool {
        let (Some(account), Some(workspace)) = (self.account(), self.route.workspace()) else { return false };
        let to = account.workspaces.iter().find(|w| w.url_key == *workspace).map(|w| w.id.clone());
        let Some(id) = to.filter(|id| account.current_workspace.as_ref() != Some(id)) else { return false };
        let body = Body::json(&CurrentWorkspace { id });
        self.change(request("PUT", "/api/v1/me/current-workspace", body), |s, saved: Result<Account, Failure>, _| {
            match saved {
                Ok(account) => s.set_account(account),
                Err(failure) => s.issues.error = Some(failure.message),
            }
        });
        true
    }

    /// Asks for a page, then for the next one until the last.
    // shortcut: every issue of the list is loaded, 100 at a time. Past some thousands, filter and sort on the server.
    fn load_page(&mut self, path: String, before: Option<String>) {
        let asked = self.issues.asked;
        let url = match before {
            Some(before) => format!("{path}before={before}"),
            None => path.trim_end_matches(['?', '&']).to_owned(),
        };
        self.get(&url, move |s, page: Result<IssuePage, Failure>, tx| {
            let here = s.workspace_path().is_some_and(|workspace| path.starts_with(&workspace));
            if !here || s.issues.asked != asked {
                return;
            }
            let list = &mut s.issues;
            match page {
                Ok(page) => {
                    let mentions = matches!(list.scope, Some(Scope::Member(_, PersonTab::Mentioned)));
                    for issue in page.issues {
                        if mentions {
                            list.mentioned.insert(issue.id.clone());
                        }
                        list.seen.insert(issue.id.clone());
                        list.merge(issue);
                    }
                    list.loading = page.next.is_some();
                    if !list.loading {
                        list.finish();
                    }
                    s.refresh_issues();
                    if let Some(next) = page.next {
                        s.load_page(path, Some(next));
                    }
                }
                Err(failure) if failure.status == 401 => s.sign_out(tx),
                Err(failure) => {
                    list.loading = false;
                    list.error = Some(failure.message);
                }
            }
        });
    }

    /// Changes every checked issue the same way. They stay checked, for the next change.
    pub fn change_checked(&mut self, change: &IssueChange) {
        for id in self.issues.checked.clone() {
            self.patch_issue(&id, change);
        }
    }

    /// Changes an issue of the list: at once here, and back with a message if the server refuses.
    pub fn patch_issue(&mut self, id: &str, change: &IssueChange) {
        let Some(workspace) = self.workspace_path() else { return };
        let before = self.show_change(id, change);
        let path = format!("{workspace}/issues/{id}");
        let (id, change) = (id.to_owned(), change.clone());
        self.change(request("PATCH", &path, Body::json(&change)), move |s, saved: Result<Issue, Failure>, tx| {
            match saved {
                Ok(issue) => s.issues.merge(issue),
                Err(failure) => s.refused(&id, before.as_ref(), &change, failure, tx),
            }
            s.refresh_issues();
        });
    }

    /// Shows `change` on the issue before the server answers. What it was, if it is known here.
    pub fn show_change(&mut self, id: &str, change: &IssueChange) -> Option<Issue> {
        let before = self.detail.issue().filter(|open| open.id == id).or_else(|| self.issues.known_one(id)).cloned()?;
        let after = applied(&before, change);
        if let Some(open) = self.detail.issue.as_mut().filter(|open| open.id == id) {
            *open = Issue { description: open.description.take(), ..after.clone() };
            if let Some(Some(project)) = &change.project {
                self.load_milestones(&project.clone());
            }
        }
        self.issues.merge(after);
        self.refresh_issues();
        Some(before)
    }

    /// The server refused `change`: what it changed is put back, and they are told why.
    pub fn refused(&mut self, id: &str, before: Option<&Issue>, change: &IssueChange, failure: Failure, tx: &mut Tx) {
        self.fail(t!("issues.not-saved", message = failure.message));
        let Some(back) = before.map(|before| undo(before, change)) else { return };
        if let Some(open) = self.detail.issue().filter(|open| open.id == id) {
            let shown = applied(open, &back);
            self.show_issue(shown, tx);
        }
        if let Some(known) = self.issues.known_one(id) {
            let known = applied(known, &back);
            self.issues.merge(known);
        }
        self.refresh_issues();
    }

    /// Puts an issue that was just created in the list, if it belongs there.
    pub fn add_issue(&mut self, issue: Issue) {
        if !self.route.is_issue() && self.issues.belongs(&issue) {
            self.issues.select(&issue.id);
        }
        self.issues.merge(issue);
        self.refresh_issues();
    }

    /// Makes the list again after what is known changed, and asks for what it lacks.
    pub fn refresh_issues(&mut self) {
        self.issues.gather_all();
        let list = &self.issues;
        let teams: BTreeSet<String> = list.all.iter().map(|issue| issue.team.clone()).collect();
        let made: BTreeSet<String> =
            list.all.iter().filter(|issue| issue.recurring_task.is_some()).map(|issue| issue.team.clone()).collect();
        self.load_states(teams);
        self.load_tasks(made);
    }

    /// The states of a team changed: reads them again, if they were ever asked.
    pub fn states_changed(&mut self, team: String) {
        if self.issues.states_asked.remove(&team) {
            self.load_states([team]);
        }
    }

    /// Asks once for the states of each of these teams.
    pub fn load_states(&mut self, teams: impl IntoIterator<Item = String>) {
        let Some(workspace) = self.workspace_path() else { return };
        for team in teams {
            if !self.issues.states_asked.insert(team.clone()) {
                continue;
            }
            let from = workspace.clone();
            let path = format!("{workspace}/teams/{team}/states");
            self.get(&path, move |s, states: Result<Vec<WorkflowState>, Failure>, _| {
                if s.workspace_path() != Some(from) {
                    return;
                }
                match states {
                    Ok(states) => {
                        s.issues.put_states(team, states);
                    }
                    Err(failure) => {
                        s.issues.states_asked.remove(&team);
                        s.issues.error = Some(failure.message);
                    }
                }
            });
        }
    }

    /// Any team gives everyone of the workspace.
    pub fn load_people(&mut self) {
        let Some(workspace) = self.workspace_path() else { return };
        let Some(team) = self.teams.list.iter().flatten().next() else { return };
        let path = format!("{workspace}/teams/{}/members", team.id);
        let from = workspace;
        self.get(&path, move |s, people: Result<Vec<TeamPerson>, Failure>, _| {
            if s.workspace_path() != Some(from) {
                return;
            }
            match people {
                Ok(people) => s.know_people(people),
                Err(failure) => s.issues.error = Some(failure.message),
            }
        });
    }

    /// Takes everyone of the workspace, as any team gives them.
    pub fn know_people(&mut self, people: Vec<TeamPerson>) {
        self.load_images(people.iter().filter_map(|person| person.avatar.clone()).collect());
        self.issues.people = people.into_iter().map(|person| (person.id.clone(), person)).collect();
        self.issues.arrange();
        self.load_startable();
    }

    /// Which agents they may start, for the pickers: grants change with the people.
    fn load_startable(&mut self) {
        let Some(workspace) = self.workspace_path() else { return };
        let from = workspace.clone();
        self.get(&format!("{workspace}/agents"), move |s, agents: Result<Vec<bento_api::Agent>, Failure>, _| {
            // Without them, the server still refuses an agent they may not start.
            if let (Ok(agents), true) = (agents, s.workspace_path() == Some(from)) {
                s.issues.startable = Some(agents.into_iter().filter(|a| a.may_start).map(|a| a.id).collect());
            }
        });
    }
}

/// `issue` as it is once `change` is saved, as far as can be told here. The team is the server's to change, as the
/// identifier comes with it, and the description goes by its document.
pub fn applied(issue: &Issue, change: &IssueChange) -> Issue {
    let mut after = issue.clone();
    let IssueChange {
        title,
        team: _,
        state,
        priority,
        estimate,
        due_date,
        assignee,
        labels,
        parent,
        project,
        milestone,
        cycle,
        description: _,
        description_version: _,
        triage,
    } = change.clone();
    after.title = title.unwrap_or(after.title);
    after.state = state.unwrap_or(after.state);
    after.priority = priority.unwrap_or(after.priority);
    after.estimate = estimate.unwrap_or(after.estimate);
    after.due_date = due_date.unwrap_or(after.due_date);
    after.assignee = assignee.unwrap_or(after.assignee);
    after.labels = labels.unwrap_or(after.labels);
    after.parent = parent.unwrap_or(after.parent);
    after.project = project.unwrap_or(after.project);
    after.milestone = milestone.unwrap_or(after.milestone);
    after.cycle = cycle.unwrap_or(after.cycle);
    after.triage = triage.unwrap_or(after.triage);
    after
}

/// What puts back the fields `change` changes, as they were in `before`. The others stay as they are now.
pub fn undo(before: &Issue, change: &IssueChange) -> IssueChange {
    IssueChange {
        title: change.title.as_ref().map(|_| before.title.clone()),
        team: None,
        state: change.state.as_ref().map(|_| before.state.clone()),
        priority: change.priority.map(|_| before.priority),
        estimate: change.estimate.map(|_| before.estimate),
        due_date: change.due_date.as_ref().map(|_| before.due_date.clone()),
        assignee: change.assignee.as_ref().map(|_| before.assignee.clone()),
        labels: change.labels.as_ref().map(|_| before.labels.clone()),
        parent: change.parent.as_ref().map(|_| before.parent.clone()),
        project: change.project.as_ref().map(|_| before.project.clone()),
        milestone: change.milestone.as_ref().map(|_| before.milestone.clone()),
        cycle: change.cycle.as_ref().map(|_| before.cycle.clone()),
        description: None,
        description_version: None,
        triage: change.triage.map(|_| before.triage),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn issue(id: &str, state: &str, priority: Priority) -> Issue {
        Issue {
            id: id.into(),
            identifier: format!("ENG-{id}"),
            team: "eng".into(),
            title: format!("Issue {id}"),
            description: None,
            description_version: None,
            state: state.into(),
            priority,
            estimate: None,
            due_date: None,
            creator: Some("m1".into()),
            assignee: None,
            created_at: String::new(),
            updated_at: format!("2026-12-{id:0>2}"),
            started_at: None,
            completed_at: None,
            canceled_at: None,
            trashed_at: None,
            labels: Vec::new(),
            parent: None,
            project: None,
            milestone: None,
            cycle: None,
            recurring_task: None,
            triage: false,
            sla_due_at: None,
            ci_status: bento_api::CiStatus::None,
        }
    }

    pub fn states(team: &str) -> Vec<WorkflowState> {
        let all =
            [("Todo", StateCategory::Unstarted), ("Doing", StateCategory::Started), ("Done", StateCategory::Completed)];
        let state = |(name, category): (&str, _)| WorkflowState {
            id: format!("{team}-{}", name.to_lowercase()),
            name: name.into(),
            category,
            color: "#f2c94c".into(),
            role: None,
        };
        all.into_iter().map(state).collect()
    }

    pub fn list(all: Vec<Issue>) -> Issues {
        let states = ["eng", "ops"].map(|team| (team.to_owned(), states(team))).into();
        let person = |id: &str, name: &str| TeamPerson {
            id: id.into(),
            user: None,
            name: name.into(),
            avatar: None,
            joined: true,
        };
        let people = [person("m1", "Zoe"), person("m2", "adam")].map(|person| (person.id.clone(), person)).into();
        let mut list = Issues { states, people, scope: Some(Scope::Created), me: "m1".into(), ..Issues::default() };
        all.into_iter().for_each(|issue| list.put(issue));
        list.gather_all();
        list
    }

    /// `*Group 2` then the ids of its issues.
    fn shown(list: &Issues) -> String {
        let row = |row: &Row| match &row.content {
            Content::Group { of, count } => format!("*{} {count}", list.name_of(of)),
            Content::Sub { of, count } => format!("+{} {count}", list.name_of(of)),
            Content::Issue(at) => list.all[*at].id.clone(),
        };
        list.rows.iter().map(row).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn groups_fold_and_gather_again_inside() {
        let mut all = vec![
            issue("3", "eng-todo", Priority::Low),
            issue("2", "eng-doing", Priority::Urgent),
            issue("1", "eng-todo", Priority::Urgent),
        ];
        all[0].labels = vec!["bug".into()];
        let mut list = list(all);
        list.sub_group_by(Some(GroupBy::Priority));
        assert_eq!(shown(&list), "*Doing 1 +Urgent 1 2 *Todo 2 +Urgent 1 1 +Low 1 3");
        list.fold("state-1-Todo");
        assert_eq!(shown(&list), "*Doing 1 +Urgent 1 2 *Todo 2", "a folded group keeps its count and hides its lines");
        assert_eq!(list.left, 3);
        list.fold("state-1-Todo");
        list.sub_group_by(None);
        list.group_by(GroupBy::Label);
        assert_eq!(shown(&list), "*bug 1 3 * 2 2 1", "by their first label, those with none last");
    }

    #[test]
    fn issues_are_grouped_and_sorted() {
        let mut all = vec![
            issue("5", "eng-done", Priority::None),
            issue("4", "eng-todo", Priority::Low),
            issue("3", "ops-doing", Priority::None),
            issue("2", "eng-doing", Priority::Urgent),
            issue("1", "eng-todo", Priority::Low),
        ];
        all[2].team = "ops".into();
        (all[1].due_date, all[4].due_date) = (Some("2027-01-02".into()), Some("2026-12-31".into()));
        (all[0].assignee, all[3].assignee) = (Some("m1".into()), Some("m2".into()));
        let mut list = list(all);
        assert_eq!(shown(&list), "*Doing 2 2 3 *Todo 2 4 1 *Done 1 5", "one group for the state of two teams");
        list.sort_by(SortBy::DueDate);
        assert_eq!(shown(&list), "*Doing 2 3 2 *Todo 2 1 4 *Done 1 5");
        list.group_by(GroupBy::Nothing);
        assert_eq!(shown(&list), "1 4 5 3 2");
        list.sort_by(SortBy::Updated);
        assert_eq!(shown(&list), "5 4 3 2 1");
        list.sort_by(SortBy::Created);
        list.group_by(GroupBy::Priority);
        assert_eq!(shown(&list), "*Urgent 1 2 *Low 2 4 1 *No priority 2 5 3");
        list.group_by(GroupBy::Assignee);
        assert_eq!(shown(&list), "*adam 1 2 *Zoe 1 5 *No assignee 3 4 3 1");
    }

    #[test]
    fn filters_of_one_kind_add_up_and_two_kinds_cross() {
        let mut list = list(vec![
            issue("3", "eng-todo", Priority::High),
            issue("2", "eng-doing", Priority::High),
            issue("1", "eng-todo", Priority::Low),
        ]);
        list.group_by(GroupBy::Nothing);
        let states = list.choices(GroupBy::State);
        assert_eq!(states.iter().map(|of| list.name_of(of)).collect::<Vec<_>>(), ["Doing", "Todo"]);
        list.select("1");
        list.toggle(&states[1]);
        assert_eq!((shown(&list).as_str(), list.selected.as_deref()), ("3 1", Some("1")));
        list.toggle(&Trait::Priority(Priority::High));
        assert_eq!((shown(&list).as_str(), list.selected.as_deref()), ("3", None));
        list.toggle(&states[0]);
        assert_eq!(shown(&list), "3 2");
        for of in [&states[0], &states[1], &Trait::Priority(Priority::High)] {
            list.toggle(of);
        }
        assert!(!list.filtered() && list.rows.len() == 3);
    }
}
