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
    let mut form = col().w_full().gap(16.0).mt(24.0).role("form").label("Log in to Bento");
    if let Some(error) = &s.login.error {
        let message = label(error.clone(), UI, t.danger_text).wrap().align(Align::Center);
        form = form.child(message.key("login-error").role("alert").live_region(LiveRegion::Assertive));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let server = text_input(&s.login.server, UI).on_edit(|s: &mut State| &mut s.login.server);
        let server = pill_field(t, server, "server", "Server", "Server address");
        form = form.child(labelled(
            t,
            "Server",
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
        .radius(radius::PILL)
        .label("Continue with email")
        .child(label("Continue with email", UI_MEDIUM, t.accent_text));
    let submit = if s.busy { submit } else { submit.on_press(State::submit_login) };
    let email = checked(s, "email", pill_field(t, email, "email", "Email", "Enter your email address…"));
    let password = checked(s, "password", pill_field(t, password, "password", "Password", "Password"));
    form = form
        .child(labelled(
            t,
            "Email",
            email.on_submit(State::submit_login).input_mode(InputMode::Email).autofill(Autofill::Email),
        ))
        .child(labelled(t, "Password", password.autofill(Autofill::CurrentPassword).on_submit(State::submit_login)))
        .child(submit);
    if can_reset(s) {
        form = form.child(text_link(t, "forgot", "Forgot password?", Route::ForgotPassword));
    }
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
    let foot = if can_sign_up(s) {
        text_link(t, "sign-up", "No account? Create one", Route::SignUp).mt(32.0)
    } else {
        label("Accounts are created by your workspace admin.", UI, t.text_secondary)
            .wrap()
            .align(Align::Center)
            .mt(32.0)
    };
    let card = col()
        .w(288.0)
        .mt(144.0)
        .child(logo)
        .child(label("Log in to Bento", LARGE, t.text).role("heading").level(1).self_center().mt(32.0))
        .child(form)
        .child(foot);
    col().w_full().h_full().items_center().pt(48.0).pb(88.0).fill(t.base).role("main").child(card)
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
fn screen(s: &State, t: &Theme, heading: &str, body: impl IntoIterator<Item = El>) -> El {
    let card = card_of(s, t, heading, (288.0, 144.0), body);
    col().w_full().h_full().items_center().pt(48.0).pb(88.0).fill(t.base).role("main").child(card)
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
        .w(width)
        .mt(top)
        .gap(16.0)
        .child(logo)
        .child(label(heading, LARGE, t.text).role("heading").level(1).self_center().mt(16.0))
        .children(body)
}

fn words(t: &Theme, words: impl Into<String>) -> El {
    label(words.into(), UI, t.text_secondary).wrap().align(Align::Center)
}

fn alert(t: &Theme, error: Option<&String>) -> Option<El> {
    let error = label(error?.clone(), UI, t.danger_text).wrap().align(Align::Center);
    Some(error.key("login-error").role("alert").live_region(LiveRegion::Assertive))
}

fn primary(s: &State, t: &Theme, key: &str, name: &str, then: fn(&mut State, &mut Tx)) -> El {
    let button = button_box(t, Tone::Primary, !s.busy)
        .key(key.to_owned())
        .h(44.0)
        .w_full()
        .radius(radius::PILL)
        .label(name)
        .child(label(name, UI_MEDIUM, t.accent_text));
    if s.busy { button } else { button.on_press(then) }
}

/// `/forgot-password`: an email to send a link to. What comes back says nothing of whether it has an account.
pub fn forgot_view(s: &State, t: &Theme) -> El {
    let back = text_link(t, "back-to-login", "Back to log in", Route::Login);
    if let Some(email) = &s.login.sent {
        let sent = words(
            t,
            format!(
                "If an account uses {email}, a link to choose a new password is on its way. It works for 30 minutes."
            ),
        );
        return screen(
            s,
            t,
            "Check your email",
            [sent.key("sent").role("status").live_region(LiveRegion::Polite), back],
        );
    }
    let email = text_input(&s.login.email, UI).on_edit(|s: &mut State| &mut s.login.email);
    let email = checked(s, "email", pill_field(t, email, "email", "Email", "Enter your email address…"))
        .on_submit(State::submit_forgot)
        .input_mode(InputMode::Email)
        .autofill(Autofill::Email)
        .enter_key_hint(EnterKeyHint::Send);
    let form = col()
        .w_full()
        .gap(16.0)
        .role("form")
        .label("Reset your password")
        .children(alert(t, s.login.error.as_ref()))
        .child(labelled(t, "Email", email))
        .child(primary(s, t, "send-link", "Send reset link", State::submit_forgot));
    let help = words(t, "Enter the email of your account, and we will send you a link to choose a new password.");
    screen(s, t, "Reset your password", [help, form, back])
}

/// `/reset-password/{token}`: the link sent by email.
pub fn reset_view(s: &State, t: &Theme) -> El {
    let email = match &s.login.reset {
        None => return screen(s, t, "Choose a new password", [words(t, "Opening the link…").role("status")]),
        Some(Err(problem)) => {
            let back = text_link(t, "back-to-login", "Back to log in", Route::Login);
            return screen(s, t, "This link does not work", [words(t, problem.clone()), back]);
        }
        Some(Ok(email)) => email,
    };
    // The email too, for password managers to save the new password with it.
    let account = locked_field(t, "reset-email", "Email", email).w_full().h(44.0).px(18.0).radius(radius::PILL);
    let password = secret_input(&s.login.password, UI).on_secret_edit(|s: &mut State| &mut s.login.password);
    let password = pill_field(t, password, "new-password", "New password", "8 characters or more");
    let password = checked(s, "new-password", password).autofill(Autofill::NewPassword).on_submit(State::submit_reset);
    let form = col()
        .w_full()
        .gap(16.0)
        .role("form")
        .label("Choose a new password")
        .children(alert(t, s.login.error.as_ref()))
        .child(labelled(t, "Email", account))
        .child(labelled(t, "New password", password))
        .child(primary(s, t, "set-password", "Set password and log in", State::submit_reset));
    let help = words(t, "You are signed out everywhere else once it is set.");
    screen(s, t, "Choose a new password", [help, form])
}

/// `/sign-up`: a name, an email and a password. The account is made once the link sent to the email is opened.
pub fn sign_up_view(s: &State, t: &Theme) -> El {
    let back = text_link(t, "back-to-login", "Back to log in", Route::Login);
    if let Some(email) = &s.login.sent {
        let sent =
            words(t, format!("A link to finish making your account is on its way to {email}. It works for 24 hours."));
        return screen(
            s,
            t,
            "Check your email",
            [sent.key("sent").role("status").live_region(LiveRegion::Polite), back],
        );
    }
    let name = text_input(&s.login.name, UI).on_edit(|s: &mut State| &mut s.login.name);
    let name = checked(s, "name", pill_field(t, name, "name", "Full name", "Your name")).autofill(Autofill::Name);
    let email = text_input(&s.login.email, UI).on_edit(|s: &mut State| &mut s.login.email);
    let email = checked(s, "email", pill_field(t, email, "email", "Email", "Enter your email address…"))
        .input_mode(InputMode::Email)
        .autofill(Autofill::Email);
    let password = secret_input(&s.login.password, UI).on_secret_edit(|s: &mut State| &mut s.login.password);
    let password = pill_field(t, password, "new-password", "Password", "8 characters or more");
    let password = checked(s, "new-password", password).autofill(Autofill::NewPassword);
    let form = col()
        .w_full()
        .gap(16.0)
        .role("form")
        .label("Create your account")
        .children(alert(t, s.login.error.as_ref()))
        .child(labelled(t, "Full name", name.on_submit(State::submit_sign_up)))
        .child(labelled(t, "Email", email.on_submit(State::submit_sign_up)))
        .child(labelled(t, "Password", password.on_submit(State::submit_sign_up)))
        .child(primary(s, t, "create-account", "Create account", State::submit_sign_up));
    let help = words(t, "We will send a link to your email to confirm it.");
    screen(s, t, "Create your account", [help, form, back])
}

/// `/sign-up/{token}`: the link sent to confirm a sign-up, which signs in.
pub fn confirm_view(s: &State, t: &Theme) -> El {
    match &s.login.error {
        None => screen(s, t, "Confirm your account", [words(t, "Opening the link…").role("status")]),
        Some(problem) => {
            let back = text_link(t, "back-to-login", "Back to log in", Route::Login);
            screen(s, t, "This link does not work", [words(t, problem.clone()).role("alert"), back])
        }
    }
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
        .border(HAIRLINE, t.field_border)
        .hover_border(t.field_border_hover)
        .focus_within_ring(1.0, -1.0, t.accent)
        .placeholder(placeholder, t.text_tertiary)
        .enter_key_hint(EnterKeyHint::Go)
}
