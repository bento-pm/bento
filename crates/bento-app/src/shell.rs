//! The window around the issues: the sidebar, with its workspace menu.

use std::rc::Rc;

use bento_api::{Account, Workspace};
use rune::{El, HasPopup, Key, KeyEvent, Mods, Tx, col, el, icon, row};
use rune_kit::{Menu, MenuEntry, MenuItem};

use crate::compose;
use crate::icons;
use crate::issue;
use crate::list;
use crate::route::Route;
use crate::state::State;
use crate::theme::{HAIRLINE, MINI, MINI_MEDIUM, NARROW, Theme, UI_MEDIUM, UI_SEMIBOLD, radius};
use crate::ui::{
    LogoSize, avatar, frame, icon_button, label, link, nav_fold, nav_icon, nav_item, opens_on, team_mark,
    workspace_logo,
};

pub fn view(
    s: &State,
    t: &Rc<Theme>,
    account: &Account,
    workspace: &Workspace,
    window: (f32, f32),
    layer: &mut Vec<El>,
) -> El {
    let narrow = window.0 <= NARROW;
    let sidebar = sidebar(s, t, account, workspace, layer);
    let main = if s.shows_first_steps() {
        crate::settings::Page { s, t, account, window, layer }.admin()
    } else if s.route == Route::Inbox {
        crate::inbox::view(s, t, narrow, layer)
    } else if s.route == Route::Attention {
        crate::attention::view(s, t)
    } else if s.route == Route::Projects {
        crate::projects::list(s, t, narrow, layer)
    } else if s.route == Route::Initiatives {
        crate::initiatives::list(s, t)
    } else if s.route == Route::Docs {
        crate::initiatives::docs(s, t)
    } else if matches!(s.route, Route::Search(_)) {
        crate::search::view(s, t)
    } else if matches!(s.route, Route::Initiative { .. }) {
        crate::initiatives::page(s, t, window, layer)
    } else if matches!(s.route, Route::Doc { .. }) {
        crate::initiatives::doc(s, t, window, layer)
    } else if matches!(s.route, Route::Cycles { .. }) {
        crate::cycles::list(s, t, narrow, layer)
    } else if matches!(s.route, Route::Insights { .. }) {
        crate::insights::page(s, t)
    } else if matches!(s.route, Route::Project { issues: false, .. }) {
        crate::projects::page(s, t, window, narrow, layer)
    } else if matches!(s.route, Route::Review { .. }) {
        crate::review::view(s, t, window, narrow)
    } else if s.route.is_issue() {
        issue::view(s, t, window, narrow, layer)
    } else {
        list::view(s, t, account, workspace, narrow, layer)
    };
    compose::dialog(s, t, window, layer);
    crate::views::dialog(s, t, window, layer);
    crate::filters::dialog(s, t, window, layer);
    crate::palette::dialog(s, t, window, layer);
    crate::snooze::dialog(s, t, window, layer);
    crate::shortcuts::dialog(s, t, window, layer);
    frame(s, t, window, sidebar, main, layer)
}

/// The keys no control took: G then S opens the settings, as in Linear.
pub fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.account().is_none() {
        return false;
    }
    // ⌘K on a Mac, Control and K elsewhere; it may come as a command rather than as text.
    if event.edit_command() == Some('k') {
        if s.palette.open {
            s.palette.open = false;
        } else {
            s.open_palette(tx);
        }
        return true;
    }
    // ⌘B: the list as a board, and back.
    if event.edit_command() == Some('b') && listing(&s.route) && !s.palette.open && !s.compose.open {
        s.issues.board = !s.issues.board;
        return true;
    }
    let Key::Text(text) = &event.key else { return false };
    if !s.single_keys {
        return false;
    }
    // Shift is how some keyboards type ?.
    let asked = s.palette.open || s.compose.open || s.shortcuts || s.inbox.snoozes.form.is_some();
    if asked || (Mods { shift: false, ..event.mods }) != Mods::default() {
        return false;
    }
    if std::mem::take(&mut s.go_to) {
        match text.as_str() {
            "s" => s.go(Route::Preferences, tx),
            "i" => s.go(Route::Inbox, tx),
            "n" => s.go(Route::Attention, tx),
            "p" => s.go(Route::Projects, tx),
            "c" => {
                // The cycles of the team in sight, or of the first of theirs.
                let team = s.listed_team().or_else(|| s.own_teams().find(|team| team.cycles)).or(s.own_teams().next());
                if let Some(to) = team.and_then(|team| s.cycles_route(team)) {
                    s.go(to, tx);
                }
            }
            _ => {}
        }
        return true;
    }
    if matches!(s.route, Route::Review { .. }) && s.review_key(event, tx) {
        return true;
    }
    match text.as_str() {
        "g" => s.go_to = true,
        "c" if s.may_compose() => s.open_compose(tx),
        "j" | "k" => return step(s, text == "j", event, tx),
        "/" => s.open_palette(tx),
        "?" => {
            s.shortcuts = true;
            s.drawer = false;
            tx.focus_when_shown("shortcuts-close", true);
        }
        "f" if listing(&s.route) => {
            s.open_filters(None, tx);
            tx.focus_when_shown("filter-query", true);
        }
        "V" if listing(&s.route) => {
            s.issues.display_menu.open();
            tx.focus_when_shown("grouping", true);
        }
        "H" if matches!(s.route, Route::Issue { .. }) => return s.remind_me(tx),
        "s" | "p" | "a" | "l" => {
            if let Route::Issue { .. } = s.route {
                return s.open_property(text, tx);
            }
            if !listing(&s.route) {
                return false;
            }
            let Some(first) = s.issues.open_bulk(text) else { return false };
            tx.focus_when_shown(first, true);
        }
        _ => return false,
    }
    true
}

/// A page with a list of issues.
fn listing(route: &Route) -> bool {
    matches!(
        route,
        Route::Issues
            | Route::CreatedIssues
            | Route::TeamIssues { .. }
            | Route::View { .. }
            | Route::Project { issues: true, .. }
            | Route::Cycle { .. }
    )
}

/// J and K: the next or the previous issue, in the list or from an issue's page.
fn step(s: &mut State, down: bool, event: &KeyEvent, tx: &mut Tx) -> bool {
    if let Route::Issue { .. } = s.route {
        let Some(issue) = s.detail.issue() else { return false };
        let Some((_, _, before, after)) = s.issues.around(&issue.id) else { return false };
        let to = if down { after } else { before };
        if let Some(route) = to.and_then(|issue| s.issue_route(issue)) {
            s.go(route, tx);
        }
        return true;
    }
    if s.route == Route::Attention {
        s.step_attention(down, tx);
        return true;
    }
    if !listing(&s.route) {
        return false;
    }
    s.issues.key(event);
    tx.focus(list::LIST, true);
    true
}

/// The pages kept on this device, under a title of their own: none, and the sidebar says nothing of them.
fn favorites(s: &State, t: &Theme) -> Option<El> {
    let items = s.favorites.iter().enumerate().map(|(at, url)| {
        let to = Route::parse(url);
        // An issue is known by its identifier, a team by its name; any other page by what it is.
        let name = match &to {
            Route::Issue { identifier, .. } => identifier.to_uppercase(),
            Route::TeamIssues { key, .. } => {
                let team = s.teams.list.iter().flatten().find(|team| team.key.eq_ignore_ascii_case(key));
                team.map_or_else(|| key.to_uppercase(), |team| team.name.clone())
            }
            _ => to.title().to_owned(),
        };
        link(nav_item(t, nav_icon(&icons::STAR), &name, s.route == to).key(format!("favorite-{at}")), to)
    });
    let title = label(t!("shell.favorites"), MINI_MEDIUM, t.text_secondary).px(8.0).mt(22.0).mb(6.0);
    (!s.favorites.is_empty()).then(|| col().key("favorites").gap(1.0).child(title).children(items))
}

fn sidebar(s: &State, t: &Theme, account: &Account, workspace: &Workspace, layer: &mut Vec<El>) -> El {
    let nothing_yet =
        |glyph, name| nav_item(t, nav_icon(glyph), name, false).role("link").aria_disabled(true).layer_opacity(0.5);
    let mine = matches!(s.route, Route::Issues | Route::CreatedIssues);
    let teams = s.teams.list.iter().flatten().filter(|team| team.joined);
    let teams = teams.flat_map(|team| {
        let to = Route::TeamIssues { workspace: workspace.url_key.clone(), key: team.key.clone() };
        let mut items = vec![link(
            nav_item(t, team_mark(&team.key, 16.0), &team.name, s.route == to).key(format!("team-{}", team.id)),
            to,
        )];
        // As in Linear, its cycles under it once it works in them.
        let here = matches!(&s.route, Route::Cycles { key, .. } | Route::Cycle { key, .. } if *key == team.key);
        if team.cycles || here {
            let to = Route::Cycles { workspace: workspace.url_key.clone(), key: team.key.clone() };
            let item = nav_item(t, nav_icon(&icons::CYCLE), t!("shell.cycles"), here)
                .pl(26.0)
                .key(format!("team-{}-cycles", team.id));
            items.push(link(item.label(t!("shell.team-cycles", team = team.name)), to));
        }
        items.extend(crate::views::sidebar_items(s, t, team, &workspace.url_key));
        items
    });
    col()
        .child(top(s, t, account, workspace, layer))
        .child(attention_item(s, t))
        .child(inbox_item(s, t))
        .child(link(nav_item(t, nav_icon(&icons::ISSUES), t!("shell.my-issues"), mine), Route::Issues))
        .children(workspace.first_steps.then(|| {
            let item = nav_item(t, nav_icon(&icons::AGENT), t!("route.first-steps"), s.route == Route::FirstSteps);
            link(item.key("nav-first-steps"), Route::FirstSteps)
        }))
        .children(favorites(s, t))
        .child(
            nav_fold(t, t!("shell.workspace"), !s.folded[0]).key("fold-workspace").on_press(|s: &mut State| s.fold(0)),
        )
        .children((!s.folded[0]).then(|| {
            col()
                .gap(1.0)
                .child(link(
                    nav_item(
                        t,
                        nav_icon(&icons::PROJECTS),
                        t!("shell.projects"),
                        matches!(s.route, Route::Projects | Route::Project { .. }),
                    )
                    .key("nav-projects"),
                    Route::Projects,
                ))
                .child(link(
                    nav_item(
                        t,
                        nav_icon(&icons::INITIATIVE),
                        t!("shell.initiatives"),
                        matches!(s.route, Route::Initiatives | Route::Initiative { .. }),
                    )
                    .key("nav-initiatives"),
                    Route::Initiatives,
                ))
                .child(link(
                    nav_item(
                        t,
                        nav_icon(&icons::DOC),
                        t!("shell.docs"),
                        matches!(s.route, Route::Docs | Route::Doc { .. }),
                    )
                    .key("nav-docs"),
                    Route::Docs,
                ))
                .child(nothing_yet(&icons::VIEWS, t!("shell.views")))
        }))
        .child(nav_fold(t, t!("shell.your-teams"), !s.folded[1]).key("fold-teams").on_press(|s: &mut State| s.fold(1)))
        .children((!s.folded[1]).then(|| col().gap(1.0).children(teams)))
        .child(el().grow(1.0))
        .children(offline_card(s, t))
        .children(update_card(s, t))
        .child(signed_in(s, t, account, workspace))
}

/// The server is out of reach: the pages are those this device saved, and nothing can be changed.
fn offline_card(s: &State, t: &Theme) -> Option<El> {
    s.client.offline().then(|| {
        col()
            .key("offline")
            .mx(4.0)
            .mb(8.0)
            .px(12.0)
            .py(12.0)
            .gap(4.0)
            .radius(radius::CARD)
            .fill(t.card)
            .border(HAIRLINE, t.border_solid)
            .role("status")
            .child(label(t!("shell.offline"), UI_MEDIUM, t.text))
            .child(label(t!("shell.offline-help"), MINI, t.text_secondary).wrap())
    })
}

/// A newer version of the desktop app, above who is signed in, as in Linear.
#[cfg(not(target_arch = "wasm32"))]
fn update_card(s: &State, t: &Theme) -> Option<El> {
    use crate::ui::{Tone, small_button};
    use crate::update::Step;
    let update = s.update.as_ref()?;
    let (words, color, action) = match &update.step {
        Step::Offered => {
            (t!("shell.update-ready", version = update.version), t.text_secondary, Some(t!("shell.update")))
        }
        Step::Downloading => (t!("shell.update-downloading", version = update.version), t.text_secondary, None),
        Step::Opened => (t!("shell.update-opened").to_owned(), t.text_secondary, None),
        Step::Restart => (t!("shell.update-restart", version = update.version), t.text_secondary, None),
        Step::Failed(why) => (why.clone(), t.danger_text, Some(t!("shell.update-release-page"))),
    };
    let button =
        action.map(|name| small_button(t, name, Tone::Secondary).key("update").on_press(State::install_update));
    let card = col()
        .mx(4.0)
        .mb(8.0)
        .px(12.0)
        .py(12.0)
        .gap(4.0)
        .radius(radius::CARD)
        .fill(t.card)
        .border(HAIRLINE, t.border_solid)
        .role("status")
        .child(label(t!("shell.update-available"), UI_MEDIUM, t.text))
        .child(label(words, MINI, color));
    Some(card.children(button.map(|button| row().pt(4.0).child(button))))
}

#[cfg(target_arch = "wasm32")]
fn update_card(_: &State, _: &Theme) -> Option<El> {
    None
}

/// What needs them, with how many there are.
fn attention_item(s: &State, t: &Theme) -> El {
    let waiting = s.attention.count();
    let name = if waiting > 0 { tn!("shell.attention-count", waiting) } else { t!("shell.attention").to_owned() };
    let here = s.route == Route::Attention;
    let mut item = nav_item(t, nav_icon(&icons::ATTENTION), t!("shell.attention"), here).key("nav-attention");
    if waiting > 0 {
        let count = if waiting > 99 { "99+".to_owned() } else { waiting.to_string() };
        item = item.child(el().grow(1.0)).child(label(count, MINI, t.text_secondary).key("nav-attention-count"));
    }
    link(item.label(name), Route::Attention)
}

/// Inbox, with how many are unread.
fn inbox_item(s: &State, t: &Theme) -> El {
    let unread = s.inbox.unread();
    let name = if unread > 0 { tn!("shell.inbox-unread", unread) } else { t!("shell.inbox").to_owned() };
    let mut item = nav_item(t, nav_icon(&icons::INBOX), t!("shell.inbox"), s.route == Route::Inbox).key("nav-inbox");
    if unread > 0 {
        let count = if unread > 99 { "99+".to_owned() } else { unread.to_string() };
        item = item.child(el().grow(1.0)).child(label(count, MINI, t.text_secondary).key("nav-inbox-count"));
    }
    link(item.label(name), Route::Inbox)
}

/// The workspace and its menu, search, and the new issue button.
fn top(s: &State, t: &Theme, account: &Account, workspace: &Workspace, layer: &mut Vec<El>) -> El {
    let trigger = row()
        .h(28.0)
        .px(6.0)
        .gap(8.0)
        .center_y()
        .radius(radius::CONTROL)
        .shrink()
        .hover_fill(t.translucent)
        .role("button")
        .label(t!("shell.workspace-menu", workspace = workspace.name))
        .child(workspace_logo(&s.images, workspace, LogoSize::Sidebar))
        .child(label(workspace.name.clone(), UI_SEMIBOLD, t.title).truncate())
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(t.text_secondary));
    let trigger = if s.menu.is_open() { trigger.fill(t.translucent) } else { trigger };
    let trigger = menu(s, account, workspace).trigger(trigger).build(&t.kit, layer);
    let compose = el()
        .size(28.0, 28.0)
        .center()
        .radius(radius::FLOATING)
        .fill(t.control)
        .hover_fill(t.control_hover)
        .key("compose")
        .role("button")
        .label(t!("shell.new-issue"))
        .help(t!("shell.new-issue-help"))
        .has_popup(HasPopup::Dialog)
        .disabled(!s.may_compose())
        .on_press(State::open_compose)
        .child(icon(&icons::COMPOSE, 16.0).color(t.text));
    row()
        .h(36.0)
        .pb(4.0)
        .gap(4.0)
        .center_y()
        .child(row().grow(1.0).min_w(0.0).child(trigger))
        .child(
            icon_button(t, &icons::SEARCH, t!("shell.search"))
                .key("search")
                .hover_fill(t.tertiary_hover)
                .help(t!("shell.search-help"))
                .has_popup(HasPopup::Dialog)
                .on_press(State::open_palette),
        )
        .child(t.button_rim(compose))
}

fn menu(s: &State, account: &Account, current: &Workspace) -> Menu {
    let to =
        |name: &str, route: Route| MenuItem::new(name).on_select_tx(move |s: &mut State, tx| s.go(route.clone(), tx));
    let menu = opens_on("workspace-menu", "workspace-menu-item0")
        .label(t!("shell.workspace"))
        .gutter(4.0)
        .min_width(224.0)
        .open_state(&s.menu, |s: &mut State| &mut s.menu)
        .item(to(t!("common.settings"), Route::Preferences).shortcut(t!("shell.go-settings-keys")))
        .separator();
    let mut workspaces = vec![MenuEntry::Label(account.email.clone())];
    for workspace in &account.workspaces {
        let id = workspace.id.clone();
        let is_current = workspace.id == current.id;
        let item = MenuItem::new(workspace.name.clone())
            .key(format!("switch-{id}"))
            .lead(workspace_logo(&s.images, workspace, LogoSize::Menu))
            .checked(is_current)
            .close_on_select(true);
        workspaces.push(MenuEntry::item(if is_current {
            item
        } else {
            item.on_select_tx(move |s: &mut State, tx| s.switch_workspace(id.clone(), tx))
        }));
    }
    workspaces.push(MenuEntry::Separator);
    workspaces.push(MenuEntry::item(to(t!("shell.create-workspace"), Route::NewWorkspace)));
    menu.item(
        MenuItem::new(t!("shell.switch-workspace"))
            .key("switch-workspace")
            .submenu_entries(workspaces)
            .submenu_gutter(5.0)
            .submenu_min_width(224.0),
    )
    .item(MenuItem::new(t!("shell.log-out")).on_select_tx(|s: &mut State, tx: &mut Tx| s.log_out(tx)))
}

/// Who is signed in, at the bottom of the sidebar.
fn signed_in(s: &State, t: &Theme, account: &Account, workspace: &Workspace) -> El {
    let role = crate::members::role_name(workspace.role);
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(label(account.name.clone(), UI_MEDIUM.lh(17.0), t.text).truncate())
        .child(label(role, MINI.lh(16.0), t.text_secondary).truncate());
    let settings = icon_button(t, &icons::SETTINGS, t!("common.settings"))
        .radius(radius::FLOATING)
        .border(HAIRLINE, t.border_solid)
        .hover_fill(t.tertiary_hover)
        .help(t!("common.settings"));
    let line = el().h(HAIRLINE).mx(8.0).fill(t.border);
    let block = row().pt(12.0).px(8.0).gap(8.0).center_y();
    let block = block.child(avatar(&s.images, account)).child(words).child(link(settings, Route::Profile));
    col().child(line).child(block)
}
