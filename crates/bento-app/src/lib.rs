//! The Bento client: one Rune app, native, on phones and in the browser (ADR-0001).
//! `cargo run -p bento-app -- --snap out.png` draws it without a window.

// First, so that `t!` and `tn!` reach every module.
#[macro_use]
mod i18n;
mod actions;
mod admin;
mod agents;
mod ai_providers;
mod api_keys;
mod assist;
mod attachments;
mod attention;
mod blocks;
mod board;
mod budgets;
mod changes;
mod client;
mod code;
mod comments;
mod compose;
mod connected_apps;
mod consent;
mod criteria;
mod cycles;
mod decisions;
mod documents;
mod drafts;
mod enroll;
mod evidence;
mod exports;
mod extensions;
mod filters;
mod first_steps;
mod forges;
mod forms;
mod github;
mod icons;
mod inbox;
mod initiatives;
mod insights;
mod issue;
mod issues;
mod labels;
mod links;
mod list;
mod live;
mod login;
mod members;
mod merge_rules;
mod notify;
mod occurrences;
mod open_sessions;
mod pages;
mod palette;
mod people;
mod preference;
mod presence;
mod project_github;
mod project_updates;
mod projects;
mod prose;
mod providers;
mod pull_requests;
mod recurring;
mod refs;
mod repositories;
mod review;
mod rounds;
mod route;
mod runners;
mod search;
mod security;
mod sessions;
mod settings;
mod shell;
mod shortcuts;
mod snooze;
mod state;
mod states;
mod teams;
mod templates;
#[cfg(test)]
mod tests;
mod theme;
mod ui;
#[cfg(not(target_arch = "wasm32"))]
mod update;
mod views;
mod webhooks;
mod workflow;

use std::rc::Rc;

use rune::{App, AppSpec, Cursor, Cx, El, el};

use crate::route::Route;
use crate::state::{Session, State};
use crate::theme::Theme;

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = s.theme.dark(cx.system_dark());
    let t = &Rc::new(Theme::with(dark, s.look_in(dark)));
    // Before the window is measured: its size is then in the points of that zoom.
    cx.zoom(s.text_size.zoom());
    // On a phone: what the status bar, the notch and the keyboard leave of the screen.
    let [top, right, bottom, left] = cx.safe_area();
    let bottom = bottom.max(cx.keyboard_inset());
    let (width, height) = cx.window_size();
    let window = ((width - left - right).max(0.0), (height - top - bottom).max(0.0));
    ui::set_screen(left, top, window.0, s.density);
    if s.still {
        cx.reduced_motion(true);
    }
    cx.web_focus();
    cx.focus_ring(2.0, 2.0, t.focus);
    // The hand over all that can be pressed, so it reads as a link; fields keep their caret.
    cx.press_cursor(Cursor::Pointer);
    let mut layer = Vec::new();
    let page = match (&s.session, &s.route) {
        (Session::Unknown, _) => el(),
        (_, Route::Invite(_)) => members::invite_view(s, t).key("invite"),
        (_, Route::ResetPassword(_)) => login::reset_view(s, t).key("reset"),
        (Session::Out, Route::ForgotPassword) => login::forgot_view(s, t).key("forgot"),
        (_, Route::ConfirmSignUp(_)) => login::confirm_view(s, t).key("confirm-sign-up"),
        (_, Route::LinkAccount) => login::link_view(s, t).key("link-account"),
        (Session::Out, Route::SignUp) => login::sign_up_view(s, t).key("sign-up"),
        (Session::Out, _) => login::view(s, t).key("login"),
        (Session::In(_), Route::Consent(_)) => consent::view(s, t).key("consent"),
        (Session::In(account), Route::ConfirmEmail(_)) => {
            security::confirm_view(s, t, account).key("confirm-new-email")
        }
        (Session::In(account), route)
            if route.in_shell()
                && let Some(workspace) = account.current() =>
        {
            shell::view(s, t, account, workspace, window, &mut layer).key("shell")
        }
        (Session::In(account), _) => settings::Page { s, t, account, window, layer: &mut layer }.view().key("settings"),
    };
    // Hover lands at once and fades out in 150 ms, as in Linear.
    let fade = rune::Anim::new(rune::Curve::tween(0.15, rune::Easing::EASE_OUT));
    el().w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .fill(t.chrome)
        .hover_motion_within(rune::Anim::INSTANT, fade)
        .child(page.grow(1.0))
        .children(layer.into_iter().map(ui::pop_in))
}

/// The interface is set in Inter Variable; the desktop carries it, the browser fetches the same file.
#[cfg(not(target_arch = "wasm32"))]
const FONTS: &[&[u8]] = &[include_bytes!("../../../assets/fonts/InterVariable.woff2")];

/// Starts the client: the binary's `main`, and the entry point of the Android library.
pub fn run() {
    i18n::follow(None);
    let spec = AppSpec {
        setup: Some(|s: &mut State, wake| {
            s.setup(wake);
            s.start();
        }),
        poll: Some(state::poll),
        on_key: Some(shell::on_key),
        families: ("Inter Variable, Inter", "ui-monospace, IBM Plex Mono"),
        #[cfg(not(target_arch = "wasm32"))]
        fonts: FONTS,
        ..AppSpec::new("Bento", (1280.0, 800.0), State::default, view)
    };
    let app = App::new(spec).on_url_change(state::on_url_change);
    // Code is never in the first frame: the mono font comes after it.
    #[cfg(target_arch = "wasm32")]
    let app =
        app.font_url("/assets/fonts/InterVariable.woff2").font_url_later("/assets/fonts/IBMPlexMono-Regular.woff2");
    notify::attach(app).color_scheme(preference::theme().scheme()).run();
}
