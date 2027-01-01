//! The command palette, opened with ⌘K (Control and K elsewhere), as in Linear: what one types filters the
//! commands, and the issues it names: those already known at once, then the issues, projects, docs and initiatives the
//! server finds by their titles and texts.

use bento_api::{SearchKind, SearchPage, SearchResult};
use rune::{Autofill, El, Icon, Key, KeyEvent, TextEdit, Tx, col, el, icon, row, text_input};

use crate::client::Failure;
use crate::icons;
use crate::list::state_icon;
use crate::preference::ThemeChoice;
use crate::route::Route;
use crate::state::State;
use crate::theme::{HAIRLINE, MINI, PROMPT, Theme, UI, radius};
use crate::ui::{label, team_mark};

const QUERY: &str = "palette-query";
/// Results shown for what is typed, at most.
const RESULTS: usize = 8;
/// As the server.
pub const SEARCH_MAX: usize = 200;

/// For a URL's query: all but letters, digits and `-_.~` as `%` and two hex digits for each byte.
pub fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[derive(Default)]
pub struct Palette {
    pub open: bool,
    pub query: TextEdit,
    /// Among the commands shown.
    pub selected: usize,
    /// What the server found for `searched`.
    pub found: Vec<SearchResult>,
    pub searched: String,
}

#[derive(Clone)]
enum Action {
    Go(Route),
    Compose,
    Theme(ThemeChoice),
    Shortcuts,
}

struct Command {
    key: String,
    name: String,
    mark: El,
    shortcut: &'static str,
    /// What it is, for what a search found.
    kind: Option<SearchKind>,
    action: Action,
}

impl State {
    pub fn open_palette(&mut self, tx: &mut Tx) {
        self.palette = Palette { open: true, ..Palette::default() };
        self.drawer = false;
        self.know_projects();
        tx.focus_when_shown(QUERY, false);
    }

    /// Asks the server for what holds what is typed. An answer to what is no longer typed is dropped.
    // shortcut: one request a key typed; wait for a pause in the typing if the server feels it.
    fn search(&mut self) {
        let text = self.palette.query.text.trim().to_owned();
        if text.is_empty() || text.chars().count() > SEARCH_MAX {
            return;
        }
        let Some(workspace) = self.workspace_path() else { return };
        let path = format!("{workspace}/search/all?q={}", encode(&text));
        self.get(&path, move |s, page: Result<SearchPage, Failure>, _| {
            if s.palette.query.text.trim() == text {
                s.palette.found = page.map(|page| page.results).unwrap_or_default();
                s.palette.searched = text;
            }
        });
    }

    fn run(&mut self, action: Action, tx: &mut Tx) {
        self.palette.open = false;
        match action {
            Action::Go(route) => self.go(route, tx),
            Action::Compose => self.open_compose(tx),
            Action::Theme(theme) => self.set_theme(theme, tx),
            Action::Shortcuts => {
                self.shortcuts = true;
                tx.focus_when_shown("shortcuts-close", true);
            }
        }
    }
}

fn glyph(t: &Theme, glyph: &'static Icon) -> El {
    icon(glyph, 16.0).color(t.text_secondary).a11y_hidden()
}

/// What matches what is typed: the commands, then what the search found.
fn commands(s: &State, t: &Theme) -> Vec<Command> {
    let query = s.palette.query.text.trim().to_lowercase();
    let mut all = Vec::new();
    let command = |key: &str, name: &str, mark: El, shortcut: &'static str, action: Action| Command {
        key: format!("palette-{key}"),
        name: name.to_owned(),
        mark,
        shortcut,
        kind: None,
        action,
    };
    if s.may_compose() {
        all.push(command("compose", t!("palette.create-issue"), glyph(t, &icons::COMPOSE), "C", Action::Compose));
    }
    all.push(command(
        "attention",
        t!("palette.go-attention"),
        glyph(t, &icons::ATTENTION),
        t!("palette.keys-go-attention"),
        Action::Go(Route::Attention),
    ));
    all.push(command(
        "inbox",
        t!("palette.go-inbox"),
        glyph(t, &icons::INBOX),
        t!("palette.keys-go-inbox"),
        Action::Go(Route::Inbox),
    ));
    all.push(command("my-issues", t!("palette.go-my-issues"), glyph(t, &icons::ISSUES), "", Action::Go(Route::Issues)));
    all.push(command(
        "projects",
        t!("palette.go-projects"),
        glyph(t, &icons::PROJECTS),
        t!("palette.keys-go-projects"),
        Action::Go(Route::Projects),
    ));
    let workspace = s.account().and_then(|account| account.current()).map(|w| w.url_key.clone()).unwrap_or_default();
    for team in s.teams.list.iter().flatten().filter(|team| team.joined) {
        let to = Route::TeamIssues { workspace: workspace.clone(), key: team.key.clone() };
        let mark = team_mark(&team.key, 16.0);
        all.push(command(
            &format!("team-{}", team.id),
            &t!("palette.go-to", name = team.name),
            mark,
            "",
            Action::Go(to),
        ));
        if team.cycles {
            let to = Route::Cycles { workspace: workspace.clone(), key: team.key.clone() };
            let glyph = glyph(t, &icons::CYCLE);
            let name = t!("palette.go-cycles", team = team.name);
            all.push(command(
                &format!("team-{}-cycles", team.id),
                &name,
                glyph,
                t!("palette.keys-go-cycles"),
                Action::Go(to),
            ));
        }
    }
    for project in s.projects.list.iter().flatten() {
        let to = Route::Project { workspace: workspace.clone(), id: project.id.clone(), issues: false };
        let mark = crate::projects::mark(t, &project.color, 16.0);
        let go = command(
            &format!("project-{}", project.id),
            &t!("palette.go-to", name = project.name),
            mark,
            "",
            Action::Go(to),
        );
        all.push(Command { kind: Some(SearchKind::Project), ..go });
    }
    all.push(command(
        "settings",
        t!("palette.go-settings"),
        glyph(t, &icons::SETTINGS),
        t!("palette.keys-go-settings"),
        Action::Go(Route::Preferences),
    ));
    all.push(command("shortcuts", t!("palette.shortcuts"), glyph(t, &icons::DISPLAY), "?", Action::Shortcuts));
    let themes = [
        (ThemeChoice::Dark, "dark", t!("palette.theme-dark")),
        (ThemeChoice::Light, "light", t!("palette.theme-light")),
        (ThemeChoice::System, "system", t!("palette.theme-system")),
    ];
    for (theme, name, words) in themes {
        if theme != s.theme {
            all.push(command(&format!("theme-{name}"), words, glyph(t, &icons::DISPLAY), "", Action::Theme(theme)));
        }
    }
    all.retain(|command| command.name.to_lowercase().contains(&query));
    if !query.is_empty() {
        let found = s.palette.found.iter().filter(|_| s.palette.searched.to_lowercase() == query);
        let found = found.map(|found| {
            let (key, name) = (format!("palette-{}", crate::search::key(found)), crate::search::name(found));
            (key, name, crate::search::mark(s, t, found), found.kind, crate::search::route(s, found))
        });
        // The server answers with the best first: those known here show until then, and stay after them.
        let known = s.issues.known().filter(|issue| {
            issue.identifier.to_lowercase().contains(&query) || issue.title.to_lowercase().contains(&query)
        });
        let known = known.map(|issue| {
            let mark = s
                .issues
                .state(issue)
                .map_or_else(|| glyph(t, &icons::ISSUES), |state| state_icon(t, state.category, &state.color));
            let name = format!("{} {}", issue.identifier, issue.title);
            (format!("palette-issue-{}", issue.id), name, mark, SearchKind::Issue, s.issue_route(issue))
        });
        let mut shown = 0_usize;
        for (key, name, mark, kind, to) in found.chain(known) {
            // A project may be there already, as the command that goes to it.
            let Some(to) = to.filter(|_| shown < RESULTS && all.iter().all(|command| command.key != key)) else {
                continue;
            };
            shown = shown.saturating_add(1);
            all.push(Command { key, name, mark, shortcut: "", kind: Some(kind), action: Action::Go(to) });
        }
        if shown > 0 {
            let words = s.palette.query.text.trim().to_owned();
            let name = t!("search.all", words = words);
            all.push(command("search-all", &name, glyph(t, &icons::SEARCH), "", Action::Go(Route::Search(words))));
        }
    }
    all
}

pub fn dialog(s: &State, t: &Theme, window: (f32, f32), layer: &mut Vec<El>) {
    if !s.palette.open {
        return;
    }
    let commands = commands(s, t);
    let count = commands.len();
    let selected = s.palette.selected.min(count.saturating_sub(1));
    let actions: Vec<Action> = commands.iter().map(|command| command.action.clone()).collect();
    let query = text_input(&s.palette.query, PROMPT)
        .single_line()
        .key(QUERY)
        .label(t!("palette.query"))
        .w_full()
        .py(2.5)
        .autofill(Autofill::Off)
        .color(t.text)
        .caret_color(t.text)
        .placeholder(t!("palette.query-placeholder"), t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.palette.query)
        .on_input_change(|s: &mut State, _: &mut Tx| {
            s.palette.selected = 0;
            s.search();
        })
        .on_input_key(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let last = count.saturating_sub(1);
            match event.key {
                Key::Down => s.palette.selected = if selected >= last { 0 } else { selected.saturating_add(1) },
                Key::Up => s.palette.selected = if selected == 0 { last } else { selected.saturating_sub(1) },
                Key::Enter => {
                    if let Some(action) = actions.get(selected) {
                        s.run(action.clone(), tx);
                    }
                }
                _ => return false,
            }
            true
        });
    let rows = commands.into_iter().enumerate().map(|(at, command)| {
        let action = command.action;
        let kind = command.kind.map(crate::search::kind_name);
        let words = kind.map_or_else(|| command.name.clone(), |kind| format!("{}, {kind}", command.name));
        let mut line = row()
            .key(command.key)
            .h(46.0)
            .px(12.0)
            .gap(12.0)
            .center_y()
            .radius(radius::CONTROL)
            .role("option")
            .checked(at == selected)
            .label(words)
            .hover_fill(t.tertiary_hover)
            .on_press(move |s: &mut State, tx: &mut Tx| s.run(action.clone(), tx))
            .child(command.mark)
            .child(label(command.name, UI, t.text).truncate().grow(1.0).min_w(0.0));
        let aside = kind.unwrap_or(command.shortcut);
        if !aside.is_empty() {
            line = line.child(label(aside, MINI, t.text_tertiary).a11y_hidden());
        }
        if at == selected { line.fill(t.tertiary_hover) } else { line }
    });
    let list = col().key("palette-list").px(6.0).py(6.0).max_h(414.0).scroll(rune::ScrollSpec { stick_bottom: false });
    let list = if count == 0 {
        let words = label(t!("palette.no-results"), UI, t.text_secondary);
        list.child(
            row()
                .key("palette-empty")
                .px(12.0)
                .py(10.0)
                .gap(12.0)
                .center_y()
                .child(glyph(t, &icons::SEARCH))
                .child(words),
        )
    } else {
        list.role("listbox").label(t!("palette.commands")).children(rows)
    };
    let panel = col()
        .key("palette")
        .w(720.0_f32.min(window.0 - 32.0))
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("dialog")
        .label(t!("palette.title"))
        .modal(true, |s: &mut State| s.palette.open = false)
        .child(row().h(46.0).px(18.0).center_y().child(query))
        .child(el().w_full().h(HAIRLINE).fill(t.border).a11y_hidden())
        .child(list);
    let top = (window.1 * 0.14).clamp(16.0, 140.0);
    layer.push(
        col()
            .key("palette-dialog")
            .absolute(crate::ui::origin().0, crate::ui::origin().1)
            .size(window.0, window.1)
            .items_center()
            .pt(top)
            .fill(t.overlay)
            .child(t.raise_high(panel)),
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_query_is_encoded_byte_by_byte() {
        assert_eq!(super::encode("BEN-1 a&b=c%d/é"), "BEN-1%20a%26b%3Dc%25d%2F%C3%A9");
    }
}
