//! `bento-slack`: Bento and one Slack channel (#65, ADR-0026), outside the server like `bento-git`. Bento's webhook
//! sends it the events of a workspace, which it posts to the channel's incoming webhook; Slack sends it the `/bento`
//! slash command, which files an issue. It acts through the public API, as one key.

mod config;

use std::path::PathBuf;
use std::time::Duration;

use actix_web::web::{Bytes, Data, ServiceConfig, scope};
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, get, post};
use async_trait::async_trait;
use bento_sdk::types::{Issue, NewIssue, Team};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::Config;

/// What it needs of Bento, in one workspace.
#[async_trait]
pub trait Bento: Send + Sync {
    async fn issue(&self, id: &str) -> Result<Issue, bento_sdk::Error>;
    /// The name of a state of a team.
    async fn state(&self, team: &str, id: &str) -> Result<Option<String>, bento_sdk::Error>;
    async fn comment(&self, issue: &str, id: &str) -> Result<Option<String>, bento_sdk::Error>;
    async fn teams(&self) -> Result<Vec<Team>, bento_sdk::Error>;
    async fn create(&self, team: &str, issue: &NewIssue) -> Result<Issue, bento_sdk::Error>;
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

    async fn state(&self, team: &str, id: &str) -> Result<Option<String>, bento_sdk::Error> {
        let states = self.client.read_states(&self.workspace, team).await?;
        Ok(states.into_iter().find(|state| state.id == id).map(|state| state.name))
    }

    async fn comment(&self, issue: &str, id: &str) -> Result<Option<String>, bento_sdk::Error> {
        let comments = self.client.read_comments(&self.workspace, issue).await?;
        Ok(comments.into_iter().find(|comment| comment.id == id).map(|comment| comment.body))
    }

    async fn teams(&self) -> Result<Vec<Team>, bento_sdk::Error> {
        self.client.read_teams(&self.workspace).await
    }

    async fn create(&self, team: &str, issue: &NewIssue) -> Result<Issue, bento_sdk::Error> {
        self.client.create_issue(&self.workspace, team, issue).await
    }
}

/// Where messages go.
#[async_trait]
pub trait Channel: Send + Sync {
    async fn post(&self, text: &str) -> Result<(), reqwest::Error>;
}

/// A Slack incoming webhook.
struct IncomingWebhook {
    http: reqwest::Client,
    url: String,
}

#[async_trait]
impl Channel for IncomingWebhook {
    async fn post(&self, text: &str) -> Result<(), reqwest::Error> {
        self.http.post(&self.url).json(&json!({ "text": text })).send().await?.error_for_status().map(drop)
    }
}

pub struct Service {
    bento: Box<dyn Bento>,
    channel: Box<dyn Channel>,
    /// What Bento's webhook is signed with.
    bento_secret: String,
    /// What Slack signs its slash commands with.
    signing_secret: String,
    /// Such as `https://bento.example.com/acme`: an issue is at `<pages>/issue/ENG-12`.
    pages: String,
}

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

/// What Slack sends for a slash command, of what is used.
#[derive(Deserialize)]
struct SlashCommand {
    #[serde(default)]
    text: String,
    #[serde(default)]
    user_name: String,
}

/// `&`, `<` and `>` are Slack's markup.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// At most `n` characters, on one line.
fn excerpt(text: &str, n: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= n { line } else { format!("{}…", line.chars().take(n).collect::<String>()) }
}

impl Service {
    fn link(&self, issue: &Issue) -> String {
        format!("<{}/issue/{}|{} {}>", self.pages, issue.identifier, issue.identifier, escape(&issue.title))
    }

    /// The message an event makes, if it is one people want in the channel.
    async fn message(&self, event: &BentoEvent) -> Result<Option<String>, bento_sdk::Error> {
        let state = event.payload.pointer("/after/state").and_then(Value::as_str);
        let issue = match (event.name.as_str(), state) {
            ("issue.created" | "comment.created", _) | ("issue.updated", Some(_)) => {
                self.bento.issue(&event.subject.id).await?
            }
            _ => return Ok(None),
        };
        let link = self.link(&issue);
        Ok(Some(match (event.name.as_str(), state) {
            ("issue.created", _) => format!("New issue {link}"),
            ("issue.updated", Some(state)) => match self.bento.state(&issue.team, state).await? {
                Some(name) => format!("{link} moved to *{}*", escape(&name)),
                None => return Ok(None),
            },
            _ => {
                let id = event.payload.get("comment").and_then(Value::as_str).unwrap_or_default();
                match self.bento.comment(&issue.id, id).await? {
                    Some(body) if !body.is_empty() => format!("Comment on {link}\n>{}", escape(&excerpt(&body, 300))),
                    _ => return Ok(None),
                }
            }
        }))
    }

    /// Files the issue a slash command asks for; the answer is what Slack shows.
    async fn command(&self, command: &SlashCommand) -> Value {
        let private = |text: String| json!({ "response_type": "ephemeral", "text": text });
        let usage = "Usage: `/bento TEAM title`, such as `/bento ENG Fix the login page`.";
        let Some((key, title)) = command.text.trim().split_once(char::is_whitespace) else {
            return private(usage.to_owned());
        };
        let teams = match self.bento.teams().await {
            Ok(teams) => teams,
            Err(e) => return private(format!("Bento did not answer: {e}")),
        };
        let Some(team) = teams.iter().find(|team| team.key.eq_ignore_ascii_case(key)) else {
            let keys: Vec<&str> = teams.iter().map(|team| team.key.as_str()).collect();
            return private(format!("No team {}. {usage} Teams: {}.", escape(key), keys.join(", ")));
        };
        let new = NewIssue {
            title: title.trim().to_owned(),
            description: format!("Filed from Slack by {}.", command.user_name),
            ..NewIssue::default()
        };
        match self.bento.create(&team.id, &new).await {
            Ok(issue) => json!({ "response_type": "in_channel", "text": format!("Filed {}", self.link(&issue)) }),
            Err(bento_sdk::Error::Api { message, .. }) => private(format!("Bento refused it: {}", escape(&message))),
            Err(e) => private(format!("Bento did not answer: {e}")),
        }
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

/// `X-Slack-Signature: v0=<hex HMAC-SHA256 of "v0:<X-Slack-Request-Timestamp>:<body>">`.
fn slack_signed(secret: &str, timestamp: &str, signature: &str, body: &[u8], now: i64) -> bool {
    let Some(v0) = signature.strip_prefix("v0=") else { return false };
    recent(timestamp, now) && hmac_matches(secret, &[b"v0:", timestamp.as_bytes(), b":", body].concat(), v0)
}

fn header<'a>(req: &'a HttpRequest, name: &str) -> &'a str {
    req.headers().get(name).and_then(|value| value.to_str().ok()).unwrap_or_default()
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
    match service.message(&event).await {
        Ok(None) => HttpResponse::Accepted().finish(),
        Ok(Some(text)) => match service.channel.post(&text).await {
            Ok(()) => HttpResponse::Accepted().finish(),
            // Bento tries again later.
            Err(e) => HttpResponse::BadGateway().body(format!("Slack: {e}")),
        },
        Err(e) => HttpResponse::BadGateway().body(format!("Bento: {e}")),
    }
}

/// Where Slack sends `/bento`.
#[post("/slack/command")]
async fn slack_command(service: Data<Service>, req: HttpRequest, body: Bytes) -> HttpResponse {
    let now = chrono::Utc::now().timestamp();
    let (timestamp, signature) = (header(&req, "X-Slack-Request-Timestamp"), header(&req, "X-Slack-Signature"));
    if !slack_signed(&service.signing_secret, timestamp, signature, &body, now) {
        return HttpResponse::Unauthorized().body("The signature does not match, or is too old.");
    }
    let Ok(command) = serde_urlencoded::from_bytes::<SlashCommand>(&body) else {
        return HttpResponse::BadRequest().body("This command cannot be read.");
    };
    HttpResponse::Ok().json(service.command(&command).await)
}

/// Its own address, if it was given one.
struct PublicUrl(Option<String>);

/// What Bento reads to list it in Settings → Extensions (#287). It asks for nothing: it acts with its agent's key.
#[get("/slack/.well-known/bento-extension.json")]
async fn manifest(public_url: Data<PublicUrl>) -> HttpResponse {
    let Some(public_url) = &public_url.0 else { return HttpResponse::NotFound().finish() };
    // A manifest's version is three numbers: no `-beta.1`.
    let version = concat!(
        env!("CARGO_PKG_VERSION_MAJOR"),
        ".",
        env!("CARGO_PKG_VERSION_MINOR"),
        ".",
        env!("CARGO_PKG_VERSION_PATCH")
    );
    HttpResponse::Ok().json(json!({
        "client_id": format!("{}/slack/.well-known/bento-extension.json", public_url.trim_end_matches('/')),
        "client_name": "Bento in Slack",
        "bento": { "version": version, "api": "1" },
    }))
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
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[actix_web::main]
async fn main() -> Result<(), StartError> {
    tracing_subscriber::fmt().with_target(false).init();
    let file = std::env::var_os("BENTO_SLACK_CONFIG").map_or_else(|| PathBuf::from("bento-slack.toml"), PathBuf::from);
    let config = Config::load(&file)?;
    let client = bento_sdk::Client::new(&config.bento.url, config.bento.api_key.expose())?;
    let account = client.read_account().await?;
    let workspace = account.current_workspace.ok_or(StartError::NoWorkspace)?;
    let url_key = account.workspaces.iter().find(|w| w.id == workspace).map(|w| w.url_key.clone());
    let pages = format!("{}/{}", config.bento.url.trim_end_matches('/'), url_key.ok_or(StartError::NoWorkspace)?);
    let http = reqwest::Client::builder()
        .user_agent(concat!("bento-slack/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(10))
        .build()?;
    let service = Data::new(Service {
        bento: Box::new(Sdk { client, workspace }),
        channel: Box::new(IncomingWebhook { http, url: config.slack.webhook_url.expose().to_owned() }),
        bento_secret: config.bento.webhook_secret.expose().to_owned(),
        signing_secret: config.slack.signing_secret.expose().to_owned(),
        pages,
    });
    tracing::info!("bento-slack listening on {}", config.listen);
    let public_url = Data::new(PublicUrl(config.public_url));
    HttpServer::new(move || App::new().app_data(service.clone()).app_data(public_url.clone()).configure(routes))
        .bind(&config.listen)?
        .run()
        .await?;
    Ok(())
}

/// Under `/slack`, so that it can share Bento's address (ADR-0032). `/bento` stays for the webhooks Bento was given
/// before.
fn routes(cfg: &mut ServiceConfig) {
    // Before the scope, which would take its path.
    cfg.service(manifest)
        .service(scope("/slack").service(bento_webhook))
        .service(bento_webhook)
        .service(slack_command)
        .service(health);
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use actix_web::test::{TestRequest, call_service, init_service, read_body};

    use super::*;

    /// One team, `ENG`, and the issues it is asked to file.
    #[derive(Clone, Default)]
    struct FakeBento {
        filed: Arc<Mutex<Vec<NewIssue>>>,
    }

    fn issue(title: &str) -> Issue {
        serde_json::from_value(json!({
            "id": "0199-issue", "identifier": "ENG-12", "team": "0199-team", "title": title,
            "description": null, "description_version": null, "state": "0199-done", "priority": "none",
            "estimate": null, "due_date": null, "creator": null, "assignee": null,
            "created_at": "2026-12-26T10:00:00Z", "updated_at": "2026-12-26T10:00:00Z",
            "started_at": null, "completed_at": null, "canceled_at": null,
        }))
        .unwrap()
    }

    #[async_trait]
    impl Bento for FakeBento {
        async fn issue(&self, _: &str) -> Result<Issue, bento_sdk::Error> {
            Ok(issue("Fix <the> login & more"))
        }
        async fn state(&self, _: &str, id: &str) -> Result<Option<String>, bento_sdk::Error> {
            Ok((id == "0199-done").then(|| "Done".to_owned()))
        }
        async fn comment(&self, _: &str, id: &str) -> Result<Option<String>, bento_sdk::Error> {
            Ok((id == "0199-comment").then(|| "Looks good,\nshipping it.".to_owned()))
        }
        async fn teams(&self) -> Result<Vec<Team>, bento_sdk::Error> {
            let team = json!({ "id": "0199-team", "key": "ENG", "name": "Engineering", "private": false,
                               "members": 3, "joined": true, "cycles": false, "triage": false });
            Ok(vec![serde_json::from_value(team).unwrap()])
        }
        async fn create(&self, _: &str, new: &NewIssue) -> Result<Issue, bento_sdk::Error> {
            self.filed.lock().unwrap().push(new.clone());
            Ok(issue(&new.title))
        }
    }

    #[derive(Clone, Default)]
    struct FakeChannel(Arc<Mutex<Vec<String>>>);

    #[async_trait]
    impl Channel for FakeChannel {
        async fn post(&self, text: &str) -> Result<(), reqwest::Error> {
            self.0.lock().unwrap().push(text.to_owned());
            Ok(())
        }
    }

    fn service(bento: FakeBento, channel: FakeChannel) -> Data<Service> {
        Data::new(Service {
            bento: Box::new(bento),
            channel: Box::new(channel),
            bento_secret: "whsec".into(),
            signing_secret: slack_example().into(),
            pages: "https://bento.example.com/acme".into(),
        })
    }

    /// The signing secret of Slack's example, in its documentation on verifying requests.
    fn slack_example() -> &'static str {
        include_str!("../tests/fixtures/slack-signing-secret.txt").trim()
    }

    fn sign(secret: &str, message: &str) -> String {
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret.as_bytes());
        hex::encode(aws_lc_rs::hmac::sign(&key, message.as_bytes()).as_ref())
    }

    #[test]
    fn slack_signs_with_its_secret_and_the_time() {
        // Slack's own example, from its documentation on verifying requests.
        let body = include_str!("../tests/fixtures/slash-command.txt").trim_end();
        let signature = "v0=a2114d57b48eac39b9ad189dd8316235a7b4a8d21a10bd27519666489c69b503";
        let (secret, t) = (slack_example(), 1_531_420_618);
        assert!(slack_signed(secret, "1531420618", signature, body.as_bytes(), t + 60));
        assert!(!slack_signed(secret, "1531420618", signature, body.as_bytes(), t + 600), "sent again later");
        assert!(!slack_signed(secret, "1531420619", signature, body.as_bytes(), t), "another time");
        assert!(!slack_signed("other", "1531420618", signature, body.as_bytes(), t));
        assert!(!slack_signed(secret, "1531420618", &signature.replace("v0=", "v1="), body.as_bytes(), t));
        assert!(bento_signed("whsec", &format!("t={t},v1={}", sign("whsec", &format!("{t}.{{}}"))), b"{}", t));
        assert!(!bento_signed("whsec", &format!("t={t},v1={}", sign("whsec", &format!("{t}.{{}}"))), b"{ }", t));
    }

    #[actix_web::test]
    async fn bento_events_become_messages_in_the_channel() {
        let channel = FakeChannel::default();
        let app =
            init_service(App::new().app_data(service(FakeBento::default(), channel.clone())).configure(routes)).await;
        let now = chrono::Utc::now().timestamp();
        let send = |body: &str| {
            let signature = format!("t={now},v1={}", sign("whsec", &format!("{now}.{body}")));
            TestRequest::post()
                .uri("/slack/bento")
                .insert_header(("Bento-Signature", signature))
                .set_payload(body.to_owned())
        };
        let before = send("{}").uri("/bento").to_request();
        assert_eq!(call_service(&app, before).await.status(), 400, "the path without /slack still reaches it");
        for body in [
            include_str!("../tests/fixtures/issue-created.json"),
            include_str!("../tests/fixtures/issue-completed.json"),
            include_str!("../tests/fixtures/comment-created.json"),
            include_str!("../tests/fixtures/issue-renamed.json"),
        ] {
            assert_eq!(call_service(&app, send(body).to_request()).await.status(), 202);
        }
        let link = "<https://bento.example.com/acme/issue/ENG-12|ENG-12 Fix &lt;the&gt; login &amp; more>";
        assert_eq!(
            *channel.0.lock().unwrap(),
            [
                format!("New issue {link}"),
                format!("{link} moved to *Done*"),
                format!("Comment on {link}\n>Looks good, shipping it."),
            ],
            "a rename is not worth a message"
        );
        let forged = send("{}").insert_header(("Bento-Signature", format!("t={now},v1=00"))).to_request();
        assert_eq!(call_service(&app, forged).await.status(), 401);
        assert_eq!(call_service(&app, send("not json").to_request()).await.status(), 400);
    }

    #[actix_web::test]
    async fn the_slash_command_files_an_issue_once_signed_by_slack() {
        let bento = FakeBento::default();
        let secret = slack_example();
        let app =
            init_service(App::new().app_data(service(bento.clone(), FakeChannel::default())).service(slack_command))
                .await;
        let now = chrono::Utc::now().timestamp().to_string();
        let send = |text: &str, signature: Option<&str>| {
            let recorded = include_str!("../tests/fixtures/slash-command.txt").trim_end();
            let body = recorded.replace("text=", &format!("text={}", text.replace(' ', "+")));
            let signed = format!("v0={}", sign(secret, &format!("v0:{now}:{body}")));
            TestRequest::post()
                .uri("/slack/command")
                .insert_header(("X-Slack-Request-Timestamp", now.clone()))
                .insert_header(("X-Slack-Signature", signature.map_or(signed, str::to_owned)))
                .set_payload(body)
                .to_request()
        };
        let answer = |response| async { serde_json::from_slice::<Value>(&read_body(response).await).unwrap() };

        assert_eq!(call_service(&app, send("eng Fix the login", Some("v0=00"))).await.status(), 401);
        assert!(bento.filed.lock().unwrap().is_empty(), "nothing done unsigned");
        let filed = answer(call_service(&app, send("eng Fix the login", None)).await).await;
        assert_eq!(filed["response_type"], "in_channel");
        assert_eq!(filed["text"], "Filed <https://bento.example.com/acme/issue/ENG-12|ENG-12 Fix the login>");
        let new = bento.filed.lock().unwrap()[0].clone();
        assert_eq!(
            (new.title.as_str(), new.description.as_str()),
            ("Fix the login", "Filed from Slack by roadrunner.")
        );

        let usage = answer(call_service(&app, send("", None)).await).await;
        assert_eq!(usage["response_type"], "ephemeral");
        assert!(usage["text"].as_str().unwrap().starts_with("Usage"));
        let unknown = answer(call_service(&app, send("OPS Restart", None)).await).await;
        assert!(unknown["text"].as_str().unwrap().contains("No team OPS"), "{unknown}");
        assert_eq!(bento.filed.lock().unwrap().len(), 1);
    }

    #[actix_web::test]
    async fn its_manifest_is_served_at_its_own_address() {
        let read = async |public_url: Option<&str>| {
            let public_url = Data::new(PublicUrl(public_url.map(Into::into)));
            let app = init_service(App::new().app_data(public_url).configure(routes)).await;
            let request = TestRequest::get().uri("/slack/.well-known/bento-extension.json").to_request();
            let response = call_service(&app, request).await;
            (response.status().as_u16(), String::from_utf8(read_body(response).await.to_vec()).unwrap())
        };
        assert_eq!(read(None).await.0, 404);
        let (status, said) = read(Some("https://bento.example.com/")).await;
        let client = r#""client_id":"https://bento.example.com/slack/.well-known/bento-extension.json""#;
        assert!(status == 200 && said.contains(client), "{said}");
    }
}
