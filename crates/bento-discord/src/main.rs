//! `bento-discord`: Bento in Discord (#263, ADR-0030), outside the server like `bento-slack`. Discord sends it the
//! interactions (slash commands, buttons, modals) over HTTP, signed with the application's key; Bento's webhook sends
//! it the events of a workspace. It writes in Discord through the REST API with its bot token, and acts in Bento
//! through the public API, as one key.

mod config;
mod discord;
mod link;
mod store;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use actix_web::web::{Bytes, Data};
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, get, post};
use async_trait::async_trait;
use bento_sdk::types::{Issue, IssueChange, Member, NewIssue, Priority, SessionAnswer, Team, WorkflowState};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::Config;
use crate::discord::{Discord, DiscordError, Rest};
use crate::link::{Accounts, Client, Linked, OAuth, OAuthError, Pending};
use crate::store::{Store, StoreError};

/// What it needs of Bento, in one workspace.
#[async_trait]
pub trait Bento: Send + Sync {
    async fn issue(&self, id: &str) -> Result<Issue, bento_sdk::Error>;
    async fn states(&self, team: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error>;
    async fn members(&self) -> Result<Vec<Member>, bento_sdk::Error>;
    async fn comment(&self, issue: &str, id: &str) -> Result<Option<String>, bento_sdk::Error>;
    async fn teams(&self) -> Result<Vec<Team>, bento_sdk::Error>;
    async fn create(&self, team: &str, issue: &NewIssue) -> Result<Issue, bento_sdk::Error>;
    /// The first matches, the last created first.
    async fn search(&self, text: &str) -> Result<Vec<Issue>, bento_sdk::Error>;
    async fn change(&self, issue: &str, change: &IssueChange) -> Result<Issue, bento_sdk::Error>;
    async fn answer(&self, issue: &str, session: &str, answer: &str) -> Result<(), bento_sdk::Error>;
    /// The membership of whoever the key or token is.
    async fn me(&self) -> Result<Option<String>, bento_sdk::Error>;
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

    async fn create(&self, team: &str, issue: &NewIssue) -> Result<Issue, bento_sdk::Error> {
        self.client.create_issue(&self.workspace, team, issue).await
    }

    async fn search(&self, text: &str) -> Result<Vec<Issue>, bento_sdk::Error> {
        Ok(self.client.search_issues(&self.workspace, text, None, None).await?.issues)
    }

    async fn change(&self, issue: &str, change: &IssueChange) -> Result<Issue, bento_sdk::Error> {
        self.client.change_issue(&self.workspace, issue, change).await
    }

    async fn answer(&self, issue: &str, session: &str, answer: &str) -> Result<(), bento_sdk::Error> {
        let answer = SessionAnswer { answer: answer.to_owned() };
        self.client.answer_agent_session(&self.workspace, issue, session, &answer).await.map(drop)
    }

    async fn me(&self) -> Result<Option<String>, bento_sdk::Error> {
        // A member's account id is their user; an agent's is its membership already.
        let me = self.client.read_account().await?.id;
        let members = self.client.read_members(&self.workspace).await?;
        Ok(members.into_iter().find(|member| member.user == me || member.id == me).map(|member| member.id))
    }
}

pub struct Service {
    bento: Box<dyn Bento>,
    discord: Box<dyn Discord>,
    /// Which team goes to which channel, and the linked accounts.
    store: Box<dyn Store>,
    /// The last message of an issue, or of an agent session, edited rather than followed by another while it is recent.
    last: Mutex<HashMap<String, (String, String, Instant)>>,
    /// What Bento's webhook is signed with.
    bento_secret: String,
    /// The application's Ed25519 public key, which Discord's interactions are signed with.
    public_key: Vec<u8>,
    /// Such as `https://bento.example.com/acme`: an issue is at `<pages>/issue/ENG-12`.
    pages: String,
    /// Id of the agent's workspace: a member links for this one.
    workspace: String,
    /// Bento slower than this, and Discord is told the answer comes later: it waits three seconds at most.
    defer: Duration,
    /// Bento's OAuth server, when members may link their account: a public URL is set.
    accounts: Option<Box<dyn Accounts>>,
    pending: Pending,
    /// One refresh at a time: a refresh token used twice revokes its grant.
    refreshing: tokio::sync::Mutex<()>,
    /// Refuse to act as the agent for who has not linked their account.
    require_link: bool,
}

/// A token this close to its end is refreshed first.
const REFRESH_BEFORE: i64 = 60;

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
    guild_id: String,
    #[serde(default)]
    member: Value,
    #[serde(default)]
    application_id: String,
    /// The message a button or a select is on.
    #[serde(default)]
    message: Value,
    /// What a later answer is sent with.
    #[serde(default)]
    token: String,
}

impl Interaction {
    fn subcommand(&self) -> Option<&Value> {
        self.data.pointer("/options/0")
    }

    /// The value of an option of the subcommand.
    fn option(&self, name: &str) -> Option<&str> {
        let options = self.subcommand()?.get("options")?.as_array()?;
        options
            .iter()
            .find(|option| option.get("name").and_then(Value::as_str) == Some(name))?
            .get("value")?
            .as_str()
            .map(str::trim)
    }

    /// What a modal was sent with: its text inputs, by their id.
    fn input(&self, id: &str) -> &str {
        let rows = self.data.get("components").and_then(Value::as_array).into_iter().flatten();
        let mut inputs = rows.filter_map(|row| row.get("components").and_then(Value::as_array)).flatten();
        let input = inputs.find(|input| input.get("custom_id").and_then(Value::as_str) == Some(id));
        input.and_then(|input| input.get("value")).and_then(Value::as_str).unwrap_or_default()
    }

    fn custom_id(&self) -> &str {
        self.data.get("custom_id").and_then(Value::as_str).unwrap_or_default()
    }

    fn user_id(&self) -> &str {
        self.member.pointer("/user/id").and_then(Value::as_str).unwrap_or_default()
    }

    fn who(&self) -> &str {
        let user = self.member.get("user");
        let name = |field| user.and_then(|user| user.get(field)).and_then(Value::as_str);
        name("global_name").or_else(|| name("username")).unwrap_or("someone")
    }
}

/// `kind` of an interaction.
const PING: u8 = 1;
const COMMAND: u8 = 2;
const AUTOCOMPLETE: u8 = 4;
const COMPONENT: u8 = 3;
const MODAL_SUBMIT: u8 = 5;
/// `type` of an answer.
const PONG: u8 = 1;
const MESSAGE: u8 = 4;
const LATER: u8 = 5;
const CHOICES: u8 = 8;
const MODAL: u8 = 9;
/// Seen, and the message stays as it is.
const SEEN: u8 = 6;
/// `type` of a command, in its data: one on a message rather than a slash command.
const ON_A_MESSAGE: u8 = 3;
/// What a command on a message is called, in Discord's menu.
const FROM_A_MESSAGE: &str = "Create a Bento issue";
/// Only whoever asked sees it.
const EPHEMERAL: u32 = 1 << 6;
/// Of a member's permissions.
const ADMINISTRATOR: u64 = 1 << 3;
const MANAGE_CHANNELS: u64 = 1 << 4;

/// The commands it registers, all of them: Discord replaces what was there with this.
fn commands() -> Value {
    let team = json!({ "type": 3, "name": "team", "description": "The team's key, such as ENG", "required": true });
    let new_in =
        json!({ "type": 3, "name": "team", "description": "The team, or this channel's", "autocomplete": true });
    let key = json!({ "type": 3, "name": "key", "description": "Such as ENG-12", "required": true });
    let text = json!({ "type": 3, "name": "text", "description": "What to look for", "required": true,
                       "max_length": 200 });
    json!([
        {
            "name": "bento", "type": 1, "description": "Bento, from Discord", "contexts": [0],
            "options": [
                { "type": 1, "name": "new", "description": "File an issue", "options": [new_in] },
                { "type": 1, "name": "issue", "description": "Show an issue, to you only", "options": [key] },
                { "type": 1, "name": "search", "description": "Find issues, for you only", "options": [text] },
                { "type": 1, "name": "subscribe", "description": "Send a team's issues to this channel",
                  "options": [team] },
                { "type": 1, "name": "unsubscribe", "description": "Stop sending Bento's issues to this channel" },
                { "type": 1, "name": "link", "description": "Act as yourself in Bento, not as its bot" },
                { "type": 1, "name": "unlink", "description": "Forget your Bento account" },
            ],
        },
        { "name": FROM_A_MESSAGE, "type": ON_A_MESSAGE, "contexts": [0] },
    ])
}

fn private(text: &str) -> Value {
    json!({ "type": MESSAGE, "data": { "content": text, "flags": EPHEMERAL, "allowed_mentions": { "parse": [] } } })
}

fn public(text: &str) -> Value {
    json!({ "type": MESSAGE, "data": { "content": text, "allowed_mentions": { "parse": [] } } })
}

/// At most `n` characters, lines kept.
fn excerpt_lines(text: &str, n: usize) -> String {
    if text.chars().count() <= n { text.to_owned() } else { format!("{}…", text.chars().take(n).collect::<String>()) }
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
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl Service {
    /// What Discord shows for an interaction.
    async fn answer(&self, interaction: &Interaction) -> Value {
        let on_a_message = interaction.data.get("type").and_then(Value::as_u64) == Some(ON_A_MESSAGE.into());
        let name = interaction.subcommand().and_then(|sub| sub.get("name")).and_then(Value::as_str);
        match (interaction.kind, name) {
            (PING, _) => json!({ "type": PONG }),
            (COMMAND, _) if on_a_message => self.new_from_message(interaction).await,
            (COMMAND, Some("new")) => self.new_issue(interaction).await,
            (COMMAND, Some("subscribe" | "unsubscribe")) => self.channel_settings(interaction).await,
            (COMMAND, Some("link")) => self.link(interaction),
            (COMMAND, Some("unlink")) => self.unlink(interaction).await,
            (COMPONENT, _) => self.act(interaction).await,
            (MODAL_SUBMIT, _) if interaction.custom_id().starts_with("answer:") => self.act(interaction).await,
            (AUTOCOMPLETE | MODAL_SUBMIT, _) | (COMMAND, Some("issue" | "search")) => {
                let member = match self.member(interaction).await {
                    Ok(member) => member,
                    Err(refused) if interaction.kind == AUTOCOMPLETE => {
                        tracing::debug!("no choices: {refused}");
                        return json!({ "type": CHOICES, "data": { "choices": [] } });
                    }
                    Err(refused) => return refused,
                };
                let bento = member.as_deref().unwrap_or(&*self.bento);
                match (interaction.kind, name) {
                    (AUTOCOMPLETE, _) => self.complete(bento, interaction).await,
                    (MODAL_SUBMIT, _) => self.file(bento, member.is_some(), interaction).await,
                    (_, Some("issue")) => self.show(bento, interaction.option("key").unwrap_or_default()).await,
                    _ => self.search(bento, interaction.option("text").unwrap_or_default()).await,
                }
            }
            _ => private("This command is not known to this version of Bento's bot."),
        }
    }

    /// The Bento of whoever asked, if they linked their account; `None`, the agent's. The refusal to show otherwise.
    async fn member(&self, interaction: &Interaction) -> Result<Option<Box<dyn Bento>>, Value> {
        let user = interaction.user_id();
        let linked =
            self.store.member(user).await.map_err(|e| private(&format!("Your link could not be read: {e}")))?;
        let (Some(accounts), Some(linked)) = (&self.accounts, linked) else {
            return if self.require_link {
                Err(private("Link your Bento account first: `/bento link`."))
            } else {
                Ok(None)
            };
        };
        let fresh =
            |linked: &Linked| linked.tokens.expires_at.saturating_sub(chrono::Utc::now().timestamp()) > REFRESH_BEFORE;
        let tokens = if fresh(&linked) {
            linked.tokens
        } else {
            let _one = self.refreshing.lock().await;
            // Another interaction may have refreshed them while this one waited.
            let again = self.store.member(user).await;
            match again.map_err(|e| private(&format!("Your link could not be read: {e}")))? {
                Some(again) if fresh(&again) => again.tokens,
                Some(again) => match accounts.refresh(&again.tokens.refresh).await {
                    Ok(tokens) => {
                        let kept = self.store.link(user, &Linked { name: again.name, tokens: tokens.clone() }).await;
                        kept.map_err(|e| private(&format!("Your new Bento tokens could not be kept: {e}")))?;
                        tokens
                    }
                    Err(OAuthError::Refused(why)) => {
                        // shortcut: a grant revoked in Bento is seen here at the next refresh, within the hour.
                        if let Err(e) = self.store.unlink(user).await {
                            tracing::warn!("a link was not forgotten: {e}");
                        }
                        return Err(private(&format!("Bento ended your link ({why}): `/bento link` again.")));
                    }
                    Err(e) => return Err(private(&format!("Bento did not answer: {e}"))),
                },
                None => return Err(private("Your link to Bento was just removed.")),
            }
        };
        accounts.as_member(&tokens.access).map(Some).map_err(|e| private(&format!("Bento cannot be reached: {e}")))
    }

    /// A button, a select or the answer form, under a message of Bento's: done as the member, never as the agent.
    async fn act(&self, interaction: &Interaction) -> Value {
        let custom_id = interaction.custom_id();
        let (action, ids) = custom_id.split_once(':').unwrap_or_default();
        let (issue, session) = ids.split_once(':').unwrap_or((ids, ""));
        let link_first = || private("Link your Bento account first: `/bento link`.");
        if action == "answer" && interaction.kind == COMPONENT {
            match self.store.member(interaction.user_id()).await {
                Ok(Some(_)) => {}
                Ok(None) => return link_first(),
                Err(e) => return private(&format!("Your link could not be read: {e}")),
            }
            let input = json!({ "type": 4, "custom_id": "answer", "label": "Answer", "style": 2, "max_length": 4000,
                                "required": true });
            return json!({ "type": MODAL, "data": {
                "custom_id": custom_id, "title": "Answer the agent",
                "components": [{ "type": 1, "components": [input] }],
            } });
        }
        let bento = match self.member(interaction).await {
            Ok(Some(bento)) => bento,
            Ok(None) => return link_first(),
            Err(refused) => return refused,
        };
        // What Bento sends back edits the message clicked, not another.
        let message = interaction.message.get("id").and_then(Value::as_str);
        if let (Some(message), Ok(mut last)) = (message, self.last.lock()) {
            last.insert(issue.to_owned(), (interaction.channel_id.clone(), message.to_owned(), Instant::now()));
        }
        let done = match action {
            "assign" => match bento.me().await {
                Ok(Some(me)) => bento
                    .change(issue, &IssueChange { assignee: Some(Some(me)), ..IssueChange::default() })
                    .await
                    .map(drop),
                Ok(None) => return private("You are not a member of this workspace."),
                Err(e) => Err(e),
            },
            "move" => {
                let state = interaction.data.pointer("/values/0").and_then(Value::as_str).map(str::to_owned);
                bento.change(issue, &IssueChange { state, ..IssueChange::default() }).await.map(drop)
            }
            "answer" => match bento.answer(issue, session, interaction.input("answer").trim()).await {
                Ok(()) => return private("Sent to the agent."),
                Err(e) => Err(e),
            },
            _ => return private("This button is not known to this version of Bento's bot."),
        };
        match done {
            Ok(()) => json!({ "type": SEEN }),
            Err(bento_sdk::Error::Api { message, .. }) => private(&format!("Bento refused it: {message}")),
            Err(e) => private(&format!("Bento did not answer: {e}")),
        }
    }

    /// The buttons under an issue's message: assign, move to one of the team's states, open.
    fn actions(&self, issue: &Issue, states: &[WorkflowState]) -> Value {
        let open = json!({ "type": 2, "style": 5, "label": "Open in Bento",
                           "url": format!("{}/issue/{}", self.pages, issue.identifier) });
        let assign =
            json!({ "type": 2, "style": 2, "label": "Assign to me", "custom_id": format!("assign:{}", issue.id) });
        let options: Vec<Value> = states
            .iter()
            .take(25)
            .map(|state| json!({ "label": excerpt(&state.name, 100), "value": state.id, "default": state.id == issue.state }))
            .collect();
        let mut rows = vec![json!({ "type": 1, "components": [assign, open] })];
        if !options.is_empty() {
            let select = json!({ "type": 3, "custom_id": format!("move:{}", issue.id), "placeholder": "Move to…",
                                 "options": options });
            rows.push(json!({ "type": 1, "components": [select] }));
        }
        json!(rows)
    }

    /// `/bento link`: a link to Bento, to whoever asked only, where they allow it to act as them.
    fn link(&self, interaction: &Interaction) -> Value {
        let Some(accounts) = &self.accounts else {
            return private("Linking accounts is not set up: this bot has no `public_url`.");
        };
        let (state, challenge) = self.pending.start(interaction.user_id());
        let url = accounts.authorize_url(&state, &challenge);
        let button = json!({ "type": 2, "style": 5, "label": "Link in Bento", "url": url });
        json!({ "type": MESSAGE, "data": {
            "content": "Allow it in Bento, in the next ten minutes; pick this bot's workspace if it asks.",
            "flags": EPHEMERAL, "components": [{ "type": 1, "components": [button] }],
        } })
    }

    async fn unlink(&self, interaction: &Interaction) -> Value {
        match self.store.unlink(interaction.user_id()).await {
            Ok(true) => private("Forgotten. To end the grant in Bento too: Settings → Connected apps."),
            Ok(false) => private("Your Discord account is not linked to Bento."),
            Err(e) => private(&format!("It could not be saved: {e}")),
        }
    }

    /// Where Bento sends the member back: the code becomes their tokens, kept for their Discord account.
    async fn linked(&self, back: &Callback) -> Result<String, String> {
        let Some(accounts) = &self.accounts else { return Err("Linking accounts is not set up.".into()) };
        let (Some(state), Some(code)) = (&back.state, &back.code) else {
            return Err(back.error_description.clone().unwrap_or_else(|| "Nothing was allowed.".into()));
        };
        let (user, verifier) = self
            .pending
            .take(state)
            .ok_or("This link was used, or is more than ten minutes old: `/bento link` again.")?;
        let tokens = accounts.exchange(code, &verifier).await.map_err(|e| format!("Bento refused it: {e}"))?;
        let (name, workspace) = accounts.who(&tokens.access).await.map_err(|e| format!("Bento did not answer: {e}"))?;
        if workspace.as_deref() != Some(self.workspace.as_str()) {
            return Err("The bot works in one workspace: `/bento link` again, and choose only this bot's.".into());
        }
        self.store
            .link(&user, &Linked { name: name.clone(), tokens })
            .await
            .map_err(|e| format!("It could not be kept: {e}"))?;
        Ok(name)
    }

    /// `subscribe` and `unsubscribe`, by who may manage the channel.
    async fn channel_settings(&self, interaction: &Interaction) -> Value {
        let sub = interaction.subcommand();
        let name = sub.and_then(|sub| sub.get("name")).and_then(Value::as_str).unwrap_or_default();
        let permissions = interaction.member.get("permissions").and_then(Value::as_str).unwrap_or_default();
        let permissions = permissions.parse::<u64>().unwrap_or_default();
        if permissions & (ADMINISTRATOR | MANAGE_CHANNELS) == 0 {
            return private("Only members who may manage channels choose what this channel gets.");
        }
        let channel = interaction.channel_id.as_str();
        match name {
            "subscribe" => self.subscribe(channel, interaction.option("team").unwrap_or_default()).await,
            "unsubscribe" => match self.store.unsubscribe(channel).await {
                Ok(0) => private("This channel gets no team's issues."),
                Ok(_) => public("This channel no longer gets Bento's issues."),
                Err(e) => private(&format!("It could not be saved: {e}")),
            },
            _ => private("This command is not known to this version of Bento's bot."),
        }
    }

    /// The teams the agent files in whose key or name has `typed`, for the `team` option.
    async fn complete(&self, bento: &dyn Bento, interaction: &Interaction) -> Value {
        let typed = interaction.option("team").unwrap_or_default().to_lowercase();
        let teams = bento.teams().await.unwrap_or_default();
        let choices: Vec<Value> = teams
            .iter()
            .filter(|team| team.joined)
            .filter(|team| format!("{} {}", team.key, team.name).to_lowercase().contains(&typed))
            .take(25)
            .map(|team| json!({ "name": excerpt(&format!("{} · {}", team.key, team.name), 100), "value": team.key }))
            .collect();
        json!({ "type": CHOICES, "data": { "choices": choices } })
    }

    /// The form of a new issue, for `team` (a key, or an id), with its description already written.
    fn modal(team: &str, description: &str) -> Value {
        let input = |id: &str, label: &str, style: u8, max: u16, value: &str, required: bool| {
            json!({ "type": 1, "components": [{
                "type": 4, "custom_id": id, "label": label, "style": style, "max_length": max,
                "value": value, "required": required,
            }] })
        };
        json!({ "type": MODAL, "data": {
            "custom_id": format!("new:{team}"), "title": "New Bento issue",
            "components": [
                input("title", "Title", 1, 255, "", true),
                input("description", "Description", 2, 4000, description, false),
            ],
        } })
    }

    /// `/bento new`: the form, for the team named or the channel's.
    async fn new_issue(&self, interaction: &Interaction) -> Value {
        let team = interaction.option("team").filter(|team| !team.is_empty()).map(str::to_owned);
        let team = match team {
            Some(team) => Some(team),
            None => match self.store.team(&interaction.channel_id).await {
                Ok(team) => team,
                Err(e) => return private(&format!("This channel's team could not be read: {e}")),
            },
        };
        match team {
            Some(team) => Self::modal(&team, ""),
            None => private("Name a team, `/bento new team:ENG`: this channel gets no team's issues."),
        }
    }

    /// "Create a Bento issue" on a message: the form, with the message and a link back to it.
    async fn new_from_message(&self, interaction: &Interaction) -> Value {
        let team = match self.store.team(&interaction.channel_id).await {
            Ok(team) => team,
            Err(e) => return private(&format!("This channel's team could not be read: {e}")),
        };
        let Some(team) = team else {
            return private(
                "This channel gets no team's issues: `/bento subscribe ENG` first, or `/bento new team:ENG`.",
            );
        };
        let id = interaction.data.get("target_id").and_then(Value::as_str).unwrap_or_default();
        let message = interaction.data.pointer(&format!("/resolved/messages/{id}"));
        let content = message.and_then(|message| message.get("content")).and_then(Value::as_str).unwrap_or_default();
        let link = format!("https://discord.com/channels/{}/{}/{id}", interaction.guild_id, interaction.channel_id);
        Self::modal(&team, &format!("{}\n\n[From Discord]({link})", excerpt_lines(content, 3000)))
    }

    /// The form sent back: the issue filed, for the channel to see.
    async fn file(&self, bento: &dyn Bento, as_member: bool, interaction: &Interaction) -> Value {
        let custom_id = interaction.data.get("custom_id").and_then(Value::as_str).unwrap_or_default();
        let Some(wanted) = custom_id.strip_prefix("new:") else { return private("This form is not Bento's.") };
        let teams = match bento.teams().await {
            Ok(teams) => teams,
            Err(e) => return private(&format!("Bento did not answer: {e}")),
        };
        let Some(team) = teams.iter().find(|team| team.id == wanted || team.key.eq_ignore_ascii_case(wanted)) else {
            return private(&format!("No team {wanted}."));
        };
        let description = interaction.input("description").trim();
        // As the member, Bento says who filed it; as the agent, the description does.
        let by = if as_member {
            "Filed from Discord.".to_owned()
        } else {
            format!("Filed from Discord by {}.", interaction.who())
        };
        let new = NewIssue {
            title: interaction.input("title").split_whitespace().collect::<Vec<_>>().join(" "),
            description: if description.is_empty() { by } else { format!("{description}\n\n{by}") },
            ..NewIssue::default()
        };
        let issue = match bento.create(&team.id, &new).await {
            Ok(issue) => issue,
            Err(bento_sdk::Error::Api { message, .. }) => return private(&format!("Bento refused it: {message}")),
            Err(e) => return private(&format!("Bento did not answer: {e}")),
        };
        match self.embed(&issue, &format!("Filed by {}", interaction.who()), None).await {
            Ok(embed) => json!({ "type": MESSAGE, "data": { "embeds": [embed], "allowed_mentions": { "parse": [] } } }),
            Err(_) => public(&format!("Filed {} {}/issue/{}", issue.identifier, self.pages, issue.identifier)),
        }
    }

    /// `/bento issue ENG-12`, to whoever asked only.
    async fn show(&self, bento: &dyn Bento, key: &str) -> Value {
        let issue = match bento.issue(key).await {
            Ok(issue) => issue,
            Err(bento_sdk::Error::Api { status, .. }) if status == 404 => return private(&format!("No issue {key}.")),
            Err(e) => return private(&format!("Bento did not answer: {e}")),
        };
        match self.embed(&issue, "Only you see this", None).await {
            Ok(embed) => json!({ "type": MESSAGE, "data": { "embeds": [embed], "flags": EPHEMERAL,
                                                            "allowed_mentions": { "parse": [] } } }),
            Err(e) => private(&format!("Bento did not answer: {e}")),
        }
    }

    /// `/bento search text`: the first ten matches, to whoever asked only.
    async fn search(&self, bento: &dyn Bento, text: &str) -> Value {
        let found = match bento.search(text).await {
            Ok(found) => found,
            Err(e) => return private(&format!("Bento did not answer: {e}")),
        };
        if found.is_empty() {
            return private(&format!("Nothing found for {}.", excerpt(text, 100)));
        }
        let lines: Vec<String> = found
            .iter()
            .take(10)
            .map(|issue| {
                let title = excerpt(&issue.title, 120).replace(['[', ']'], "");
                format!("[{} {title}]({}/issue/{})", issue.identifier, self.pages, issue.identifier)
            })
            .collect();
        let embed = json!({ "title": excerpt(&format!("Search: {text}"), 256), "description": lines.join("\n") });
        json!({ "type": MESSAGE, "data": { "embeds": [embed], "flags": EPHEMERAL, "allowed_mentions": { "parse": [] } } })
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
        match self.store.subscribe(&team.id, channel).await {
            Ok(()) => public(&format!("This channel now gets the issues of {} ({}).", team.name, team.key)),
            Err(e) => private(&format!("It could not be saved: {e}")),
        }
    }

    /// An issue as an embed: key and title linked to it, state with its colour, assignee, priority.
    async fn embed(&self, issue: &Issue, what: &str, text: Option<String>) -> Result<Value, bento_sdk::Error> {
        let states = self.bento.states(&issue.team).await?;
        self.render(issue, &states, what, text).await
    }

    /// The embed, and the buttons under it, of the team's states read once.
    async fn with_actions(&self, issue: &Issue, what: &str) -> Result<(Value, Value), bento_sdk::Error> {
        let states = self.bento.states(&issue.team).await?;
        Ok((self.render(issue, &states, what, None).await?, self.actions(issue, &states)))
    }

    async fn render(
        &self,
        issue: &Issue,
        states: &[WorkflowState],
        what: &str,
        text: Option<String>,
    ) -> Result<Value, bento_sdk::Error> {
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
    async fn send(&self, key: &str, channel: &str, embed: Value, components: Value) -> Result<(), DiscordError> {
        let message = json!({ "embeds": [embed], "components": components, "allowed_mentions": { "parse": [] } });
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
        let Some(channel) = self.store.channel(&issue.team).await? else { return Ok(()) };
        match event.name.as_str() {
            "issue.created" | "issue.updated" => {
                let what = if event.name == "issue.created" {
                    "New issue"
                } else if moved {
                    "Moved"
                } else {
                    "Assigned"
                };
                let (embed, actions) = self.with_actions(&issue, what).await?;
                self.send(&issue.id, &channel, embed, actions).await?;
            }
            "comment.created" => {
                let id = event.payload.get("comment").and_then(Value::as_str).unwrap_or_default();
                let Some(body) = self.bento.comment(&issue.id, id).await?.filter(|body| !body.is_empty()) else {
                    return Ok(());
                };
                let embed = self.embed(&issue, "New comment", Some(excerpt(&body, 300))).await?;
                self.send(id, &channel, embed, json!([])).await?;
            }
            _ => {
                let why = event.payload.get("waiting_for").and_then(Value::as_str).unwrap_or("an answer");
                let text = format!("Waiting for {}", excerpt(why, 300));
                let embed = self.embed(&issue, "An agent is waiting", Some(text)).await?;
                let answer = json!({ "type": 2, "style": 1, "label": "Answer",
                                     "custom_id": format!("answer:{}:{}", issue.id, event.subject.id) });
                let open = json!({ "type": 2, "style": 5, "label": "Open in Bento",
                                   "url": format!("{}/issue/{}", self.pages, issue.identifier) });
                self.send(&event.subject.id, &channel, embed, json!([{ "type": 1, "components": [answer, open] }]))
                    .await?;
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
    // Choices cannot come later; the rest can, as the edit of a first "thinking…" answer.
    if interaction.kind == AUTOCOMPLETE || interaction.kind == PING {
        return HttpResponse::Ok().json(service.answer(&interaction).await);
    }
    let filing = interaction.kind == MODAL_SUBMIT && interaction.custom_id().starts_with("new:");
    // A button's late answer is a new message, never an edit of the message it is under.
    let component = interaction.kind == COMPONENT;
    let (application, token) = (interaction.application_id.clone(), interaction.token.clone());
    let working = service.clone();
    let mut answer = actix_web::rt::spawn(async move { working.answer(&interaction).await });
    match actix_web::rt::time::timeout(service.defer, &mut answer).await {
        Ok(Ok(answer)) => HttpResponse::Ok().json(answer),
        Ok(Err(_)) => HttpResponse::InternalServerError().body("The answer could not be made."),
        Err(_) => {
            actix_web::rt::spawn(async move {
                let Ok(answer) = answer.await else { return };
                let data = answer.get("data").cloned().unwrap_or_default();
                let sent = match (component, answer.get("type").and_then(Value::as_u64)) {
                    (true, Some(t)) if t == u64::from(SEEN) => Ok(()),
                    (true, _) => service.discord.follow_up(&application, &token, &data).await,
                    (false, _) => service.discord.answer_later(&application, &token, &data).await,
                };
                if let Err(e) = sent {
                    tracing::warn!("a later answer was refused: {e}");
                }
            });
            if component {
                return HttpResponse::Ok().json(json!({ "type": SEEN }));
            }
            let flags = if filing { 0 } else { EPHEMERAL };
            HttpResponse::Ok().json(json!({ "type": LATER, "data": { "flags": flags } }))
        }
    }
}

/// Where Bento sends the events of the workspace.
#[post("/discord/bento")]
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

#[derive(Deserialize)]
struct Callback {
    code: Option<String>,
    state: Option<String>,
    error_description: Option<String>,
}

/// What is shown in a page: no markup.
fn html_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Where Bento's consent page sends the member back (`redirect_uri`).
#[get("/discord/oauth/callback")]
async fn oauth_callback(service: Data<Service>, back: actix_web::web::Query<Callback>) -> HttpResponse {
    let (title, said) = match service.linked(&back).await {
        Ok(name) => ("Linked", format!("Your Discord account now acts as {name} in Bento. You can close this page.")),
        Err(why) => ("Not linked", why),
    };
    HttpResponse::Ok().insert_header(("Cache-Control", "no-store")).content_type("text/html; charset=utf-8").body(
        format!(
            "<!DOCTYPE html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" \
             content=\"width=device-width\"><title>{title}</title><main><h1>{title}</h1><p>{}</p></main></html>",
            html_text(&said)
        ),
    )
}

/// What Bento reads to know it, as an OAuth client and in Settings → Extensions. Without a `public_url`, it has none.
#[get("/discord/.well-known/bento-extension.json")]
async fn manifest(client: Data<Option<Client>>) -> HttpResponse {
    client
        .as_ref()
        .as_ref()
        .map_or_else(|| HttpResponse::NotFound().finish(), |c| HttpResponse::Ok().json(c.manifest()))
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
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Overwrites the commands of each server with these, so that a new version brings its commands with it.
async fn register(http: &reqwest::Client, discord: &config::Discord) -> Result<(), reqwest::Error> {
    for guild in &discord.guilds {
        let url = format!("{}/applications/{}/guilds/{guild}/commands", discord.api_url, discord.application_id);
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
    let database = &config.database;
    let options: sqlx::postgres::PgConnectOptions = database.url.expose().parse().map_err(StoreError::Database)?;
    let store = store::Postgres::connect(options, &database.schema, database.key.expose()).await?;
    let bento_url = config.bento.url.trim_end_matches('/').to_owned();
    let itself = config.public_url.as_deref().map(Client::at);
    let accounts = itself.clone().map(|client| -> Box<dyn Accounts> {
        Box::new(OAuth { http: http.clone(), bento: bento_url, workspace: workspace.clone(), client })
    });
    let itself = Data::new(itself);
    let discord = Rest {
        http,
        api: config.discord.api_url.trim_end_matches('/').to_owned(),
        bot_token: config.discord.bot_token.expose().to_owned(),
    };
    let service = Data::new(Service {
        bento: Box::new(Sdk { client, workspace: workspace.clone() }),
        discord: Box::new(discord),
        store: Box::new(store),
        last: Mutex::default(),
        bento_secret: config.bento.webhook_secret.expose().to_owned(),
        public_key,
        pages,
        workspace,
        defer: Duration::from_millis(2500),
        accounts,
        pending: Pending::default(),
        refreshing: tokio::sync::Mutex::default(),
        require_link: config.require_link,
    });
    tracing::info!("bento-discord listening on {}, commands in {} servers", config.listen, config.discord.guilds.len());
    HttpServer::new(move || {
        App::new()
            .app_data(service.clone())
            .app_data(itself.clone())
            .service(interactions)
            .service(bento_webhook)
            .service(oauth_callback)
            .service(manifest)
            .service(health)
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

    /// One team, `ENG`, and one issue in it, done and assigned to Ada; the issues it is asked to file.
    #[derive(Clone, Default)]
    struct FakeBento {
        filed: Arc<Mutex<Vec<NewIssue>>>,
        changed: Arc<Mutex<Vec<(String, IssueChange)>>>,
        answered: Arc<Mutex<Vec<(String, String, String)>>>,
        /// How long a search takes.
        slow: Duration,
    }

    fn issue(title: &str) -> Issue {
        serde_json::from_value(json!({
            "id": "0199-issue", "identifier": "ENG-12", "team": "0199-team", "title": title,
            "description": null, "description_version": null, "state": "0199-done", "priority": "high",
            "estimate": null, "due_date": null, "creator": null, "assignee": "0199-ada",
            "created_at": "2026-12-26T10:00:00Z", "updated_at": "2026-12-26T10:00:00Z",
            "started_at": null, "completed_at": null, "canceled_at": null,
        }))
        .unwrap()
    }

    #[async_trait]
    impl Bento for FakeBento {
        async fn issue(&self, id: &str) -> Result<Issue, bento_sdk::Error> {
            if id == "ENG-99" {
                let status = reqwest::StatusCode::NOT_FOUND;
                return Err(bento_sdk::Error::Api { status, message: "No such issue".into() });
            }
            Ok(issue("Fix the login"))
        }
        async fn create(&self, _: &str, new: &NewIssue) -> Result<Issue, bento_sdk::Error> {
            self.filed.lock().unwrap().push(new.clone());
            Ok(issue(&new.title))
        }
        async fn change(&self, id: &str, change: &IssueChange) -> Result<Issue, bento_sdk::Error> {
            self.changed.lock().unwrap().push((id.to_owned(), change.clone()));
            Ok(issue("Fix the login"))
        }
        async fn answer(&self, issue: &str, session: &str, answer: &str) -> Result<(), bento_sdk::Error> {
            self.answered.lock().unwrap().push((issue.to_owned(), session.to_owned(), answer.to_owned()));
            Ok(())
        }
        async fn me(&self) -> Result<Option<String>, bento_sdk::Error> {
            Ok(Some("0199-ada".into()))
        }
        async fn search(&self, _: &str) -> Result<Vec<Issue>, bento_sdk::Error> {
            actix_web::rt::time::sleep(self.slow).await;
            Ok(vec![issue("Fix the [login]"), issue("Another")])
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
        /// The answers sent after "thinking…", to which application.
        later: Arc<Mutex<Vec<(String, Value)>>>,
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
        async fn follow_up(&self, application: &str, _: &str, message: &Value) -> Result<(), DiscordError> {
            self.later.lock().unwrap().push((application.to_owned(), message.clone()));
            Ok(())
        }
        async fn answer_later(&self, application: &str, _: &str, message: &Value) -> Result<(), DiscordError> {
            self.later.lock().unwrap().push((application.to_owned(), message.clone()));
            Ok(())
        }
    }

    fn service(bento: FakeBento, discord: FakeDiscord) -> Data<Service> {
        linking(bento, discord, None, false)
    }

    /// Bento's OAuth server: it gives the tokens of Ada, in `workspace`, acting with `member`.
    #[derive(Clone, Default)]
    struct FakeAccounts {
        member: FakeBento,
        workspace: String,
        /// Refresh tokens are refused: the grant was revoked.
        revoked: bool,
        refreshed: Arc<Mutex<Vec<String>>>,
    }

    fn tokens(n: u8, expires_at: i64) -> link::Tokens {
        link::Tokens { access: format!("bento_at_{n}"), refresh: format!("bento_rt_{n}"), expires_at }
    }

    #[async_trait]
    impl Accounts for FakeAccounts {
        fn authorize_url(&self, state: &str, challenge: &str) -> String {
            format!("https://bento.example.com/oauth/authorize?state={state}&code_challenge={challenge}")
        }
        async fn exchange(&self, code: &str, verifier: &str) -> Result<link::Tokens, OAuthError> {
            assert_eq!(verifier.len(), 43);
            match code {
                "good" => Ok(tokens(1, i64::MAX)),
                _ => Err(OAuthError::Refused("The code was used, is too old, or is not known.".into())),
            }
        }
        async fn refresh(&self, refresh: &str) -> Result<link::Tokens, OAuthError> {
            self.refreshed.lock().unwrap().push(refresh.to_owned());
            if self.revoked {
                return Err(OAuthError::Refused("The refresh token was used, revoked, or is too old".into()));
            }
            Ok(tokens(2, i64::MAX))
        }
        fn as_member(&self, access: &str) -> Result<Box<dyn Bento>, bento_sdk::Error> {
            assert!(access.starts_with("bento_at_"));
            Ok(Box::new(self.member.clone()))
        }
        async fn who(&self, _: &str) -> Result<(String, Option<String>), bento_sdk::Error> {
            Ok(("Ada".into(), Some(self.workspace.clone())))
        }
    }

    fn linking(
        bento: FakeBento,
        discord: FakeDiscord,
        accounts: Option<FakeAccounts>,
        require_link: bool,
    ) -> Data<Service> {
        Data::new(Service {
            bento: Box::new(bento),
            discord: Box::new(discord),
            store: Box::new(store::memory::Memory::default()),
            last: Mutex::default(),
            bento_secret: "whsec".into(),
            public_key: application().public_key().as_ref().to_vec(),
            pages: "https://bento.example.com/acme".into(),
            workspace: "0199-workspace".into(),
            defer: Duration::from_millis(500),
            accounts: accounts.map(|accounts| Box::new(accounts) as Box<dyn Accounts>),
            pending: Pending::default(),
            refreshing: tokio::sync::Mutex::default(),
            require_link,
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
            .uri("/discord/bento")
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
        let service = service(FakeBento::default(), FakeDiscord::default());
        let app = init_service(App::new().app_data(service.clone()).service(interactions)).await;
        let ping = include_str!("../tests/fixtures/ping.json").trim_end();
        // What Discord does when the URL is set: a forged PING must be refused.
        assert_eq!(call_service(&app, interaction(ping, Some(&"0".repeat(128)))).await.status(), 401);
        assert_eq!(answer(call_service(&app, interaction(ping, None)).await).await, json!({ "type": 1 }));
        assert_eq!(call_service(&app, interaction("not json", None)).await.status(), 400);
        let forged = interaction(&subscribe("16"), Some(&"0".repeat(128)));
        assert_eq!(call_service(&app, forged).await.status(), 401);
        assert_eq!(service.store.channel("0199-team").await.unwrap(), None, "nothing done unsigned");
    }

    #[actix_web::test]
    async fn a_channel_subscribes_to_a_team_by_who_may_manage_it() {
        let service = service(FakeBento::default(), FakeDiscord::default());
        let app = init_service(App::new().app_data(service.clone()).service(interactions)).await;

        let refused = answer(call_service(&app, interaction(&subscribe("2048"), None)).await).await;
        assert_eq!(refused["data"]["flags"], 64, "only to whoever asked");
        assert!(refused["data"]["content"].as_str().unwrap().contains("manage channels"));
        assert_eq!(service.store.channel("0199-team").await.unwrap(), None);

        let done = answer(call_service(&app, interaction(&subscribe("16"), None)).await).await;
        assert_eq!(done["data"]["content"], "This channel now gets the issues of Engineering (ENG).");
        assert_eq!(done["data"].get("flags"), None, "the channel sees it");
        assert_eq!(service.store.channel("0199-team").await.unwrap().as_deref(), Some("1322156700000000001"));

        let unknown = subscribe("8").replace("\"eng\"", "\"ops\"");
        let unknown = answer(call_service(&app, interaction(&unknown, None)).await).await;
        assert_eq!(unknown["data"]["content"], "No team ops. Teams: ENG.");

        let unsubscribe = subscribe("16").replace(
            r#"{"name":"subscribe","type":1,"options":[{"name":"team","type":3,"value":"eng"}]}"#,
            r#"{"name":"unsubscribe","type":1}"#,
        );
        let stopped = answer(call_service(&app, interaction(&unsubscribe, None)).await).await;
        assert_eq!(stopped["data"]["content"], "This channel no longer gets Bento's issues.");
        assert_eq!(service.store.channel("0199-team").await.unwrap(), None);
    }

    #[actix_web::test]
    async fn a_teams_events_go_to_its_channel() {
        let discord = FakeDiscord::default();
        let service = service(FakeBento::default(), discord.clone());
        let app = init_service(App::new().app_data(service.clone()).service(bento_webhook)).await;
        let created = include_str!("../tests/fixtures/issue-created.json");

        assert_eq!(call_service(&app, event(created)).await.status(), 202);
        assert!(discord.sent.lock().unwrap().is_empty(), "no channel for the team yet");

        service.store.subscribe("0199-team", "42").await.unwrap();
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

    /// `/bento <name>` with these options, in the channel of the recorded ones.
    fn command(name: &str, options: Value) -> String {
        let mut command: Value = serde_json::from_str(include_str!("../tests/fixtures/subscribe.json")).unwrap();
        command["data"]["options"] = json!([{ "name": name, "type": 1, "options": options }]);
        command.to_string()
    }

    #[actix_web::test]
    async fn issues_are_filed_shown_and_found() {
        let bento = FakeBento::default();
        let service = service(bento.clone(), FakeDiscord::default());
        let app = init_service(App::new().app_data(service.clone()).service(interactions)).await;
        let ask = |body: String| {
            let app = &app;
            async move { answer(call_service(app, interaction(&body, None)).await).await }
        };

        let unsure = ask(command("new", json!([]))).await;
        assert!(unsure["data"]["content"].as_str().unwrap().starts_with("Name a team"), "{unsure}");
        let form = ask(command("new", json!([{ "name": "team", "type": 3, "value": "ENG" }]))).await;
        assert_eq!((form["type"].as_u64(), form["data"]["custom_id"].as_str()), (Some(9), Some("new:ENG")));
        service.store.subscribe("0199-team", "1322156700000000001").await.unwrap();
        let form = ask(command("new", json!([]))).await;
        assert_eq!(form["data"]["custom_id"], "new:0199-team", "the channel's team");

        let choices = ask(include_str!("../tests/fixtures/autocomplete.json").trim_end().to_owned()).await;
        assert_eq!(
            choices,
            json!({ "type": 8, "data": { "choices": [{ "name": "ENG · Engineering", "value": "ENG" }] } })
        );

        let filed = ask(include_str!("../tests/fixtures/modal-submit.json").trim_end().to_owned()).await;
        assert_eq!(filed["data"].get("flags"), None, "the channel sees it");
        assert_eq!(filed["data"]["embeds"][0]["footer"]["text"], "Filed by Mason");
        let new = bento.filed.lock().unwrap()[0].clone();
        assert_eq!(
            (new.title.as_str(), new.description.as_str()),
            ("Fix the login", "Blank on Firefox.\n\nFiled from Discord by Mason.")
        );

        let from = ask(include_str!("../tests/fixtures/message-command.json").trim_end().to_owned()).await;
        let description = &from["data"]["components"][1]["components"][0]["value"];
        assert_eq!(
            description,
            "The login page is blank on Firefox\n\n[From Discord](https://discord.com/channels/1234567890123456780/1322156700000000001/1322156700000000777)"
        );

        let shown = ask(command("issue", json!([{ "name": "key", "type": 3, "value": "ENG-12" }]))).await;
        assert_eq!(
            (shown["data"]["flags"].as_u64(), shown["data"]["embeds"][0]["title"].as_str()),
            (Some(64), Some("ENG-12 Fix the login"))
        );
        let missing = ask(command("issue", json!([{ "name": "key", "type": 3, "value": "ENG-99" }]))).await;
        assert_eq!(missing["data"]["content"], "No issue ENG-99.");

        let found = ask(command("search", json!([{ "name": "text", "type": 3, "value": "login" }]))).await;
        assert_eq!(found["data"]["flags"], 64);
        assert_eq!(
            found["data"]["embeds"][0]["description"],
            "[ENG-12 Fix the login](https://bento.example.com/acme/issue/ENG-12)\n[ENG-12 Another](https://bento.example.com/acme/issue/ENG-12)"
        );
    }

    #[actix_web::test]
    async fn a_slow_bento_is_answered_later() {
        let (bento, discord) =
            (FakeBento { slow: Duration::from_secs(1), ..FakeBento::default() }, FakeDiscord::default());
        let app = init_service(App::new().app_data(service(bento, discord.clone())).service(interactions)).await;
        let search = command("search", json!([{ "name": "text", "type": 3, "value": "login" }]));
        let first = answer(call_service(&app, interaction(&search, None)).await).await;
        assert_eq!(first, json!({ "type": 5, "data": { "flags": 64 } }), "thinking…, to whoever asked");
        actix_web::rt::time::sleep(Duration::from_millis(1200)).await;
        let later = discord.later.lock().unwrap().clone();
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].0, "1234567890123456789");
        assert_eq!(later[0].1["embeds"][0]["title"], "Search: login");
    }

    const MASON: &str = "53908232506183680";

    #[actix_web::test]
    async fn its_manifest_is_the_client_it_signs_in_as() {
        let read = async |public_url: Option<&str>| {
            let client = Data::new(public_url.map(Client::at));
            let app = init_service(App::new().app_data(client).service(manifest)).await;
            let request = TestRequest::get().uri("/discord/.well-known/bento-extension.json").to_request();
            let response = call_service(&app, request).await;
            (response.status().as_u16(), serde_json::from_slice(&read_body(response).await).unwrap_or(Value::Null))
        };
        assert_eq!(read(None).await.0, 404, "no address, no manifest");
        let (status, said) = read(Some("https://bento.example.com/")).await;
        let at = "https://bento.example.com/discord";
        assert_eq!((status, &said["client_id"]), (200, &json!(format!("{at}/.well-known/bento-extension.json"))));
        assert_eq!(said["redirect_uris"], json!([format!("{at}/oauth/callback")]));
        let version = said["bento"]["version"].as_str().unwrap();
        assert!(version.split('.').filter(|n| n.parse::<u32>().is_ok()).count() == 3, "{version}");
    }

    #[actix_web::test]
    async fn a_member_links_their_account_and_files_as_themselves() {
        let (agent, accounts) =
            (FakeBento::default(), FakeAccounts { workspace: "0199-workspace".into(), ..FakeAccounts::default() });
        let member = accounts.member.clone();
        let service = linking(agent.clone(), FakeDiscord::default(), Some(accounts), false);
        let app =
            init_service(App::new().app_data(service.clone()).service(interactions).service(oauth_callback)).await;
        let ask = |body: String| {
            let app = &app;
            async move { answer(call_service(app, interaction(&body, None)).await).await }
        };
        let back = |query: String| {
            let app = &app;
            async move {
                let request = TestRequest::get().uri(&format!("/discord/oauth/callback?{query}")).to_request();
                String::from_utf8(read_body(call_service(app, request).await).await.to_vec()).unwrap()
            }
        };
        let state_of = |link: &Value| {
            let url = link["data"]["components"][0]["components"][0]["url"].as_str().unwrap().to_owned();
            url.split("state=").nth(1).unwrap().split('&').next().unwrap().to_owned()
        };

        let link = ask(command("link", json!([]))).await;
        assert_eq!(link["data"]["flags"], 64, "only to whoever asked");
        let state = state_of(&link);
        assert!(back(format!("code=forged&state={state}")).await.contains("Bento refused it"));
        assert!(back(format!("code=good&state={state}")).await.contains("This link was used"), "once only");
        assert!(back("error=access_denied&error_description=They+said+no".into()).await.contains("They said no"));
        assert!(service.store.member(MASON).await.unwrap().is_none());

        let state = state_of(&ask(command("link", json!([]))).await);
        let page = back(format!("code=good&state={state}")).await;
        assert!(page.contains("now acts as Ada in Bento"), "{page}");
        assert_eq!(service.store.member(MASON).await.unwrap().map(|linked| linked.name).as_deref(), Some("Ada"));

        let filed = ask(include_str!("../tests/fixtures/modal-submit.json").trim_end().to_owned()).await;
        assert_eq!(filed["data"]["embeds"][0]["footer"]["text"], "Filed by Mason");
        assert!(agent.filed.lock().unwrap().is_empty(), "not as the agent");
        assert_eq!(member.filed.lock().unwrap()[0].description, "Blank on Firefox.\n\nFiled from Discord.");

        let unlinked = ask(command("unlink", json!([]))).await;
        assert!(unlinked["data"]["content"].as_str().unwrap().starts_with("Forgotten"));
        ask(include_str!("../tests/fixtures/modal-submit.json").trim_end().to_owned()).await;
        assert_eq!(agent.filed.lock().unwrap().len(), 1, "as the agent again");
    }

    #[actix_web::test]
    async fn only_the_bots_workspace_is_linked() {
        let accounts = FakeAccounts { workspace: "0199-other".into(), ..FakeAccounts::default() };
        let service = linking(FakeBento::default(), FakeDiscord::default(), Some(accounts), false);
        let (state, _) = service.pending.start(MASON);
        let back = Callback { code: Some("good".into()), state: Some(state), error_description: None };
        assert!(service.linked(&back).await.unwrap_err().contains("choose only this bot's"));
        assert!(service.store.member(MASON).await.unwrap().is_none());
    }

    #[actix_web::test]
    async fn old_tokens_are_refreshed_once_and_a_revoked_grant_ends_the_link() {
        let accounts = FakeAccounts { workspace: "0199-workspace".into(), ..FakeAccounts::default() };
        let refreshed = accounts.refreshed.clone();
        let service = linking(FakeBento::default(), FakeDiscord::default(), Some(accounts), true);
        let app = init_service(App::new().app_data(service.clone()).service(interactions)).await;
        let search = command("search", json!([{ "name": "text", "type": 3, "value": "login" }]));

        let refused = answer(call_service(&app, interaction(&search, None)).await).await;
        assert_eq!(refused["data"]["content"], "Link your Bento account first: `/bento link`.", "require_link");

        service.store.link(MASON, &Linked { name: "Ada".into(), tokens: tokens(1, 0) }).await.unwrap();
        let found = answer(call_service(&app, interaction(&search, None)).await).await;
        assert_eq!(found["data"]["embeds"][0]["title"], "Search: login");
        assert_eq!(
            service.store.member(MASON).await.unwrap().map(|linked| linked.tokens.refresh).as_deref(),
            Some("bento_rt_2")
        );
        answer(call_service(&app, interaction(&search, None)).await).await;
        assert_eq!(*refreshed.lock().unwrap(), ["bento_rt_1"], "fresh tokens are not refreshed again");
        let revoked = FakeAccounts { workspace: "0199-workspace".into(), revoked: true, ..FakeAccounts::default() };
        let service = linking(FakeBento::default(), FakeDiscord::default(), Some(revoked), false);
        let app = init_service(App::new().app_data(service.clone()).service(interactions)).await;
        service.store.link(MASON, &Linked { name: "Ada".into(), tokens: tokens(1, 0) }).await.unwrap();
        let ended = answer(call_service(&app, interaction(&search, None)).await).await;
        assert!(ended["data"]["content"].as_str().unwrap().starts_with("Bento ended your link"), "{ended}");
        assert!(service.store.member(MASON).await.unwrap().is_none());
    }

    #[actix_web::test]
    async fn an_issues_message_has_its_buttons_and_a_waiting_agent_an_answer() {
        let discord = FakeDiscord::default();
        let service = service(FakeBento::default(), discord.clone());
        service.store.subscribe("0199-team", "42").await.unwrap();
        let app = init_service(App::new().app_data(service).service(bento_webhook)).await;
        call_service(&app, event(include_str!("../tests/fixtures/issue-created.json"))).await;
        call_service(&app, event(include_str!("../tests/fixtures/session-waiting.json"))).await;
        let sent = discord.sent.lock().unwrap().clone();
        let open = json!({ "type": 2, "style": 5, "label": "Open in Bento",
                           "url": "https://bento.example.com/acme/issue/ENG-12" });
        assert_eq!(
            sent[0].2["components"],
            json!([
                { "type": 1, "components": [
                    { "type": 2, "style": 2, "label": "Assign to me", "custom_id": "assign:0199-issue" }, open,
                ] },
                { "type": 1, "components": [{
                    "type": 3, "custom_id": "move:0199-issue", "placeholder": "Move to…",
                    "options": [{ "label": "Done", "value": "0199-done", "default": true }],
                }] },
            ])
        );
        assert_eq!(sent[1].2["components"][0]["components"][0]["custom_id"], "answer:0199-issue:0199-session");
    }

    #[actix_web::test]
    async fn buttons_act_as_the_linked_member_and_bento_updates_the_message() {
        let (agent, discord) = (FakeBento::default(), FakeDiscord::default());
        let accounts = FakeAccounts { workspace: "0199-workspace".into(), ..FakeAccounts::default() };
        let member = accounts.member.clone();
        let service = linking(agent.clone(), discord.clone(), Some(accounts), false);
        service.store.subscribe("0199-team", "1322156700000000001").await.unwrap();
        let app = init_service(App::new().app_data(service.clone()).service(interactions).service(bento_webhook)).await;
        let click = |fixture: &str| {
            let app = &app;
            let body = fixture.trim_end().to_owned();
            async move { answer(call_service(app, interaction(&body, None)).await).await }
        };
        let assign = include_str!("../tests/fixtures/button-assign.json");

        let unlinked = click(assign).await;
        assert_eq!(unlinked["data"]["content"], "Link your Bento account first: `/bento link`.");
        assert_eq!(unlinked["data"]["flags"], 64);
        assert!(click(include_str!("../tests/fixtures/button-answer.json")).await["data"]["content"].is_string());
        assert!(agent.changed.lock().unwrap().is_empty(), "never as the agent");

        let far = i64::MAX;
        service.store.link(MASON, &Linked { name: "Ada".into(), tokens: tokens(1, far) }).await.unwrap();
        assert_eq!(click(assign).await, json!({ "type": 6 }), "the message stays until Bento says");
        assert_eq!(click(include_str!("../tests/fixtures/select-move.json")).await, json!({ "type": 6 }));
        let changed = member.changed.lock().unwrap().clone();
        assert_eq!(
            changed[0],
            ("0199-issue".into(), IssueChange { assignee: Some(Some("0199-ada".into())), ..IssueChange::default() })
        );
        assert_eq!(
            changed[1],
            ("0199-issue".into(), IssueChange { state: Some("0199-done".into()), ..IssueChange::default() })
        );
        assert!(discord.sent.lock().unwrap().is_empty());

        // Bento's event comes back: the message clicked is the one edited.
        call_service(&app, event(include_str!("../tests/fixtures/issue-completed.json"))).await;
        let sent = discord.sent.lock().unwrap().clone();
        assert_eq!((sent[0].0.as_str(), sent[0].1.as_deref()), ("1322156700000000001", Some("1322156700000000888")));

        let form = click(include_str!("../tests/fixtures/button-answer.json")).await;
        assert_eq!(
            (form["type"].as_u64(), form["data"]["custom_id"].as_str()),
            (Some(9), Some("answer:0199-issue:0199-session"))
        );
        let sent = click(include_str!("../tests/fixtures/modal-answer.json")).await;
        assert_eq!(sent["data"]["content"], "Sent to the agent.");
        assert_eq!(*member.answered.lock().unwrap(), [("0199-issue".into(), "0199-session".into(), "Approve".into())]);
    }

    #[test]
    fn one_command_with_its_subcommands() {
        let commands = commands();
        let subcommands: Vec<&str> =
            commands[0]["options"].as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
        assert_eq!(subcommands, ["new", "issue", "search", "subscribe", "unsubscribe", "link", "unlink"]);
        assert_eq!((commands[1]["name"].as_str(), commands[1]["type"].as_u64()), (Some(FROM_A_MESSAGE), Some(3)));
    }
}
