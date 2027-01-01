//! The pieces every screen is made of.

use bento_api::rules::initials;
use bento_api::{Account, Workspace};
use rune::{
    Align, Color, El, Icon, SecretInput, SurfaceFit, TextEdit, TextStyle, Tx, col, el, icon, row, secret_input, text,
    text_input,
};
use std::cell::Cell;

use crate::icons;
use crate::route::Route;
use crate::state::{Images, Notice, State};
use crate::theme::{
    APPEAR, DISAPPEAR, HAIRLINE, MINI, MINI_MEDIUM, SECTION, Theme, UI, UI_MEDIUM, identity, letters_on, radius, vivid,
};

pub fn label(content: impl Into<String>, style: TextStyle, color: Color) -> El {
    text(content.into()).font(style).color(color)
}

/// A link to a screen: the browser shows its URL, opens it in a new tab, and reads it as a link.
pub fn link(el: El, route: Route) -> El {
    el.href(route.url()).on_press(move |s: &mut State, tx: &mut Tx| s.go(route.clone(), tx))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// A button 28px high, without its action. `on` is false while there is nothing to press.
pub fn button(t: &Theme, name: &str, tone: Tone, on: bool) -> El {
    button_box(t, tone, on)
        .h(28.0)
        .px(12.0)
        .radius(radius::CONTROL)
        .child(label(name, UI_MEDIUM, ink(t, tone)))
        .label(name)
}

pub fn small_button(t: &Theme, name: &str, tone: Tone) -> El {
    button_box(t, tone, true)
        .h(28.0)
        .px(8.0)
        .radius(radius::CONTROL)
        .child(label(name, MINI_MEDIUM, ink(t, tone)))
        .label(name)
}

/// A small button with an icon before its name.
pub fn icon_small_button(t: &Theme, glyph: &'static Icon, name: &str, tone: Tone) -> El {
    button_box(t, tone, true)
        .h(28.0)
        .pl(6.0)
        .pr(8.0)
        .gap(6.0)
        .radius(radius::CONTROL)
        .child(icon(glyph, 16.0).color(t.text_secondary))
        .child(label(name, MINI_MEDIUM, ink(t, tone)))
        .label(name)
}

fn ink(t: &Theme, tone: Tone) -> Color {
    match tone {
        Tone::Primary => t.primary_text,
        Tone::Secondary => t.text,
        Tone::Ghost => t.text_secondary,
        Tone::Danger => Color::WHITE,
    }
}

pub fn button_box(t: &Theme, tone: Tone, on: bool) -> El {
    let el = row().center().gap(8.0).role("button");
    let el = match tone {
        Tone::Primary => t.raise_low(el.fill(t.primary)),
        Tone::Secondary => t.button_rim(el.fill(t.control)),
        Tone::Ghost => el,
        Tone::Danger => el.fill(t.danger),
    };
    if !on {
        return el.disabled(true).layer_opacity(0.5);
    }
    el.hover_fill(match tone {
        Tone::Primary => t.primary_hover,
        Tone::Secondary => t.control_hover,
        Tone::Ghost => t.tertiary_hover,
        Tone::Danger => t.danger_hover,
    })
}

/// A square icon button, 28px.
pub fn icon_button(t: &Theme, glyph: &'static Icon, name: &str) -> El {
    el().size(28.0, 28.0)
        .center()
        .radius(radius::CONTROL)
        .role("button")
        .label(name)
        .help(name)
        .child(icon(glyph, 16.0).color(t.text_secondary))
}

fn field_look(t: &Theme, field: El) -> El {
    field
        .px(12.0)
        .radius(radius::CONTROL)
        .fill(t.base)
        .color(t.text)
        .caret_color(t.text)
        .border(HAIRLINE, t.field_border)
        .hover_border(t.field_border_hover)
        .focus_within_ring(1.0, -1.0, t.focus)
}

/// Gives the kit's select the look of a secondary button: it is pressed, not typed in.
pub fn select_look(t: &Theme, select: El) -> El {
    t.button_rim(select.h(32.0).pl(12.0).radius(radius::CONTROL).fill(t.control))
        .hover_fill(t.control_hover)
        .focus_ring(1.0, -1.0, t.focus)
}

/// A one-line field, 32px high. The caller binds it with `on_edit`.
pub fn field(t: &Theme, key: &str, name: &str, value: &TextEdit) -> El {
    field_look(t, text_input(value, UI).single_line()).h(32.0).align_y(Align::Center).key(key.to_owned()).label(name)
}

/// A field of several lines, that grows with its text. Tab leaves it; Ctrl or ⌘ with Return submits.
pub fn area_field(t: &Theme, key: &str, name: &str, value: &TextEdit) -> El {
    field_look(t, bare_field(t, key, name, value)).py(8.0).min_h(96.0)
}

/// A text of several lines without a frame of its own, for a box that gives it one.
pub fn bare_field(t: &Theme, key: &str, name: &str, value: &TextEdit) -> El {
    text_input(value, UI)
        .return_inserts_newline(true)
        .indent_with_tab(false)
        .wrap_anywhere()
        .color(t.text)
        .caret_color(t.text)
        .key(key.to_owned())
        .label(name)
}

pub fn secret_field(t: &Theme, key: &str, name: &str, value: &SecretInput) -> El {
    field_look(t, secret_input(value, UI).single_line()).h(32.0).align_y(Align::Center).key(key.to_owned()).label(name)
}

/// A value to read, in the shape of a field.
pub fn locked_field(t: &Theme, key: &str, name: &str, value: &str) -> El {
    row()
        .key(key.to_owned())
        .h(32.0)
        .px(12.0)
        .center_y()
        .radius(radius::CONTROL)
        .fill(t.base)
        .border(HAIRLINE, t.border_solid)
        .role("textbox")
        .label(name)
        .description(value.to_owned())
        .disabled(true)
        .child(label(value, UI, t.text_secondary).truncate())
}

/// The box of a checkbox, which its row makes pressable.
pub fn tick(t: &Theme, on: bool) -> El {
    let border = if on { t.primary } else { t.field_border };
    let tick = el().size(14.0, 14.0).radius(radius::SMALL).center().border(HAIRLINE, border);
    if on { tick.fill(t.primary).child(el().size(6.0, 6.0).radius(2.0).fill(t.primary_text)) } else { tick }
}

/// The two-letter square or the round photo; `size` is its side.
struct Badge<'a> {
    size: f32,
    radius: f32,
    letters: f32,
    name: &'a str,
    color: Color,
}

fn badge(look: &Badge, image: Option<&rune::Image>) -> El {
    let shape = el().size(look.size, look.size).radius(look.radius).center().a11y_hidden();
    if let Some(image) = image {
        return shape.pixels_fit(image.pixels(), SurfaceFit::Fill);
    }
    let style = TextStyle::new(look.letters, 600.0).lh(look.letters);
    shape.fill(look.color).child(label(initials(look.name), style, letters_on(look.color)))
}

/// The photo of the person, or their initials: a circle of 28px.
pub fn avatar(images: &Images, account: &Account) -> El {
    photo(&account.name, account.avatar.as_deref().and_then(|path| images.get(path)))
}

pub fn photo(name: &str, image: Option<&rune::Image>) -> El {
    badge(&Badge { size: 28.0, radius: 14.0, letters: 11.0, name, color: identity(name) }, image)
}

/// Menus and dialogs grow out of where they open, from 98% of their size, with a fade: in 120ms, out in 90ms.
pub fn pop_in(overlay: El) -> El {
    let springs = rune::SpringPair::new(rune::Spring::new(APPEAR, 0.0), rune::Spring::new(DISAPPEAR, 0.0));
    overlay.transition(rune::Transition::scale(0.98).combined(rune::Transition::opacity()).springs(springs))
}

/// A menu that opens on its first item. With `Cx::web_focus` one of `Menu::new` keeps the focus to itself, where the
/// arrows do nothing.
#[expect(clippy::disallowed_methods, reason = "the one place that gives it the focus")]
pub fn menu(key: impl Into<String>) -> rune_kit::Menu {
    let key = key.into();
    let surface = format!("{key}-menu");
    rune_kit::Menu::new(key).on_toggle_tx(move |_: &mut State, tx: &mut Tx| {
        let ring = tx.focus_visible();
        tx.focus_next_in(&surface, ring);
    })
}

/// A menu that opens on its item keyed `first`: the one chosen, or a field.
#[expect(clippy::disallowed_methods, reason = "it gives it the focus")]
pub fn opens_on(key: impl Into<String>, first: impl Into<String>) -> rune_kit::Menu {
    let first = first.into();
    rune_kit::Menu::new(key).on_toggle_tx(move |_: &mut State, tx: &mut Tx| {
        let ring = tx.focus_visible();
        tx.focus_when_shown(&first, ring);
    })
}

/// A circle of 18px, for the rows of a list.
pub fn small_photo(name: &str, image: Option<&rune::Image>) -> El {
    badge(&Badge { size: 18.0, radius: 9.0, letters: 8.0, name, color: identity(name) }, image)
}

/// The sizes of a workspace's logo: in the menu, the sidebar and the settings.
#[derive(Clone, Copy)]
pub enum LogoSize {
    Menu,
    Sidebar,
    Settings,
}

pub fn workspace_logo(images: &Images, workspace: &Workspace, size: LogoSize) -> El {
    logo(&workspace.name, &workspace.color, workspace.icon.as_deref().and_then(|path| images.get(path)), size)
}

pub fn logo(name: &str, color: &str, image: Option<&rune::Image>, size: LogoSize) -> El {
    let (size, radius, letters) = match size {
        LogoSize::Menu => (18.0, 4.0, 9.0),
        LogoSize::Sidebar => (20.0, 4.0, 10.0),
        LogoSize::Settings => (28.0, 6.0, 12.0),
    };
    badge(&Badge { size, radius, letters, name, color: vivid(color) }, image)
}

pub fn section(t: &Theme, name: &str, first: bool) -> El {
    label(name, SECTION, t.text).role("heading").level(2).mb(12.0).mt(if first { 0.0 } else { 48.0 })
}

/// Rows in a tray, with a line between them that stops 16px short of its edges.
pub fn card(t: &Theme, rows: impl IntoIterator<Item = El>) -> El {
    let card = col().w_full().radius(radius::CARD).clip_rounded(radius::CARD).fill(t.sub);
    let rows: Vec<El> = rows.into_iter().collect();
    let last = rows.len().saturating_sub(1);
    rows.into_iter().enumerate().fold(card, |card, (at, row)| {
        let card = if at == 0 { card } else { card.child(el().h(HAIRLINE).mx(16.0).fill(t.border_solid)) };
        // The first and the last take the corners of the tray: a focus ring or a hover then turns with it.
        let (top, bottom) = (if at == 0 { radius::CARD } else { 0.0 }, if at == last { radius::CARD } else { 0.0 });
        card.child(row.corners([top, top, bottom, bottom]))
    })
}

/// A settings row: what it is at the left, its control at the right, or below on a narrow window.
pub fn setting(t: &Theme, name: &str, help: &str, control: El, narrow: bool) -> El {
    setting_with(name_and_help(t, name, help), control, narrow)
}

pub fn name_and_help(t: &Theme, name: &str, help: &str) -> El {
    let words = col().gap(2.0).child(label(name, UI_MEDIUM, t.text));
    if help.is_empty() { words } else { words.child(label(help, UI, t.text_secondary).wrap()) }
}

pub fn setting_with(words: El, control: El, narrow: bool) -> El {
    let line = if narrow { col() } else { row().center_y() };
    let words = if narrow { words } else { words.grow(1.0).min_w(0.0) };
    line.w_full().min_h(60.0).py(12.0).px(16.0).gap(12.0).child(words).child(control)
}

/// What was saved, or what went wrong, above the form. `State::done` and `State::fail` have it read aloud: a live
/// region mounted with its text is not read by every reader, nor the same words twice.
pub fn notice(t: &Theme, notice: &Notice) -> El {
    let (fill, message) = match notice {
        Notice::Done(message) => (t.success_tint, message),
        Notice::Error(message) => (t.danger_tint, message),
    };
    row()
        .key("notice")
        .w_full()
        .mb(16.0)
        .py(8.0)
        .px(12.0)
        .radius(radius::CONTROL)
        .fill(fill)
        .child(label(message.clone(), UI, t.text).wrap().grow(1.0))
}

/// One line of the sidebar. The caller adds where it goes.
pub fn nav_item(t: &Theme, glyph: El, name: &str, active: bool) -> El {
    let ink = if active { t.text } else { t.text_secondary };
    let item = row().h(28.0).w_full().px(8.0).gap(8.0).center_y().radius(radius::CONTROL).hover_group().label(name);
    // Where one is shows as a lighter line, and nothing else: the plum is kept for what waits.
    let item = item
        .child(glyph.color(ink).group_color(t.text))
        .child(label(name, UI_MEDIUM, ink).group_color(t.text).truncate());
    if active { item.fill(t.translucent_strong).current(rune::Current::Page) } else { item.hover_fill(t.translucent) }
}

/// The title of a part of the sidebar that folds: a press hides what is under it.
pub fn nav_fold(t: &Theme, name: &str, open: bool) -> El {
    let glyph = if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT };
    row()
        .h(28.0)
        .mt(16.0)
        .px(8.0)
        .gap(2.0)
        .center_y()
        .radius(radius::CONTROL)
        .role("button")
        .expanded(open)
        .label(name)
        .hover_group()
        .hover_fill(t.translucent)
        .child(label(name, MINI_MEDIUM, t.text_secondary).group_color(t.text))
        .child(icon(glyph, 14.0).color(t.text_tertiary).a11y_hidden())
}

pub fn nav_icon(glyph: &'static Icon) -> El {
    icon(glyph, 16.0)
}

pub fn nav_section(t: &Theme, name: &str) -> El {
    row().h(28.0).mt(16.0).px(8.0).center_y().child(label(name, MINI_MEDIUM, t.text_secondary))
}

/// The window around a screen: the sidebar in the chrome, the content in an inset panel.
pub fn frame(s: &State, t: &Theme, window: (f32, f32), sidebar: El, main: El, layer: &mut Vec<El>) -> El {
    let narrow = window.0 <= crate::theme::NARROW;
    let sidebar = sidebar.gap(1.0).pt(8.0).px(8.0).pb(12.0).role("navigation").label(t!("ui.sidebar"));
    if window.0 <= crate::theme::COMPACT {
        return phone_frame(s, t, window, sidebar, main, layer);
    }
    let sidebar = sidebar.w(sidebar_width(narrow)).h_full();
    let main = main.grow(1.0).min_h(0.0).w_full().role("main");
    // A page made of compartments draws each of them; any other is one compartment.
    let main = if OPEN.get() { main } else { main.radius(radius::DIALOG).clip_rounded(radius::DIALOG).fill(t.base) };
    // Padding around the panel, not margins on it: a page as high as its parent would go over them.
    let main = col().grow(1.0).min_w(0.0).h_full().py(8.0).pr(8.0).child(main);
    row().w_full().h_full().items_stretch().child(sidebar).child(main)
}

/// On a phone: the page on the whole screen, under a bar whose button opens the sidebar over it.
fn phone_frame(s: &State, t: &Theme, window: (f32, f32), sidebar: El, main: El, layer: &mut Vec<El>) -> El {
    if s.drawer {
        let close = |s: &mut State| s.drawer = false;
        let panel =
            sidebar.key("drawer").w(280.0_f32.min(window.0 - 48.0)).h(window.1).fill(t.chrome).modal(true, close);
        let scrim = el().key("drawer-scrim").grow(1.0).h(window.1).a11y_hidden().on_press(close);
        layer.push(
            row()
                .key("drawer-layer")
                .absolute(crate::ui::origin().0, crate::ui::origin().1)
                .size(window.0, window.1)
                .fill(t.overlay)
                .child(panel)
                .child(scrim),
        );
    }
    let open = icon_button(t, &icons::MENU, t!("ui.open-menu"))
        .key("drawer-open")
        .size(40.0, 40.0)
        .hover_fill(t.tertiary_hover)
        .on_press(|s: &mut State| s.drawer = true);
    let offline = s
        .client
        .offline()
        .then(|| label(t!("ui.offline"), MINI_MEDIUM, t.text_secondary).key("offline").role("status"));
    let bar = row().key("compact-bar").h(44.0).px(4.0).center_y().fill(t.chrome).child(open).children(offline);
    let main = main.grow(1.0).min_h(0.0).w_full().fill(if OPEN.get() { t.chrome } else { t.base }).role("main");
    col().w_full().h_full().child(bar).child(el().w_full().h(HAIRLINE).fill(t.border).a11y_hidden()).child(main)
}

thread_local! {
    /// Where the safe area starts on the screen, as the root view found it for the frame it draws. Per thread, as
    /// tests draw several apps at once.
    #[cfg_attr(target_os = "android", expect(clippy::missing_const_for_thread_local, reason = "it is const: \
        clippy misreads Android's thread locals"))]
    static ORIGIN: Cell<(f32, f32)> = const { Cell::new((0.0, 0.0)) };
    /// Whether the screen is a phone's.
    #[cfg_attr(target_os = "android", expect(clippy::missing_const_for_thread_local, reason = "as above"))]
    static COMPACT: Cell<bool> = const { Cell::new(false) };
    /// How much room the lines of the frame being drawn take.
    #[cfg_attr(target_os = "android", expect(clippy::missing_const_for_thread_local, reason = "as above"))]
    static DENSITY: Cell<crate::theme::Density> = const { Cell::new(crate::theme::Density::Comfortable) };
    /// The page being drawn is made of compartments: the frame leaves the lacquer bare around them.
    #[cfg_attr(target_os = "android", expect(clippy::missing_const_for_thread_local, reason = "as above"))]
    static OPEN: Cell<bool> = const { Cell::new(false) };
    /// How wide the window being drawn is.
    #[cfg_attr(target_os = "android", expect(clippy::missing_const_for_thread_local, reason = "as above"))]
    static WIDTH: Cell<f32> = const { Cell::new(0.0) };
}

/// The width of the window, for what is laid over a page from its right edge.
pub fn page_width() -> f32 {
    WIDTH.get()
}

/// Said by a page that draws its own compartments, before the frame is made around it.
pub fn open_box() {
    OPEN.set(true);
}

/// Keeps the page on screen among the favorites of the sidebar, or takes it out.
pub fn favorite_button(s: &State, t: &Theme) -> El {
    let on = s.favorites.contains(&s.route.url());
    let name = if on { t!("shell.remove-favorite") } else { t!("shell.add-favorite") };
    let star = icon_button(t, if on { &icons::STAR_ON } else { &icons::STAR }, name).key("favorite").help(name);
    let star = if on { star.color(t.text) } else { star };
    star.hover_fill(t.tertiary_hover).on_press(|s: &mut State| s.toggle_favorite())
}

/// A compartment of the box: what a page is made of, on the lacquer of the chrome. Its color alone says where it ends.
pub fn tile(t: &Theme) -> El {
    col().w_full().radius(radius::CARD).clip_rounded(radius::CARD).fill(t.base)
}

/// A choice among two or three, all in sight: the one chosen is a key raised from the groove the others lie in.
pub fn segments<const N: usize>(
    t: &Theme,
    key: &str,
    name: &str,
    options: [(&'static str, &str); N],
    current: &str,
    choose: fn(&mut State, &'static str, &mut Tx),
) -> El {
    let group = row().key(key.to_owned()).h(32.0).px(2.0).gap(2.0).center_y().radius(radius::CONTROL);
    let group = group.fill(t.translucent_strong).role("radiogroup").label(name);
    options.into_iter().fold(group, |group, (id, words)| {
        let on = id == current;
        let ink = if on { t.text } else { t.text_secondary };
        let segment = row().key(format!("{key}-{id}")).h(28.0).px(12.0).center().radius(radius::CONTROL - 2.0);
        let segment = segment.role("radio").checked(on).label(words).focus_ring(1.0, -1.0, t.focus);
        let segment = segment.child(label(words, MINI_MEDIUM, ink));
        let segment = if on { t.raise_low(segment.fill(t.raised)) } else { segment.hover_fill(t.translucent) };
        group.child(segment.on_press(move |s: &mut State, tx: &mut Tx| choose(s, id, tx)))
    })
}

/// Rounds each corner by itself, from the top left clockwise: a compartment made of several lines.
pub fn corners(el: El, radii: [f32; 4]) -> El {
    el.corners(radii)
}

pub fn set_screen(left: f32, top: f32, width: f32, density: crate::theme::Density) {
    ORIGIN.set((left, top));
    COMPACT.set(width <= crate::theme::COMPACT);
    DENSITY.set(density);
    OPEN.set(false);
    WIDTH.set(width);
}

/// The height of a line of a list, as the person chose it.
pub fn row_height() -> f32 {
    DENSITY.get().row()
}

/// Where what covers the window starts: below the status bar of a phone, beside its notch.
pub fn origin() -> (f32, f32) {
    ORIGIN.get()
}

/// A phone's screen: the page alone, with fewer columns.
pub fn compact() -> bool {
    COMPACT.get()
}

/// How wide the page is beside the sidebar, or without it on a phone.
pub fn main_width(window: (f32, f32)) -> f32 {
    if window.0 <= crate::theme::COMPACT {
        window.0
    } else {
        window.0 - sidebar_width(window.0 <= crate::theme::NARROW) - 8.0
    }
}

pub const fn sidebar_width(narrow: bool) -> f32 {
    if narrow { 200.0 } else { 244.0 }
}

pub fn pill(t: &Theme, name: &str) -> El {
    row().h(20.0).px(8.0).center_y().radius(10.0).fill(t.translucent_strong).child(label(name, MINI, t.text_secondary))
}

/// The square beside a team's name: the first letter of its key, on a color of its own.
pub fn team_mark(key: &str, size: f32) -> El {
    let letter = key.chars().next().map(String::from).unwrap_or_default();
    let style = TextStyle::new(size * 0.6, 600.0).lh(size);
    el().size(size, size)
        .radius(radius::SMALL)
        .center()
        .fill(identity(key))
        .child(label(letter, style, Color::WHITE))
        .a11y_hidden()
}

/// A tab of a header, a pill 28px high. `words` is what it shows, `name` what it is called.
pub fn tab(t: &Theme, name: &str, words: &str, active: bool) -> El {
    let ink = if active { t.title } else { t.text_secondary };
    let tab =
        row().h(26.0).px(10.0).center_y().radius(radius::CONTROL).label(name).child(label(words, MINI_MEDIUM, ink));
    // The one chosen lies a tone above the lid. Ink is kept for the one button that acts.
    if active { tab.fill(t.translucent_strong) } else { tab.hover_fill(t.tertiary_hover) }
}

pub fn chevron(t: &Theme) -> El {
    icon(&icons::CHEVRON_RIGHT, 14.0).color(t.text_tertiary).a11y_hidden()
}

/// The box of the logo, empty: a large compartment with the icon where the plum goes, and two small ones.
fn empty_box(t: &Theme, glyph: &'static Icon) -> El {
    let part = || el().radius(radius::FLOATING).fill(t.card);
    let large = part().size(60.0, 76.0).center().child(icon(glyph, 28.0).color(t.text_tertiary));
    let small = col().gap(4.0).child(part().size(28.0, 36.0)).child(part().size(28.0, 36.0));
    row().gap(4.0).px(6.0).py(6.0).radius(radius::DIALOG).fill(t.sub).a11y_hidden().child(large).child(small)
}

/// The same empty state everywhere, as in Linear: a large thin icon, a title, a line, and what to do next.
pub fn empty_state(t: &Theme, glyph: &'static Icon, title: &str, words: &str, action: Option<El>) -> El {
    let empty = col()
        .key("empty-state")
        .w_full()
        .max_w(320.0)
        .items_center()
        .child(empty_box(t, glyph).mb(20.0))
        .child(label(title, SECTION, t.title).role("heading").level(2).mb(4.0))
        .child(label(words, UI, t.text_secondary).wrap().w_full().align(rune::Align::Center))
        .children(action.map(|action| action.mt(16.0)));
    col().grow(1.0).center().px(16.0).child(empty).child(el().h_frac(0.1))
}
