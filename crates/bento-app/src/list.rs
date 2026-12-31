//! The screen of a list of issues. Only the rows in sight, and some around them, are built.

use std::rc::Rc;

use bento_api::{Account, Issue, IssueChange, Priority, StateCategory, Workspace};
use rune::{
    Autofill, Color, El, GrowthSpec, HasPopup, Icon, Key, KeyEvent, LiveRegion, Mods, ScrollSpec, TextEdit, Tx, col,
    el, icon, row, spacer, text_input,
};
use rune_kit::{Checkbox, Menu, MenuEntry, MenuItem, Switch};

use crate::icons;
use crate::issues::{Column, Content, GroupBy, Issues, SortBy, Trait, View, priority_key, priority_name};
use crate::route::{PersonTab, Route};
use crate::state::{Images, State};
use crate::theme::{
    GUTTER, HAIRLINE, LARGE, MINI, MINI_MEDIUM, SECTION, TAG, Theme, UI, UI_MEDIUM, UI_SEMIBOLD, hue, radius,
};
use crate::ui::{
    Tone, corners, empty_state, favorite_button, icon_button, icon_small_button, label, link, notice, opens_on,
    row_height, small_button, small_photo, tab, tile,
};

pub const LIST: &str = "issue-list";

pub fn view(
    s: &State,
    t: &Rc<Theme>,
    account: &Account,
    workspace: &Workspace,
    narrow: bool,
    layer: &mut Vec<El>,
) -> El {
    let team = s.listed_team();
    let title = match &s.route {
        Route::Person { member, .. } => s.issues.person_name(Some(member)),
        Route::View { .. } => s.open_view().map_or_else(|| s.route.title().to_owned(), |view| view.name.clone()),
        _ => team.map_or_else(|| s.route.title().to_owned(), |team| team.name.clone()),
    };
    let compact = crate::ui::compact();
    let mut header = row()
        .h(44.0)
        .px(16.0)
        .gap(12.0)
        .center_y()
        // Squeezed by the tabs of a narrow window, the title would go, and with it the page's heading.
        .child(
            label(title.clone(), SECTION, t.title)
                .truncate()
                .min_w(if narrow { 72.0 } else { 0.0 })
                .role("heading")
                .level(1),
        )
        .child(favorite_button(s, t).ml(-8.0));
    header = match (&s.route, team) {
        (Route::TeamIssues { .. }, Some(team)) => {
            let settings = icon_button(t, &icons::SETTINGS, t!("list.team-settings")).hover_fill(t.tertiary_hover);
            let settings = link(settings.help(t!("list.team-settings")), Route::Team(team.id.clone()));
            let header = if compact { header } else { header.child(views(s, t)) };
            let header = header.child(spacer()).children(crate::insights::button(s, t, team));
            let cycles = s.cycles_route(team).filter(|_| team.cycles || s.may_plan_cycles(team));
            let header = match cycles {
                Some(to) => {
                    let name = if team.cycles { t!("list.cycles") } else { t!("list.set-up-cycles") };
                    let button = icon_button(t, &icons::CYCLE, name).hover_fill(t.tertiary_hover);
                    header.child(link(button.key("team-cycles").help(t!("list.cycles-help", name = name)), to))
                }
                None => header,
            };
            header.child(settings)
        }
        (Route::TeamIssues { .. }, None) => header.child(spacer()),
        (Route::View { .. }, _) => {
            let header = crate::views::header(s, t, header, layer);
            if compact { header } else { header.child(views(s, t)) }.child(spacer())
        }
        (Route::Cycle { .. }, _) => match crate::cycles::issues_header(s, t, narrow) {
            Some(cycle) => cycle,
            None => header.child(spacer()),
        },
        (Route::Person { .. }, _) => crate::people::header(s, t, narrow).unwrap_or(header),
        (Route::Project { .. }, _) => match crate::projects::issues_header(s, t, narrow, layer) {
            Some(project) => project,
            None => header.child(spacer()),
        },
        _ => header.child(tabs(s, t).grow(1.0).shrink().clip_x()),
    };
    let list = &s.issues;
    let error = list.error.as_ref().or(s.teams.error.as_ref());
    let body = if let Some(error) = error {
        let words = label(error.clone(), UI, t.danger_text).wrap().role("alert");
        let again = small_button(t, t!("list.try-again"), Tone::Secondary).key("retry");
        let again = again.on_press(|s: &mut State, tx: &mut Tx| s.retry_issues(tx));
        col().grow(1.0).center().gap(12.0).px(16.0).child(words).child(again)
    } else if s.teams.list.is_none() || list.waiting() {
        col().grow(1.0).center().child(label(t!("list.loading-issues"), UI, t.text_secondary).role("status"))
    } else if list.is_empty() {
        nothing(s, t, account)
    } else if list.rows.is_empty() && !list.filtered() {
        let all = small_button(t, t!("list.show-all-issues"), Tone::Secondary).key("show-all");
        let all = all.on_press(|s: &mut State| s.issues.show_view(View::All));
        let words = t!("list.empty-view-help");
        empty_state(t, &icons::EMPTY, t!("list.empty-view"), words, Some(all))
    } else if list.rows.is_empty() {
        let clear = small_button(t, t!("list.clear-filters"), Tone::Secondary).key("clear-empty");
        let clear = clear.on_press(|s: &mut State| s.issues.clear_filters());
        let words = t!("list.empty-filtered-help");
        empty_state(t, &icons::FILTER, t!("list.empty-filtered"), words, Some(clear))
    } else if list.board {
        crate::board::view(s, t)
    } else {
        rows(s, t, &title, narrow)
    };
    let line = |key| el().key(key).h(HAIRLINE).fill(t.border);
    // On a phone the views go below, where they fit.
    let below =
        (compact && matches!(s.route, Route::TeamIssues { .. } | Route::View { .. }) && s.listed_team().is_some())
            .then(|| row().key("issues-views").px(16.0).pb(8.0).child(views(s, t)));
    let update = crate::drafts::panel(s, t, &crate::drafts::Place::Cycle).map(|update| {
        // The issues keep most of the page.
        let part = col().key("cycle-update").px(16.0).pb(12.0).max_h(320.0);
        part.scroll(ScrollSpec { stick_bottom: false }).child(update)
    });
    // The page is a box: the head in one compartment, then one for each group, on the lacquer of the chrome.
    crate::ui::open_box();
    let head = tile(t).child(header.key("issues-header")).children(below).children(update);
    let head = match &s.notice {
        Some(message) => head.child(col().key("issues-notice").px(16.0).py(12.0).child(notice(t, message))),
        None => head,
    };
    let head = match (&s.route, crate::insights::burnup(s, t)) {
        (Route::Cycle { .. }, Some(burnup)) => head.child(burnup),
        _ => head,
    };
    let head = if list.is_empty() {
        head
    } else {
        head.child(line("header-line")).child(toolbar(s, t, layer)).children(filter_chips(s, t))
    };
    // The lines and the board draw their own compartments; anything else is one.
    let own = error.is_none() && s.teams.list.is_some() && !list.waiting() && !list.rows.is_empty();
    // A list that starts with a group has its gutter above it already.
    let leads = own && !list.board && matches!(list.rows.first().map(|row| &row.content), Some(Content::Group { .. }));
    let body = if own { body } else { tile(t).grow(1.0).min_h(0.0).child(body) };
    let edge = if compact { GUTTER } else { 0.0 };
    let page = col().px(edge).pt(edge).child(head.mb(if leads { 0.0 } else { GUTTER }));
    peek(s, t, layer);
    let page = page.key(format!("issues-{}", workspace.id)).child(body.key(LIST));
    if list.checked.is_empty() { page } else { page.child(bulk_bar(s, t, layer)) }
}

fn tabs(s: &State, t: &Theme) -> El {
    let page = |name, active| {
        let tab = tab(t, name, name, active);
        if active { tab.current(rune::Current::Page) } else { tab }
    };
    let created = s.route == Route::CreatedIssues;
    row()
        .gap(4.0)
        .role("navigation")
        .label(t!("list.my-issues"))
        .child(link(page(t!("list.assigned"), !created), Route::Issues))
        .child(link(page(t!("list.created"), created), Route::CreatedIssues))
        .child(
            tab(t, t!("list.subscribed"), t!("list.subscribed"), false)
                .role("link")
                .aria_disabled(true)
                .layer_opacity(0.5),
        )
}

/// All the issues of a team, those under way, those not planned yet, and what waits in its triage.
fn views(s: &State, t: &Theme) -> El {
    let waiting = s.issues.in_triage();
    let triage = s.listed_team().is_some_and(|team| team.triage) || waiting > 0;
    let shown = View::all().into_iter().filter(|(view, _)| *view != View::Triage || triage);
    shown.fold(row().gap(4.0).role("group").label(t!("list.views")), |bar, (view, name)| {
        let on = s.issues.view == view;
        let key = format!("view-{}", name.to_lowercase().replace(' ', "-"));
        let tab = if view == View::Triage && waiting > 0 {
            let words = format!("{name} {waiting}");
            tab(t, name, &words, on).label(tn!("list.triage-waiting", waiting, name = name))
        } else {
            tab(t, name, name, on)
        };
        let tab = tab.key(key).role("button").checked(on);
        bar.child(tab.on_press(move |s: &mut State| s.issues.show_view(view)))
    })
}

fn nothing(s: &State, t: &Theme, account: &Account) -> El {
    let (title, words) = match &s.route {
        Route::Issues => (t!("list.empty-mine"), t!("list.empty-mine-help", name = account.name)),
        Route::CreatedIssues => (t!("list.empty-created"), t!("list.empty-created-help").to_owned()),
        Route::Cycle { .. } => (t!("list.empty-cycle"), t!("list.empty-cycle-help").to_owned()),
        Route::Project { .. } => (t!("list.empty-project"), t!("list.empty-project-help").to_owned()),
        Route::Person { tab, .. } => match tab {
            PersonTab::Assigned => (t!("list.empty-person-assigned"), t!("list.empty-person-assigned-help").to_owned()),
            PersonTab::Created => (t!("list.empty-person-created"), t!("list.empty-person-created-help").to_owned()),
            PersonTab::Mentioned => {
                (t!("list.empty-person-mentioned"), t!("list.empty-person-mentioned-help").to_owned())
            }
        },
        _ => (t!("list.empty-team"), t!("list.empty-team-help").to_owned()),
    };
    let create = s.may_compose().then(|| {
        let create = small_button(t, t!("list.create-issue"), Tone::Primary)
            .key("empty-compose")
            .help(t!("list.create-issue-help"));
        create.on_press(State::open_compose)
    });
    empty_state(t, &icons::EMPTY, title, &words, create)
}

/// The filters, how many issues are left, and how they are shown.
fn toolbar(s: &State, t: &Theme, layer: &mut Vec<El>) -> El {
    let list = &s.issues;
    let count = tn!("list.issue-count", list.left);
    let count = if list.loading { t!("list.count-loading-more", count = count) } else { count };
    let filter = icon_small_button(t, &icons::FILTER, t!("list.filter"), Tone::Ghost);
    let filter = if list.filtered() { t.button_rim(filter.fill(t.tertiary_selected)) } else { filter };
    let display = icon_small_button(t, &icons::DISPLAY, t!("list.display"), Tone::Secondary);
    let mut bar = row().key("issues-toolbar").h(40.0).px(12.0).gap(8.0).center_y();
    bar = bar.child(filter_menu(s, t).trigger(filter).build(&t.kit, layer));
    if list.filtered() {
        let clear = small_button(t, t!("list.clear-filters"), Tone::Ghost).key("clear-filters");
        bar = bar.child(clear.on_press(|s: &mut State| s.issues.clear_filters()));
    }
    match &s.route {
        Route::TeamIssues { .. } if s.listed_team().is_some() => {
            let save = small_button(t, t!("list.save-view"), Tone::Ghost).key("save-view").has_popup(HasPopup::Dialog);
            bar = bar.child(save.on_press(|s: &mut State, tx: &mut Tx| s.open_view_form(false, tx)));
        }
        Route::View { .. } if s.view_changed() && s.open_view().is_some_and(|view| s.may_edit_view(view)) => {
            let save = small_button(t, t!("list.save-changes"), Tone::Ghost).key("save-view-changes");
            bar = bar.child(save.on_press(State::save_view_filter));
        }
        _ => {}
    }
    bar.child(
        label(count, MINI, t.text_secondary)
            .truncate()
            .role("status")
            .live_region(LiveRegion::Polite)
            .key("issue-count"),
    )
    .child(spacer().key("toolbar-gap"))
    .child(display_menu(s, t).trigger(display).build(&t.kit, layer))
}

/// What the list is filtered by, each with a cross that lets it go: one sees why an issue is missing.
fn filter_chips(s: &State, t: &Theme) -> Option<El> {
    let list = &s.issues;
    if !list.filtered() {
        return None;
    }
    let chip = |key: String, mark: El, name: String| {
        let cross = el()
            .size(24.0, 24.0)
            .center()
            .radius(radius::SMALL)
            .role("button")
            .key(format!("unfilter-{key}"))
            .label(t!("list.remove-filter", name = name))
            .hover_fill(t.tertiary_hover)
            .focus_ring(1.0, 0.0, t.accent)
            .child(icon(&icons::CLOSE, 12.0).color(t.text_secondary));
        let chip = row().h(26.0).pl(8.0).pr(1.0).gap(6.0).center_y().radius(radius::CONTROL).fill(t.accent_tint);
        (chip.border(HAIRLINE, t.border_solid).child(mark).child(label(name, MINI_MEDIUM, t.text).truncate()), cross)
    };
    let traits = list.wanted_traits().map(|of| {
        let (chip, cross) = chip(of.key(), mark(t, list, &s.images, of), group_name(s, of));
        let of = of.clone();
        chip.child(cross.on_press(move |s: &mut State| s.issues.toggle(&of)))
    });
    let labels = list.labels_wanted.iter().filter_map(|id| s.labels.get(id)).map(|label| {
        let dot = el().size(8.0, 8.0).radius(4.0).fill(crate::labels::color(&label.color)).a11y_hidden();
        let (chip, cross) = chip(format!("label-{}", label.id), dot, label.name.clone());
        let id = label.id.clone();
        chip.child(cross.on_press(move |s: &mut State| s.issues.toggle_label(&id)))
    });
    let task = list.task_wanted.iter().map(|task| {
        let name = task.as_ref().and_then(|id| list.tasks.get(id).cloned());
        let name = name.unwrap_or_else(|| t!("list.any-recurring-task").to_owned());
        let glyph = icon(&icons::RECURRING, 14.0).color(t.text_secondary).a11y_hidden();
        let (chip, cross) = chip("task".to_owned(), glyph, name);
        let task = task.clone();
        chip.child(cross.on_press(move |s: &mut State| s.issues.toggle_task(task.clone())))
    });
    let chips = row().key("filter-chips").h(36.0).px(12.0).gap(6.0).center_y().role("group");
    Some(chips.label(t!("list.filters")).children(traits).children(labels).children(task))
}

fn filter_menu(s: &State, t: &Theme) -> Menu {
    let list = &s.issues;
    let menu = crate::ui::menu("filter-menu")
        .label(t!("list.filter"))
        .gutter(4.0)
        .min_width(224.0)
        .on_toggle_tx(|s: &mut State, tx: &mut Tx| {
            s.issues.filter_query = TextEdit::default();
            let ring = tx.focus_visible();
            tx.focus_when_shown("filter-query", ring);
        })
        .open_state(&list.filter_menu, |s: &mut State| &mut s.issues.filter_menu);
    // What it offers is gathered from every issue: only once it is open, not at each frame of the list.
    if !list.filter_menu.is_open() {
        return menu;
    }
    let mine = s.route == Route::Issues;
    let kinds = [
        (GroupBy::State, t!("common.status"), &icons::STATE_STARTED),
        (GroupBy::Priority, t!("common.priority"), &icons::PRIORITY_HIGH),
        (GroupBy::Assignee, t!("common.assignee"), &icons::PROFILE),
        (GroupBy::Ci, t!("list.ci"), &icons::STATE_STARTED),
    ];
    let has_ci = list.has_ci();
    let kinds = kinds
        .into_iter()
        .filter(|(by, ..)| !(mine && *by == GroupBy::Assignee))
        .filter(|(by, ..)| *by != GroupBy::Ci || has_ci);
    let value = |of: Trait| {
        let key = format!("filter-{}", of.key());
        let item = MenuItem::new(list.name_of(&of))
            .key(key.clone())
            .lead(mark(t, list, &s.images, &of))
            .checked(list.wants(&of))
            .close_on_select(false);
        (key, item.on_select(move |s: &mut State| s.issues.toggle(&of)))
    };
    // Typed: the values that match, of every kind. Otherwise the kinds, each with its values.
    let query = list.filter_query.text.trim().to_lowercase();
    // The labels the issues hold.
    let held = list.labels_held();
    let labels = s.labels.list.iter().filter(|label| held.contains(label.id.as_str()));
    let label_value = |label: &bento_api::Label| {
        let id = label.id.clone();
        let key = format!("filter-label-{id}");
        let dot = el().size(8.0, 8.0).radius(4.0).fill(crate::labels::color(&label.color)).a11y_hidden();
        let item = MenuItem::new(label.name.clone())
            .key(key.clone())
            .lead(row().size(16.0, 16.0).center().child(dot))
            .checked(list.labels_wanted.contains(&id))
            .close_on_select(false);
        (key, item.on_select(move |s: &mut State| s.issues.toggle_label(&id)))
    };
    let mut items: Vec<(String, MenuItem)> = if query.is_empty() {
        kinds
            .map(|(by, name, glyph)| {
                let entries = list.choices(by).into_iter().map(|of| MenuEntry::item(value(of).1)).collect();
                let key = format!("filter-{}", name.to_lowercase());
                let kind = MenuItem::new(name).key(key.clone()).icon(glyph);
                (key, kind.submenu_entries(entries).submenu_gutter(5.0).submenu_min_width(200.0))
            })
            .collect()
    } else {
        kinds
            .flat_map(|(by, ..)| list.choices(by))
            .filter(|of| list.name_of(of).to_lowercase().contains(&query))
            .map(value)
            .collect()
    };
    if query.is_empty() {
        let entries: Vec<MenuEntry> = labels.map(|label| MenuEntry::item(label_value(label).1)).collect();
        if !entries.is_empty() {
            let kind = MenuItem::new(t!("common.labels")).key("filter-labels").icon(&icons::LABEL);
            items.push((
                "filter-labels".to_owned(),
                kind.submenu_entries(entries).submenu_gutter(5.0).submenu_min_width(200.0),
            ));
        }
    } else {
        items.extend(labels.filter(|label| label.name.to_lowercase().contains(&query)).map(label_value));
    }
    // The recurring tasks that made issues here, by name, after "any of them".
    let mut tasks: Vec<(String, String)> =
        list.tasks_held().into_iter().map(|id| (crate::occurrences::task_name(s, id), id.to_owned())).collect();
    tasks.sort();
    let task_value = |task: Option<String>, name: String| {
        let key = format!("filter-task-{}", task.as_deref().unwrap_or("any"));
        let glyph = icon(&icons::RECURRING, 16.0).color(t.text_secondary).a11y_hidden();
        let item = MenuItem::new(name)
            .key(key.clone())
            .lead(glyph)
            .checked(list.task_wanted.as_ref() == Some(&task))
            .close_on_select(false);
        (key, item.on_select(move |s: &mut State| s.issues.toggle_task(task.clone())))
    };
    if !tasks.is_empty() {
        let any = (None, t!("list.any-recurring-task").to_owned());
        let values = std::iter::once(any).chain(tasks.into_iter().map(|(name, id)| (Some(id), name)));
        if query.is_empty() {
            let entries = values.map(|(task, name)| MenuEntry::item(task_value(task, name).1)).collect();
            let kind = MenuItem::new(t!("list.recurring-task")).key("filter-tasks").icon(&icons::RECURRING);
            items.push((
                "filter-tasks".to_owned(),
                kind.submenu_entries(entries).submenu_gutter(5.0).submenu_min_width(200.0),
            ));
        } else {
            items.extend(
                values
                    .filter(|(_, name)| name.to_lowercase().contains(&query))
                    .map(|(task, name)| task_value(task, name)),
            );
        }
    }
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

/// How the list is grouped and ordered, and what its lines show.
fn display_menu(s: &State, t: &Theme) -> Menu {
    let list = &s.issues;
    let has_ci = list.has_ci();
    let grouping = GroupBy::all().into_iter().filter(|(by, _)| *by != GroupBy::Ci || has_ci).map(|(by, name)| {
        let item = MenuItem::new(name).key(format!("group-by-{}", name.to_lowercase().replace(' ', "-")));
        let item = item.checked(list.group == by).close_on_select(false);
        MenuEntry::item(item.on_select(move |s: &mut State| {
            // Their names are read with their team's cycles.
            if let Some(team) = s.listed_team().filter(|_| by == GroupBy::Cycle).map(|team| team.id.clone()) {
                s.load_cycles(&team);
            }
            s.issues.group_by(by);
        }))
    });
    let within = list.sub.filter(|sub| *sub != list.group);
    let none = MenuItem::new(t!("issues.no-grouping")).key("sub-group-by-none").checked(within.is_none());
    let none = MenuEntry::item(none.close_on_select(false).on_select(|s: &mut State| s.issues.sub_group_by(None)));
    let offered = |by: &GroupBy| !matches!(by, GroupBy::Nothing | GroupBy::Cycle) && *by != list.group;
    let sub_grouping = GroupBy::all().into_iter().filter(|(by, _)| offered(by) && (*by != GroupBy::Ci || has_ci));
    let sub_grouping = sub_grouping.map(|(by, name)| {
        let item = MenuItem::new(name).key(format!("sub-group-by-{}", by.id()));
        let item = item.checked(within == Some(by)).close_on_select(false);
        MenuEntry::item(item.on_select(move |s: &mut State| s.issues.sub_group_by(Some(by))))
    });
    let sub_grouping: Vec<MenuEntry> = std::iter::once(none).chain(sub_grouping).collect();
    let within =
        within.and_then(|sub| GroupBy::all().into_iter().find(|(by, _)| *by == sub)).map_or("", |(_, name)| name);
    let ordering = SortBy::all().into_iter().map(|(by, name)| {
        let item = MenuItem::new(name).key(format!("sort-by-{}", name.to_lowercase().replace(' ', "-")));
        let item = item.checked(list.sort == by).close_on_select(false);
        MenuEntry::item(item.on_select(move |s: &mut State| s.issues.sort_by(by)))
    });
    let group = GroupBy::all().into_iter().find(|(by, _)| *by == list.group).map_or("", |(_, name)| name);
    let sort = SortBy::all().into_iter().find(|(by, _)| *by == list.sort).map_or("", |(_, name)| name);
    let closed = Switch::new(!list.hide_closed)
        .key("show-closed")
        .label(t!("list.show-closed"))
        .web()
        .flat()
        .track_on_color(t.accent)
        .on_toggle(|s: &mut State| s.issues.toggle_closed())
        .build(&t.kit)
        .min_h(24.0);
    let switch = |on: bool, key: &'static str, name: &'static str| {
        Switch::new(on).key(key).label(name).web().flat().track_on_color(t.accent)
    };
    let reverse = switch(list.reverse, "reverse-order", t!("list.reverse-order"))
        .on_toggle(|s: &mut State| s.issues.toggle_reverse())
        .build(&t.kit)
        .min_h(24.0);
    let empty = switch(list.empty_groups, "empty-groups", t!("list.show-empty-groups"))
        .on_toggle(|s: &mut State| s.issues.toggle_empty_groups())
        .build(&t.kit)
        .min_h(24.0);
    let chip = |(column, name): (Column, &'static str)| {
        let on = !list.hidden.contains(&column);
        let chip = row().h(24.0).px(8.0).center_y().radius(radius::CONTROL).role("button").checked(on).label(name);
        let chip = chip.key(format!("column-{}", name.to_lowercase().replace(' ', "-")));
        let chip = if on {
            t.button_rim(chip.fill(t.tertiary_selected)).child(label(name, MINI_MEDIUM, t.title))
        } else {
            chip.border(HAIRLINE, t.border).hover_fill(t.tertiary_hover).child(label(
                name,
                MINI_MEDIUM,
                t.text_secondary,
            ))
        };
        chip.on_press(move |s: &mut State| s.issues.toggle_column(column))
    };
    let [a, b, c, d, e, f, g] = Column::all();
    let chips = col()
        .px(8.0)
        .pt(2.0)
        .pb(6.0)
        .gap(6.0)
        .role("group")
        .label(t!("list.display-properties"))
        .child(row().gap(6.0).children([a, b, c].map(chip)))
        .child(row().gap(6.0).children([d, e, f, g].map(chip)));
    let layout = |board: bool, name: &'static str| {
        let on = list.board == board;
        let chip = row().h(28.0).grow(1.0).center().radius(radius::CONTROL).role("button").checked(on).label(name);
        let chip = chip.key(format!("layout-{}", name.to_lowercase()));
        let chip = if on {
            t.button_rim(chip.fill(t.tertiary_selected)).child(label(name, MINI_MEDIUM, t.title))
        } else {
            chip.hover_fill(t.tertiary_hover).child(label(name, MINI_MEDIUM, t.text_secondary))
        };
        chip.on_press(move |s: &mut State| s.issues.board = board)
    };
    let layouts = row().px(8.0).py(4.0).gap(4.0).role("group").label(t!("list.layout"));
    let layouts = layouts.child(layout(false, t!("list.list"))).child(layout(true, t!("list.board")));
    opens_on("display-menu", "grouping")
        .label(t!("list.display"))
        .gutter(4.0)
        .min_width(260.0)
        .open_state(&list.display_menu, |s: &mut State| &mut s.issues.display_menu)
        .custom(layouts)
        .separator()
        .item(
            MenuItem::new(t!("list.grouping"))
                .key("grouping")
                .icon(&icons::VIEWS)
                .shortcut(group)
                .submenu_entries(grouping.collect())
                .submenu_gutter(5.0)
                .submenu_min_width(176.0),
        )
        .item(
            MenuItem::new(t!("list.sub-grouping"))
                .key("sub-grouping")
                .icon(&icons::VIEWS)
                .shortcut(within)
                .submenu_entries(sub_grouping)
                .submenu_gutter(5.0)
                .submenu_min_width(176.0),
        )
        .item(
            MenuItem::new(t!("list.ordering"))
                .key("ordering")
                .icon(&icons::DISPLAY)
                .shortcut(sort)
                .submenu_entries(ordering.collect())
                .submenu_gutter(5.0)
                .submenu_min_width(176.0),
        )
        .custom(row().h(32.0).px(8.0).center_y().child(reverse))
        .separator()
        .custom(row().h(32.0).px(8.0).center_y().child(closed))
        .custom(row().h(32.0).px(8.0).center_y().child(empty))
        .separator()
        .group_label(t!("list.display-properties"))
        .custom(chips)
}

fn rows(s: &State, t: &Rc<Theme>, title: &str, narrow: bool) -> El {
    let list = &s.issues;
    let total = list.order().count();
    let mut place = 0usize;
    let mut headers = Vec::new();
    let mut places = Vec::with_capacity(list.rows.len());
    for (at, row) in list.rows.iter().enumerate() {
        match row.content {
            Content::Group { .. } => {
                headers.push(at);
                places.push(None);
            }
            Content::Sub { .. } => places.push(None),
            Content::Issue(_) => {
                place = place.saturating_add(1);
                places.push(Some((place, Some(total))));
            }
        }
    }
    let selected = list.selected_row();
    let colors = Rc::clone(t);
    let rows = col()
        .key("issue-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            list.rows.len(),
            row_height(),
            |s: &State, at| s.issues.rows.get(at).map_or("", |row| row.key.as_str()).into(),
            move |s: &State, at| line(s, &colors, at, narrow),
        )
        .virtual_rows_version(list.revision)
        .virtual_row_heights(|s: &State, at| match s.issues.rows.get(at).map(|row| &row.content) {
            // A group starts a compartment: the gutter is above it.
            Some(Content::Group { .. }) => s.density.row() + GUTTER,
            _ => s.density.row(),
        })
        .virtual_sticky_headers(headers)
        .virtual_row_set_pos(move |at| places.get(at).copied().flatten())
        .reveal_selected(true)
        .virtual_selected_row(selected.as_deref());
    // One Tab stop: the arrows move inside.
    col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_margin(row_height())
        .focusable(true)
        .role("listbox")
        .label(t!("list.issues-of", title = title))
        .active_descendant(selected.unwrap_or_default())
        .on_focus_change(|s: &mut State, on, _: &mut Tx| {
            if !on {
                s.issues.keyboard = false;
            }
            if on {
                s.issues.focused();
            }
        })
        .on_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let plain = event.mods == Mods::default();
            if plain && matches!(&event.key, Key::Text(text) if text == "c") && s.may_compose() {
                s.open_compose(tx);
                return true;
            }
            let open = event.key == Key::Enter && plain;
            if open {
                s.open_selected(tx);
            }
            open || s.issues.key(event)
        })
        // Around the compartments, in the gutter: inside, the lines would cover it.
        .focus_ring(1.0, 1.0, t.accent)
        .child(rows)
}

/// The issue of the keyboard's line, in a compartment over the right of the list: Space shows and hides it.
fn peek(s: &State, t: &Theme, layer: &mut Vec<El>) {
    let list = &s.issues;
    let Some(issue) = list.peeked() else { return };
    let line = |mark: El, words: String| {
        row().h(28.0).gap(10.0).center_y().child(mark).child(label(words, UI, t.text).truncate())
    };
    let state = list.state(issue);
    let state = state.map(|state| line(state_icon(t, state.category, &state.color), state.name.clone()));
    let assignee = Trait::Assignee(issue.assignee.clone());
    let labels = issue.labels.iter().filter_map(|id| s.labels.get(id)).map(|label| crate::labels::chip(t, label));
    // ponytail: the first lines of the Markdown as they are typed; the editor's own rendering once a peek is edited in.
    let text: String = issue.description.as_deref().unwrap_or_default().chars().take(480).collect();
    // The page is what the sidebar leaves of the window.
    let page = crate::ui::page_width();
    let width = 360.0_f32.min(page - 2.0 * GUTTER);
    let panel = tile(t)
        .key("peek")
        .w(width)
        .px(20.0)
        .py(16.0)
        .gap(4.0)
        .fill(t.raised)
        .role("complementary")
        .label(t!("list.peek"))
        .child(label(issue.identifier.clone(), TAG, t.text_secondary))
        .child(label(issue.title.clone(), LARGE, t.title).wrap().mb(8.0))
        .children(state)
        .child(line(priority_icon(t, issue.priority), crate::issues::priority_name(issue.priority).to_owned()))
        .child(line(mark(t, list, &s.images, &assignee), list.name_of(&assignee)))
        .child(row().gap(6.0).wrap().py(4.0).children(labels))
        .children((!text.is_empty()).then(|| label(text, UI, t.text_secondary).wrap().max_lines(12).mt(8.0)))
        .child(label(t!("list.peek-help"), MINI, t.text_tertiary).mt(12.0));
    let origin = crate::ui::origin();
    layer.push(
        col()
            .key("peek-layer")
            .absolute(origin.0 + page - width - GUTTER - 8.0, origin.1 + 104.0)
            .child(t.raise_high(panel)),
    );
}

/// The name of a group. Those of projects, cycles and labels are the workspace's.
pub fn group_name(s: &State, of: &Trait) -> String {
    match of {
        Trait::Project(Some(id)) => {
            let project = s.projects.list.iter().flatten().find(|project| project.id == *id);
            project.map_or_else(|| t!("common.project").to_owned(), |project| project.name.clone())
        }
        Trait::Project(None) => t!("issue.no-project").to_owned(),
        Trait::Cycle(Some(id)) => {
            s.cycles.get(id).map_or_else(|| t!("issue.a-cycle").to_owned(), |cycle| cycle.title())
        }
        Trait::Cycle(None) => t!("issue.no-cycle").to_owned(),
        Trait::Label(Some(id)) => {
            s.labels.get(id).map_or_else(|| t!("issues.label").to_owned(), |label| label.name.clone())
        }
        Trait::Label(None) => t!("issues.no-label").to_owned(),
        _ => s.issues.name_of(of),
    }
}

fn line(s: &State, t: &Theme, at: usize, narrow: bool) -> El {
    let list = &s.issues;
    let round = radius::CARD;
    match list.rows.get(at).map(|row| &row.content) {
        Some(Content::Group { of, count }) => {
            let key = of.key();
            let folded = list.folded.contains(&key);
            let glyph = if folded { &icons::CHEVRON_RIGHT } else { &icons::CHEVRON_DOWN };
            let header = row()
                .h(row_height())
                .w_full()
                .pl(10.0)
                .pr(8.0)
                .gap(8.0)
                .center_y()
                .fill(t.base)
                // Each issue says its state, priority and assignee itself.
                .a11y_hidden()
                .child(icon(glyph, 14.0).color(t.text_tertiary))
                .child(mark(t, list, &s.images, of))
                .child(label(group_name(s, of), UI_SEMIBOLD, t.title).truncate())
                .child(label(count.to_string(), TAG, t.text_secondary))
                .child(spacer())
                // T folds it from the keyboard: Tab does not stop on what a reader is not told of.
                .focusable(false)
                .on_press(move |s: &mut State| s.issues.fold(&key));
            // The lid of the compartment: alone when nothing is under it.
            let alone = folded || *count == 0;
            let header = corners(header, if alone { [round; 4] } else { [round, round, 0.0, 0.0] });
            let header = if s.may_compose() {
                let of = of.clone();
                let add = icon_button(t, &icons::PLUS, t!("list.new-issue")).key(format!("add-{}", of.key()));
                let add = add.hover_fill(t.tertiary_hover).help(t!("list.new-issue"));
                header.child(add.on_press(move |s: &mut State, tx: &mut Tx| s.compose_in(&of, tx)))
            } else {
                header
            };
            // The gutter between two compartments, in the color of the lacquer: lines go under it once it sticks.
            col().w_full().pt(GUTTER).fill(t.chrome).child(header)
        }
        Some(Content::Sub { of, count }) => row()
            .h(row_height())
            .w_full()
            .pl(34.0)
            .gap(8.0)
            .center_y()
            .fill(t.base)
            .a11y_hidden()
            .child(mark(t, list, &s.images, of))
            .child(label(group_name(s, of), MINI_MEDIUM, t.text_secondary).truncate())
            .child(label(count.to_string(), TAG, t.text_tertiary)),
        Some(Content::Issue(issue)) => {
            // The first line with no group above it opens a compartment; the last of a group closes one.
            let last = !matches!(
                list.rows.get(at.saturating_add(1)).map(|row| &row.content),
                Some(Content::Issue(_) | Content::Sub { .. })
            );
            let (top, bottom) = (if at == 0 { round } else { 0.0 }, if last { round } else { 0.0 });
            let line = list.issue(*issue).map_or_else(el, |issue| issue_row(s, t, issue, narrow));
            corners(line.fill(t.base), [top, top, bottom, bottom])
        }
        None => el(),
    }
}

fn issue_row(s: &State, t: &Theme, issue: &Issue, narrow: bool) -> El {
    let list = &s.issues;
    let state = list.state(issue);
    let assignee = Trait::Assignee(issue.assignee.clone());
    let mut name = vec![issue.identifier.clone(), issue.title.clone()];
    name.extend(state.map(|state| state.name.clone()));
    name.push(priority_name(issue.priority).to_owned());
    name.push(list.name_of(&assignee));
    let due = issue.due_date.as_deref().map(day);
    name.extend(due.iter().map(|due| t!("list.due", due = due)));
    let held: Vec<_> = issue.labels.iter().filter_map(|id| s.labels.get(id)).collect();
    name.extend(held.iter().map(|label| t!("list.label-name", name = label.name)));
    let ci = crate::code::ci(t, issue.ci_status);
    name.extend(ci.map(|(words, _)| words.to_owned()));

    let is_selected = list.selected_row() == Some(crate::issues::row_key(&issue.id));
    let is_checked = list.checked.contains(&issue.id);
    name.extend(is_checked.then(|| t!("list.checked").to_owned()));
    let id = issue.id.clone();
    // For the pointer. From the keyboard it is `x`, and the line itself says that it is checked: a line of a listbox
    // holds no other control.
    let check = Checkbox::new(is_checked)
        .label(t!("list.select", id = issue.identifier))
        .hide_label()
        .on_toggle(move |s: &mut State| s.issues.toggle_check(&id))
        .build(&t.kit)
        .size(24.0, 24.0)
        .center()
        .mx(-4.0)
        .focusable(false)
        .a11y_hidden()
        .key(format!("check-{}", issue.id));
    // Shown on hover, and on every line once one is checked.
    let check = if list.checked.is_empty() { check.group_opacity(0.0, 1.0) } else { check };
    let line =
        row().h(row_height()).grow(1.0).min_w(0.0).px(8.0).gap(8.0).center_y().radius(radius::CONTROL).child(check);
    let mut line = line;
    let shows = |column| !list.hidden.contains(&column);
    if shows(Column::Priority) {
        line = line.child(priority_icon(t, issue.priority));
    }
    if !narrow && shows(Column::Id) {
        line = line.child(label(issue.identifier.clone(), TAG, t.text_secondary).min_w(60.0));
    }
    if let Some(state) = state.filter(|_| shows(Column::Status)) {
        line = line.child(state_icon(t, state.category, &state.color));
    }
    line = line.child(label(issue.title.clone(), UI_MEDIUM, t.text).truncate().grow(1.0).min_w(0.0));
    if !narrow && shows(Column::Labels) {
        // Three at most: the title keeps the room.
        for label in held.iter().take(3) {
            line = line.child(crate::labels::chip(t, label).max_w(140.0).a11y_hidden());
        }
        if held.len() > 3 {
            line = line.child(label(format!("+{}", held.len().saturating_sub(3)), MINI, t.text_secondary));
        }
    }
    if let Some((_, color)) = ci {
        // Said in the line's name; the dot repeats it.
        line = line.child(el().key(format!("ci-{}", issue.id)).size(8.0, 8.0).radius(4.0).fill(color).a11y_hidden());
    }
    if let Some(due) = due.filter(|_| !narrow && shows(Column::DueDate)) {
        line = line.child(label(due, MINI, t.text_secondary));
    }
    if issue.assignee.is_some() && shows(Column::Assignee) {
        line = line.child(mark(t, list, &s.images, &assignee));
    }
    if let Some(created) = issue.created_at.get(..10).filter(|_| !narrow && shows(Column::Created)) {
        line = line.child(label(day(created), MINI, t.text_secondary).w(84.0).align(rune::Align::End));
    }
    let line = if is_checked {
        line.fill(t.accent_tint)
    } else if is_selected && list.keyboard {
        // The keyboard's line shows only once the keyboard moves in the list, not after a click.
        line.fill(t.translucent_strong)
    } else {
        line.hover_fill(t.translucent)
    };
    // Without `href`: in the browser it would be read as a link, and no more as a line of the list.
    let id = issue.id.clone();
    // The light is 8px in from each side, as in Linear.
    row()
        .h(row_height())
        .w_full()
        .px(8.0)
        .hover_group()
        .role("option")
        .checked(is_selected)
        .label(name.join(", "))
        .child(line)
        .focusable(false)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.issues.select(&id);
            s.open_selected(tx);
        })
}

/// Under the list while issues are checked: changes them all at once.
fn bulk_bar(s: &State, t: &Theme, layer: &mut Vec<El>) -> El {
    let list = &s.issues;
    let set = |change: IssueChange| move |s: &mut State| s.change_checked(&change);
    let clear = icon_button(t, &icons::CLOSE, t!("list.uncheck-all"))
        .help(t!("list.uncheck-all-help"))
        .key("bulk-clear")
        .hover_fill(t.tertiary_hover);
    let mut bar = row()
        .key("bulk-bar")
        .h(40.0)
        .pl(12.0)
        .pr(6.0)
        .gap(4.0)
        .center_y()
        .radius(radius::FLOATING)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("toolbar")
        .label(t!("list.change-checked"))
        .child(label(tn!("list.selected", list.checked.len()), MINI_MEDIUM, t.text).live_region(LiveRegion::Polite))
        .child(clear.on_press(|s: &mut State| s.issues.checked.clear()))
        .child(el().w(HAIRLINE).h(20.0).mx(4.0).fill(t.border_solid));
    // States belong to a team: offered when the checked issues are all of one.
    let mut teams = list.checked_issues().map(|issue| issue.team.as_str());
    if let Some(team) = teams.next().filter(|team| teams.all(|other| other == *team)) {
        let menu = crate::ui::menu("bulk-state")
            .label(t!("common.status"))
            .gutter(4.0)
            .min_width(176.0)
            .open_state(&list.bulk_state_menu, |s: &mut State| &mut s.issues.bulk_state_menu);
        let menu = list.states_of(team).iter().fold(menu, |menu, state| {
            let change = IssueChange { state: Some(state.id.clone()), ..IssueChange::default() };
            let item = MenuItem::new(state.name.clone()).key(format!("bulk-state-{}", state.id));
            menu.item(item.lead(state_icon(t, state.category, &state.color)).on_select(set(change)))
        });
        let trigger = icon_small_button(t, &icons::STATE_STARTED, t!("common.status"), Tone::Ghost);
        bar = bar.child(menu.trigger(trigger).build(&t.kit, layer));
    }
    let menu = crate::ui::menu("bulk-priority")
        .label(t!("common.priority"))
        .gutter(4.0)
        .min_width(176.0)
        .open_state(&list.bulk_priority_menu, |s: &mut State| &mut s.issues.bulk_priority_menu);
    let priorities = [Priority::None, Priority::Urgent, Priority::High, Priority::Medium, Priority::Low];
    let menu = priorities.into_iter().fold(menu, |menu, priority| {
        let change = IssueChange { priority: Some(priority), ..IssueChange::default() };
        let item = MenuItem::new(priority_name(priority)).key(format!("bulk-priority-{}", priority_key(priority)));
        menu.item(item.lead(priority_icon(t, priority)).on_select(set(change)))
    });
    let trigger = icon_small_button(t, &icons::PRIORITY_HIGH, t!("common.priority"), Tone::Ghost);
    bar = bar.child(menu.trigger(trigger).build(&t.kit, layer));
    let menu = crate::ui::menu("bulk-assignee")
        .label(t!("common.assignee"))
        .gutter(4.0)
        .min_width(200.0)
        .open_state(&list.bulk_assignee_menu, |s: &mut State| &mut s.issues.bulk_assignee_menu);
    let people = list.people().into_iter().filter(|person| list.assignable(person));
    let members = std::iter::once(None).chain(people.map(|person| Some(person.id.clone())));
    let menu = members.fold(menu, |menu, member| {
        let of = Trait::Assignee(member.clone());
        let item = MenuItem::new(list.name_of(&of)).key(format!("bulk-{}", of.key()));
        let change = IssueChange { assignee: Some(member), ..IssueChange::default() };
        menu.item(item.lead(mark(t, list, &s.images, &of)).on_select(set(change)))
    });
    let trigger = icon_small_button(t, &icons::PROFILE, t!("common.assignee"), Tone::Ghost);
    bar = bar.child(menu.trigger(trigger).build(&t.kit, layer));
    row().w_full().center().py(12.0).child(t.raise_high(bar))
}

/// `2026-12-31` → `Dec 31, 2026`.
pub fn day(date: &str) -> String {
    let months = [
        t!("list.month-1"),
        t!("list.month-2"),
        t!("list.month-3"),
        t!("list.month-4"),
        t!("list.month-5"),
        t!("list.month-6"),
        t!("list.month-7"),
        t!("list.month-8"),
        t!("list.month-9"),
        t!("list.month-10"),
        t!("list.month-11"),
        t!("list.month-12"),
    ];
    let mut parts = date.split('-').map(str::parse::<usize>);
    let (Some(Ok(year)), Some(Ok(month)), Some(Ok(day))) = (parts.next(), parts.next(), parts.next()) else {
        return date.to_owned();
    };
    let month = month.checked_sub(1).and_then(|at| months.get(at));
    month.map_or_else(|| date.to_owned(), |month| t!("list.day", month = month, day = day, year = year))
}

/// The day and month of `2026-12-21`, without the year.
pub fn short_day(date: &str) -> String {
    let mut parts = date.split('-').skip(1).map(str::parse::<usize>);
    let (Some(Ok(month)), Some(Ok(day))) = (parts.next(), parts.next()) else { return date.to_owned() };
    let months = [
        t!("list.month-1"),
        t!("list.month-2"),
        t!("list.month-3"),
        t!("list.month-4"),
        t!("list.month-5"),
        t!("list.month-6"),
        t!("list.month-7"),
        t!("list.month-8"),
        t!("list.month-9"),
        t!("list.month-10"),
        t!("list.month-11"),
        t!("list.month-12"),
    ];
    let month = month.checked_sub(1).and_then(|at| months.get(at));
    month.map_or_else(|| date.to_owned(), |month| t!("list.short-day", month = month, day = day))
}

/// The small drawing that goes with a group, a filter or an issue. Its name is always written beside it.
pub fn mark(t: &Theme, list: &Issues, images: &Images, of: &Trait) -> El {
    match of {
        Trait::State { category, color, .. } => state_icon(t, *category, color),
        Trait::Priority(priority) => priority_icon(t, *priority),
        Trait::Assignee(Some(member)) => {
            let photo = list.person(member).and_then(|person| images.get(person.avatar.as_deref()?));
            small_photo(&list.person_name(Some(member)), photo)
        }
        Trait::Assignee(None) => icon(&icons::NOBODY, 18.0).color(t.text_secondary).a11y_hidden(),
        Trait::Ci(status) => {
            let color = crate::code::ci(t, *status).map_or(t.border_solid, |(_, color)| color);
            row().size(16.0, 16.0).center().child(el().size(8.0, 8.0).radius(4.0).fill(color)).a11y_hidden()
        }
        Trait::Project(_) => icon(&icons::PROJECTS, 16.0).color(t.text_secondary).a11y_hidden(),
        Trait::Cycle(_) => icon(&icons::CYCLE, 16.0).color(t.text_secondary).a11y_hidden(),
        Trait::Label(_) => {
            row().size(16.0, 16.0).center().child(el().size(8.0, 8.0).radius(4.0).fill(t.text_tertiary)).a11y_hidden()
        }
    }
}

pub fn state_icon(t: &Theme, category: StateCategory, color: &str) -> El {
    let glyph: &'static Icon = match category {
        StateCategory::Backlog => &icons::STATE_BACKLOG,
        StateCategory::Unstarted => &icons::STATE_UNSTARTED,
        StateCategory::Started => &icons::STATE_STARTED,
        StateCategory::Completed => &icons::STATE_COMPLETED,
        StateCategory::Canceled => &icons::STATE_CANCELED,
    };
    let color = color.strip_prefix('#').and_then(|hex| u32::from_str_radix(hex, 16).ok());
    icon(glyph, 16.0).color(t.ink(Color::srgb(color.unwrap_or(hue::IDLE)))).a11y_hidden()
}

pub fn priority_icon(t: &Theme, priority: Priority) -> El {
    let (glyph, color): (&'static Icon, Color) = match priority {
        Priority::None => (&icons::PRIORITY_NONE, t.text_secondary),
        Priority::Urgent => (&icons::PRIORITY_URGENT, t.ink(Color::srgb(hue::URGENT))),
        Priority::High => (&icons::PRIORITY_HIGH, t.ink(Color::srgb(hue::HIGH))),
        Priority::Medium => (&icons::PRIORITY_MEDIUM, t.ink(Color::srgb(hue::MEDIUM))),
        Priority::Low => (&icons::PRIORITY_LOW, t.ink(Color::srgb(hue::LOW))),
    };
    icon(glyph, 16.0).color(color).a11y_hidden()
}

#[cfg(test)]
mod tests {
    use super::day;

    #[test]
    fn days_are_short() {
        assert_eq!(day("2026-12-31"), "Dec 31, 2026");
        assert_eq!(day("2027-01-02"), "Jan 2, 2027");
        assert_eq!(day("2027-13-02"), "2027-13-02");
    }
}
