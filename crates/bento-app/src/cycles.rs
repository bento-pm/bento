//! Cycles, in the style of Linear: the weeks a team works in, one after the other, planned ahead by the server.
//! The list shows the one that runs, those to come and those over; a cycle's page lists its issues. When a cycle
//! ends, the server hands its unfinished issues to the next one.

use std::collections::HashMap;

use bento_api::{Cycle, CycleChange, CycleSettings, CycleState, Team, TeamCycles, rules};
use rune::{
    Autofill, Color, El, HasPopup, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, spacer, text_input,
};
use rune_kit::{Menu, MenuItem, MenuState};

use crate::client::{Body, Failure};
use crate::icons;
use crate::list::day;
use crate::route::Route;
use crate::state::{State, request};
use crate::theme::{HAIRLINE, MINI, MINI_MEDIUM, SECTION, Theme, UI, UI_MEDIUM, hue, radius};
use crate::ui::{Tone, button, chevron, empty_state, icon_button, label, link, notice, opens_on, small_button};

pub const LIST: &str = "cycles-list";
const NAME: &str = "cycle-name";

#[derive(Default)]
pub struct Cycles {
    /// By id of team, once read.
    teams: HashMap<String, TeamCycles>,
    pub error: Option<String>,
    pub settings: Option<SettingsForm>,
    /// The name being typed on a cycle's page, and the id of that cycle.
    pub name: TextEdit,
    named: Option<String>,
    weeks_menu: MenuState,
    cooldown_menu: MenuState,
    day_menu: MenuState,
    upcoming_menu: MenuState,
}

pub struct SettingsForm {
    team: String,
    pub settings: CycleSettings,
    /// Whether the team works in cycles now: the dialog can turn them off.
    on: bool,
    sending: bool,
    error: Option<String>,
}

impl Cycles {
    pub fn of(&self, team: &str) -> Option<&TeamCycles> {
        self.teams.get(team)
    }

    /// Any known cycle, by its id.
    pub fn get(&self, id: &str) -> Option<&Cycle> {
        self.teams.values().flat_map(|team| &team.cycles).find(|cycle| cycle.id == id)
    }

    /// Those an issue can go in: the one that runs, then those to come.
    pub fn open_of(&self, team: &str) -> impl Iterator<Item = &Cycle> {
        self.of(team).into_iter().flat_map(|known| &known.cycles).filter(|c| c.state != CycleState::Past)
    }
}

/// `Dec 21 – Jan 3`.
pub fn dates(cycle: &Cycle) -> String {
    format!("{} – {}", day(&cycle.starts_on), day(&cycle.ends_on))
}

pub fn days_left(n: u32) -> String {
    if n == 1 {
        t!("cycles.last-day").to_owned()
    } else {
        tn!("cycles.days-left", usize::try_from(n).unwrap_or(usize::MAX))
    }
}

fn weeks(n: u8) -> String {
    match n {
        0 => t!("cycles.no-cooldown").to_owned(),
        n => tn!("cycles.weeks", usize::from(n)),
    }
}

/// The round mark of a cycle: full when over, half when it runs, empty when to come.
pub fn mark(t: &Theme, state: CycleState) -> El {
    let ink = match state {
        CycleState::Current => t.started,
        CycleState::Upcoming => t.text_secondary,
        CycleState::Past => Color::srgb(hue::DONE),
    };
    icon(&icons::CYCLE, 16.0).color(ink).a11y_hidden()
}

/// Done, then under way, out of what it holds.
fn bar(t: &Theme, cycle: &Cycle, width: f32) -> El {
    let p = cycle.progress;
    let part = |n: u32| if p.issues == 0 { 0.0 } else { width * n as f32 / p.issues as f32 };
    row()
        .w(width)
        .h(4.0)
        .radius(2.0)
        .fill(t.translucent_strong)
        .clip_rounded(2.0)
        .child(el().w(part(p.completed)).h(4.0).fill(Color::srgb(hue::DONE)))
        .child(el().w(part(p.started)).h(4.0).fill(t.started))
        .a11y_hidden()
}

fn scope(n: u32) -> String {
    tn!("cycles.issues", usize::try_from(n).unwrap_or(usize::MAX))
}

impl State {
    /// The team of the cycles in sight.
    pub fn cycles_team(&self) -> Option<&Team> {
        let key = match &self.route {
            Route::Cycles { key, .. } | Route::Cycle { key, .. } => key,
            _ => return None,
        };
        self.teams.list.iter().flatten().find(|team| team.key == *key)
    }

    /// The cycle whose page is open, once its team's cycles are read.
    pub fn open_cycle(&self) -> Option<&Cycle> {
        let Route::Cycle { number, .. } = &self.route else { return None };
        let team = self.cycles_team()?;
        self.cycles.of(&team.id)?.cycles.iter().find(|cycle| cycle.number == *number)
    }

    pub fn cycles_route(&self, team: &Team) -> Option<Route> {
        let workspace = self.account()?.current()?.url_key.clone();
        Some(Route::Cycles { workspace, key: team.key.clone() })
    }

    pub fn cycle_route(&self, cycle: &Cycle) -> Option<Route> {
        let workspace = self.account()?.current()?.url_key.clone();
        let team = self.teams.list.iter().flatten().find(|team| team.id == cycle.team)?;
        Some(Route::Cycle { workspace, key: team.key.clone(), number: cycle.number })
    }

    /// Whether they can plan the cycles of a team: its members and the admins, not the guests.
    pub fn may_plan_cycles(&self, team: &Team) -> bool {
        let Some(workspace) = self.account().and_then(|account| account.current()) else { return false };
        !workspace.is_guest() && (team.joined || workspace.is_admin())
    }

    fn may_name_cycles(&self) -> bool {
        self.account().and_then(|account| account.current()).is_some_and(|w| !w.is_guest())
    }

    pub fn load_cycles(&mut self, team: &str) {
        let Some(workspace) = self.workspace_path() else { return };
        let id = team.to_owned();
        self.get(
            &format!("{workspace}/teams/{id}/cycles"),
            move |s, read: Result<TeamCycles, Failure>, tx| match read {
                Ok(read) => {
                    s.cycles.error = None;
                    s.take_cycles(&id, read, tx);
                }
                Err(failure) => s.cycles.error = Some(failure.message),
            },
        );
    }

    /// Loads them the first time they are needed, as when a menu of cycles opens.
    pub fn know_cycles(&mut self, team: &str) {
        if self.cycles.of(team).is_none() {
            self.load_cycles(team);
        }
    }

    /// Only once known: what nobody looks at is read when it is looked at.
    pub fn hear_cycles(&mut self, team: &str) {
        if self.cycles.of(team).is_some() {
            self.load_cycles(team);
        }
    }

    fn take_cycles(&mut self, team: &str, read: TeamCycles, tx: &mut Tx) {
        if let Some(known) = self.teams.list.iter_mut().flatten().find(|known| known.id == team) {
            known.cycles = read.settings.is_some();
        }
        let first = self.cycles.teams.insert(team.to_owned(), read).is_none();
        if matches!(self.route, Route::Cycle { .. }) && self.cycles_team().is_some_and(|known| known.id == team) {
            // The page waited for them to know which cycle the number is.
            if first {
                self.open_issues(tx);
            }
            self.fill_cycle_name();
        }
    }

    /// The name on the page follows the cycle, unless they are typing one.
    pub fn fill_cycle_name(&mut self) {
        let Some(cycle) = self.open_cycle() else { return };
        let (id, name) = (cycle.id.clone(), cycle.name.clone().unwrap_or_default());
        if self.cycles.named.as_ref() != Some(&id) || self.cycles.name.text != name {
            self.cycles.named = Some(id);
            self.cycles.name = TextEdit::new(name);
        }
    }

    fn rename_cycle(&mut self) {
        let Some(cycle) = self.open_cycle() else { return };
        let name = self.cycles.name.text.trim().to_owned();
        if cycle.name.as_deref().unwrap_or_default() == name {
            return;
        }
        if !name.is_empty() && !rules::valid_title(&name) {
            return self.fail(rules::TITLE_INVALID);
        }
        let (Some(workspace), id) = (self.workspace_path(), cycle.id.clone()) else { return };
        let team = cycle.team.clone();
        let change = CycleChange { name: Some(name).filter(|name| !name.is_empty()) };
        let sent = request("PATCH", &format!("{workspace}/cycles/{id}"), Body::json(&change));
        self.change(sent, move |s, saved: Result<TeamCycles, Failure>, tx| match saved {
            Ok(read) => s.take_cycles(&team, read, tx),
            Err(failure) => s.fail(failure.message),
        });
    }

    pub fn open_cycle_settings(&mut self, _: &mut Tx) {
        let Some(team) = self.cycles_team().map(|team| team.id.clone()) else { return };
        let known = self.cycles.of(&team).and_then(|known| known.settings);
        self.cycles.settings = Some(SettingsForm {
            team,
            settings: known.unwrap_or_default(),
            on: known.is_some(),
            sending: false,
            error: None,
        });
    }

    /// Saves the settings, or turns cycles off; the cycles to come move, the one that runs stays.
    fn save_cycle_settings(&mut self, on: bool) {
        let (Some(workspace), Some(form)) = (self.workspace_path(), self.cycles.settings.as_mut()) else { return };
        form.sending = true;
        form.error = None;
        let team = form.team.clone();
        let settings = on.then_some(form.settings);
        let sent = request("PUT", &format!("{workspace}/teams/{team}/cycles"), Body::json(&settings));
        self.change(sent, move |s, saved: Result<TeamCycles, Failure>, tx| match saved {
            Ok(read) => {
                s.cycles.settings = None;
                s.done(if on { t!("cycles.saved") } else { t!("cycles.turned-off") });
                s.take_cycles(&team, read, tx);
            }
            Err(failure) => {
                if let Some(form) = s.cycles.settings.as_mut() {
                    form.sending = false;
                    form.error = Some(failure.message);
                }
            }
        });
    }
}

fn line(t: &Theme, key: &str) -> El {
    el().key(key.to_owned()).h(HAIRLINE).fill(t.border)
}

fn failed(t: &Theme, error: &str) -> El {
    let words = label(error.to_owned(), UI, t.danger_text).wrap().role("alert");
    let again = small_button(t, t!("cycles.try-again"), Tone::Secondary).key("cycles-retry").on_press(
        |s: &mut State, _: &mut Tx| {
            if let Some(team) = s.cycles_team().map(|team| team.id.clone()) {
                s.load_cycles(&team);
            }
        },
    );
    col().grow(1.0).center().gap(12.0).px(16.0).child(words).child(again)
}

/// The team's name, which leads to its issues, then `Cycles`.
fn crumbs(s: &State, t: &Theme, team: &Team, here: bool) -> El {
    let to = s
        .account()
        .and_then(|account| account.current())
        .map(|workspace| Route::TeamIssues { workspace: workspace.url_key.clone(), key: team.key.clone() });
    let team_name = label(team.name.clone(), UI_MEDIUM, t.text_secondary).key("cycles-crumb-team").py(2.5);
    let team_name = match to {
        Some(to) => link(team_name, to),
        None => team_name,
    };
    let cycles = if here {
        label(t!("cycles.cycles"), UI_MEDIUM, t.text).role("heading").level(1)
    } else {
        let cycles = label(t!("cycles.cycles"), UI_MEDIUM, t.text_secondary).key("cycles-crumb").py(2.5);
        match s.cycles_route(team) {
            Some(to) => link(cycles, to),
            None => cycles,
        }
    };
    row().gap(8.0).center_y().min_w(0.0).child(team_name).child(chevron(t)).child(cycles)
}

/// The list of a team's cycles.
pub fn list(s: &State, t: &Theme, narrow: bool, layer: &mut Vec<El>) -> El {
    let Some(team) = s.cycles_team() else {
        return col()
            .key("cycles")
            .grow(1.0)
            .center()
            .child(label(t!("common.loading"), UI, t.text_secondary).role("status"));
    };
    let mut header = row()
        .key("cycles-header")
        .h(44.0)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .child(crumbs(s, t, team, true))
        .child(spacer());
    let known = s.cycles.of(&team.id);
    let planner = s.may_plan_cycles(team);
    if planner && known.is_some_and(|known| known.settings.is_some()) {
        let settings = icon_button(t, &icons::SETTINGS, t!("cycles.settings")).hover_fill(t.tertiary_hover);
        let settings = settings.key("cycles-settings").help(t!("cycles.settings")).has_popup(HasPopup::Dialog);
        header = header.child(settings.on_press(State::open_cycle_settings));
    }
    let mut view = col().key("cycles").child(header).child(line(t, "cycles-line"));
    if let Some(message) = &s.notice {
        view = view.child(col().px(16.0).pt(16.0).child(notice(t, message)));
    }
    let enable = || {
        planner.then(|| {
            small_button(t, t!("cycles.enable"), Tone::Primary)
                .key("cycles-enable")
                .has_popup(HasPopup::Dialog)
                .on_press(State::open_cycle_settings)
        })
    };
    let body = match known {
        _ if s.cycles.error.is_some() => failed(t, s.cycles.error.as_deref().unwrap_or_default()),
        None => col().grow(1.0).center().child(label(t!("cycles.loading"), UI, t.text_secondary).role("status")),
        Some(known) if known.cycles.is_empty() => {
            empty_state(t, &icons::CYCLE, t!("cycles.off-title"), t!("cycles.off-text"), enable())
        }
        Some(known) => {
            let mut sections = col().key(LIST).w_full().max_w(960.0).px(24.0).py(24.0).gap(8.0);
            if known.settings.is_none() {
                let off = row()
                    .key("cycles-off")
                    .w_full()
                    .gap(12.0)
                    .px(16.0)
                    .py(12.0)
                    .radius(radius::FLOATING)
                    .center_y()
                    .fill(t.card)
                    .border(HAIRLINE, t.border_solid)
                    .child(label(t!("cycles.off-banner"), UI, t.text_secondary).grow(1.0).wrap());
                sections = sections.child(match enable() {
                    Some(enable) => off.child(enable),
                    None => off,
                });
            }
            let of = |state| known.cycles.iter().filter(move |cycle| cycle.state == state);
            if let Some(current) = of(CycleState::Current).next() {
                sections =
                    sections.child(section(t, t!("cycles.current"), true)).child(current_card(s, t, current, narrow));
            }
            let upcoming: Vec<&Cycle> = of(CycleState::Upcoming).collect();
            if !upcoming.is_empty() {
                sections =
                    sections.child(section(t, t!("cycles.upcoming"), false)).child(rows(s, t, &upcoming, narrow));
            }
            let mut past: Vec<&Cycle> = of(CycleState::Past).collect();
            past.reverse();
            if !past.is_empty() {
                sections = sections.child(section(t, t!("cycles.past"), false)).child(rows(s, t, &past, narrow));
            }
            col().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).items_center().child(sections)
        }
    };
    settings_dialog(s, t, team, layer);
    view.child(body)
}

fn section(t: &Theme, name: &str, first: bool) -> El {
    label(name, MINI_MEDIUM, t.text_secondary).role("heading").level(2).mt(if first { 0.0 } else { 20.0 }).mb(4.0)
}

/// What it holds, started and done, in numbers.
fn counts(t: &Theme, cycle: &Cycle) -> El {
    let p = cycle.progress;
    let figure = |name: &str, n: u32, mark: Option<Color>| {
        let mark = mark.map(|color| el().size(8.0, 8.0).radius(4.0).fill(color).a11y_hidden());
        let name = row().gap(6.0).center_y().children(mark).child(label(name.to_owned(), MINI, t.text_tertiary));
        col().gap(2.0).child(name).child(label(n.to_string(), SECTION.features("'tnum' 1"), t.text))
    };
    row()
        .gap(32.0)
        .child(figure(t!("cycles.scope"), p.issues, None))
        .child(figure(t!("cycles.started"), p.started, Some(t.started)))
        .child(figure(t!("cycles.completed"), p.completed, Some(Color::srgb(hue::DONE))))
}

/// The cycle that runs, larger: how far it is and how long it has left.
fn current_card(s: &State, t: &Theme, cycle: &Cycle, narrow: bool) -> El {
    let percent = cycle.progress.percent();
    let title = row()
        .gap(10.0)
        .center_y()
        .child(mark(t, cycle.state))
        .child(label(cycle.title(), UI_MEDIUM, t.title))
        .child(label(dates(cycle), UI, t.text_secondary).truncate().shrink())
        .child(spacer())
        .child(pill(t, &days_left(cycle.days_left), Color::srgb(hue::STARTED)).key("cycle-days-left"));
    let progress = row().gap(12.0).center_y().child(bar(t, cycle, if narrow { 160.0 } else { 360.0 })).child(label(
        t!("cycles.percent-done", percent = percent),
        MINI.features("'tnum' 1"),
        t.text_secondary,
    ));
    let card = col()
        .key(format!("cycle-{}", cycle.id))
        .w_full()
        .gap(16.0)
        .px(16.0)
        .py(16.0)
        .radius(10.0)
        .fill(t.card)
        .border(HAIRLINE, t.border_solid)
        .hover_border(t.border_solid_hover)
        .child(title)
        .child(progress)
        .child(counts(t, cycle));
    let p = cycle.progress;
    let words = t!(
        "cycles.current-label",
        title = cycle.title(),
        dates = dates(cycle),
        left = days_left(cycle.days_left),
        percent = percent,
        scope = p.issues,
        started = p.started,
        completed = p.completed,
    );
    match s.cycle_route(cycle) {
        Some(to) => link(card.label(words), to),
        None => card,
    }
}

fn pill(t: &Theme, words: &str, ink: Color) -> El {
    row().h(20.0).px(8.0).center_y().radius(10.0).fill(ink.alpha(0.14)).child(label(
        words.to_owned(),
        MINI_MEDIUM,
        t.text,
    ))
}

/// Cycles to come or over, one line each, in a frame.
fn rows(s: &State, t: &Theme, cycles: &[&Cycle], narrow: bool) -> El {
    let frame =
        col().w_full().radius(radius::CARD).clip_rounded(radius::CARD).border(HAIRLINE, t.border_solid).role("list");
    cycles.iter().enumerate().fold(frame, |frame, (at, cycle)| {
        let frame = if at == 0 { frame } else { frame.child(el().h(HAIRLINE).fill(t.border)) };
        frame.child(col().w_full().role("listitem").child(cycle_row(s, t, cycle, narrow)))
    })
}

fn cycle_row(s: &State, t: &Theme, cycle: &Cycle, narrow: bool) -> El {
    let percent = cycle.progress.percent();
    let mut name = row().min_w(0.0).gap(10.0).center_y().child(mark(t, cycle.state)).child(label(
        t!("cycles.cycle-number", number = cycle.number),
        UI_MEDIUM,
        t.text,
    ));
    if let Some(given) = &cycle.name {
        name = name.child(label(given.clone(), UI, t.text_secondary).truncate().shrink());
    }
    let mut line = row().h(44.0).px(16.0).gap(16.0).center_y().hover_fill(t.translucent);
    let when = label(dates(cycle), MINI, t.text_secondary).truncate();
    // A phone has room for the dates under the name only.
    line = if crate::ui::compact() {
        line.h(56.0).child(col().grow(1.0).min_w(0.0).gap(2.0).child(name).child(when))
    } else {
        line.child(name.grow(1.0)).child(when.w(180.0))
    };
    if !narrow {
        let moved = if cycle.moved > 0 {
            tn!("cycles.moved", usize::try_from(cycle.moved).unwrap_or(usize::MAX))
        } else {
            String::new()
        };
        line = line
            .child(label(moved, MINI, t.text_tertiary).w(72.0).key(format!("cycle-moved-{}", cycle.number)))
            .child(label(scope(cycle.progress.issues), MINI.features("'tnum' 1"), t.text_secondary).w(64.0));
    }
    let line = line.child(row().w(92.0).gap(8.0).center_y().child(bar(t, cycle, 48.0)).child(label(
        format!("{percent}%"),
        MINI.features("'tnum' 1"),
        t.text_secondary,
    )));
    let (title, dates, scope) = (cycle.title(), dates(cycle), scope(cycle.progress.issues));
    let words = if cycle.moved > 0 && !narrow {
        tn!(
            "cycles.row-label-moved",
            usize::try_from(cycle.moved).unwrap_or(usize::MAX),
            title = title,
            dates = dates,
            scope = scope,
            percent = percent
        )
    } else {
        t!("cycles.row-label", title = title, dates = dates, scope = scope, percent = percent)
    };
    let line = line.key(format!("cycle-{}", cycle.id)).label(words);
    match s.cycle_route(cycle) {
        Some(to) => link(line, to),
        None => line,
    }
}

/// Above the issues of a cycle: where it is, its name, how far it is.
pub fn issues_header(s: &State, t: &Theme, narrow: bool) -> Option<El> {
    let team = s.cycles_team()?;
    let cycle = s.open_cycle()?;
    // As wide as what it shows, give or take: an input does not grow with its text.
    let shown =
        s.cycles.name.text.chars().count().max(t!("cycles.cycle-number", number = cycle.number).chars().count());
    let width = (shown as f32 * 7.4 + 16.0).clamp(80.0, 320.0);
    let title = if s.may_name_cycles() {
        text_input(&s.cycles.name, UI_MEDIUM)
            .single_line()
            .key(NAME)
            .label(t!("cycles.cycle-name"))
            .w(width)
            .h(28.0)
            .align_y(rune::Align::Center)
            .px(6.0)
            .radius(radius::CONTROL)
            .hover_fill(t.tertiary_hover)
            .max_len(255)
            .autofill(Autofill::Off)
            .color(t.text)
            .caret_color(t.text)
            .placeholder(t!("cycles.cycle-number", number = cycle.number), t.text)
            .on_edit(|s: &mut State| &mut s.cycles.name)
            .on_submit(|s: &mut State, _: &mut Tx| s.rename_cycle())
            .on_focus_change(|s: &mut State, on, _: &mut Tx| {
                if !on {
                    s.rename_cycle();
                }
            })
    } else {
        label(cycle.title(), UI_MEDIUM, t.text).truncate()
    };
    let mut header = row()
        .key("cycle-header")
        .h(44.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(crumbs(s, t, team, false))
        .child(chevron(t))
        .child(mark(t, cycle.state))
        .child(title.role("heading").level(1));
    if !narrow {
        header = header.child(label(dates(cycle), MINI, t.text_secondary));
    }
    header = header.child(spacer());
    if !narrow {
        header = header.children(crate::drafts::button(s, t, crate::drafts::Place::Cycle));
    }
    // A phone keeps the name: how far the cycle is shows in the list of cycles.
    if crate::ui::compact() {
        return Some(header);
    }
    match cycle.state {
        CycleState::Current => header = header.child(pill(t, &days_left(cycle.days_left), Color::srgb(hue::STARTED))),
        CycleState::Upcoming => header = header.child(pill(t, t!("cycles.upcoming"), t.text_secondary)),
        CycleState::Past if cycle.moved > 0 => {
            header = header.child(pill(
                t,
                &tn!("cycles.moved-on", usize::try_from(cycle.moved).unwrap_or(usize::MAX)),
                Color::srgb(hue::DONE),
            ))
        }
        CycleState::Past => header = header.child(pill(t, t!("cycles.completed"), Color::srgb(hue::DONE))),
    }
    let percent = cycle.progress.percent();
    let progress = row().gap(8.0).center_y().child(bar(t, cycle, 64.0)).child(label(
        format!("{percent}%"),
        MINI.features("'tnum' 1"),
        t.text_secondary,
    ));
    Some(header.child(progress.label(t!("cycles.percent-done", percent = percent))))
}

fn choice_menu(
    key: &str,
    name: &str,
    current: String,
    state: &MenuState,
    access: fn(&mut State) -> &mut MenuState,
) -> Menu {
    opens_on(key, current).label(name).gutter(4.0).min_width(160.0).open_state(state, access)
}

fn choice(t: &Theme, words: String, key: &str) -> El {
    row()
        .key(key.to_owned())
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(radius::CONTROL)
        .border(HAIRLINE, t.border_solid)
        .hover_fill(t.tertiary_hover)
        .hover_border(t.border_solid_hover)
        .focus_ring(1.0, -1.0, t.accent)
        .child(label(words, MINI_MEDIUM, t.text))
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(t.text_secondary).a11y_hidden())
}

/// One setting of the dialog, as a menu of the values it takes. Plain function pointers: one copy of the code
/// for the four.
struct Pick {
    key: &'static str,
    name: &'static str,
    values: &'static [u8],
    field: fn(&mut CycleSettings) -> &mut u8,
    state: fn(&mut State) -> &mut MenuState,
    words: fn(u8) -> String,
}

fn day_name(n: u8) -> String {
    let name = match n {
        0 => t!("cycles.monday"),
        1 => t!("cycles.tuesday"),
        2 => t!("cycles.wednesday"),
        3 => t!("cycles.thursday"),
        4 => t!("cycles.friday"),
        5 => t!("cycles.saturday"),
        6 => t!("cycles.sunday"),
        _ => "",
    };
    name.to_owned()
}

fn pick(t: &Theme, p: &Pick, current: u8, shown: &MenuState, menus: &mut Vec<El>) -> El {
    let menu = choice_menu(p.key, p.name, format!("{}-{current}", p.key), shown, p.state);
    let menu = p.values.iter().fold(menu, |menu, &n| {
        let field = p.field;
        let item = MenuItem::new((p.words)(n)).key(format!("{}-{n}", p.key)).checked(current == n);
        menu.item(item.on_select(move |s: &mut State| {
            if let Some(form) = s.cycles.settings.as_mut() {
                *field(&mut form.settings) = n;
            }
        }))
    });
    menu.trigger(choice(t, (p.words)(current), &format!("{}-button", p.key))).build(&t.kit, menus)
}

/// How long cycles are, the weeks between them, the day they start, and how many are planned.
fn settings_dialog(s: &State, t: &Theme, team: &Team, layer: &mut Vec<El>) {
    let Some(form) = &s.cycles.settings else { return };
    let set = form.settings;
    let mut menus = Vec::new();
    let weeks_menu = pick(
        t,
        &Pick {
            key: "cycles-weeks",
            name: t!("cycles.duration"),
            values: &[1, 2, 3, 4, 5, 6, 7, 8],
            field: |set| &mut set.weeks,
            state: |s| &mut s.cycles.weeks_menu,
            words: weeks,
        },
        set.weeks,
        &s.cycles.weeks_menu,
        &mut menus,
    );
    let cooldown_menu = pick(
        t,
        &Pick {
            key: "cycles-cooldown",
            name: t!("cycles.cooldown"),
            values: &[0, 1, 2, 3, 4],
            field: |set| &mut set.cooldown,
            state: |s| &mut s.cycles.cooldown_menu,
            words: weeks,
        },
        set.cooldown,
        &s.cycles.cooldown_menu,
        &mut menus,
    );
    let day_menu = pick(
        t,
        &Pick {
            key: "cycles-day",
            name: t!("cycles.starts-on"),
            values: &[0, 1, 2, 3, 4, 5, 6],
            field: |set| &mut set.start_day,
            state: |s| &mut s.cycles.day_menu,
            words: day_name,
        },
        set.start_day,
        &s.cycles.day_menu,
        &mut menus,
    );
    let upcoming_menu = pick(
        t,
        &Pick {
            key: "cycles-upcoming",
            name: t!("cycles.upcoming-cycles"),
            values: &[1, 2, 3, 4, 5, 6, 7, 8],
            field: |set| &mut set.upcoming,
            state: |s| &mut s.cycles.upcoming_menu,
            words: |n| n.to_string(),
        },
        set.upcoming,
        &s.cycles.upcoming_menu,
        &mut menus,
    );
    let setting = |name: &str, help: &str, control: El| {
        row()
            .w_full()
            .min_h(56.0)
            .py(10.0)
            .gap(16.0)
            .center_y()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(label(name.to_owned(), UI_MEDIUM, t.text))
                    .child(label(help.to_owned(), MINI, t.text_secondary).wrap()),
            )
            .child(control)
    };
    let close = |s: &mut State| s.cycles.settings = None;
    let header = row()
        .h(48.0)
        .pl(20.0)
        .pr(10.0)
        .center_y()
        .child(label(t!("cycles.cycles-of", team = team.name), MINI, t.text_secondary).role("heading").level(2))
        .child(spacer())
        .child(
            icon_button(t, &icons::CLOSE, t!("common.close"))
                .help(t!("cycles.close-esc"))
                .key("cycles-settings-close")
                .hover_fill(t.tertiary_hover)
                .on_press(close),
        );
    let fields = col()
        .px(20.0)
        .pb(8.0)
        .child(label(t!("cycles.settings-intro"), UI, t.text_secondary).wrap().mb(8.0))
        .child(setting(t!("cycles.duration"), t!("cycles.duration-help"), weeks_menu))
        .child(setting(t!("cycles.cooldown"), t!("cycles.cooldown-help"), cooldown_menu))
        .child(setting(t!("cycles.starts-on"), t!("cycles.starts-on-help"), day_menu))
        .child(setting(t!("cycles.upcoming-cycles"), t!("cycles.upcoming-cycles-help"), upcoming_menu));
    let save_words = match (form.sending, form.on) {
        (true, _) => t!("cycles.saving"),
        (false, true) => t!("common.save"),
        (false, false) => t!("cycles.enable"),
    };
    let save = button(t, save_words, Tone::Primary, !form.sending).key("cycles-settings-save");
    let save = if form.sending { save } else { save.on_press(|s: &mut State| s.save_cycle_settings(true)) };
    let mut footer = row().min_h(52.0).py(8.0).px(16.0).gap(12.0).center_y();
    if form.on {
        let off = small_button(t, t!("cycles.turn-off"), Tone::Ghost)
            .key("cycles-settings-off")
            .on_press(|s: &mut State| s.save_cycle_settings(false));
        footer = footer.child(off);
    }
    if let Some(error) = &form.error {
        footer = footer.child(
            label(error.clone(), MINI, t.danger_text).wrap().shrink().key("cycles-settings-error").role("alert"),
        );
    }
    let cancel = small_button(t, t!("common.cancel"), Tone::Ghost).key("cycles-settings-cancel").on_press(close);
    let footer = footer.child(spacer()).child(cancel).child(save);
    let panel = col()
        .w(520.0)
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("dialog")
        .label(t!("cycles.settings"))
        .modal(false, close)
        .focus_return(if form.on { "cycles-settings" } else { "cycles-enable" })
        .on_key(|s: &mut State, event: &KeyEvent, _: &mut Tx| {
            let send = event.key == Key::Enter && event.mods.cmd;
            if send {
                s.save_cycle_settings(true);
            }
            send
        })
        .child(header)
        .child(fields)
        .child(el().w_full().h(HAIRLINE).fill(t.border).a11y_hidden())
        .child(footer);
    layer.push(
        col()
            .key("cycles-settings-overlay")
            .absolute(crate::ui::origin().0, crate::ui::origin().1)
            .w_full()
            .h_full()
            .items_center()
            .pt(96.0)
            .fill(t.overlay)
            .child(t.raise_high(panel)),
    );
    layer.append(&mut menus);
}
