//! The login screen. On the web its fields are real fields of one form, so password managers fill them.

use rune::{Align, Autofill, El, EnterKeyHint, InputMode, LiveRegion, Tx, col, el, row, secret_input, text_input};

use crate::route::Route;
use crate::state::State;
use crate::theme::{HAIRLINE, LARGE, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{Tone, button_box, label, link, locked_field};

pub fn view(s: &State, t: &Theme) -> El {
    let logo = el().size(48.0, 48.0).radius(10.0).role("img").label("Bento").self_center();
    let logo = match if t.dark { &s.images.symbol } else { &s.images.symbol_dark } {
        Some(symbol) => logo.pixels(symbol.pixels()),
        None => logo,
    };
    let mut form = col().w_full().gap(16.0).mt(24.0).role("form").label(t!("login.log-in-to-bento"));
    if let Some(error) = &s.login.error {
        let message = label(error.clone(), UI, t.danger_text).wrap().align(Align::Center);
        form = form.child(message.key("login-error").role("alert").live_region(LiveRegion::Assertive));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let server = text_input(&s.login.server, UI).on_edit(|s: &mut State| &mut s.login.server);
        let server = tall_field(t, server, "server", t!("login.server"), t!("login.server-address"));
        form = form.child(labelled(
            t,
            t!("login.server"),
            checked(s, "server", server)
                .on_submit(State::submit_login)
                // The buttons of its providers follow the address.
                .on_focus_change(|s: &mut State, on, _: &mut Tx| {
                    if !on {
                        s.find_server();
                    }
                })
                .input_mode(InputMode::Url)
                .autofill(Autofill::Url),
        ));
    }
    let email = text_input(&s.login.email, UI).on_edit(|s: &mut State| &mut s.login.email);
    let password = secret_input(&s.login.password, UI).on_secret_edit(|s: &mut State| &mut s.login.password);
    let submit = button_box(t, Tone::Primary, !s.busy)
        .key("submit")
        .h(44.0)
        .w_full()
        .radius(radius::FLOATING)
        .label(t!("login.continue-with-email"))
        .child(label(t!("login.continue-with-email"), UI_MEDIUM, t.primary_text));
    let submit = if s.busy { submit } else { submit.on_press(State::submit_login) };
    let email = checked(s, "email", tall_field(t, email, "email", t!("common.email"), t!("login.email-placeholder")));
    let password =
        checked(s, "password", tall_field(t, password, "password", t!("common.password"), t!("common.password")));
    form = form
        .child(labelled(
            t,
            t!("common.email"),
            email.on_submit(State::submit_login).input_mode(InputMode::Email).autofill(Autofill::Email),
        ))
        .child(labelled(
            t,
            t!("common.password"),
            password.autofill(Autofill::CurrentPassword).on_submit(State::submit_login),
        ))
        .children(code_field(s, t, State::submit_login))
        .child(submit);
    if can_reset(s) {
        form = form.child(text_link(t, "forgot", t!("login.forgot-password"), Route::ForgotPassword));
    }
    if s.login.away.is_some() {
        let words = label(t!("login.finish-in-browser"), UI, t.text_secondary);
        let cancel = button_box(t, Tone::Secondary, true).key("away-cancel").h(44.0).w_full().radius(radius::FLOATING);
        form = form
            .child(words.wrap().align(Align::Center).key("away").role("status").live_region(LiveRegion::Polite))
            .child(
                cancel
                    .label(t!("common.cancel"))
                    .child(label(t!("common.cancel"), UI_MEDIUM, t.text))
                    .on_press(|s: &mut State| s.login.away = None),
            );
    } else {
        form = form.children(providers(s, t));
    }
    let foot = if can_sign_up(s) {
        text_link(t, "sign-up", t!("login.no-account"), Route::SignUp).mt(32.0)
    } else {
        label(t!("login.accounts-by-admin"), UI, t.text_secondary).wrap().align(Align::Center).mt(32.0)
    };
    let card = col()
        .w(288.0)
        .child(logo)
        .child(label(t!("login.log-in-to-bento"), LARGE, t.text).role("heading").level(1).self_center().mt(32.0))
        .child(form)
        .child(foot);
    boxed(t, card)
}

/// Whether the server sends email, so a forgotten password can be reset.
fn can_reset(s: &State) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if !s.at_typed_server() {
        return false;
    }
    s.instance.as_ref().is_some_and(|instance| instance.password_reset)
}

/// Whether the server lets people ask for an account.
fn can_sign_up(s: &State) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if !s.at_typed_server() {
        return false;
    }
    s.instance.as_ref().is_some_and(|instance| instance.sign_up)
}

/// Small words that open another screen.
pub fn text_link(t: &Theme, key: &str, words: &str, to: Route) -> El {
    let words = row()
        .key(key.to_owned())
        .h(28.0)
        .px(8.0)
        .center_y()
        .self_center()
        .radius(radius::CONTROL)
        .hover_group()
        .label(words)
        .child(label(words, UI, t.text_secondary).group_color(t.text));
    link(words, to)
}

/// The logo, a heading and what goes under it, in the middle of the screen, as the login.
pub fn screen(s: &State, t: &Theme, heading: &str, body: impl IntoIterator<Item = El>) -> El {
    boxed(t, card_of(s, t, heading, (288.0, 0.0), body))
}

/// The one compartment of a screen with nobody signed in, in the middle of the lacquer.
fn boxed(t: &Theme, card: El) -> El {
    let part = crate::ui::tile(t).w(352.0).px(32.0).py(40.0).items_center().child(card);
    col().w_full().h_full().items_center().px(16.0).pt(96.0).pb(48.0).fill(t.chrome).role("main").child(part)
}

/// What `screen` holds, of this width and so far from the top.
pub fn card_of(
    s: &State,
    t: &Theme,
    heading: &str,
    (width, top): (f32, f32),
    body: impl IntoIterator<Item = El>,
) -> El {
    let logo = el().size(48.0, 48.0).radius(10.0).role("img").label("Bento").self_center();
    let logo = match if t.dark { &s.images.symbol } else { &s.images.symbol_dark } {
        Some(symbol) => logo.pixels(symbol.pixels()),
        None => logo,
    };
    col()
        .w_full()
        .max_w(width)
        .mt(top)
        .gap(16.0)
        .child(logo)
        .child(label(heading, LARGE, t.text).role("heading").level(1).self_center().mt(16.0))
        .children(body)
}

fn words(t: &Theme, words: impl Into<String>) -> El {
    label(words.into(), UI, t.text_secondary).wrap().align(Align::Center)
}

pub fn alert(t: &Theme, error: Option<&String>) -> Option<El> {
    let error = label(error?.clone(), UI, t.danger_text).wrap().align(Align::Center);
    Some(error.key("login-error").role("alert").live_region(LiveRegion::Assertive))
}

pub fn primary(s: &State, t: &Theme, key: &str, name: &str, then: fn(&mut State, &mut Tx)) -> El {
    let button = button_box(t, Tone::Primary, !s.busy)
        .key(key.to_owned())
        .h(44.0)
        .w_full()
        .radius(radius::FLOATING)
        .label(name)
        .child(label(name, UI_MEDIUM, t.primary_text));
    if s.busy { button } else { button.on_press(then) }
}

/// `/forgot-password`: an email to send a link to. What comes back says nothing of whether it has an account.
pub fn forgot_view(s: &State, t: &Theme) -> El {
    let back = text_link(t, "back-to-login", t!("login.back-to-log-in"), Route::Login);
    if let Some(email) = &s.login.sent {
        let sent = words(t, t!("login.reset-sent", email = email));
        return screen(
            s,
            t,
            t!("login.check-your-email"),
            [sent.key("sent").role("status").live_region(LiveRegion::Polite), back],
        );
    }
    let email = text_input(&s.login.email, UI).on_edit(|s: &mut State| &mut s.login.email);
    let email = checked(s, "email", tall_field(t, email, "email", t!("common.email"), t!("login.email-placeholder")))
        .on_submit(State::submit_forgot)
        .input_mode(InputMode::Email)
        .autofill(Autofill::Email)
        .enter_key_hint(EnterKeyHint::Send);
    let form = col()
        .w_full()
        .gap(16.0)
        .role("form")
        .label(t!("login.reset-your-password"))
        .children(alert(t, s.login.error.as_ref()))
        .child(labelled(t, t!("common.email"), email))
        .child(primary(s, t, "send-link", t!("login.send-reset-link"), State::submit_forgot));
    let help = words(t, t!("login.forgot-help"));
    screen(s, t, t!("login.reset-your-password"), [help, form, back])
}

/// `/reset-password/{token}`: the link sent by email.
pub fn reset_view(s: &State, t: &Theme) -> El {
    let email = match &s.login.reset {
        None => {
            return screen(s, t, t!("login.choose-new-password"), [words(t, t!("login.opening-link")).role("status")]);
        }
        Some(Err(problem)) => {
            let back = text_link(t, "back-to-login", t!("login.back-to-log-in"), Route::Login);
            return screen(s, t, t!("login.link-does-not-work"), [words(t, problem.clone()), back]);
        }
        Some(Ok(email)) => email,
    };
    // The email too, for password managers to save the new password with it.
    let account =
        locked_field(t, "reset-email", t!("common.email"), email).w_full().h(44.0).px(14.0).radius(radius::FLOATING);
    let password = secret_input(&s.login.password, UI).on_secret_edit(|s: &mut State| &mut s.login.password);
    let password = tall_field(t, password, "new-password", t!("login.new-password"), t!("login.password-placeholder"));
    let password = checked(s, "new-password", password).autofill(Autofill::NewPassword).on_submit(State::submit_reset);
    let form = col()
        .w_full()
        .gap(16.0)
        .role("form")
        .label(t!("login.choose-new-password"))
        .children(alert(t, s.login.error.as_ref()))
        .child(labelled(t, t!("common.email"), account))
        .child(labelled(t, t!("login.new-password"), password))
        .children(code_field(s, t, State::submit_reset))
        .child(primary(s, t, "set-password", t!("login.set-password"), State::submit_reset));
    let help = words(t, t!("login.reset-help"));
    screen(s, t, t!("login.choose-new-password"), [help, form])
}

/// `/sign-up`: a name and an email. The account is made from the link sent to the email.
pub fn sign_up_view(s: &State, t: &Theme) -> El {
    let back = text_link(t, "back-to-login", t!("login.back-to-log-in"), Route::Login);
    if let Some(email) = &s.login.sent {
        let sent = words(t, t!("login.sign-up-sent", email = email));
        return screen(
            s,
            t,
            t!("login.check-your-email"),
            [sent.key("sent").role("status").live_region(LiveRegion::Polite), back],
        );
    }
    let name = text_input(&s.login.name, UI).on_edit(|s: &mut State| &mut s.login.name);
    let name = checked(s, "name", tall_field(t, name, "name", t!("login.full-name"), t!("login.your-name")))
        .autofill(Autofill::Name);
    let email = text_input(&s.login.email, UI).on_edit(|s: &mut State| &mut s.login.email);
    let email = checked(s, "email", tall_field(t, email, "email", t!("common.email"), t!("login.email-placeholder")))
        .input_mode(InputMode::Email)
        .autofill(Autofill::Email);
    let form = col()
        .w_full()
        .gap(16.0)
        .role("form")
        .label(t!("login.create-your-account"))
        .children(alert(t, s.login.error.as_ref()))
        .child(labelled(t, t!("login.full-name"), name.on_submit(State::submit_sign_up)))
        .child(labelled(t, t!("common.email"), email.on_submit(State::submit_sign_up)))
        .child(primary(s, t, "create-account", t!("login.create-account"), State::submit_sign_up));
    let help = words(t, t!("login.sign-up-help"));
    screen(s, t, t!("login.create-your-account"), [help, form, back])
}

/// `/sign-up/{token}`: the link sent to confirm a sign-up. Who opens it chooses the password, which signs in.
pub fn confirm_view(s: &State, t: &Theme) -> El {
    let password = secret_input(&s.login.password, UI).on_secret_edit(|s: &mut State| &mut s.login.password);
    let password = tall_field(t, password, "new-password", t!("common.password"), t!("login.password-placeholder"));
    let password = checked(s, "new-password", password).autofill(Autofill::NewPassword);
    let form = col()
        .w_full()
        .gap(16.0)
        .role("form")
        .label(t!("login.confirm-your-account"))
        .children(alert(t, s.login.error.as_ref()))
        .child(labelled(t, t!("common.password"), password.on_submit(State::submit_confirm)))
        .child(primary(s, t, "create-account", t!("login.create-account"), State::submit_confirm));
    let back = text_link(t, "back-to-login", t!("login.back-to-log-in"), Route::Login);
    screen(s, t, t!("login.confirm-your-account"), [words(t, t!("login.confirm-help")), form, back])
}

/// `/link-account`: what a sign-in with a provider asks before it takes the account that has the email.
pub fn link_view(s: &State, t: &Theme) -> El {
    let link = match &s.login.link {
        None => {
            return screen(s, t, t!("login.link-your-account"), [words(t, t!("login.opening-link")).role("status")]);
        }
        Some(Err(problem)) => {
            let back = text_link(t, "back-to-login", t!("login.back-to-log-in"), Route::Login);
            return screen(s, t, t!("login.link-your-account"), [words(t, problem.clone()).role("alert"), back]);
        }
        Some(Ok(link)) => link,
    };
    let cancel = button_box(t, Tone::Secondary, !s.busy).key("link-cancel").h(44.0).w_full().radius(radius::FLOATING);
    let cancel = cancel.label(t!("common.cancel")).child(label(t!("common.cancel"), UI_MEDIUM, t.text));
    let cancel = if s.busy { cancel } else { cancel.on_press(State::refuse_link) };
    let mut form = col().w_full().gap(16.0).role("form").label(t!("login.link-your-account"));
    let help = if link.asks_password {
        // For password managers to find the password of this account.
        let account = locked_field(t, "email", t!("common.email"), &link.email)
            .w_full()
            .h(44.0)
            .px(14.0)
            .radius(radius::FLOATING);
        let password = secret_input(&s.login.password, UI).on_secret_edit(|s: &mut State| &mut s.login.password);
        let password = tall_field(t, password, "password", t!("common.password"), t!("common.password"))
            .autofill(Autofill::CurrentPassword)
            .on_submit(State::accept_link);
        form = form.child(labelled(t, t!("common.email"), account)).child(labelled(t, t!("common.password"), password));
        words(t, t!("login.link-admin", provider = link.provider))
    } else {
        form = form.child(label(t!("login.link-loses"), UI, t.danger_text).wrap().align(Align::Center).key("loses"));
        words(t, t!("login.link-unproven", email = link.email, provider = link.provider))
    };
    let go = if link.asks_password { t!("login.link-and-log-in") } else { t!("login.link-anyway") };
    let form = form
        .children(code_field(s, t, State::accept_link))
        .children(alert(t, s.login.error.as_ref()))
        .child(primary(s, t, "link-accept", go, State::accept_link))
        .child(cancel);
    screen(s, t, t!("login.link-your-account"), [help, form])
}

/// The code of the second factor, once the server asked for it.
pub fn code_field(s: &State, t: &Theme, then: fn(&mut State, &mut Tx)) -> Option<El> {
    let code = text_input(s.login.code.as_ref()?, UI)
        .on_edit(|s: &mut State| s.login.code.get_or_insert_with(rune::TextEdit::default));
    let code = tall_field(t, code, "code", t!("login.code"), t!("login.code-placeholder"))
        .description(t!("login.code-help"))
        .autofill(Autofill::OneTimeCode)
        .on_submit(then);
    let help = label(t!("login.code-help"), UI, t.text_secondary).wrap().a11y_hidden();
    Some(col().w_full().gap(6.0).child(labelled(t, t!("login.code"), code)).child(help))
}

/// A button for each provider of the server.
fn providers(s: &State, t: &Theme) -> Vec<El> {
    #[cfg(not(target_arch = "wasm32"))]
    if !s.at_typed_server() {
        return Vec::new();
    }
    let list = s.instance.iter().flat_map(|instance| &instance.providers);
    let button = |provider: &bento_api::SignInProvider| {
        let (name, id) = (t!("login.continue-with", name = provider.name), provider.id.clone());
        let button = button_box(t, Tone::Secondary, !s.busy)
            .key(format!("provider-{id}"))
            .h(44.0)
            .w_full()
            .px(14.0)
            .radius(radius::FLOATING)
            .label(name.clone())
            .child(label(name, UI_MEDIUM, t.text).truncate());
        // A page of the server, not a screen: the browser leaves for it.
        #[cfg(target_arch = "wasm32")]
        let button = button.href(s.provider_start(&id));
        if s.busy { button } else { button.on_press(move |s: &mut State, tx: &mut Tx| s.sign_in_with(&id, tx)) }
    };
    list.map(button).collect()
}

/// The name of a field, seen above it. The field has it as its own name, so it is not read twice.
pub fn labelled(t: &Theme, name: &str, field: El) -> El {
    col().w_full().gap(6.0).child(label(name, UI_MEDIUM, t.text).a11y_hidden()).child(field)
}

/// The field the error of the login screens is about says it, as `aria-invalid` and its description.
fn checked(s: &State, key: &str, field: El) -> El {
    match s.login.error.as_ref().filter(|_| s.login.invalid == Some(key)) {
        Some(error) => field.invalid(true).description(error.clone()),
        None => field,
    }
}

pub fn tall_field(t: &Theme, field: El, key: &str, name: &str, placeholder: &str) -> El {
    field
        .single_line()
        .key(key.to_owned())
        .label(name)
        .required(true)
        .w_full()
        .h(44.0)
        .px(14.0)
        .align_y(Align::Center)
        .radius(radius::FLOATING)
        .fill(t.base)
        .color(t.text)
        .caret_color(t.text)
        .border(HAIRLINE, t.field_border)
        .hover_border(t.field_border_hover)
        .focus_within_ring(1.0, -1.0, t.focus)
        .placeholder(placeholder, t.text_tertiary)
        .enter_key_hint(EnterKeyHint::Go)
}
