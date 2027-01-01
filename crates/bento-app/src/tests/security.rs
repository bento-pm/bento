//! How a person signs in: what they change on their profile, and the code asked at the login.

use bento_api::{RecoveryCodes, Security, TwoFactorSecret};
use rune::{SecretInput, TextEdit};

use super::*;

const SECURITY: &str = "GET /api/v1/me/security";

fn security(two_factor: bool) -> Security {
    Security {
        password: true,
        two_factor,
        two_factor_ready: true,
        recovery_codes: if two_factor { 10 } else { 0 },
        sends_email: true,
        pending_email: None,
    }
}

fn profile(now: &Security) -> App {
    let mut app = App::open_sized(Route::Profile, 1400.0);
    app.0.update(|s, tx| s.sign_in(account(false), tx));
    app.frame();
    app.0.state.client.sent.retain(|(r, _)| r.path.ends_with("/me/security"));
    app.answer(SECURITY, Ok(&json(now)));
    app
}

#[test]
fn only_what_can_be_changed_is_offered() {
    let app = profile(&security(false));
    for key in ["change-email", "change-password", "two-factor-on"] {
        assert!(app.0.find(key).is_some(), "{key}");
    }
    let app = profile(&Security { two_factor_ready: false, sends_email: false, ..security(false) });
    assert!(app.0.find("change-password").is_some());
    assert!(app.0.find("change-email").is_none() && app.0.find("two-factor-on").is_none());
    let app = profile(&Security { password: false, ..security(false) });
    assert!(app.0.find("email").is_some(), "a provider signs them in");
    for key in ["change-email", "change-password", "two-factor-on"] {
        assert!(app.0.find(key).is_none(), "{key}");
    }
}

#[test]
fn a_password_is_changed_with_the_current_one() {
    let mut app = profile(&security(false));
    app.click("change-password");
    app.type_in("current-password", "wrong one");
    app.type_in("new-password", "short");
    app.click("security-send");
    assert!(app.0.state.client.sent.is_empty() && app.0.find("security-error").is_some());
    app.type_in("new-password", "a new one");
    app.click("security-send");
    let sent = app.answer("PUT /api/v1/me/password", Err(422));
    assert_eq!(sent, r#"{"current":"wrong one","password":"a new one"}"#);
    assert!(app.0.find("security-error").is_some() && app.0.state.account().is_some());
    app.click("security-send");
    app.answer("PUT /api/v1/me/password", Ok(""));
    assert!(app.0.find("current-password").is_none());
    assert!(matches!(&app.0.state.notice, Some(Notice::Done(_))));
    app.answer(SECURITY, Ok(&json(&security(false))));
}

#[test]
fn a_second_factor_is_set_up_then_turned_off() {
    let mut app = profile(&security(false));
    app.click("two-factor-on");
    app.type_in("current-password", "secret");
    app.click("security-send");
    let qr = vec!["110".to_owned(), "011".to_owned(), "101".to_owned()];
    let setup = TwoFactorSecret { secret: "ABCD".into(), uri: "otpauth://totp/x".into(), qr };
    assert_eq!(app.answer("POST /api/v1/me/two-factor", Ok(&json(&setup))), r#"{"password":"secret"}"#);
    assert!(app.0.find("qr").is_some() && app.0.find("secret").is_some());
    app.type_in("code", "123456");
    app.click("security-send");
    let codes = RecoveryCodes { codes: vec!["aaaa-bbbb".into()] };
    assert_eq!(app.answer("PUT /api/v1/me/two-factor", Ok(&json(&codes))), r#"{"code":"123456"}"#);
    assert!(app.0.find("qr").is_none() && app.0.find("recovery-codes").is_some());
    app.answer(SECURITY, Ok(&json(&security(true))));
    assert!(app.0.find("recovery-codes").is_some(), "until they say they kept them");
    app.click("codes-done");
    assert!(app.0.find("recovery-codes").is_none());

    app.click("two-factor-off");
    app.type_in("current-password", "secret");
    app.click("security-send");
    assert!(app.0.state.client.sent.is_empty(), "a code is needed too");
    app.type_in("code", "aaaa-bbbb");
    app.click("security-send");
    let sent = app.answer("DELETE /api/v1/me/two-factor", Ok(""));
    assert_eq!(sent, r#"{"password":"secret","code":"aaaa-bbbb"}"#);
    app.answer(SECURITY, Ok(&json(&security(false))));
    assert!(app.0.find("two-factor-on").is_some());
}

#[test]
fn a_new_email_waits_for_its_link() {
    let mut app = profile(&security(false));
    app.click("change-email");
    app.type_in("new-email", "New@bento.local");
    app.type_in("current-password", "secret");
    app.click("security-send");
    let waiting = Security { pending_email: Some("new@bento.local".into()), ..security(false) };
    let sent = app.answer("PUT /api/v1/me/email", Ok(&json(&waiting)));
    assert_eq!(sent, r#"{"email":"new@bento.local","password":"secret"}"#);
    assert!(app.0.find("new-email").is_none());

    let mut app = App::open(Route::ConfirmEmail("tok".into()));
    app.0.update(|s, tx| s.sign_out(tx));
    app.frame();
    assert_eq!(app.route(), &Route::Login, "for the account that asked");
    app.0.update(|s, tx| s.sign_in(account(false), tx));
    app.frame();
    assert_eq!(app.route(), &Route::ConfirmEmail("tok".into()));
    app.0.state.client.sent.clear();
    app.click("confirm-email");
    app.answer("PUT /api/v1/me/email/tok", Err(404));
    assert!(app.0.find("login-error").is_some());
    app.click("confirm-email");
    let changed = Account { email: "new@bento.local".into(), ..account(false) };
    app.answer("PUT /api/v1/me/email/tok", Ok(&json(&changed)));
    assert_eq!(app.route(), &Route::Profile);
    assert_eq!(app.0.state.account().unwrap().email, "new@bento.local");
}

#[test]
fn a_code_is_asked_at_the_login_only_when_the_server_wants_it() {
    let mut app = login_at(false);
    app.0.update(|s, _| {
        s.login.email = TextEdit::new("ada@bento.local");
        s.login.password = SecretInput::new("secret");
    });
    app.frame();
    assert!(app.0.find("code").is_none());
    app.click("submit");
    let sent = app.answer("POST /api/v1/session", Err(428));
    assert_eq!(sent, r#"{"email":"ada@bento.local","password":"secret"}"#);
    assert!(app.0.find("login-error").is_none(), "nothing went wrong");
    app.type_in("code", "123 456");
    app.click("submit");
    let sent = app.answer("POST /api/v1/session", Err(401));
    assert_eq!(sent, r#"{"email":"ada@bento.local","password":"secret","code":"123 456"}"#);
    assert!(app.0.find("login-error").is_some() && !app.0.state.login.password.is_empty(), "only the code again");
    app.type_in("code", "654321");
    app.click("submit");
    app.answer("POST /api/v1/session", Ok(&json(&account(false))));
    assert!(app.0.state.account().is_some());
    assert!(app.0.state.login.password.is_empty() && app.0.state.login.code.is_none());
}

#[test]
fn a_reset_asks_for_the_code_too() {
    let mut app = App::open(Route::ResetPassword("tok".into()));
    app.0.update(|s, tx| s.sign_out(tx));
    app.frame();
    app.answer("GET /api/v1/password-resets/tok", Ok(r#"{"email":"ada@bento.local","two_factor":true}"#));
    app.0.update(|s, _| s.login.password = SecretInput::new("a new one"));
    app.frame();
    app.type_in("code", "123456");
    app.click("set-password");
    let sent = app.answer("PUT /api/v1/password-resets/tok", Ok(&json(&account(false))));
    assert_eq!(sent, r#"{"password":"a new one","code":"123456"}"#);
    assert_eq!(app.route(), &Route::Issues);
}
