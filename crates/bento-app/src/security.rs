//! How the person signs in, on their profile: their email, their password and their second factor (ADR-0060).

use bento_api::{
    Account, EmailAddressChange, PasswordChange, PasswordProof, RecoveryCodes, Security, TwoFactorCode,
    TwoFactorSecret, rules,
};
use rune::{Autofill, Color, El, InputMode, LiveRegion, SecretInput, TextEdit, Tx, col, el, row};

use crate::client::{Body, Failure, Request};
use crate::login::labelled;
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{CODE, Theme, UI};
use crate::ui::{
    Tone, button, card, field, label, locked_field, name_and_help, pill, secret_field, section, setting, small_button,
};

const TWO_FACTOR: &str = "/api/v1/me/two-factor";

/// What is being changed: one thing at a time.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    Email,
    Password,
    TurnOn,
    /// The app is to be given the secret, and to give a first code back.
    Setup,
    /// The recovery codes, once.
    Codes,
    TurnOff,
}

#[derive(Default)]
pub struct SecurityForm {
    /// `None` until the server answers.
    now: Option<Security>,
    open: Option<Open>,
    email: TextEdit,
    password: SecretInput,
    new: SecretInput,
    code: TextEdit,
    setup: Option<TwoFactorSecret>,
    codes: Vec<String>,
    error: Option<String>,
}

impl State {
    pub fn load_security(&mut self) {
        self.security = SecurityForm::default();
        self.read_security();
    }

    fn read_security(&mut self) {
        self.get("/api/v1/me/security", |s, now: Result<Security, Failure>, _| match now {
            Ok(now) => s.security.now = Some(now),
            // A server from before it: there is nothing to change.
            Err(failure) if failure.status == 404 => {}
            Err(failure) => s.fail(failure.message),
        });
    }

    fn open_security(&mut self, open: Open, tx: &mut Tx) {
        self.security = SecurityForm { now: self.security.now.take(), open: Some(open), ..SecurityForm::default() };
        self.notice = None;
        let first = match open {
            Open::Email => "new-email",
            Open::Setup => "code",
            Open::Codes => "codes-done",
            Open::Password | Open::TurnOn | Open::TurnOff => "current-password",
        };
        tx.focus_when_shown(first, false);
    }

    fn close_security(&mut self) {
        self.security = SecurityForm { now: self.security.now.take(), ..SecurityForm::default() };
    }

    fn refuse_security(&mut self, problem: impl Into<String>) {
        let problem = problem.into();
        self.say(problem.clone(), LiveRegion::Assertive);
        self.security.error = Some(problem);
    }

    /// Sends the form that is open. `then` runs when the server took it.
    fn send_security<T: serde::de::DeserializeOwned>(
        &mut self,
        request: Request,
        then: impl FnOnce(&mut State, T, &mut Tx) + Send + 'static,
    ) {
        if self.busy {
            return;
        }
        self.security.error = None;
        let open = self.security.open;
        self.change(request, move |s, answer: Result<T, Failure>, tx| {
            if s.route != Route::Profile || s.security.open != open {
                return;
            }
            match answer {
                Ok(answer) => then(s, answer, tx),
                Err(failure) => s.refuse_security(failure.message),
            }
        });
    }

    fn typed_password(&self) -> String {
        self.security.password.expose_secret(str::to_owned)
    }

    fn submit_security(&mut self, _: &mut Tx) {
        let (password, code) = (self.typed_password(), self.security.code.text.trim().to_owned());
        let Some(open) = self.security.open else { return };
        if password.is_empty() && !matches!(open, Open::Setup | Open::Codes) {
            return self.refuse_security(t!("security.enter-password"));
        }
        if code.is_empty() && matches!(open, Open::Setup | Open::TurnOff) {
            return self.refuse_security(t!("security.enter-code"));
        }
        match open {
            Open::Email => {
                let email = self.security.email.text.trim().to_lowercase();
                if !rules::valid_email(&email) {
                    return self.refuse_security(rules::EMAIL_INVALID);
                }
                let body = Body::json(&EmailAddressChange { email, password });
                self.send_security(request("PUT", "/api/v1/me/email", body), |s, now: Security, _| {
                    s.close_security();
                    s.security.now = Some(now);
                    s.done(t!("security.link-sent"));
                });
            }
            Open::Password => {
                let new = self.security.new.expose_secret(str::to_owned);
                if !rules::valid_password(&new) {
                    return self.refuse_security(rules::PASSWORD_INVALID);
                }
                let body = Body::json(&PasswordChange { current: password, password: new });
                self.send_security(request("PUT", "/api/v1/me/password", body), |s, (), _| {
                    s.close_security();
                    s.done(t!("security.password-changed"));
                    // A change of email that waited does not any more.
                    s.read_security();
                });
            }
            Open::TurnOn => {
                let body = Body::json(&PasswordProof { password, code: None });
                self.send_security(request("POST", TWO_FACTOR, body), |s, setup: TwoFactorSecret, tx| {
                    s.open_security(Open::Setup, tx);
                    s.security.setup = Some(setup);
                });
            }
            Open::Setup => {
                let body = Body::json(&TwoFactorCode { code });
                self.send_security(request("PUT", TWO_FACTOR, body), |s, made: RecoveryCodes, tx| {
                    s.open_security(Open::Codes, tx);
                    s.security.codes = made.codes;
                    s.read_security();
                });
            }
            Open::Codes => self.close_security(),
            Open::TurnOff => {
                let body = Body::json(&PasswordProof { password, code: Some(code) });
                self.send_security(request("DELETE", TWO_FACTOR, body), |s, (), _| {
                    s.close_security();
                    s.done(t!("security.turned-off"));
                    s.read_security();
                });
            }
        }
    }

    /// Takes the email of the link, for the account signed in.
    pub fn confirm_email(&mut self, _: &mut Tx) {
        let Route::ConfirmEmail(token) = &self.route else { return };
        let path = format!("/api/v1/me/email/{token}");
        self.login.error = None;
        self.change(request("PUT", &path, Body::None), |s, changed: Result<Account, Failure>, tx| match changed {
            Ok(account) => {
                s.set_account(account);
                s.go(Route::Profile, tx);
                s.done(t!("security.email-changed"));
            }
            Err(failure) => s.login.error = Some(failure.message),
        });
    }
}

impl Page<'_> {
    pub fn signing_in(&self) -> El {
        let (t, form, narrow) = (self.t, &self.s.security, self.narrow());
        let now = form.now.as_ref();
        let password = now.is_some_and(|now| now.password);
        let change = |open: Open, key: &str, name: &str| {
            let change = small_button(t, t!("security.change"), Tone::Secondary).key(key.to_owned()).label(name);
            self.opens(change, open)
        };

        let may_change = password && now.is_some_and(|now| now.sends_email);
        let email = if form.open == Some(Open::Email) {
            self.email_form()
        } else {
            let pending = now.and_then(|now| now.pending_email.as_ref());
            let help = match pending {
                Some(new) => t!("security.email-pending", email = new),
                None if may_change => t!("security.email-help").to_owned(),
                None => t!("settings.email-help").to_owned(),
            };
            let button = may_change.then(|| change(Open::Email, "change-email", t!("security.change-email")));
            let width = self.control_width();
            let value = locked_field(t, "email", t!("common.email"), &self.account.email).grow(1.0).min_w(0.0);
            let value = row().w(width).gap(8.0).center_y().child(value).children(button);
            setting(t, t!("common.email"), &help, value, narrow)
        };
        let mut rows = vec![email];
        if password {
            rows.push(if form.open == Some(Open::Password) {
                self.password_form()
            } else {
                let button = change(Open::Password, "change-password", t!("security.change-password"));
                setting(t, t!("common.password"), t!("security.password-help"), row().child(button), narrow)
            });
        }
        if let Some(now) = now.filter(|now| now.password) {
            rows.push(self.two_factor(now));
        }
        col().child(section(t, t!("security.title"), false)).child(card(t, rows))
    }

    fn opens(&self, button: El, open: Open) -> El {
        if self.s.busy {
            button.disabled(true)
        } else {
            button.on_press(move |s: &mut State, tx: &mut Tx| s.open_security(open, tx))
        }
    }

    fn email_form(&self) -> El {
        let t = self.t;
        let email = field(t, "new-email", t!("security.new-email"), &self.s.security.email)
            .w_full()
            .input_mode(InputMode::Email)
            .autofill(Autofill::Email)
            .on_edit(|s: &mut State| &mut s.security.email)
            .on_submit(State::submit_security);
        self.form(
            t!("common.email"),
            t!("security.email-form-help"),
            [labelled(t, t!("security.new-email"), email), self.current_password()],
            t!("security.send-link"),
        )
    }

    fn password_form(&self) -> El {
        let t = self.t;
        let new = secret_field(t, "new-password", t!("login.new-password"), &self.s.security.new)
            .w_full()
            .placeholder(t!("login.password-placeholder"), t.text_tertiary)
            .autofill(Autofill::NewPassword)
            .on_secret_edit(|s: &mut State| &mut s.security.new)
            .on_submit(State::submit_security);
        self.form(
            t!("common.password"),
            t!("security.password-form-help"),
            [self.current_password(), labelled(t, t!("login.new-password"), new)],
            t!("security.change-password"),
        )
    }

    fn two_factor(&self, now: &Security) -> El {
        let (t, form, narrow) = (self.t, &self.s.security, self.narrow());
        let name = t!("security.two-factor");
        match form.open {
            Some(Open::TurnOn) => {
                self.form(name, t!("security.turn-on-help"), [self.current_password()], t!("common.continue"))
            }
            Some(Open::Setup) => {
                let secret = form.setup.as_ref().map(|setup| self.secret(setup));
                let fields = secret.into_iter().chain([self.code(t!("security.code"))]);
                self.form(name, t!("security.setup-help"), fields, t!("security.turn-on"))
            }
            Some(Open::Codes) => self.recovery_codes(),
            Some(Open::TurnOff) => self.form(
                name,
                t!("security.turn-off-help"),
                [self.current_password(), self.code(t!("security.code-or-recovery"))],
                t!("security.turn-off"),
            ),
            _ if now.two_factor => {
                let off = small_button(t, t!("security.turn-off"), Tone::Secondary)
                    .key("two-factor-off")
                    .label(t!("security.turn-off-name"));
                let state =
                    row().gap(8.0).center_y().child(pill(t, t!("security.on"))).child(self.opens(off, Open::TurnOff));
                setting(t, name, &t!("security.codes-left", count = now.recovery_codes), state, narrow)
            }
            _ if now.two_factor_ready => {
                let on = small_button(t, t!("security.turn-on"), Tone::Secondary)
                    .key("two-factor-on")
                    .label(t!("security.turn-on-name"));
                setting(t, name, t!("security.two-factor-help"), row().child(self.opens(on, Open::TurnOn)), narrow)
            }
            _ => setting(t, name, t!("security.needs-key"), row().child(pill(t, t!("security.unavailable"))), narrow),
        }
    }

    fn current_password(&self) -> El {
        let t = self.t;
        let name = t!("security.current-password");
        let password = secret_field(t, "current-password", name, &self.s.security.password)
            .w_full()
            .autofill(Autofill::CurrentPassword)
            .on_secret_edit(|s: &mut State| &mut s.security.password)
            .on_submit(State::submit_security);
        labelled(t, name, password)
    }

    fn code(&self, name: &str) -> El {
        let t = self.t;
        let code = field(t, "code", name, &self.s.security.code)
            .w_full()
            .max_len(32)
            .autofill(Autofill::OneTimeCode)
            .on_edit(|s: &mut State| &mut s.security.code)
            .on_submit(State::submit_security);
        labelled(t, name, code)
    }

    /// The QR code, and the same to type for who has no camera at hand.
    fn secret(&self, setup: &TwoFactorSecret) -> El {
        let t = self.t;
        let words = t!("security.key");
        let value = setup.secret.clone();
        let copy = small_button(t, t!("security.copy"), Tone::Secondary)
            .key("copy-secret")
            .label(t!("security.copy-key"))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                tx.copy(value.clone());
                s.say(t!("security.copied").to_owned(), LiveRegion::Polite);
            });
        let key = locked_field(t, "secret", words, &setup.secret).grow(1.0).min_w(0.0);
        col().w_full().gap(12.0).child(qr(&setup.qr)).child(labelled(
            t,
            words,
            row().w_full().gap(8.0).center_y().child(key).child(copy),
        ))
    }

    fn recovery_codes(&self) -> El {
        let t = self.t;
        let codes = &self.s.security.codes;
        let all = codes.join("\n");
        let copy = button(t, t!("security.copy-codes"), Tone::Secondary, true).key("copy-codes").on_press(
            move |s: &mut State, tx: &mut Tx| {
                tx.copy(all.clone());
                s.say(t!("security.copied").to_owned(), LiveRegion::Polite);
            },
        );
        let done = button(t, t!("security.codes-kept"), Tone::Primary, true)
            .key("codes-done")
            .on_press(|s: &mut State| s.close_security());
        let list = codes.iter().map(|code| label(code.clone(), CODE, t.text).role("listitem"));
        col()
            .w_full()
            .px(16.0)
            .py(16.0)
            .gap(16.0)
            .child(name_and_help(t, t!("security.codes-title"), t!("security.codes-help")))
            .child(col().key("recovery-codes").gap(4.0).role("list").label(t!("security.codes-title")).children(list))
            .child(actions().mt(0.0).child(copy).child(done))
    }

    /// The row of a setting, opened: what it asks, and the buttons that send it or give up.
    fn form(&self, name: &str, help: &str, fields: impl IntoIterator<Item = El>, send: &str) -> El {
        let (t, busy) = (self.t, self.s.busy);
        let error = self.s.security.error.as_ref();
        let error = error.map(|error| label(error.clone(), UI, t.danger_text).wrap().key("security-error"));
        let cancel = button(t, t!("common.cancel"), Tone::Ghost, true)
            .key("security-cancel")
            .on_press(|s: &mut State| s.close_security());
        let send = button(t, send, Tone::Primary, !busy).key("security-send");
        let send = if busy { send } else { send.on_press(State::submit_security) };
        let width = if self.narrow() { self.control_width() } else { 360.0 };
        let fields = col().w(width).gap(12.0).children(fields).children(error);
        col()
            .w_full()
            .px(16.0)
            .py(16.0)
            .gap(16.0)
            .role("form")
            .label(name)
            .child(name_and_help(t, name, help))
            .child(fields)
            .child(actions().mt(0.0).child(cancel).child(send))
    }
}

/// Black on white in both themes, with the margin of 4 squares cameras need.
fn qr(lines: &[String]) -> El {
    const SQUARE: f32 = 4.0;
    let line = |line: &String| {
        // A run of squares of one color at a time.
        let mut runs: Vec<(char, f32)> = Vec::new();
        for square in line.chars() {
            match runs.last_mut() {
                Some((color, width)) if *color == square => *width += SQUARE,
                _ => runs.push((square, SQUARE)),
            }
        }
        row().h(SQUARE).children(runs.into_iter().map(|(color, width)| {
            let run = el().size(width, SQUARE);
            if color == '1' { run.fill(Color::BLACK) } else { run }
        }))
    };
    col()
        .key("qr")
        .self_start()
        .px(4.0 * SQUARE)
        .py(4.0 * SQUARE)
        .radius(8.0)
        .fill(Color::WHITE)
        .role("img")
        .label(t!("security.qr"))
        .children(lines.iter().map(line))
}

/// `/confirm-email/{token}`: the link sent to a new email. A button, for what opens links to check them not to press it.
pub fn confirm_view(s: &State, t: &Theme, account: &Account) -> El {
    let words = label(t!("security.confirm-help", email = account.email), UI, t.text_secondary);
    let name = t!("security.confirm");
    let confirm = crate::login::primary(s, t, "confirm-email", name, State::confirm_email);
    let error = crate::login::alert(t, s.login.error.as_ref());
    let back = crate::login::text_link(t, "back-to-profile", t!("security.back"), Route::Profile);
    let body = [words.wrap().align(rune::Align::Center)].into_iter().chain(error).chain([confirm, back]);
    crate::login::screen(s, t, t!("route.confirm-your-email"), body)
}
