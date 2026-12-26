//! `bento-discord`: Bento in Discord (#263, ADR-0030), outside the server like `bento-slack`. Discord sends it the
//! interactions (slash commands, buttons, modals) over HTTP, signed with the application's key; Bento's webhook sends
//! it the events of a workspace. It writes in Discord through the REST API with its bot token, and acts in Bento
//! through the public API, as one key.

mod config;
mod discord;
mod subscriptions;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use actix_web::web::{Bytes, Data};
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, get, post};
use async_trait::async_trait;
use bento_sdk::types::{Issue, Member, Priority, Team, WorkflowState};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::Config;
use crate::discord::{Discord, DiscordError, Rest};
use crate::subscriptions::Subscriptions;

const DISCORD_API: &str = "https://discord.com/api/v10";

/// What it needs of Bento, in one workspace.
#[async_trait]
pub trait Bento: Send + Sync {
    async fn issue(&self, id: &str) -> Result<Issue, bento_sdk::Error>;
    async fn states(&self, team: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error>;
    async fn members(&self) -> Result<Vec<Member>, bento_sdk::Error>;
    async fn comment(&self, issue: &str, id: &str) -> Result<Option<String>, bento_sdk::Error>;
    async fn teams(&self) -> Result<Vec<Team>, bento_sdk::Error>;
}

/// The SDK, in the workspace of its key.
struct Sdk {
    client: bento_sdk::Client,
    workspace: String,
}

#[async_trait]
impl Bento for Sdk {
    async fn issue(&self, id: &str) -> Result<Issue, bento_sdk::Error> {
        self.client.read_issue(&self.workspace, id).await
    }

    async fn states(&self, team: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error> {
        self.client.read_states(&self.workspace, team).await
    }

    async fn members(&self) -> Result<Vec<Member>, bento_sdk::Error> {
        self.client.read_members(&self.workspace).await
    }

    async fn comment(&self, issue: &str, id: &str) -> Result<Option<String>, bento_sdk::Error> {
        let comments = self.client.read_comments(&self.workspace, issue).await?;
        Ok(comments.into_iter().find(|comment| comment.id == id).map(|comment| comment.body))
    }

    async fn teams(&self) -> Result<Vec<Team>, bento_sdk::Error> {
        self.client.read_teams(&self.workspace).await
    }
}

pub struct Service {
    bento: Box<dyn Bento>,
    discord: Box<dyn Discord>,
    /// Which team goes to which channel.
    subscriptions: Subscriptions,
    /// The last message of an issue, or of an agent session, edited rather than followed by another while it is recent.
    last: Mutex<HashMap<String, (String, String, Instant)>>,
    /// What Bento's webhook is signed with.
    bento_secret: String,
    /// The application's Ed25519 public key, which Discord's interactions are signed with.
    public_key: Vec<u8>,
    /// Such as `https://bento.example.com/acme`: an issue is at `<pages>/issue/ENG-12`.
    pages: String,
}

/// An issue that changes again within this edits its message.
const RECENT: Duration = Duration::from_secs(5 * 60);

#[derive(Deserialize)]
struct BentoEvent {
    name: String,
    subject: Subject,
    #[serde(default)]
    payload: Value,
}

#[derive(Deserialize)]
struct Subject {
    id: String,
}

/// What Discord sends, of what is used.
#[derive(Deserialize)]
struct Interaction {
    #[serde(rename = "type")]
    kind: u8,
    #[serde(default)]
    data: Value,
    #[serde(default)]
    channel_id: String,
    #[serde(default)]
    member: Value,
}

/// `kind` of an interaction.
const PING: u8 = 1;
/// `type` of an answer.
const PONG: u8 = 1;
const MESSAGE: u8 = 4;
/// Only whoever asked sees it.
const EPHEMERAL: u32 = 1 << 6;
/// Of a member's permissions.
const ADMINISTRATOR: u64 = 1 << 3;
const MANAGE_CHANNELS: u64 = 1 << 4;

/// The commands it registers, all of them: Discord replaces what was there with this.
fn commands() -> Value {
    let team = json!({ "type": 3, "name": "team", "description": "The team's key, such as ENG", "required": true });
    json!([{
        "name": "bento", "type": 1, "description": "Bento, from Discord", "contexts": [0],
        "options": [
            { "type": 1, "name": "subscribe", "description": "Send a team's issues to this channel", "options": [team] },
            { "type": 1, "name": "unsubscribe", "description": "Stop sending Bento's issues to this channel" },
        ],
    }])
}

fn private(text: &str) -> Value {
    json!({ "type": MESSAGE, "data": { "content": text, "flags": EPHEMERAL, "allowed_mentions": { "parse": [] } } })
}

fn public(text: &str) -> Value {
    json!({ "type": MESSAGE, "data": { "content": text, "allowed_mentions": { "parse": [] } } })
}

/// At most `n` characters, on one line.
fn excerpt(text: &str, n: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= n { line } else { format!("{}…", line.chars().take(n).collect::<String>()) }
}

#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("Bento: {0}")]
    Bento(#[from] bento_sdk::Error),
    #[error("Discord: {0}")]
    Discord(#[from] DiscordError),
}

impl Service {
    /// What Discord shows for an interaction.
    async fn answer(&self, interaction: &Interaction) -> Value {
        if interaction.kind == PING {
            return json!({ "type": PONG });
        }
        let sub = interaction.data.pointer("/options/0");
        let name = sub.and_then(|sub| sub.get("name")).and_then(Value::as_str).unwrap_or_default();
        let permissions = interaction.member.get("permissions").and_then(Value::as_str).unwrap_or_default();
        let permissions = permissions.parse::<u64>().unwrap_or_default();
        if permissions & (ADMINISTRATOR | MANAGE_CHANNELS) == 0 {
            return private("Only members who may manage channels choose what this channel gets.");
        }
        let channel = interaction.channel_id.as_str();
        match name {
            "subscribe" => {
                let key = sub.and_then(|sub| sub.pointer("/options/0/value")).and_then(Value::as_str);
                self.subscribe(channel, key.unwrap_or_default().trim()).await
            }
            "unsubscribe" => match self.subscriptions.remove_channel(channel) {
                Ok(0) => private("This channel gets no team's issues."),
                Ok(_) => public("This channel no longer gets Bento's issues."),
                Err(e) => private(&format!("It could not be saved: {e}")),
            },
            _ => private("This command is not known to this version of Bento's bot."),
        }
    }

    async fn subscribe(&self, channel: &str, key: &str) -> Value {
        let teams = match self.bento.teams().await {
            Ok(teams) => teams,
            Err(e) => return private(&format!("Bento did not answer: {e}")),
        };
        let Some(team) = teams.iter().find(|team| team.key.eq_ignore_ascii_case(key)) else {
            let keys: Vec<&str> = teams.iter().map(|team| team.key.as_str()).collect();
            return private(&format!("No team {key}. Teams: {}.", keys.join(", ")));
        };
        match self.subscriptions.set(&team.id, channel) {
            Ok(()) => public(&format!("This channel now gets the issues of {} ({}).", team.name, team.key)),
            Err(e) => private(&format!("It could not be saved: {e}")),
        }
    }

    /// An issue as an embed: key and title linked to it, state with its colour, assignee, priority.
    async fn embed(&self, issue: &Issue, what: &str, text: Option<String>) -> Result<Value, bento_sdk::Error> {
        let states = self.bento.states(&issue.team).await?;
        let state = states.iter().find(|state| state.id == issue.state);
        let mut fields = vec![];
        if let Some(state) = state {
            fields.push(json!({ "name": "State", "value": state.name, "inline": true }));
        }
        if let Some(assignee) = &issue.assignee {
            let members = self.bento.members().await?;
            let name = members.into_iter().find(|member| &member.id == assignee).map(|member| member.name);
            fields
                .push(json!({ "name": "Assignee", "value": name.unwrap_or_else(|| "someone".into()), "inline": true }));
        }
        if issue.priority != Priority::None {
            fields.push(json!({ "name": "Priority", "value": format!("{:?}", issue.priority), "inline": true }));
        }
        let color = state.and_then(|state| u32::from_str_radix(state.color.trim_start_matches('#'), 16).ok());
        let mut embed = json!({
            "title": excerpt(&format!("{} {}", issue.identifier, issue.title), 256),
            "url": format!("{}/issue/{}", self.pages, issue.identifier),
            "color": color,
            "fields": fields,
            "footer": { "text": what },
        });
        if let (Some(text), Some(fields)) = (text, embed.as_object_mut()) {
            fields.insert("description".into(), json!(text));
        }
        Ok(embed)
    }

    /// Posts in a channel, or edits the message of the same `key` if it is recent.
    async fn send(&self, key: &str, channel: &str, embed: Value) -> Result<(), DiscordError> {
        let message = json!({ "embeds": [embed], "allowed_mentions": { "parse": [] } });
        let last = self.last.lock().map(|last| last.get(key).cloned()).unwrap_or_default();
        if let Some((was_in, id, at)) = last
            && was_in == channel
            && at.elapsed() < RECENT
            && self.discord.edit(channel, &id, &message).await.is_ok()
        {
            return Ok(());
        }
        let id = self.discord.post(channel, &message).await?;
        if let Ok(mut last) = self.last.lock() {
            last.retain(|_, (_, _, at)| at.elapsed() < RECENT);
            last.insert(key.to_owned(), (channel.to_owned(), id, Instant::now()));
        }
        Ok(())
    }

    /// Writes in the channel of the issue's team what an event says, if it is one people want there.
    async fn heard(&self, event: &BentoEvent) -> Result<(), Failure> {
        let after = event.payload.get("after");
        let moved = after.is_some_and(|after| after.get("state").is_some());
        let assigned = after.is_some_and(|after| after.get("assignee").is_some());
        let waiting = event.payload.get("status").and_then(Value::as_str) == Some("waiting");
        let issue = match event.name.as_str() {
            "issue.created" | "comment.created" => event.subject.id.as_str(),
            "issue.updated" if moved || assigned => event.subject.id.as_str(),
            "agent_session.updated" if waiting => {
                event.payload.get("issue").and_then(Value::as_str).unwrap_or_default()
            }
            _ => return Ok(()),
        };
        let issue = self.bento.issue(issue).await?;
        let Some(channel) = self.subscriptions.channel(&issue.team) else { return Ok(()) };
        match event.name.as_str() {
            "issue.created" => self.send(&issue.id, &channel, self.embed(&issue, "New issue", None).await?).await?,
            "issue.updated" => {
                let what = if moved { "Moved" } else { "Assigned" };
                self.send(&issue.id, &channel, self.embed(&issue, what, None).await?).await?;
            }
            "comment.created" => {
                let id = event.payload.get("comment").and_then(Value::as_str).unwrap_or_default();
                let Some(body) = self.bento.comment(&issue.id, id).await?.filter(|body| !body.is_empty()) else {
                    return Ok(());
                };
                let embed = self.embed(&issue, "New comment", Some(excerpt(&body, 300))).await?;
                self.send(id, &channel, embed).await?;
            }
            _ => {
                let why = event.payload.get("waiting_for").and_then(Value::as_str).unwrap_or("an answer");
                let text = format!("Waiting for {}", excerpt(why, 300));
                let embed = self.embed(&issue, "An agent is waiting", Some(text)).await?;
                self.send(&event.subject.id, &channel, embed).await?;
            }
        }
        Ok(())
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
    HttpResponse::Ok().json(service.answer(&interaction).await)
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
    match service.heard(&event).await {
        Ok(()) => HttpResponse::Accepted().finish(),
        // Bento sends it again later.
        Err(e) => HttpResponse::BadGateway().body(e.to_string()),
    }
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
    let subscriptions = Subscriptions::load(config.subscriptions.clone())?;
    let discord = Rest { http, api: DISCORD_API.into(), bot_token: config.discord.bot_token.expose().to_owned() };
    let service = Data::new(Service {
        bento: Box::new(Sdk { client, workspace }),
        discord: Box::new(discord),
        subscriptions,
        last: Mutex::default(),
        bento_secret: config.bento.webhook_secret.expose().to_owned(),
        public_key,
        pages,
    });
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
    use std::sync::Arc;

    use actix_web::test::{TestRequest, call_service, init_service, read_body};
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

    use super::*;

    /// A fixed key, so that the signatures of a run are those of the last.
    fn application() -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap()
    }

    /// One team, `ENG`, and one issue in it, done and assigned to Ada.
    struct FakeBento;

    #[async_trait]
    impl Bento for FakeBento {
        async fn issue(&self, _: &str) -> Result<Issue, bento_sdk::Error> {
            Ok(serde_json::from_value(json!({
                "id": "0199-issue", "identifier": "ENG-12", "team": "0199-team", "title": "Fix the login",
                "description": null, "description_version": null, "state": "0199-done", "priority": "high",
                "estimate": null, "due_date": null, "creator": null, "assignee": "0199-ada",
                "created_at": "2026-12-26T10:00:00Z", "updated_at": "2026-12-26T10:00:00Z",
                "started_at": null, "completed_at": null, "canceled_at": null,
            }))
            .unwrap())
        }
        async fn states(&self, _: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error> {
            let done = json!({ "id": "0199-done", "name": "Done", "category": "completed", "color": "#5e6ad2" });
            Ok(vec![serde_json::from_value(done).unwrap()])
        }
        async fn members(&self) -> Result<Vec<Member>, bento_sdk::Error> {
            let ada = json!({ "id": "0199-ada", "user": "0199-u", "name": "Ada", "email": "ada@example.com",
                              "avatar": null, "role": "member", "create_agents": false,
                              "joined_at": "2026-12-26T10:00:00Z" });
            Ok(vec![serde_json::from_value(ada).unwrap()])
        }
        async fn comment(&self, _: &str, id: &str) -> Result<Option<String>, bento_sdk::Error> {
            Ok((id == "0199-comment").then(|| "Looks good,\nshipping it.".to_owned()))
        }
        async fn teams(&self) -> Result<Vec<Team>, bento_sdk::Error> {
            let team = json!({ "id": "0199-team", "key": "ENG", "name": "Engineering", "private": false,
                               "members": 3, "joined": true, "cycles": false, "triage": false });
            Ok(vec![serde_json::from_value(team).unwrap()])
        }
    }

    /// In which channel, edited (the message's id) or posted (`None`), what.
    type Sent = (String, Option<String>, Value);

    #[derive(Clone, Default)]
    struct FakeDiscord {
        sent: Arc<Mutex<Vec<Sent>>>,
        down: Arc<Mutex<bool>>,
    }

    #[async_trait]
    impl Discord for FakeDiscord {
        async fn post(&self, channel: &str, message: &Value) -> Result<String, DiscordError> {
            if *self.down.lock().unwrap() {
                return Err(DiscordError::Refused(403, "Missing Permissions".into()));
            }
            let mut sent = self.sent.lock().unwrap();
            sent.push((channel.to_owned(), None, message.clone()));
            Ok(format!("message-{}", sent.len()))
        }
        async fn edit(&self, channel: &str, id: &str, message: &Value) -> Result<(), DiscordError> {
            if *self.down.lock().unwrap() {
                return Err(DiscordError::Refused(403, "Missing Permissions".into()));
            }
            self.sent.lock().unwrap().push((channel.to_owned(), Some(id.to_owned()), message.clone()));
            Ok(())
        }
    }

    fn service(discord: FakeDiscord, dir: &tempfile::TempDir) -> Data<Service> {
        Data::new(Service {
            bento: Box::new(FakeBento),
            discord: Box::new(discord),
            subscriptions: Subscriptions::load(dir.path().join("subscriptions.json")).unwrap(),
            last: Mutex::default(),
            bento_secret: "whsec".into(),
            public_key: application().public_key().as_ref().to_vec(),
            pages: "https://bento.example.com/acme".into(),
        })
    }

    fn sign(secret: &str, message: &str) -> String {
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret.as_bytes());
        hex::encode(aws_lc_rs::hmac::sign(&key, message.as_bytes()).as_ref())
    }

    fn interaction(body: &str, signature: Option<&str>) -> actix_http::Request {
        let now = chrono::Utc::now().timestamp().to_string();
        let signed = hex::encode(application().sign(format!("{now}{body}").as_bytes()));
        TestRequest::post()
            .uri("/discord/interactions")
            .insert_header(("X-Signature-Timestamp", now))
            .insert_header(("X-Signature-Ed25519", signature.map_or(signed, str::to_owned)))
            .set_payload(body.to_owned())
            .to_request()
    }

    fn event(body: &str) -> actix_http::Request {
        let now = chrono::Utc::now().timestamp();
        let signature = format!("t={now},v1={}", sign("whsec", &format!("{now}.{body}")));
        TestRequest::post()
            .uri("/bento")
            .insert_header(("Bento-Signature", signature))
            .set_payload(body.to_owned())
            .to_request()
    }

    async fn answer(response: actix_web::dev::ServiceResponse) -> Value {
        serde_json::from_slice(&read_body(response).await).unwrap()
    }

    /// `/bento subscribe eng`, by someone with these permissions.
    fn subscribe(permissions: &str) -> String {
        include_str!("../tests/fixtures/subscribe.json")
            .trim_end()
            .replace("\"2248473465835073\",\"roles\"", &format!("\"{permissions}\",\"roles\""))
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
        let dir = tempfile::tempdir().unwrap();
        let app = init_service(App::new().app_data(service(FakeDiscord::default(), &dir)).service(interactions)).await;
        let ping = include_str!("../tests/fixtures/ping.json").trim_end();
        // What Discord does when the URL is set: a forged PING must be refused.
        assert_eq!(call_service(&app, interaction(ping, Some(&"0".repeat(128)))).await.status(), 401);
        assert_eq!(answer(call_service(&app, interaction(ping, None)).await).await, json!({ "type": 1 }));
        assert_eq!(call_service(&app, interaction("not json", None)).await.status(), 400);
        let forged = interaction(&subscribe("16"), Some(&"0".repeat(128)));
        assert_eq!(call_service(&app, forged).await.status(), 401);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "nothing done unsigned");
    }

    #[actix_web::test]
    async fn a_channel_subscribes_to_a_team_by_who_may_manage_it() {
        let dir = tempfile::tempdir().unwrap();
        let service = service(FakeDiscord::default(), &dir);
        let app = init_service(App::new().app_data(service.clone()).service(interactions)).await;

        let refused = answer(call_service(&app, interaction(&subscribe("2048"), None)).await).await;
        assert_eq!(refused["data"]["flags"], 64, "only to whoever asked");
        assert!(refused["data"]["content"].as_str().unwrap().contains("manage channels"));
        assert_eq!(service.subscriptions.channel("0199-team"), None);

        let done = answer(call_service(&app, interaction(&subscribe("16"), None)).await).await;
        assert_eq!(done["data"]["content"], "This channel now gets the issues of Engineering (ENG).");
        assert_eq!(done["data"].get("flags"), None, "the channel sees it");
        assert_eq!(service.subscriptions.channel("0199-team").as_deref(), Some("1322156700000000001"));

        let unknown = subscribe("8").replace("\"eng\"", "\"ops\"");
        let unknown = answer(call_service(&app, interaction(&unknown, None)).await).await;
        assert_eq!(unknown["data"]["content"], "No team ops. Teams: ENG.");

        let unsubscribe = subscribe("16").replace(
            r#"{"name":"subscribe","type":1,"options":[{"name":"team","type":3,"value":"eng"}]}"#,
            r#"{"name":"unsubscribe","type":1}"#,
        );
        let stopped = answer(call_service(&app, interaction(&unsubscribe, None)).await).await;
        assert_eq!(stopped["data"]["content"], "This channel no longer gets Bento's issues.");
        assert_eq!(service.subscriptions.channel("0199-team"), None);
    }

    #[actix_web::test]
    async fn a_teams_events_go_to_its_channel() {
        let dir = tempfile::tempdir().unwrap();
        let discord = FakeDiscord::default();
        let service = service(discord.clone(), &dir);
        let app = init_service(App::new().app_data(service.clone()).service(bento_webhook)).await;
        let created = include_str!("../tests/fixtures/issue-created.json");

        assert_eq!(call_service(&app, event(created)).await.status(), 202);
        assert!(discord.sent.lock().unwrap().is_empty(), "no channel for the team yet");

        service.subscriptions.set("0199-team", "42").unwrap();
        for body in [
            created,
            include_str!("../tests/fixtures/issue-completed.json"),
            include_str!("../tests/fixtures/issue-renamed.json"),
            include_str!("../tests/fixtures/comment-created.json"),
            include_str!("../tests/fixtures/session-waiting.json"),
        ] {
            assert_eq!(call_service(&app, event(body)).await.status(), 202);
        }
        let sent = discord.sent.lock().unwrap().clone();
        let how: Vec<(&str, Option<&str>, &str)> = sent
            .iter()
            .map(|(channel, edited, message)| {
                (channel.as_str(), edited.as_deref(), message["embeds"][0]["footer"]["text"].as_str().unwrap())
            })
            .collect();
        assert_eq!(
            how,
            [
                ("42", None, "New issue"),
                ("42", Some("message-1"), "Moved"),
                ("42", None, "New comment"),
                ("42", None, "An agent is waiting"),
            ],
            "moved soon after: its message edited; renamed: nothing"
        );
        let issue = &sent[0].2;
        assert_eq!(issue["allowed_mentions"], json!({ "parse": [] }), "a title never pings anyone");
        assert_eq!(
            issue["embeds"][0],
            json!({
                "title": "ENG-12 Fix the login", "url": "https://bento.example.com/acme/issue/ENG-12",
                "color": 0x5e6ad2, "footer": { "text": "New issue" },
                "fields": [
                    { "name": "State", "value": "Done", "inline": true },
                    { "name": "Assignee", "value": "Ada", "inline": true },
                    { "name": "Priority", "value": "High", "inline": true },
                ],
            })
        );
        assert_eq!(sent[2].2["embeds"][0]["description"], "Looks good, shipping it.");
        assert_eq!(sent[3].2["embeds"][0]["description"], "Waiting for A plan to approve");

        // Discord refuses: Bento is told, to send it again later.
        *discord.down.lock().unwrap() = true;
        assert_eq!(
            call_service(&app, event(include_str!("../tests/fixtures/comment-created.json"))).await.status(),
            502
        );
        assert_eq!(call_service(&app, event("not json")).await.status(), 400);
    }

    #[test]
    fn one_command_with_its_subcommands() {
        let commands = commands();
        assert_eq!(commands.as_array().unwrap().len(), 1);
        let subcommands: Vec<&str> =
            commands[0]["options"].as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
        assert_eq!(subcommands, ["subscribe", "unsubscribe"]);
    }
}
