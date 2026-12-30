//! Against a provider in this process, which signs real tokens.

use std::sync::{Arc, Mutex};

use actix_web::web::{Data, Form, Json, get, post};
use actix_web::{App, HttpRequest, HttpResponse, HttpServer};
use base64::prelude::BASE64_STANDARD;
use bento_domain::Role;
use openidconnect::core::{
    CoreEdDsaPrivateSigningKey, CoreGenderClaim, CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm,
};
use openidconnect::{
    AdditionalClaims, Audience, EndUserEmail, IdToken, IdTokenClaims, JsonWebKeyId, PrivateSigningKey, StandardClaims,
    SubjectIdentifier,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::*;

/// Claims of its own.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct More(serde_json::Map<String, Value>);

impl AdditionalClaims for More {}

/// What the provider puts in its tokens, and what it was sent.
#[derive(Clone, Default)]
struct Says {
    issuer: String,
    audience: String,
    nonce: String,
    /// `None`: it is only told at the user info endpoint.
    email: Option<(String, bool)>,
    expired: bool,
    more: More,
    /// Signs with a key it does not publish.
    forged: bool,
    form: Vec<(String, String)>,
    authorization: String,
}

type Shared = Data<Mutex<Says>>;

fn key(seed: u8) -> CoreEdDsaPrivateSigningKey {
    // The fixed start of an Ed25519 key in PKCS#8, then the key.
    let mut der = vec![0x30, 0x2e, 2, 1, 0, 0x30, 5, 6, 3, 0x2b, 0x65, 0x70, 4, 0x22, 4, 0x20];
    der.extend([seed; 32]);
    let kind = "PRIVATE KEY";
    let pem = format!("-----BEGIN {kind}-----\n{}\n-----END {kind}-----\n", BASE64_STANDARD.encode(der));
    CoreEdDsaPrivateSigningKey::from_ed25519_pem(&pem, Some(JsonWebKeyId::new("k1".into()))).unwrap()
}

async fn configuration(says: Shared) -> Json<Value> {
    let issuer = says.lock().unwrap().issuer.clone();
    Json(json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "userinfo_endpoint": format!("{issuer}/me"),
        "jwks_uri": format!("{issuer}/keys"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["EdDSA"],
    }))
}

async fn keys() -> Json<Value> {
    Json(json!({ "keys": [key(1).as_verification_key()] }))
}

async fn token(req: HttpRequest, says: Shared, form: Form<Vec<(String, String)>>) -> Json<Value> {
    let mut says = says.lock().unwrap();
    says.form = form.into_inner();
    says.authorization = req.headers().get("authorization").unwrap().to_str().unwrap().to_owned();
    let mut who = StandardClaims::new(SubjectIdentifier::new("42".into()));
    if let Some((email, verified)) = &says.email {
        who = who.set_email(Some(EndUserEmail::new(email.clone()))).set_email_verified(Some(*verified));
    }
    let now = std::time::SystemTime::now();
    let hour = Duration::from_secs(3600);
    let ends = if says.expired { now.checked_sub(hour) } else { now.checked_add(hour) };
    let claims = IdTokenClaims::<More, CoreGenderClaim>::new(
        IssuerUrl::new(says.issuer.clone()).unwrap(),
        vec![Audience::new(says.audience.clone())],
        ends.unwrap().into(),
        now.into(),
        who,
        says.more.clone(),
    )
    .set_nonce(Some(Nonce::new(says.nonce.clone())));
    let signer = key(if says.forged { 2 } else { 1 });
    let id_token = IdToken::<More, CoreGenderClaim, CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm>::new(
        claims,
        &signer,
        CoreJwsSigningAlgorithm::EdDsa,
        None,
        None,
    )
    .unwrap();
    Json(json!({ "access_token": "access", "token_type": "Bearer", "id_token": id_token }))
}

async fn me() -> Json<Value> {
    Json(json!({ "sub": "42", "email": "apart@b.c", "email_verified": true, "name": "Ann Apart" }))
}

async fn elsewhere() -> HttpResponse {
    HttpResponse::Found().insert_header(("location", "/.well-known/openid-configuration")).finish()
}

fn provide() -> (Shared, IdentityProviderDetails) {
    let says: Shared = Data::from(Arc::new(Mutex::new(Says::default())));
    let shared = says.clone();
    let server = HttpServer::new(move || {
        App::new()
            .app_data(shared.clone())
            .route("/.well-known/openid-configuration", get().to(configuration))
            .route("/moved/.well-known/openid-configuration", get().to(elsewhere))
            .route("/keys", get().to(keys))
            .route("/token", post().to(token))
            .route("/me", get().to(me))
    })
    .workers(1)
    .bind(("127.0.0.1", 0))
    .unwrap();
    let issuer = format!("http://{}", server.addrs()[0]);
    actix_web::rt::spawn(server.run());
    let mut now = says.lock().unwrap();
    (now.issuer, now.audience) = (issuer.clone(), "bento".into());
    now.email = Some(("ann@b.c".into(), true));
    drop(now);
    let details = IdentityProviderDetails {
        name: "Test".into(),
        issuer,
        client_id: "bento".into(),
        client_secret: "hush".into(),
        link_by_email: false,
        create_accounts: false,
        workspace: None,
        role: Role::Member,
        password_off: false,
    };
    (says, details)
}

const BACK: &str = "https://bento.b.c/auth/callback";

#[actix_web::test]
async fn a_code_becomes_who_they_are() {
    let (says, provider) = provide();
    let openid = OpenId::new().unwrap();
    let attempt = openid.begin(&provider, BACK).await.unwrap();
    for part in [
        "response_type=code",
        "client_id=bento",
        "code_challenge_method=S256",
        "redirect_uri=https%3A%2F%2Fbento.b.c%2Fauth%2Fcallback",
        "scope=openid+email+profile",
        &format!("state={}", attempt.state),
        &format!("nonce={}", attempt.nonce),
    ] {
        assert!(attempt.url.contains(part), "{part} is not in {}", attempt.url);
    }
    assert!(!attempt.url.contains(&attempt.verifier) && !attempt.url.contains("hush"));

    says.lock().unwrap().nonce = attempt.nonce.clone();
    let who = openid.finish(&provider, BACK, "the-code", &attempt, None).await.unwrap();
    assert_eq!((who.subject.as_str(), who.email.as_deref()), ("42", Some("ann@b.c")));
    let sent = says.lock().unwrap().clone();
    let field = |name: &str| sent.form.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
    assert_eq!((field("code"), field("code_verifier")), (Some("the-code"), Some(attempt.verifier.as_str())));
    assert_eq!(sent.authorization, format!("Basic {}", BASE64_STANDARD.encode("bento:hush")));

    // An email nobody verified is not an email.
    says.lock().unwrap().email = Some(("ann@b.c".into(), false));
    assert_eq!(openid.finish(&provider, BACK, "c", &attempt, None).await.unwrap().email, None);
    says.lock().unwrap().email = None;
    let who = openid.finish(&provider, BACK, "c", &attempt, None).await.unwrap();
    assert_eq!((who.email.as_deref(), who.name.as_str()), (Some("apart@b.c"), "Ann Apart"));
}

#[actix_web::test]
async fn a_token_that_is_not_for_this_attempt_is_refused() {
    type Wrong = (&'static str, fn(&mut Says));
    let (says, provider) = provide();
    let openid = OpenId::new().unwrap();
    let attempt = openid.begin(&provider, BACK).await.unwrap();
    says.lock().unwrap().nonce = attempt.nonce.clone();
    let good = says.lock().unwrap().clone();
    let wrongs: [Wrong; 4] = [
        ("nonce", |s| s.nonce = "another".into()),
        ("audience", |s| s.audience = "another".into()),
        ("expiry", |s| s.expired = true),
        ("signature", |s| s.forged = true),
    ];
    for (what, wrong) in wrongs {
        let mut now = good.clone();
        wrong(&mut now);
        *says.lock().unwrap() = now;
        assert!(openid.finish(&provider, BACK, "c", &attempt, None).await.is_err(), "wrong {what}");
    }
    *says.lock().unwrap() = good;
    assert!(openid.finish(&provider, BACK, "c", &attempt, None).await.is_ok());
}

#[actix_web::test]
async fn an_issuer_is_checked_and_redirects_are_not_followed() {
    let (says, provider) = provide();
    let openid = OpenId::new().unwrap();
    openid.check(&provider.issuer).await.unwrap();
    for issuer in [format!("{}/moved", provider.issuer), "http://127.0.0.1:1".into()] {
        let Err(StoreError::Invalid(why)) = openid.check(&issuer).await else { panic!("{issuer} was accepted") };
        assert!(!why.is_empty());
    }
    let real = provider.issuer.clone();
    says.lock().unwrap().issuer = "https://someone.else".into();
    assert!(openid.check(&real).await.is_err(), "it says it is another one");
}

#[actix_web::test]
async fn groups_are_read_from_the_claim_named() {
    let (says, provider) = provide();
    let openid = OpenId::new().unwrap();
    let attempt = openid.begin(&provider, BACK).await.unwrap();
    says.lock().unwrap().nonce = attempt.nonce.clone();
    let more =
        json!({ "groups": ["dev", 3, "leads"], "realm_access": { "roles": ["root"] }, "https://b.c/team": "one" });
    says.lock().unwrap().more = More(more.as_object().unwrap().clone());
    for (claim, groups) in [
        (Some("groups"), vec!["dev", "leads"]),
        (Some("realm_access.roles"), vec!["root"]),
        (Some("https://b.c/team"), vec!["one"]),
        (Some("missing"), vec![]),
        (Some("realm_access"), vec![]),
        (None, vec![]),
    ] {
        assert_eq!(openid.finish(&provider, BACK, "c", &attempt, claim).await.unwrap().groups, groups, "{claim:?}");
    }
}
