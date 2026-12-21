//! The login screen. On the web its fields are real fields of one form, so password managers fill them.

use rune::{Align, Autofill, El, EnterKeyHint, InputMode, LiveRegion, Tx, col, el, secret_input, text_input};

use crate::state::State;
use crate::theme::{HAIRLINE, LARGE, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{Tone, button_box, label};

pub fn view(s: &State, t: &Theme) -> El {
    let logo = el().size(48.0, 48.0).radius(10.0).role("img").label("Bento").self_center();
    let logo = match if t.dark { &s.images.symbol } else { &s.images.symbol_dark } {
        Some(symbol) => logo.pixels(symbol.pixels()),
        None => logo,
    };
    let mut form = col().w_full().gap(16.0).mt(24.0).role("form").label("Log in to Bento");
    if let Some(error) = &s.login.error {
        let message = label(error.clone(), UI, t.danger_text).wrap().align(Align::Center);
        form = form.child(message.key("login-error").role("alert").live_region(LiveRegion::Assertive));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let server = text_input(&s.login.server, UI).on_edit(|s: &mut State| &mut s.login.server);
        form = form.child(
            pill_field(t, server, "server", "Server", "Server address")
                .on_submit(State::submit_login)
                // The buttons of its providers follow the address.
                .on_focus_change(|s: &mut State, on, _: &mut Tx| {
                    if !on {
                        s.find_server();
                    }
                })
                .input_mode(InputMode::Url)
                .autofill(Autofill::Url),
        );
    }
    let email = text_input(&s.login.email, UI).on_edit(|s: &mut State| &mut s.login.email);
    let password = secret_input(&s.login.password, UI).on_secret_edit(|s: &mut State| &mut s.login.password);
    let submit = button_box(t, Tone::Primary, !s.busy)
        .key("submit")
        .h(44.0)
        .w_full()
        .radius(radius::PILL)
        .label("Continue with email")
        .child(label("Continue with email", UI_MEDIUM, t.accent_text));
    let submit = if s.busy { submit } else { submit.on_press(State::submit_login) };
    form = form
        .child(
            pill_field(t, email, "email", "Email", "Enter your email address…")
                .on_submit(State::submit_login)
                .input_mode(InputMode::Email)
                .autofill(Autofill::Email),
        )
        .child(
            pill_field(t, password, "password", "Password", "Password")
                .autofill(Autofill::CurrentPassword)
                .on_submit(State::submit_login),
        )
        .child(submit);
    if s.login.away.is_some() {
        let words = label("Finish signing in in your browser, then come back here.", UI, t.text_secondary);
        let cancel = button_box(t, Tone::Secondary, true).key("away-cancel").h(44.0).w_full().radius(radius::PILL);
        form = form
            .child(words.wrap().align(Align::Center).key("away").role("status").live_region(LiveRegion::Polite))
            .child(
                cancel
                    .label("Cancel")
                    .child(label("Cancel", UI_MEDIUM, t.text))
                    .on_press(|s: &mut State| s.login.away = None),
            );
    } else {
        form = form.children(providers(s, t));
    }
    let foot = label("Accounts are created by your workspace admin.", UI, t.text_secondary)
        .wrap()
        .align(Align::Center)
        .mt(32.0);
    let card = col()
        .w(288.0)
        .mt(144.0)
        .child(logo)
        .child(label("Log in to Bento", LARGE, t.text).role("heading").level(1).self_center().mt(32.0))
        .child(form)
        .child(foot);
    col().w_full().h_full().items_center().pt(48.0).pb(88.0).fill(t.base).role("main").child(card)
}

/// A button for each provider of the server.
fn providers(s: &State, t: &Theme) -> Vec<El> {
    #[cfg(not(target_arch = "wasm32"))]
    if !s.at_typed_server() {
        return Vec::new();
    }
    let list = s.instance.iter().flat_map(|instance| &instance.providers);
    let button = |provider: &bento_api::SignInProvider| {
        let (name, id) = (format!("Continue with {}", provider.name), provider.id.clone());
        let button = button_box(t, Tone::Secondary, !s.busy)
            .key(format!("provider-{id}"))
            .h(44.0)
            .w_full()
            .px(18.0)
            .radius(radius::PILL)
            .label(name.clone())
            .child(label(name, UI_MEDIUM, t.text).truncate());
        // A page of the server, not a screen: the browser leaves for it.
        #[cfg(target_arch = "wasm32")]
        let button = button.href(format!("/auth/start/{id}"));
        if s.busy { button } else { button.on_press(move |s: &mut State, tx: &mut Tx| s.sign_in_with(&id, tx)) }
    };
    list.map(button).collect()
}

pub fn pill_field(t: &Theme, field: El, key: &str, name: &str, placeholder: &str) -> El {
    field
        .single_line()
        .key(key.to_owned())
        .label(name)
        .required(true)
        .w_full()
        .h(44.0)
        .px(18.0)
        .align_y(Align::Center)
        .radius(radius::PILL)
        .fill(t.base)
        .color(t.text)
        .caret_color(t.text)
        .border(HAIRLINE, t.border_solid)
        .hover_border(t.border_solid_hover)
        .focus_within_ring(1.0, -1.0, t.accent)
        .placeholder(placeholder, t.text_tertiary)
        .enter_key_hint(EnterKeyHint::Go)
}
