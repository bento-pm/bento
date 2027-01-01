//! What a list of issues is filtered by (ADR-0052): the menu that adds conditions, the chips that show each one and let
//! it go, and the day a date is compared with.

use std::collections::BTreeSet;

use bento_api::{CiStatus, Condition, ConditionGroup, Issue, Join, Operator, Priority, Property, rules};
use rune::{Autofill, El, Icon, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, spacer, text_input};
use rune_kit::{Menu, MenuEntry, MenuItem};

use crate::icons;
use crate::issues::{GroupBy, Issues, Trait};
use crate::list::{day, group_name, mark};
use crate::route::Route;
use crate::state::State;
use crate::theme::{HAIRLINE, MINI, MINI_MEDIUM, SECTION, Theme, UI, radius};
use crate::ui::{Tone, button, field, icon_button, label, small_button};

/// As many as the server takes.
const GROUPS_MAX: usize = 10;

/// In the order the menu offers them.
const PROPERTIES: [Property; 15] = [
    Property::State,
    Property::Priority,
    Property::Assignee,
    Property::Creator,
    Property::Label,
    Property::Project,
    Property::Milestone,
    Property::Cycle,
    Property::Estimate,
    Property::DueDate,
    Property::Created,
    Property::Updated,
    Property::Completed,
    Property::Ci,
    Property::RecurringTask,
];

/// The day a date is compared with, as it is typed.
pub struct DayForm {
    /// The condition being changed, by its group and its place; `None`: a new one.
    place: Option<(usize, usize)>,
    property: Property,
    op: Operator,
    day: TextEdit,
    wrong: bool,
}

/// `is` for one value and `any_of` for several, or their opposites.
fn fitting(op: Operator, values: usize) -> Operator {
    match (op.is_negative(), values) {
        (false, 1) => Operator::Is,
        (false, _) => Operator::AnyOf,
        (true, 1) => Operator::IsNot,
        (true, _) => Operator::NoneOf,
    }
}

fn lists(op: Operator) -> bool {
    matches!(op, Operator::Is | Operator::IsNot | Operator::AnyOf | Operator::NoneOf)
}

impl Issues {
    pub fn filtered(&self) -> bool {
        !self.conditions.is_empty()
    }

    pub fn clear_filters(&mut self) {
        self.conditions = bento_api::Conditions::default();
        self.filter_group = 0;
        self.arrange();
    }

    /// The group the menu changes next, the last one unless it is named. Those left empty go.
    fn aim(&mut self, group: Option<usize>) {
        let filled = |group: &ConditionGroup| !group.conditions.is_empty();
        let groups = &mut self.conditions.groups;
        let at = group.map(|at| groups.iter().take(at).filter(|group| filled(group)).count());
        groups.retain(filled);
        self.filter_group = at.unwrap_or_else(|| groups.len().saturating_sub(1));
    }

    /// Changes the conditions of the group the menu is for, made at the first of them.
    fn edit(&mut self, change: impl FnOnce(&mut Vec<Condition>)) {
        let all = &mut self.conditions;
        if all.groups.len() <= self.filter_group {
            // What one adds a second group for: in the first, a condition more would do.
            if all.groups.len() == 1 {
                all.join = Join::Or;
            }
            self.filter_group = all.groups.len();
            all.groups.push(ConditionGroup::default());
        }
        if let Some(group) = all.groups.get_mut(self.filter_group) {
            change(&mut group.conditions);
            if group.conditions.len() < 2 {
                group.join = Join::And;
            }
        }
        self.arrange();
    }

    fn wanted(&self, property: Property) -> impl Iterator<Item = &Condition> {
        let group = self.conditions.groups.get(self.filter_group);
        group.into_iter().flat_map(|group| &group.conditions).filter(move |one| one.property == property)
    }

    /// Adds these values to what the group says of the property, or takes them back.
    pub fn pick(&mut self, property: Property, values: &[Option<String>]) {
        self.edit(|conditions| {
            conditions
                .retain(|one| one.property != property || !matches!(one.op, Operator::Empty | Operator::NotEmpty));
            let Some(one) = conditions.iter_mut().find(|one| one.property == property && lists(one.op)) else {
                conditions.push(Condition {
                    property,
                    op: fitting(Operator::Is, values.len()),
                    values: values.to_vec(),
                });
                return;
            };
            let had = values.iter().all(|value| one.values.contains(value));
            one.values.retain(|value| !values.contains(value));
            if !had {
                one.values.extend_from_slice(values);
            }
            one.op = fitting(one.op, one.values.len());
            conditions.retain(|one| !lists(one.op) || !one.values.is_empty());
        });
    }

    /// Any value of it, instead of those named; picked again, all the issues.
    fn pick_any(&mut self, property: Property) {
        let had = self.wanted(property).any(|one| one.op == Operator::NotEmpty);
        self.edit(|conditions| {
            conditions.retain(|one| one.property != property);
            if !had {
                conditions.push(Condition { property, op: Operator::NotEmpty, values: Vec::new() });
            }
        });
    }

    fn remove_condition(&mut self, group: usize, at: usize) {
        if let Some(group) = self.conditions.groups.get_mut(group)
            && at < group.conditions.len()
        {
            group.conditions.remove(at);
        }
        self.conditions = std::mem::take(&mut self.conditions).tidy();
        self.aim(None);
        self.arrange();
    }

    fn flip(&mut self, group: usize, at: usize) {
        if let Some(one) = self.conditions.groups.get_mut(group).and_then(|group| group.conditions.get_mut(at)) {
            one.op = one.op.flipped();
        }
        self.arrange();
    }

    /// *And* becomes *or*, and back: between the conditions of a group, or between the groups.
    fn flip_join(&mut self, group: Option<usize>) {
        let join = match group {
            Some(group) => self.conditions.groups.get_mut(group).map(|group| &mut group.join),
            None => Some(&mut self.conditions.join),
        };
        if let Some(join) = join {
            *join = if *join == Join::And { Join::Or } else { Join::And };
        }
        self.arrange();
    }
}

impl State {
    /// Before the menu shows: an empty search, the group it changes, and the names of what it offers.
    fn prepare_filters(&mut self, group: Option<usize>, tx: &mut Tx) {
        self.issues.filter_query = TextEdit::default();
        self.issues.aim(group);
        self.name_filters(true);
        let ring = tx.focus_visible();
        tx.focus_when_shown("filter-query", ring);
    }

    /// Opens the menu for a group of conditions, the last one unless it is named.
    pub fn open_filters(&mut self, group: Option<usize>, tx: &mut Tx) {
        self.prepare_filters(group, tx);
        self.issues.filter_menu.open();
    }

    /// Reads the projects, the milestones and the cycles the conditions name, or that the menu offers, unless they are
    /// known.
    // shortcut: a milestone no listed issue is in keeps a general name; read it by its id when views need it.
    pub fn name_filters(&mut self, offered: bool) {
        let list = &self.issues;
        let named = |property| list.conditions.all().any(|one| one.property == property);
        let held = |property: Property| offered && list.all_issues().any(|issue| has(property, issue));
        let projects = named(Property::Project) || held(Property::Project);
        let mut teams: BTreeSet<String> = BTreeSet::new();
        let mut of_milestones: BTreeSet<String> = BTreeSet::new();
        if offered || named(Property::Cycle) {
            teams.extend(list.all_issues().filter(|issue| issue.cycle.is_some()).map(|issue| issue.team.clone()));
        }
        if named(Property::Cycle) {
            teams.extend(self.listed_team().map(|team| team.id.clone()));
        }
        if offered || named(Property::Milestone) {
            let held = list.all_issues().filter(|issue| issue.milestone.is_some());
            of_milestones.extend(held.filter_map(|issue| issue.project.clone()));
        }
        if projects {
            self.know_projects();
        }
        for team in teams {
            self.know_cycles(&team);
        }
        for project in of_milestones {
            if self.projects.milestones_of(&project).is_empty() {
                self.load_milestones(&project);
            }
        }
    }

    fn ask_day(&mut self, place: Option<(usize, usize)>, property: Property, op: Operator, day: &str, tx: &mut Tx) {
        self.issues.filter_menu.close();
        self.issues.day_form = Some(DayForm { place, property, op, day: TextEdit::new(day), wrong: false });
        tx.focus_when_shown("filter-day", true);
    }

    fn save_day(&mut self, _: &mut Tx) {
        let Some(form) = &mut self.issues.day_form else { return };
        let day = form.day.text.trim().to_owned();
        if !rules::valid_day(&day) {
            form.wrong = true;
            return;
        }
        let one = Condition { property: form.property, op: form.op, values: vec![Some(day)] };
        let place = form.place;
        self.issues.day_form = None;
        if let Some((group, _)) = place {
            self.issues.filter_group = group;
        }
        self.issues.edit(|conditions| match place.and_then(|(_, at)| conditions.get_mut(at)) {
            Some(changed) => *changed = one,
            None => conditions.push(one),
        });
    }
}

fn has(property: Property, issue: &Issue) -> bool {
    property.held(issue).iter().any(Option::is_some)
}

fn property_name(property: Property) -> &'static str {
    match property {
        Property::State => t!("common.status"),
        Property::Priority => t!("common.priority"),
        Property::Assignee => t!("common.assignee"),
        Property::Creator => t!("filters.creator"),
        Property::Label => t!("common.labels"),
        Property::Project => t!("common.project"),
        Property::Milestone => t!("issue.milestone"),
        Property::Cycle => t!("issue.cycle"),
        Property::Estimate => t!("issue.estimate"),
        Property::Ci => t!("list.ci"),
        Property::RecurringTask => t!("list.recurring-task"),
        Property::DueDate => t!("issue.due-date"),
        Property::Created => t!("filters.created"),
        Property::Updated => t!("filters.updated"),
        Property::Completed => t!("filters.completed"),
    }
}

/// Of its line in the menu.
fn property_key(property: Property) -> &'static str {
    match property {
        Property::State => "filter-state",
        Property::Priority => "filter-priority",
        Property::Assignee => "filter-assignee",
        Property::Creator => "filter-creator",
        Property::Label => "filter-labels",
        Property::Project => "filter-project",
        Property::Milestone => "filter-milestone",
        Property::Cycle => "filter-cycle",
        Property::Estimate => "filter-estimate",
        Property::Ci => "filter-ci",
        Property::RecurringTask => "filter-tasks",
        Property::DueDate => "filter-due-date",
        Property::Created => "filter-created",
        Property::Updated => "filter-updated",
        Property::Completed => "filter-completed",
    }
}

fn glyph(property: Property) -> &'static Icon {
    match property {
        Property::State | Property::Ci => &icons::STATE_STARTED,
        Property::Priority => &icons::PRIORITY_HIGH,
        Property::Assignee | Property::Creator => &icons::PROFILE,
        Property::Label => &icons::LABEL,
        Property::Project => &icons::PROJECTS,
        Property::Milestone => &icons::MILESTONE,
        Property::Cycle => &icons::CYCLE,
        Property::Estimate => &icons::ESTIMATE,
        Property::RecurringTask => &icons::RECURRING,
        Property::DueDate | Property::Created | Property::Updated | Property::Completed => &icons::CALENDAR,
    }
}

fn operator_name(op: Operator) -> &'static str {
    match op {
        Operator::Is => t!("filters.is"),
        Operator::IsNot => t!("filters.is-not"),
        Operator::AnyOf => t!("filters.any-of"),
        Operator::NoneOf => t!("filters.none-of"),
        Operator::Before => t!("filters.before"),
        Operator::After => t!("filters.after"),
        Operator::Empty => t!("filters.empty"),
        Operator::NotEmpty => t!("filters.not-empty"),
    }
}

/// A date is *on* a day.
fn day_operator_name(op: Operator) -> &'static str {
    match op {
        Operator::Is => t!("filters.on"),
        Operator::IsNot => t!("filters.not-on"),
        _ => operator_name(op),
    }
}

fn join_name(join: Join) -> &'static str {
    match join {
        Join::And => t!("filters.and"),
        Join::Or => t!("filters.or"),
    }
}

/// A value as the menu and the chips show it.
struct Face {
    key: String,
    name: String,
    mark: El,
}

fn face(s: &State, t: &Theme, property: Property, value: Option<&str>) -> Face {
    let list = &s.issues;
    let id = value.map(str::to_owned);
    let plain = |kind: &str, name: String| Face {
        key: format!("{kind}-{}", value.unwrap_or("none")),
        name,
        mark: icon(glyph(property), 16.0).color(t.text_secondary).a11y_hidden(),
    };
    let of = match property {
        Property::State => list.state_trait(value.unwrap_or_default()),
        Property::Priority => value.and_then(Priority::parse).map(Trait::Priority),
        Property::Ci => value.and_then(CiStatus::parse).map(Trait::Ci),
        Property::Assignee | Property::Creator => Some(Trait::Assignee(id)),
        Property::Project => Some(Trait::Project(id)),
        Property::Cycle => Some(Trait::Cycle(id)),
        Property::Label => Some(Trait::Label(id)),
        _ => None,
    };
    if let Some(of) = of {
        let color = match property {
            Property::Label => value.and_then(|id| s.labels.get(id)),
            _ => None,
        };
        let mark = match color {
            Some(label) => {
                let dot = el().size(8.0, 8.0).radius(4.0).fill(crate::labels::color(&label.color));
                row().size(16.0, 16.0).center().child(dot).a11y_hidden()
            }
            None => mark(t, list, &s.images, &of),
        };
        let key = if property == Property::Creator { plain("creator", String::new()).key } else { of.key() };
        return Face { key, name: group_name(s, &of), mark };
    }
    match (property, value) {
        (Property::State, _) => plain("state", t!("filters.state-gone").to_owned()),
        (Property::Milestone, Some(id)) => {
            let known = s.projects.milestone(id).map(|milestone| milestone.name.clone());
            plain("milestone", known.unwrap_or_else(|| t!("filters.a-milestone").to_owned()))
        }
        (Property::Milestone, None) => plain("milestone", t!("issue.no-milestone").to_owned()),
        (Property::Estimate, points) => {
            plain("estimate", points.map_or_else(|| t!("issue.no-estimate").to_owned(), str::to_owned))
        }
        (Property::RecurringTask, Some(id)) => plain("task", crate::occurrences::task_name(s, id)),
        (Property::RecurringTask, None) => plain("task", t!("filters.no-recurring-task").to_owned()),
        (_, Some(date)) => plain("day", day(date)),
        (_, None) => plain("day", t!("filters.no-date").to_owned()),
    }
}

/// What a condition says, in words: of what, how, and the values it names.
struct Words {
    property: &'static str,
    op: &'static str,
    values: Vec<Face>,
}

impl Words {
    fn all(&self) -> String {
        let values: Vec<&str> = self.values.iter().map(|value| value.name.as_str()).collect();
        format!("{} {} {}", self.property, self.op, values.join(", ")).trim_end().to_owned()
    }

    /// The first values, and how many more.
    fn short(&self) -> String {
        let first: Vec<&str> = self.values.iter().take(2).map(|value| value.name.as_str()).collect();
        match self.values.len().saturating_sub(first.len()) {
            0 => first.join(", "),
            more => format!("{} +{more}", first.join(", ")),
        }
    }
}

fn words(s: &State, t: &Theme, one: &Condition) -> Words {
    let property = property_name(one.property);
    // "Is none" is how the menu, and the views of before, say that it is empty.
    let op = match (one.op, one.values.as_slice()) {
        (Operator::Is | Operator::AnyOf, [None]) => Operator::Empty,
        (Operator::IsNot | Operator::NoneOf, [None]) => Operator::NotEmpty,
        (op, _) => op,
    };
    if matches!(op, Operator::Empty | Operator::NotEmpty) {
        return Words { property, op: operator_name(op), values: Vec::new() };
    }
    let mut values: Vec<Face> = Vec::new();
    for value in &one.values {
        let face = face(s, t, one.property, value.as_deref());
        // The same state of two teams is one.
        if !values.iter().any(|known| known.key == face.key) {
            values.push(face);
        }
    }
    let op = if lists(op) { fitting(op, values.len()) } else { op };
    Words { property, op: if one.property.is_date() { day_operator_name(op) } else { operator_name(op) }, values }
}

/// What the list is filtered by: each condition with a cross that lets it go, and how they are joined. One sees why an
/// issue is missing.
pub fn chips(s: &State, t: &Theme) -> Option<El> {
    let all = &s.issues.conditions;
    if all.is_empty() {
        return None;
    }
    let line = || row().gap(6.0).center_y().flex_wrap().min_w(0.0);
    let filled = || all.groups.iter().enumerate().filter(|(_, group)| !group.conditions.is_empty());
    let several = filled().count() > 1;
    let mut bar = line().w_full();
    for (place, (at, group)) in filled().enumerate() {
        if place > 0 {
            bar = bar.child(join(t, all.join, None, format!("join-groups-{at}")));
        }
        let mut inside = Vec::new();
        for (n, one) in group.conditions.iter().enumerate() {
            if n > 0 {
                inside.push(join(t, group.join, Some(at), format!("join-{at}-{n}")));
            }
            inside.push(chip(s, t, one, at, n));
        }
        if !several {
            bar = bar.children(inside);
            continue;
        }
        let add = icon_button(t, &icons::PLUS, t!("filters.add-condition")).size(24.0, 24.0);
        let add = add.key(format!("filter-group-add-{at}")).help(t!("filters.add-condition"));
        let add = add.hover_fill(t.tertiary_hover);
        let add = add.on_press(move |s: &mut State, tx: &mut Tx| s.open_filters(Some(at), tx));
        let frame = line().key(format!("filter-group-{at}")).role("group");
        let frame = frame.label(t!("filters.group", n = place.saturating_add(1))).max_w_full().px(5.0).py(4.0);
        let frame = frame.radius(radius::CARD).border(HAIRLINE, t.border_solid);
        bar = bar.child(frame.children(inside).child(add));
    }
    if filled().count() < GROUPS_MAX {
        let add = small_button(t, t!("filters.add-group"), Tone::Ghost).key("filter-add-group").h(26.0);
        bar = bar.child(add.help(t!("filters.add-group-help")).on_press(|s: &mut State, tx: &mut Tx| {
            s.open_filters(Some(usize::MAX), tx);
        }));
    }
    // The issues keep most of the page, however long the filter is.
    let all = col().key("filter-chips").role("group").label(t!("list.filters")).px(12.0).py(5.0).max_h(190.0);
    Some(all.scroll(ScrollSpec { stick_bottom: false }).child(bar))
}

/// A word one presses to change it.
fn word(t: &Theme, name: &str, key: String, says: String) -> El {
    row()
        .h(24.0)
        .min_w(24.0)
        .px(4.0)
        .center()
        .radius(radius::SMALL)
        .role("button")
        .key(key)
        .label(says)
        .hover_fill(t.tertiary_hover)
        .focus_ring(1.0, 0.0, t.accent)
        .child(label(name, MINI, t.text_secondary))
}

fn join(t: &Theme, join: Join, group: Option<usize>, key: String) -> El {
    let name = join_name(join);
    let says = match group {
        Some(_) => t!("filters.join-conditions", join = name),
        None => t!("filters.join-groups", join = name),
    };
    word(t, name, key, says).on_press(move |s: &mut State| s.issues.flip_join(group))
}

fn chip(s: &State, t: &Theme, one: &Condition, group: usize, at: usize) -> El {
    let words = words(s, t, one);
    let (all, short) = (words.all(), words.short());
    let mark = match words.values.into_iter().next() {
        Some(face) if one.values.len() == 1 => face.mark,
        _ => icon(glyph(one.property), 14.0).color(t.text_secondary).a11y_hidden(),
    };
    let op = word(t, words.op, format!("filter-op-{group}-{at}"), t!("filters.change-operator", name = all));
    let day = one.values.first().filter(|_| one.property.is_date() && one.values.len() == 1).cloned().flatten();
    let op = match day {
        Some(day) => {
            let (property, how) = (one.property, one.op);
            op.on_press(move |s: &mut State, tx: &mut Tx| s.ask_day(Some((group, at)), property, how, &day, tx))
        }
        None => op.on_press(move |s: &mut State| s.issues.flip(group, at)),
    };
    let cross = el()
        .size(24.0, 24.0)
        .center()
        .radius(radius::SMALL)
        .role("button")
        .key(format!("unfilter-{group}-{at}"))
        .label(t!("list.remove-filter", name = all))
        .hover_fill(t.tertiary_hover)
        .focus_ring(1.0, 0.0, t.accent)
        .child(icon(&icons::CLOSE, 12.0).color(t.text_secondary))
        .on_press(move |s: &mut State| s.issues.remove_condition(group, at));
    let chip = row()
        .h(26.0)
        .max_w(if crate::ui::compact() { 300.0 } else { 420.0 })
        .pl(8.0)
        .pr(1.0)
        .gap(4.0)
        .center_y()
        .radius(radius::CONTROL)
        .fill(t.accent_tint)
        .border(HAIRLINE, t.border_solid)
        .child(mark)
        .child(label(words.property, MINI, t.text))
        .child(op);
    let chip = if short.is_empty() {
        chip
    } else {
        chip.child(label(short, MINI_MEDIUM, t.text).truncate().min_w(0.0).shrink().help(all))
    };
    chip.child(cross)
}

/// Whether the menu offers it here: what every issue of the list shares, or none has, tells nothing apart.
fn offered(s: &State, property: Property) -> bool {
    let list = &s.issues;
    let same = match s.route {
        Route::Issues => property == Property::Assignee,
        Route::CreatedIssues => property == Property::Creator,
        Route::Project { .. } => property == Property::Project,
        Route::Cycle { .. } => property == Property::Cycle,
        _ => false,
    };
    let told = || match property {
        Property::Ci => list.has_ci(),
        Property::Label
        | Property::Project
        | Property::Milestone
        | Property::Cycle
        | Property::Estimate
        | Property::RecurringTask => list.all_issues().any(|issue| has(property, issue)),
        _ => true,
    };
    !same && (list.conditions.all().any(|one| one.property == property) || told())
}

/// A line of the menu, and its key.
type Line = (String, MenuItem);

/// The values of a property that the issues have, each with what it picks.
fn values(s: &State, t: &Theme, property: Property) -> Vec<(Face, Vec<Option<String>>)> {
    let list = &s.issues;
    if property == Property::State {
        let teams: BTreeSet<&str> = list.all_issues().map(|issue| issue.team.as_str()).collect();
        let states = list.choices(GroupBy::State).into_iter().map(|of| {
            // Two teams may have the same state: it is one choice, of both.
            let same = teams.iter().flat_map(|team| list.states_of(team)).filter(|state| {
                matches!(&of, Trait::State { category, name, .. } if state.category == *category && state.name == *name)
            });
            let ids = same.map(|state| Some(state.id.clone())).collect();
            (Face { key: of.key(), name: list.name_of(&of), mark: mark(t, list, &s.images, &of) }, ids)
        });
        return states.collect();
    }
    let mut held: BTreeSet<Option<String>> = BTreeSet::new();
    for issue in list.all_issues() {
        for value in property.held(issue) {
            if !held.iter().any(|known| known.as_deref() == value.as_deref()) {
                held.insert(value.map(std::borrow::Cow::into_owned));
            }
        }
    }
    if property.may_be_empty() {
        held.insert(None);
    }
    let mut found: Vec<_> =
        held.into_iter().map(|value| (face(s, t, property, value.as_deref()), vec![value])).collect();
    found.sort_by_cached_key(|(face, values)| {
        let value = values.first().and_then(Option::as_deref);
        let place = match property {
            Property::Priority => Priority::ALL.iter().position(|one| Some(one.id()) == value),
            Property::Ci => CiStatus::ALL.iter().rev().position(|one| Some(one.id()) == value),
            Property::Estimate => value.and_then(|points| points.parse().ok()),
            _ => None,
        };
        (value.is_none(), place, face.name.to_lowercase())
    });
    found
}

/// The values whose name holds `query`, in lower case.
fn value_lines(s: &State, t: &Theme, property: Property, query: &str) -> Vec<Line> {
    let list = &s.issues;
    let found = |name: &str| name.to_lowercase().contains(query);
    let mut lines = Vec::new();
    if property == Property::RecurringTask && found(t!("list.any-recurring-task")) {
        let any = MenuItem::new(t!("list.any-recurring-task"))
            .key("filter-task-any")
            .lead(icon(&icons::RECURRING, 16.0).color(t.text_secondary).a11y_hidden())
            .checked(list.wanted(property).any(|one| one.op == Operator::NotEmpty))
            .close_on_select(false)
            .on_select(move |s: &mut State| s.issues.pick_any(property));
        lines.push(("filter-task-any".to_owned(), any));
    }
    lines.extend(values(s, t, property).into_iter().filter(|(face, _)| found(&face.name)).map(|(face, values)| {
        let key = format!("filter-{}", face.key);
        let on = list
            .wanted(property)
            .any(|one| lists(one.op) && !values.is_empty() && values.iter().all(|value| one.values.contains(value)));
        let item = MenuItem::new(face.name).key(key.clone()).lead(face.mark).checked(on).close_on_select(false);
        (key, item.on_select(move |s: &mut State| s.issues.pick(property, &values)))
    }));
    lines
}

/// Before, after or on a day, which is asked; or no date, where there may be none.
fn date_lines(s: &State, property: Property) -> Vec<Line> {
    let base = property_key(property);
    let ways = [
        ("before", Operator::Before, t!("filters.before-day")),
        ("after", Operator::After, t!("filters.after-day")),
        ("on", Operator::Is, t!("filters.on-day")),
    ];
    let mut lines: Vec<Line> = ways
        .into_iter()
        .map(|(id, op, name)| {
            let key = format!("{base}-{id}");
            let item = MenuItem::new(name).key(key.clone());
            (key, item.on_select_tx(move |s: &mut State, tx: &mut Tx| s.ask_day(None, property, op, "", tx)))
        })
        .collect();
    if property.may_be_empty() {
        let key = format!("{base}-none");
        let on = s.issues.wanted(property).any(|one| lists(one.op) && one.values.contains(&None));
        let item = MenuItem::new(t!("filters.no-date")).key(key.clone()).checked(on).close_on_select(false);
        lines.push((key, item.on_select(move |s: &mut State| s.issues.pick(property, &[None]))));
    }
    lines
}

pub fn menu(s: &State, t: &Theme) -> Menu {
    let list = &s.issues;
    let menu = crate::ui::menu("filter-menu")
        .label(t!("list.filter"))
        .gutter(4.0)
        .min_width(224.0)
        .on_toggle_tx(|s: &mut State, tx: &mut Tx| s.prepare_filters(None, tx))
        .open_state(&list.filter_menu, |s: &mut State| &mut s.issues.filter_menu);
    // What it offers is gathered from every issue: only once it is open, not at each frame of the list.
    if !list.filter_menu.is_open() {
        return menu;
    }
    let query = list.filter_query.text.trim().to_lowercase();
    let found = |name: &str| name.to_lowercase().contains(&query);
    let offered = || PROPERTIES.into_iter().filter(|property| offered(s, *property));
    let kind = |property: Property| {
        let lines = if property.is_date() { date_lines(s, property) } else { value_lines(s, t, property, "") };
        let key = property_key(property).to_owned();
        let kind = MenuItem::new(property_name(property)).key(key.clone()).icon(glyph(property));
        let entries = lines.into_iter().map(|(_, item)| MenuEntry::item(item)).collect();
        (key, kind.submenu_entries(entries).submenu_gutter(5.0).submenu_min_width(200.0))
    };
    // Typed: the values that match, of every kind, then the kinds. Otherwise the kinds, each with its values.
    let mut items: Vec<Line> = Vec::new();
    if !query.is_empty() {
        for property in offered().filter(|property| !property.is_date()) {
            items.extend(value_lines(s, t, property, &query));
        }
    }
    items.extend(offered().filter(|property| found(property_name(*property))).map(kind));
    let first = items.first().map(|(key, _)| key.clone());
    let field = text_input(&list.filter_query, UI)
        .single_line()
        .key("filter-query")
        .label(t!("list.filter"))
        .w_full()
        .py(2.5)
        .autofill(Autofill::Off)
        .color(t.text)
        .caret_color(t.accent)
        .placeholder(t!("list.filter-placeholder"), t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.issues.filter_query)
        // Down goes to the first choice, as in Linear.
        .on_input_key(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let down = event.key == Key::Down;
            if let Some(first) = first.as_deref().filter(|_| down) {
                // The field lets go, or it would take the focus back.
                s.issues.filter_query.focused = false;
                tx.focus(first, true);
            }
            down
        });
    let menu = menu.custom(row().h(32.0).px(8.0).center_y().child(field)).separator();
    if items.is_empty() {
        return menu.custom(row().h(32.0).px(8.0).center_y().child(label(t!("list.no-results"), UI, t.text_secondary)));
    }
    items.into_iter().fold(menu, |menu, (_, item)| menu.item(item))
}

/// The dialog that asks for the day a date is compared with.
pub fn dialog(s: &State, t: &Theme, window: (f32, f32), layer: &mut Vec<El>) {
    let Some(form) = &s.issues.day_form else { return };
    let close = |s: &mut State| s.issues.day_form = None;
    let title = property_name(form.property);
    let ways = [Operator::Before, Operator::After, Operator::Is, Operator::IsNot];
    let group = row().gap(4.0).flex_wrap().role("radiogroup").label(t!("filters.how")).focus_group().focus_follows();
    let ways = ways.into_iter().enumerate().fold(group, |group, (at, op)| {
        let on = form.op == op;
        let tone = if on { Tone::Secondary } else { Tone::Ghost };
        let way = small_button(t, day_operator_name(op), tone).key(format!("filter-day-op-{at}"));
        group.child(way.role("radio").checked(on).on_press(move |s: &mut State| {
            if let Some(form) = &mut s.issues.day_form {
                form.op = op;
            }
        }))
    });
    let name = field(t, "filter-day", t!("filters.day"), &form.day)
        .w_full()
        .max_len(10)
        .required(true)
        .autofill(Autofill::Off)
        .placeholder("2026-12-31", t.text_tertiary)
        .description(t!("issue.due-date-help"))
        .invalid(form.wrong)
        .on_edit(|s: &mut State| &mut s.issues.day_form.get_or_insert_with(DayForm::default).day)
        .on_submit(State::save_day);
    let help = label(t!("issue.due-date-help"), MINI, if form.wrong { t.danger_text } else { t.text_secondary }).wrap();
    let help = if form.wrong { help.key("filter-day-error").role("alert") } else { help.a11y_hidden() };
    let cancel = button(t, t!("common.cancel"), Tone::Ghost, true).key("filter-day-cancel").on_press(close);
    let save = button(t, t!("filters.apply"), Tone::Primary, true).key("filter-day-save").on_press(State::save_day);
    let panel = col()
        .w(360.0_f32.min(window.0 - 32.0))
        .padding(20.0)
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("dialog")
        .label(title)
        .modal(true, close)
        .focus_return("filter-menu-trigger")
        .child(label(title, SECTION, t.title).role("heading").level(2).mb(12.0))
        .child(col().gap(12.0).mb(20.0).child(ways).child(name).child(help))
        .child(row().gap(8.0).child(spacer()).child(cancel).child(save));
    layer.push(crate::views::overlay(t, "filter-day-dialog", panel, window));
}

impl Default for DayForm {
    fn default() -> Self {
        Self { place: None, property: Property::DueDate, op: Operator::Before, day: TextEdit::default(), wrong: false }
    }
}
