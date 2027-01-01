//! A password, a second factor and an email changed by the person they are of.

use super::*;
use crate::two_factor::{self, tidy};

const SECURITY: &str = "/api/v1/me/security";
const PASSWORD: &str = "/api/v1/me/password";
const TWO_FACTOR: &str = "/api/v1/me/two-factor";
const EMAIL: &str = "/api/v1/me/email";

fn get(path: &str) -> TestRequest {
    TestRequest::with_uri(path)
}

/// The bytes of a secret as the app got it.
fn bytes(base32: &str) -> Vec<u8> {
    let five = |c: char| "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".find(c).unwrap();
    let bits: String = base32.chars().map(|c| format!("{:05b}", five(c))).collect();
    bits.as_bytes().chunks(8).map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 2).unwrap()).collect()
}

/// What was sent after the answer.
async fn sent(outbox: &Outbox) -> (String, String) {
    for _ in 0..100 {
        if let Some(email) = outbox.0.lock().unwrap().pop() {
            return email;
        }
        actix_web::rt::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("no email");
}

/// Turns it on for the client. Returns the secret and the recovery codes.
pub async fn turn_on<S, B>(ann: &Client<'_, S>) -> (Vec<u8>, Vec<String>)
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let (status, made) = ann.json(Method::POST, TWO_FACTOR, json!({ "password": "right" })).await;
    assert_eq!(status, 200);
    let secret = bytes(made["secret"].as_str().unwrap());
    let (status, on) = ann.json(Method::PUT, TWO_FACTOR, json!({ "code": two_factor::now(&secret, -1) })).await;
    assert_eq!(status, 200);
    (secret, on["codes"].as_array().unwrap().iter().map(|code| code.as_str().unwrap().to_owned()).collect())
}

#[actix_web::test]
async fn a_new_password_needs_the_current_one_and_closes_the_other_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, phone] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "ann@b.c").await];
    stores.accounts.ask_reset("ann@b.c", "link").await.unwrap();

    let change = |current: &str, password: &str| json!({ "current": current, "password": password });
    let (status, problem) = ann.json(Method::PUT, PASSWORD, change("wrong", "a new one")).await;
    assert_eq!((status, &problem["message"]), (422, &json!("Incorrect password.")), "still signed in");
    let (status, problem) = ann.json(Method::PUT, PASSWORD, change("right", "short")).await;
    assert_eq!((status, &problem["message"]), (422, &json!(rules::PASSWORD_INVALID)));
    assert_eq!(phone.send(get("/api/v1/me")).await.0, 200, "nothing changed");

    assert_eq!(ann.json(Method::PUT, PASSWORD, change("right", "a new one")).await.0, 204);
    assert_eq!((ann.send(get("/api/v1/me")).await.0, phone.send(get("/api/v1/me")).await.0), (200, 401));
    assert_eq!(stores.accounts.reset_email("link").await.unwrap(), None, "nor does an earlier link work");
    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };
    let with = |password: &str| json!({ "email": "ann@b.c", "password": password });
    assert_eq!(nobody.json(Method::POST, "/api/v1/session", with("right")).await.0, 401);
    assert_eq!(nobody.json(Method::POST, "/api/v1/session", with("a new one")).await.0, 200);
    assert_eq!(nobody.json(Method::PUT, PASSWORD, change("a new one", "another one")).await.0, 401);
}

#[actix_web::test]
async fn guesses_at_the_password_from_a_session_left_open_are_limited() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let guess = json!({ "current": "wrong", "password": "a new one" });
    for _ in 0..10 {
        assert_eq!(ann.json(Method::PUT, PASSWORD, guess.clone()).await.0, 422);
    }
    assert_eq!(ann.json(Method::PUT, PASSWORD, guess).await.0, 429);
}

#[actix_web::test]
async fn a_second_factor_is_asked_once_a_first_code_turned_it_on() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    assert_eq!(ann.json(Method::POST, TWO_FACTOR, json!({ "password": "wrong" })).await.0, 422);
    assert_eq!(ann.json(Method::PUT, TWO_FACTOR, json!({ "code": "123456" })).await.0, 409, "nothing was started");
    let (_, made) = ann.json(Method::POST, TWO_FACTOR, json!({ "password": "right" })).await;
    assert!(made["uri"].as_str().unwrap().starts_with("otpauth://totp/Bento:ann@b.c?secret="));
    sign_in_as(&app, "ann@b.c").await;
    assert_eq!(ann.json(Method::PUT, TWO_FACTOR, json!({ "code": "nope" })).await.0, 422);

    let (secret, codes) = turn_on(&ann).await;
    assert_eq!(codes.len(), 10);
    assert_eq!(ann.json(Method::POST, TWO_FACTOR, json!({ "password": "right" })).await.0, 409, "on already");
    let kept = stores.accounts.two_factor(stores.accounts.credentials("ann@b.c").await.unwrap().unwrap().user).await;
    assert_ne!(kept.unwrap().unwrap().secret, secret, "sealed");

    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };
    let with = |password: &str, code: &str| json!({ "email": "ann@b.c", "password": password, "code": code });
    let session = |body| nobody.json(Method::POST, "/api/v1/session", body);
    assert_eq!(session(json!({ "email": "ann@b.c", "password": "wrong" })).await.0, 401, "says nothing of it");
    assert_eq!(session(json!({ "email": "ann@b.c", "password": "right" })).await.0, 428);
    assert_eq!(session(with("wrong", &codes[0])).await.0, 401);
    assert_eq!(session(with("right", &two_factor::now(&secret, -1))).await.0, 401, "used to turn it on");
    let code = two_factor::now(&secret, 1);
    assert_eq!(session(with("right", &format!("{} {}", &code[..3], &code[3..]))).await.0, 200);
    assert_eq!(session(with("right", &code)).await.0, 401, "once");
    assert_eq!(session(with("right", &tidy(&codes[0]).to_uppercase())).await.0, 200);
    assert_eq!(session(with("right", &codes[0])).await.0, 401, "once too");
    let (_, security) = ann.send(get(SECURITY)).await;
    assert_eq!((&security["two_factor"], &security["recovery_codes"]), (&json!(true), &json!(9)));

    let off = |code: Option<&str>| json!({ "password": "right", "code": code });
    assert_eq!(ann.json(Method::DELETE, TWO_FACTOR, off(None)).await.0, 422, "the password is not enough");
    assert_eq!(ann.json(Method::DELETE, TWO_FACTOR, off(Some(&codes[1]))).await.0, 204);
    sign_in_as(&app, "ann@b.c").await;
}

#[actix_web::test]
async fn a_reset_by_email_does_not_go_round_the_second_factor() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let (_, codes) = turn_on(&sign_in_as(&app, "ann@b.c").await).await;
    stores.accounts.ask_reset("ann@b.c", &auth::sha256("tok")).await.unwrap();
    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };
    let path = "/api/v1/password-resets/tok";
    assert_eq!(nobody.send(get(path)).await.1, json!({ "email": "ann@b.c", "two_factor": true }));
    let reset = |code: Option<&str>| json!({ "password": "a new one", "code": code });
    assert_eq!(nobody.json(Method::PUT, path, reset(None)).await.0, 428);
    assert_eq!(nobody.json(Method::PUT, path, reset(Some("123456"))).await.0, 401);
    assert_eq!(nobody.json(Method::PUT, path, reset(Some(&codes[0]))).await.0, 200, "the link still worked");
}

#[actix_web::test]
async fn a_new_email_is_taken_once_its_link_is_opened_by_who_asked() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let outbox = Arc::new(Outbox::default());
    let app = app!(stores, files, crate::mail::Mail::with(Some(outbox.clone())));
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let ask = |email: &str, password: &str| json!({ "email": email, "password": password });
    for (email, password) in [("nope", "right"), ("ANN@b.c", "right"), ("new@b.c", "wrong")] {
        assert_eq!(ann.json(Method::PUT, EMAIL, ask(email, password)).await.0, 422, "{email}");
    }

    // Someone else's: the answer does not say, and its owner is told.
    let (status, security) = ann.json(Method::PUT, EMAIL, ask("bob@b.c", "right")).await;
    assert_eq!((status, &security["pending_email"]), (200, &json!("bob@b.c")));
    let (to, text) = sent(&outbox).await;
    assert!(to == "bob@b.c" && !text.contains("/confirm-email/") && !text.contains("ann@b.c"), "{text}");

    let (status, security) = ann.json(Method::PUT, EMAIL, ask(" New@b.c", "right")).await;
    assert_eq!((status, &security["pending_email"]), (200, &json!("new@b.c")));
    let (to, text) = sent(&outbox).await;
    assert_eq!(to, "new@b.c");
    let token = text.split("/confirm-email/").nth(1).unwrap().split_whitespace().next().unwrap();
    let path = format!("{EMAIL}/{token}");
    assert_eq!(ann.send(get("/api/v1/me")).await.1["email"], json!("ann@b.c"), "not yet");
    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };
    assert_eq!(nobody.json(Method::PUT, &path, json!({})).await.0, 401);
    assert_eq!(bob.json(Method::PUT, &path, json!({})).await.0, 404, "opened by someone else, it gives nothing");
    let (status, me) = ann.json(Method::PUT, &path, json!({})).await;
    assert_eq!((status, &me["email"]), (200, &json!("new@b.c")));
    let (to, text) = sent(&outbox).await;
    assert!(to == "ann@b.c" && text.contains("new@b.c"), "the old one is told: {text}");
    assert_eq!(ann.json(Method::PUT, &path, json!({})).await.0, 404, "once");
    sign_in_as(&app, "new@b.c").await;
}

#[actix_web::test]
async fn without_email_a_new_one_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    assert_eq!(ann.send(get(SECURITY)).await.1["sends_email"], json!(false));
    assert_eq!(ann.json(Method::PUT, EMAIL, json!({ "email": "new@b.c", "password": "right" })).await.0, 503);
}
