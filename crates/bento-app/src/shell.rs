//! The issues screen: the sidebar with its workspace menu, and the list that is still empty.

use bento_api::{Account, Workspace};
use rune::{El, Tx, col, el, icon, row};
use rune_kit::{Menu, MenuEntry, MenuItem};

use crate::icons;
use crate::route::Route;
use crate::state::State;
use crate::theme::{HAIRLINE, MINI, MINI_MEDIUM, SECTION, Theme, UI, UI_MEDIUM, UI_SEMIBOLD};
use crate::ui::{
    LogoSize, Tone, avatar, button, frame, icon_button, label, link, nav_icon, nav_item, nav_section, team_mark,
    workspace_logo,
};

pub fn view(s: &State, t: &Theme, account: &Account, workspace: &Workspace, narrow: bool, layer: &mut Vec<El>) -> El {
    frame(t, narrow, sidebar(s, t, account, workspace, layer), issues(t, account))
}

fn sidebar(s: &State, t: &Theme, account: &Account, workspace: &Workspace, layer: &mut Vec<El>) -> El {
    let nothing_yet = |glyph, name| nav_item(t, nav_icon(glyph), name, false).role("link").aria_disabled(true);
    let teams = s.teams.list.iter().flatten().filter(|team| team.joined);
    let teams = teams.map(|team| {
        let item = nav_item(t, team_mark(), &team.name, false).key(format!("team-{}", team.id));
        link(item, Route::Team(team.id.clone()))
    });
    col()
        .child(top(s, t, account, workspace, layer))
        .child(nothing_yet(&icons::INBOX, "Inbox"))
        .child(link(nav_item(t, nav_icon(&icons::ISSUES), "My issues", true), Route::Issues))
        .child(nav_section(t, "Workspace"))
        .child(nothing_yet(&icons::PROJECTS, "Projects"))
        .child(nothing_yet(&icons::VIEWS, "Views"))
        .child(nav_section(t, "Your teams"))
        .children(teams)
        .child(el().grow(1.0))
        .child(signed_in(s, t, account, workspace))
}

/// The workspace and its menu, search, and the new issue button.
fn top(s: &State, t: &Theme, account: &Account, workspace: &Workspace, layer: &mut Vec<El>) -> El {
    let trigger = row()
        .h(28.0)
        .px(6.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .shrink()
        .hover_fill(t.translucent)
        .role("button")
        .label(format!("Workspace menu: {}", workspace.name))
        .child(workspace_logo(&s.images, workspace, LogoSize::Sidebar))
        .child(label(workspace.name.clone(), UI_SEMIBOLD, t.title).truncate())
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(t.text_secondary));
    let trigger = if s.menu.is_open() { trigger.fill(t.translucent) } else { trigger };
    let trigger = menu(s, account, workspace).trigger(trigger).build(&t.kit, layer);
    let compose = el()
        .size(28.0, 28.0)
        .center()
        .radius(8.0)
        .fill(t.control)
        .role("button")
        .label("New issue")
        .disabled(true)
        .child(icon(&icons::COMPOSE, 16.0).color(t.text));
    row()
        .h(36.0)
        .pb(4.0)
        .gap(4.0)
        .center_y()
        .child(row().grow(1.0).min_w(0.0).child(trigger))
        .child(icon_button(t, &icons::SEARCH, "Search").disabled(true))
        .child(t.button_rim(compose))
}

fn menu(s: &State, account: &Account, current: &Workspace) -> Menu {
    let to =
        |name: &str, route: Route| MenuItem::new(name).on_select_tx(move |s: &mut State, tx| s.go(route.clone(), tx));
    let mut menu = Menu::new("workspace-menu")
        .label("Workspace")
        .gutter(4.0)
        .min_width(224.0)
        .open_state(&s.menu, |s: &mut State| &mut s.menu)
        .item(to("Preferences", Route::Preferences))
        .item(to("Profile", Route::Profile))
        .separator();
    if current.is_admin() {
        menu = menu.item(to("Workspace settings", Route::Workspace(current.id.clone()))).separator();
    }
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
    workspaces.push(MenuEntry::item(to("Create a workspace…", Route::NewWorkspace)));
    menu.item(
        MenuItem::new("Switch workspace")
            .key("switch-workspace")
            .submenu_entries(workspaces)
            .submenu_gutter(5.0)
            .submenu_min_width(224.0),
    )
    .item(MenuItem::new("Log out").on_select_tx(|s: &mut State, tx: &mut Tx| s.log_out(tx)))
}

/// Who is signed in, at the bottom of the sidebar.
fn signed_in(s: &State, t: &Theme, account: &Account, workspace: &Workspace) -> El {
    let role = if workspace.is_admin() { "Admin" } else { "Member" };
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(label(account.name.clone(), UI_MEDIUM.lh(17.0), t.text).truncate())
        .child(label(format!("{} · {role}", workspace.name), MINI.lh(16.0), t.text_secondary).truncate());
    let settings = icon_button(t, &icons::SETTINGS, "Settings")
        .radius(8.0)
        .border(HAIRLINE, t.border_solid)
        .hover_fill(t.tertiary_hover)
        .help("Settings");
    let line = el().h(HAIRLINE).mx(8.0).fill(t.border);
    let block = row().pt(12.0).px(8.0).gap(8.0).center_y();
    let block = block.child(avatar(&s.images, account)).child(words).child(link(settings, Route::Profile));
    col().child(line).child(block)
}

fn issues(t: &Theme, account: &Account) -> El {
    let tab = |name: &'static str, active: bool| {
        let ink = if active { t.title } else { t.text_secondary };
        let tab = row().h(28.0).px(10.0).center_y().radius(14.0).role("tab").checked(active);
        let tab = tab.child(label(name, MINI_MEDIUM, ink));
        if active { t.button_rim(tab.fill(t.tertiary_selected)) } else { tab.border(HAIRLINE, t.border) }
    };
    let tabs = row().grow(1.0).gap(4.0).role("tablist").label("Issues");
    let tabs = tabs.child(tab("Assigned", true)).child(tab("Created", false)).child(tab("Subscribed", false));
    let header = row()
        .h(44.0)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .child(label("My issues", UI_MEDIUM, t.text).role("heading").level(1))
        .child(tabs)
        .child(button(t, "New issue", Tone::Primary, false));
    let welcome = format!("Welcome, {}. Issues assigned to you will show up here.", account.name);
    let empty = col()
        .w_full()
        .max_w(320.0)
        .items_center()
        .child(icon(&icons::EMPTY, 48.0).color(t.text_tertiary).mb(20.0))
        .child(label("No issues assigned to you", SECTION, t.title).role("heading").level(2).mb(4.0))
        .child(label(welcome, UI, t.text_secondary).wrap().w_full().align(rune::Align::Center));
    col()
        .child(header)
        .child(el().h(HAIRLINE).fill(t.border))
        .child(col().grow(1.0).center().child(empty).child(el().h_frac(0.1)))
}
