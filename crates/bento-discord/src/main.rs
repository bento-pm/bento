//! `bento-discord`: Bento in Discord (#263, ADR-0030), outside the server like `bento-slack`. Discord sends it the
//! interactions (slash commands, buttons, modals) over HTTP, signed with the application's key; Bento's webhook sends
//! it the events of a workspace. It writes in Discord through the REST API with its bot token, and acts in Bento
//! through the public API, as one key.

mod config;

use std::path::PathBuf;
use std::time::Duration;

use actix_web::web::{Bytes, Data};
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::Config;

const DISCORD_API: &str = "https://discord.com/api/v10";

pub struct Service {
    /// What Bento's webhook is signed with.
    bento_secret: String,
    /// The application's Ed25519 public key, which Discord's interactions are signed with.
    public_key: Vec<u8>,
    /// Such as `https://bento.example.com/acme`: an issue is at `<pages>/issue/ENG-12`.
    pages: String,
}

#[derive(Deserialize)]
struct BentoEvent {
    name: String,
}

/// What Discord sends, of what is used.
#[derive(Deserialize)]
struct Interaction {
    #[serde(rename = "type")]
    kind: u8,
}

/// `kind` of an interaction.
const PING: u8 = 1;
/// `type` of an answer.
const PONG: u8 = 1;
const MESSAGE: u8 = 4;
/// Only whoever asked sees it.
const EPHEMERAL: u32 = 1 << 6;

/// The commands it registers, all of them: Discord replaces what was there with this.
fn commands() -> Value {
    json!([{ "name": "bento", "type": 1, "description": "Bento, from Discord", "contexts": [0] }])
}

impl Service {
    /// What Discord shows for an interaction.
    fn answer(&self, interaction: &Interaction) -> Value {
        if interaction.kind == PING {
            return json!({ "type": PONG });
        }
        let text = format!("Connected to Bento, {}.", self.pages);
        json!({ "type": MESSAGE, "data": { "content": text, "flags": EPHEMERAL } })
    }
}

fn hmac_matches(secret: &str, message: &[u8], hex_signature: &str) -> bool {
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret.as_bytes());
    hex::decode(hex_signature.trim()).is_ok_and(|tag| aws_lc_rs::hmac::verify(&key, message, &tag).is_ok())
}

/// Sent less than five minutes ago, so that a request seen once cannot be sent again.
fn recent(t: &str, now: i64) -> bool {
    t.parse::<i64>().is_ok_and(|t| now.abs_diff(t) < 300)
}

/// `Bento-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256 of "<t>.<body>">`.
fn bento_signed(secret: &str, signature: &str, body: &[u8], now: i64) -> bool {
    let part = |name: &str| signature.split(',').find_map(|part| part.trim().strip_prefix(name));
    let (Some(t), Some(v1)) = (part("t="), part("v1=")) else { return false };
    recent(t, now) && hmac_matches(secret, &[t.as_bytes(), b".", body].concat(), v1)
}

fn ed25519_matches(public_key: &[u8], message: &[u8], hex_signature: &str) -> bool {
    let key = aws_lc_rs::signature::UnparsedPublicKey::new(&aws_lc_rs::signature::ED25519, public_key);
    hex::decode(hex_signature.trim()).is_ok_and(|signature| key.verify(message, &signature).is_ok())
}

/// `X-Signature-Ed25519: <hex Ed25519 of "<X-Signature-Timestamp><body>">`.
fn discord_signed(public_key: &[u8], timestamp: &str, signature: &str, body: &[u8], now: i64) -> bool {
    recent(timestamp, now) && ed25519_matches(public_key, &[timestamp.as_bytes(), body].concat(), signature)
}

fn header<'a>(req: &'a HttpRequest, name: &str) -> &'a str {
    req.headers().get(name).and_then(|value| value.to_str().ok()).unwrap_or_default()
}

/// Where Discord sends the interactions: it checks this URL with a signed `PING`, and a forged one, when it is set.
#[post("/discord/interactions")]
async fn interactions(service: Data<Service>, req: HttpRequest, body: Bytes) -> HttpResponse {
    let now = chrono::Utc::now().timestamp();
    let (timestamp, signature) = (header(&req, "X-Signature-Timestamp"), header(&req, "X-Signature-Ed25519"));
    if !discord_signed(&service.public_key, timestamp, signature, &body, now) {
        return HttpResponse::Unauthorized().body("The signature does not match, or is too old.");
    }
    let Ok(interaction) = serde_json::from_slice::<Interaction>(&body) else {
        return HttpResponse::BadRequest().body("This interaction cannot be read.");
    };
    HttpResponse::Ok().json(service.answer(&interaction))
}

/// Where Bento sends the events of the workspace.
#[post("/bento")]
async fn bento_webhook(service: Data<Service>, req: HttpRequest, body: Bytes) -> HttpResponse {
    let now = chrono::Utc::now().timestamp();
    if !bento_signed(&service.bento_secret, header(&req, "Bento-Signature"), &body, now) {
        return HttpResponse::Unauthorized().body("The signature does not match, or is too old.");
    }
    let Ok(event) = serde_json::from_slice::<BentoEvent>(&body) else {
        return HttpResponse::BadRequest().body("This event cannot be read.");
    };
    tracing::debug!(event = event.name, "heard from Bento");
    HttpResponse::Accepted().finish()
}

#[get("/health")]
async fn health() -> HttpResponse {
    HttpResponse::Ok().body("ok")
}

#[derive(Debug, thiserror::Error)]
enum StartError {
    #[error(transparent)]
    Config(#[from] config::ConfigError),
    #[error("Bento: {0}")]
    Bento(#[from] bento_sdk::Error),
    #[error("the API key has no workspace")]
    NoWorkspace,
    #[error("the public key is not 32 bytes of hex")]
    PublicKey,
    #[error("Discord: {0}")]
    Discord(#[from] reqwest::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Overwrites the commands of each server with these, so that a new version brings its commands with it.
async fn register(http: &reqwest::Client, discord: &config::Discord) -> Result<(), reqwest::Error> {
    for guild in &discord.guilds {
        let url = format!("{DISCORD_API}/applications/{}/guilds/{guild}/commands", discord.application_id);
        http.put(url)
            .header("Authorization", format!("Bot {}", discord.bot_token.expose()))
            .json(&commands())
            .send()
            .await?
            .error_for_status()?;
    }
    Ok(())
}

#[actix_web::main]
async fn main() -> Result<(), StartError> {
    tracing_subscriber::fmt().with_target(false).init();
    let file =
        std::env::var_os("BENTO_DISCORD_CONFIG").map_or_else(|| PathBuf::from("bento-discord.toml"), PathBuf::from);
    let config = Config::load(&file, std::env::vars().collect())?;
    let public_key = hex::decode(config.discord.public_key.expose()).map_err(|_| StartError::PublicKey)?;
    if public_key.len() != 32 {
        return Err(StartError::PublicKey);
    }
    let client = bento_sdk::Client::new(&config.bento.url, config.bento.api_key.expose())?;
    let account = client.read_account().await?;
    let workspace = account.current_workspace.ok_or(StartError::NoWorkspace)?;
    let url_key = account.workspaces.iter().find(|w| w.id == workspace).map(|w| w.url_key.clone());
    let pages = format!("{}/{}", config.bento.url.trim_end_matches('/'), url_key.ok_or(StartError::NoWorkspace)?);
    let http = reqwest::Client::builder()
        .user_agent(concat!("DiscordBot (https://github.com/bento-pm/bento, ", env!("CARGO_PKG_VERSION"), ")"))
        .timeout(Duration::from_secs(10))
        .build()?;
    register(&http, &config.discord).await?;
    let service =
        Data::new(Service { bento_secret: config.bento.webhook_secret.expose().to_owned(), public_key, pages });
    tracing::info!("bento-discord listening on {}, commands in {} servers", config.listen, config.discord.guilds.len());
    HttpServer::new(move || {
        App::new().app_data(service.clone()).service(interactions).service(bento_webhook).service(health)
    })
    .bind(&config.listen)?
    .run()
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use actix_web::test::{TestRequest, call_service, init_service, read_body};
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

    use super::*;

    /// A fixed key, so that the signatures of a run are those of the last.
    fn application() -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap()
    }

    fn service() -> Data<Service> {
        Data::new(Service {
            bento_secret: "whsec".into(),
            public_key: application().public_key().as_ref().to_vec(),
            pages: "https://bento.example.com/acme".into(),
        })
    }

    fn sign(secret: &str, message: &str) -> String {
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret.as_bytes());
        hex::encode(aws_lc_rs::hmac::sign(&key, message.as_bytes()).as_ref())
    }

    #[test]
    fn ed25519_as_rfc_8032_signs() {
        // RFC 8032, section 7.1, TEST 2: the one-byte message 0x72.
        let public_key = hex::decode("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c").unwrap();
        let signature = "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da\
                         085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00";
        assert!(ed25519_matches(&public_key, b"\x72", signature));
        assert!(!ed25519_matches(&public_key, b"\x73", signature));
        assert!(!ed25519_matches(&public_key, b"\x72", "not hex"));
    }

    #[test]
    fn discord_signs_the_time_and_the_body() {
        let body = include_str!("../tests/fixtures/ping.json").trim_end();
        let (key, t) = (application(), 1_735_200_000);
        let signature = hex::encode(key.sign(format!("{t}{body}").as_bytes()));
        let public_key = key.public_key().as_ref();
        assert!(discord_signed(public_key, &t.to_string(), &signature, body.as_bytes(), t + 60));
        assert!(!discord_signed(public_key, &t.to_string(), &signature, body.as_bytes(), t + 600), "sent again later");
        assert!(!discord_signed(public_key, &(t + 1).to_string(), &signature, body.as_bytes(), t), "another time");
        assert!(!discord_signed(public_key, &t.to_string(), &signature, b"{}", t), "another body");
        assert!(!discord_signed(&[0; 32], &t.to_string(), &signature, body.as_bytes(), t), "another application");
    }

    #[actix_web::test]
    async fn only_what_discord_signed_is_answered() {
        let app = init_service(App::new().app_data(service()).service(interactions)).await;
        let now = chrono::Utc::now().timestamp().to_string();
        let send = |body: &str, signature: Option<&str>| {
            let signed = hex::encode(application().sign(format!("{now}{body}").as_bytes()));
            TestRequest::post()
                .uri("/discord/interactions")
                .insert_header(("X-Signature-Timestamp", now.clone()))
                .insert_header(("X-Signature-Ed25519", signature.map_or(signed, str::to_owned)))
                .set_payload(body.to_owned())
                .to_request()
        };
        let answer = |response| async { serde_json::from_slice::<Value>(&read_body(response).await).unwrap() };
        let ping = include_str!("../tests/fixtures/ping.json").trim_end();
        let command = include_str!("../tests/fixtures/command.json").trim_end();

        // What Discord does when the URL is set: a forged PING must be refused.
        assert_eq!(call_service(&app, send(ping, Some(&"0".repeat(128)))).await.status(), 401);
        assert_eq!(answer(call_service(&app, send(ping, None)).await).await, json!({ "type": 1 }));
        let bento = answer(call_service(&app, send(command, None)).await).await;
        assert_eq!(bento["type"], 4);
        assert_eq!(bento["data"]["flags"], 64, "only to whoever asked");
        assert_eq!(bento["data"]["content"], "Connected to Bento, https://bento.example.com/acme.");
        assert_eq!(call_service(&app, send("not json", None)).await.status(), 400);
    }

    #[actix_web::test]
    async fn bento_events_are_heard_once_signed() {
        let app = init_service(App::new().app_data(service()).service(bento_webhook)).await;
        let now = chrono::Utc::now().timestamp();
        let send = |body: &str, signature: Option<String>| {
            let signed = format!("t={now},v1={}", sign("whsec", &format!("{now}.{body}")));
            TestRequest::post()
                .uri("/bento")
                .insert_header(("Bento-Signature", signature.unwrap_or(signed)))
                .set_payload(body.to_owned())
                .to_request()
        };
        let created = include_str!("../tests/fixtures/issue-created.json");
        assert_eq!(call_service(&app, send(created, None)).await.status(), 202);
        assert_eq!(call_service(&app, send(created, Some(format!("t={now},v1=00")))).await.status(), 401);
        assert_eq!(call_service(&app, send("not json", None)).await.status(), 400);
    }

    #[test]
    fn one_command_for_now() {
        let commands = commands();
        let names: Vec<&str> = commands.as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
        assert_eq!(names, ["bento"]);
        assert_eq!(commands[0]["type"], 1, "a slash command");
    }
}
