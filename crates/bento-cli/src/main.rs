//! `bt`: Bento in the terminal (ADR-0036).

mod agents;
mod config;
mod hand;
mod live;
mod login;
mod out;
mod review;
mod setup;
mod watch;
mod why;

use std::collections::HashMap;
use std::io::{self, IsTerminal, Read, Write};
use std::process::{Command, ExitCode};

use bento_sdk::types::rules::issue_keys;
use bento_sdk::types::{
    AttentionItem, AttentionKind, AttentionPage, Issue, IssueChange, IssuePage, NewComment, NewIssue, Priority,
    StateCategory, Team, WorkflowState,
};
use bento_sdk::{Client, Error};
use clap::{CommandFactory, Parser, Subcommand};
use config::{Profile, Secret};
use out::{bold, dim, one, say, tell};
use serde_json::json;

/// Why it stops, which its exit code says.
#[derive(Debug)]
pub enum Stop {
    /// 1
    Refused(String),
    /// 2
    Usage(String),
    /// 3
    SignedOut(String),
    /// 1: the server did not answer, or not well. The same call may work later.
    Offline(String),
    /// 1: the server said something this version does not know.
    NotUnderstood,
}

impl Stop {
    /// The deepest cause: the ones above only say that a request failed.
    pub fn unreachable(e: &reqwest::Error) -> Self {
        let mut cause: &dyn std::error::Error = e;
        while let Some(next) = cause.source() {
            cause = next;
        }
        Self::Offline(format!("Cannot reach the server: {cause}"))
    }
}

impl Stop {
    fn words(&self) -> String {
        match self {
            Self::Refused(why) | Self::Offline(why) | Self::Usage(why) | Self::SignedOut(why) => why.clone(),
            Self::NotUnderstood => "The server gave an answer bt does not understand.".into(),
        }
    }
}

impl From<Error> for Stop {
    fn from(e: Error) -> Self {
        match e {
            Error::Api { status, message } if status.as_u16() == 401 => Self::SignedOut(message),
            Error::Api { status, message } if status.is_server_error() => Self::Offline(message),
            Error::Api { message, .. } => Self::Refused(message),
            Error::Http(e) if e.is_decode() => Self::NotUnderstood,
            Error::Http(e) => Self::unreachable(&e),
        }
    }
}

/// Bento in the terminal. Without a command: what needs you, and your issues.
///
/// Where an issue is left out, it is the one the current git branch names, such as eng-42-fix-login.
/// Exit codes: 0 done, 1 refused or failed, 2 wrong usage, 3 not signed in.
#[derive(Parser)]
#[command(name = "bt", version, verbatim_doc_comment)]
struct Cli {
    #[command(subcommand)]
    command: Option<Do>,
    /// Answer in JSON, with the names of the API
    #[arg(long, global = true)]
    json: bool,
    /// Another workspace than the current one, as `bt use` names it
    #[arg(short, long, global = true, value_name = "NAME")]
    workspace: Option<String>,
}

#[derive(Subcommand)]
enum Do {
    /// Sign in to a workspace, in your browser
    Login {
        /// Such as https://bento.example.com
        server: String,
        /// Read an API key from standard input instead, for a machine without a browser
        #[arg(long)]
        key: bool,
        /// Ask to approve and merge code too: you tick it on the page
        #[arg(long, conflicts_with = "key")]
        review: bool,
    },
    /// Forget a workspace and its token
    Logout,
    /// Change the current workspace, or list those you are signed in to
    Use { name: Option<String> },
    /// List open issues
    List {
        /// Only those of this team, by its key
        #[arg(long, value_name = "KEY")]
        team: Option<String>,
        /// Only those assigned to you
        #[arg(long)]
        mine: bool,
        /// Only those in this state, closed or not
        #[arg(long, value_name = "NAME")]
        state: Option<String>,
        /// How many at most
        #[arg(short = 'n', long, default_value_t = 50, value_name = "COUNT")]
        limit: usize,
    },
    /// Show an issue, its criteria and its agent sessions
    Show { issue: Option<String> },
    /// Create an issue
    New {
        title: String,
        /// The key of its team. Needed when you are in several
        #[arg(long, value_name = "KEY")]
        team: Option<String>,
        /// Its description, in Markdown. `-` reads standard input
        #[arg(short, long, value_name = "TEXT")]
        message: Option<String>,
        /// Write its description in $EDITOR
        #[arg(long, conflicts_with = "message")]
        edit: bool,
        /// What must be true for it to be done, on one line. Once for each
        #[arg(long, value_name = "TEXT")]
        done_when: Vec<String>,
    },
    /// Move an issue to another state: bt move [ENG-42] "In Review"
    #[command(override_usage = "bt move [OPTIONS] [ISSUE] <STATE>")]
    Move {
        #[arg(required = true, num_args = 1..=2, value_name = "[ISSUE] STATE", help = "The issue, unless the branch names it, then the state")]
        to: Vec<String>,
    },
    /// Comment on an issue: with -m, standard input, or $EDITOR
    Comment {
        issue: Option<String>,
        /// In Markdown. `-` reads standard input
        #[arg(short, long, value_name = "TEXT")]
        message: Option<String>,
    },
    /// Open an issue in the app
    Open { issue: Option<String> },
    /// List the agents you may start, and the machines online
    Agents,
    /// Launch an agent on an issue
    Run {
        issue: Option<String>,
        /// Its name. Needed when you may start several
        #[arg(long, value_name = "NAME")]
        agent: Option<String>,
        /// The machine, or a label one of them has
        #[arg(long, value_name = "LABEL")]
        on: Vec<String>,
        /// What to do this time, on top of the issue. `-` reads standard input
        #[arg(short, long, value_name = "TEXT")]
        message: Option<String>,
        /// Stay until it ends. The exit code says whether it succeeded
        #[arg(long)]
        wait: bool,
    },
    /// List the agent sessions that are open, their cost and what they wait for
    Sessions {
        /// The ended ones too
        #[arg(long)]
        all: bool,
    },
    /// Show what the last session of an issue did
    Log {
        issue: Option<String>,
        /// Go on until it ends
        #[arg(short, long)]
        follow: bool,
    },
    /// Answer the question of an agent. Without an answer: show it, and its choices
    Answer { issue: Option<String>, answer: Option<String> },
    /// Stop the session open on an issue
    Stop { issue: Option<String> },
    /// Take an issue over from its agent: its branch in a worktree of its own, next to this repository
    Take {
        issue: Option<String>,
        /// Stop the agent first, when one runs on it
        #[arg(long)]
        stop_agent: bool,
        /// The branch, when it is not the one of the last session. A new one starts from the default branch
        #[arg(long, value_name = "NAME")]
        branch: Option<String>,
        /// The git remote, when bt cannot tell
        #[arg(long, value_name = "NAME")]
        remote: Option<String>,
        /// Start this there, such as claude, with the issue as its first message. Without a value: `with` in config.json
        #[arg(long, value_name = "COMMAND", num_args = 0..=1)]
        with: Option<Option<String>>,
        /// List the worktrees of this repository on an issue, and those that can go
        #[arg(long, exclusive = true)]
        list: bool,
    },
    /// Push your branch and launch an agent on it
    Handoff {
        issue: Option<String>,
        /// Its name. Without it: the one that ran last, or the only one you may start
        #[arg(long, value_name = "NAME")]
        agent: Option<String>,
        /// The machine, or a label one of them has
        #[arg(long, value_name = "LABEL")]
        on: Vec<String>,
        /// What is left to do. `-` reads standard input. Without it: your $EDITOR
        #[arg(short, long, value_name = "TEXT")]
        message: Option<String>,
        /// The git remote, when bt cannot tell
        #[arg(long, value_name = "NAME")]
        remote: Option<String>,
    },
    /// Follow what needs you and what runs, live, in one screen
    Watch {
        /// Do not ring when something starts to wait for you
        #[arg(long)]
        quiet: bool,
    },
    /// Read a merge request: criteria, proofs, then the diff in your pager
    Review {
        #[command(flatten)]
        which: Which,
        /// Open the diff in $EDITOR: what you write under a line is a note on it, sent with your decision
        #[arg(long)]
        edit: bool,
    },
    /// Approve the commit that `bt review` showed
    Approve {
        #[command(flatten)]
        which: Which,
        /// The commit you read, when it was not with `bt review`
        #[arg(long, value_name = "COMMIT")]
        head: Option<String>,
        /// Merge it too
        #[arg(long)]
        merge: bool,
    },
    /// Ask for changes: the agent goes back to work
    Changes {
        #[command(flatten)]
        which: Which,
        /// In Markdown. `-` reads standard input
        #[arg(short, long, value_name = "TEXT")]
        message: Option<String>,
        /// The commit you read, when it was not with `bt review`
        #[arg(long, value_name = "COMMIT")]
        head: Option<String>,
    },
    /// Merge the commit that was approved
    Merge {
        #[command(flatten)]
        which: Which,
    },
    /// Say why a line is there: its issue, what was decided on the way, and who approved
    Why {
        /// src/client.rs:118, src/client.rs:118-130, or a whole file for the issues that shaped it
        #[arg(value_name = "FILE[:LINE]")]
        place: String,
    },
    /// Connect an assistant to Bento, and teach it how to work with it
    Setup {
        #[arg(value_enum)]
        assistant: Assistant,
        /// Undo it
        #[arg(long)]
        remove: bool,
        /// Do not ask first
        #[arg(short, long)]
        yes: bool,
    },
    /// Print the completions of a shell
    Completions { shell: clap_complete::Shell },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Assistant {
    Claude,
}

/// A merge request.
#[derive(clap::Args)]
struct Which {
    issue: Option<String>,
    /// Which merge request, when the issue has several
    #[arg(long)]
    url: Option<String>,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let wanted = cli.workspace.clone();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop::Refused(why) | Stop::Offline(why)) => stop(&why, 1),
        Err(Stop::Usage(why)) => stop(&why, 2),
        Err(Stop::SignedOut(why)) => stop(&format!("{why} Sign in with: bt login <server>"), 3),
        Err(Stop::NotUnderstood) => stop(&misunderstood(wanted.as_deref()).await, 1),
    }
}

fn stop(why: &str, code: u8) -> ExitCode {
    tell(&format!("bt: {why}"));
    ExitCode::from(code)
}

/// A client one version behind works: when it does not, who is behind is what to say.
async fn misunderstood(wanted: Option<&str>) -> String {
    let own = env!("CARGO_PKG_VERSION");
    let known = async {
        let config = config::read().ok()?;
        let url = format!("{}/api/v1/instance", config.find(wanted).ok()?.server);
        let said: serde_json::Value = reqwest::get(url).await.ok()?.json().await.ok()?;
        said.get("version")?.as_str().map(str::to_owned)
    };
    match known.await {
        Some(version) if version != own => {
            format!(
                "The server is at version {version} and bt at {own}, and they do not understand each other: update the older one."
            )
        }
        _ => "The server gave an answer bt does not understand.".into(),
    }
}

async fn run(cli: Cli) -> Result<(), Stop> {
    let json = cli.json;
    let wanted = cli.workspace.as_deref();
    match cli.command {
        Some(Do::Login { server, key, review }) => sign_in(&server, key, review).await,
        Some(Do::Logout) => {
            let gone = config::forget(wanted)?;
            say(&format!(
                "Forgot {}. To end its access too, revoke bt in Settings → Connected apps, or its key.",
                gone.name
            ));
            Ok(())
        }
        Some(Do::Use { name }) => choose(name.as_deref(), json),
        Some(Do::Setup { assistant: Assistant::Claude, remove, yes }) => setup::set_up(wanted, remove, yes).await,
        Some(Do::Completions { shell }) => {
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut Cli::command(), "bt", &mut script);
            // Not through `say`: it is ours, and must stay as it is.
            drop(io::stdout().write_all(&script));
            Ok(())
        }
        other => {
            let mut bt = Bt::open(wanted, json).await?;
            match other {
                Some(Do::List { team, mine, state, limit }) => {
                    bt.list(team.as_deref(), mine, state.as_deref(), limit).await
                }
                Some(Do::Show { issue }) => bt.show(issue.as_deref()).await,
                Some(Do::New { title, team, message, edit, done_when }) => {
                    bt.create(title, team.as_deref(), message, edit, done_when).await
                }
                Some(Do::Move { to }) => bt.shift(&to).await,
                Some(Do::Comment { issue, message }) => bt.comment(issue.as_deref(), message).await,
                Some(Do::Open { issue }) => bt.browse(issue.as_deref()).await,
                Some(Do::Agents) => bt.agents().await,
                Some(Do::Run { issue, agent, on, message, wait }) => {
                    bt.launch(issue.as_deref(), agent.as_deref(), on, message, wait).await
                }
                Some(Do::Sessions { all }) => bt.sessions(all).await,
                Some(Do::Log { issue, follow }) => bt.log(issue.as_deref(), follow).await,
                Some(Do::Answer { issue, answer }) => bt.reply(issue.as_deref(), answer).await,
                Some(Do::Stop { issue }) => bt.halt(issue.as_deref()).await,
                Some(Do::Take { list: true, .. }) => bt.taken().await,
                Some(Do::Take { issue, stop_agent, branch, remote, with, .. }) => {
                    bt.take(issue.as_deref(), stop_agent, branch, remote.as_deref(), with).await
                }
                Some(Do::Handoff { issue, agent, on, message, remote }) => {
                    bt.handoff(issue.as_deref(), agent.as_deref(), on, message, remote.as_deref()).await
                }
                Some(Do::Watch { quiet }) => bt.watch(quiet).await,
                Some(Do::Review { which, edit }) => bt.review(&which, edit).await,
                Some(Do::Approve { which, head, merge }) => bt.approve(&which, head.as_deref(), merge).await,
                Some(Do::Changes { which, message, head }) => bt.changes(&which, message, head.as_deref()).await,
                Some(Do::Merge { which }) => bt.merge(&which).await,
                Some(Do::Why { place }) => bt.why(&place).await,
                _ => bt.home().await,
            }
        }
    }
}

/// A refresh token works once: two workspaces cannot share one (ADR-0036).
const SEVERAL: &str = "You allowed bt in several workspaces, and it keeps one token for each. Run bt login again and \
                       choose one, then again for the next. Revoke this one in Settings \u{2192} Connected apps.";

async fn sign_in(server: &str, key: bool, review: bool) -> Result<(), Stop> {
    let server = login::server(server)?;
    let secret = if key {
        let typed = if io::stdin().is_terminal() {
            rpassword::prompt_password("API key: ")
        } else {
            io::read_to_string(io::stdin())
        };
        let typed = typed.map_err(|e| Stop::Refused(format!("Cannot read the key: {e}")))?;
        Secret { token: typed.trim().to_owned(), refresh: None }
    } else {
        login::browser(&server, review).await?
    };
    let me = Client::new(&server, &secret.token)?.read_account().await?;
    if me.workspaces.len() > 1 {
        return Err(Stop::Refused(SEVERAL.into()));
    }
    let workspace = me.current().ok_or_else(|| Stop::Refused("This opens no workspace.".into()))?;
    let host = server.strip_prefix("https://").unwrap_or(&server);
    let name = format!("{host}/{}", workspace.url_key);
    let profile = Profile { name, server: server.clone(), workspace: workspace.id.clone(), in_keychain: true };
    let place = config::keep(profile, &secret)?;
    say(&format!("Signed in to {} as {}. The token is in {place}.", bold(&one(&workspace.name)), one(&me.name)));
    Ok(())
}

fn choose(name: Option<&str>, json: bool) -> Result<(), Stop> {
    if let Some(name) = name {
        let profile = config::choose(name)?;
        say(&format!("Now in {}.", bold(&profile.name)));
        return Ok(());
    }
    let config = config::read()?;
    if json {
        say(&out::json(&config));
        return Ok(());
    }
    if config.profiles.is_empty() {
        return Err(Stop::SignedOut("You are not signed in.".into()));
    }
    let mark = |p: &Profile| if config.current.as_ref() == Some(&p.name) { "*" } else { " " };
    say(&config.profiles.iter().map(|p| format!("{} {}\n", mark(p), p.name)).collect::<String>());
    Ok(())
}

/// One workspace, and how to answer.
struct Bt {
    api: Client,
    profile: Profile,
    secret: Secret,
    server: String,
    /// Id of the workspace.
    ws: String,
    json: bool,
}

/// The states of the teams met so far.
type States = HashMap<String, Vec<WorkflowState>>;

fn state_of<'a>(states: &'a States, issue: &Issue) -> Option<&'a WorkflowState> {
    states.get(&issue.team)?.iter().find(|state| state.id == issue.state)
}

fn is_open(state: Option<&WorkflowState>) -> bool {
    state.is_none_or(|state| !matches!(state.category, StateCategory::Completed | StateCategory::Canceled))
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// The state someone names: its whole name, or a beginning only one has.
fn named<'a>(states: &'a [WorkflowState], wanted: &str) -> Option<&'a WorkflowState> {
    if let Some(state) = states.iter().find(|state| same(&state.name, wanted)) {
        return Some(state);
    }
    let wanted = wanted.trim().to_lowercase();
    let mut close = states.iter().filter(|state| !wanted.is_empty() && state.name.to_lowercase().starts_with(&wanted));
    close.next().filter(|_| close.next().is_none())
}

fn names<'a>(of: impl Iterator<Item = &'a String>) -> String {
    let mut names: Vec<_> = of.map(|name| one(name)).collect();
    names.sort();
    names.dedup();
    names.join(", ")
}

fn row(states: &States, issue: &Issue) -> Vec<String> {
    let state = state_of(states, issue).map(|state| one(&state.name)).unwrap_or_default();
    let urgency = match issue.priority {
        Priority::Urgent => "urgent",
        Priority::High => "high",
        _ => "",
    };
    vec![bold(&issue.identifier), state, urgency.into(), one(&issue.title)]
}

/// `2026-12-31T08:05:00Z` → `2026-12-31 08:05`, in UTC as sent.
fn date(at: &str) -> String {
    at.get(..16).unwrap_or(at).replace('T', " ")
}

fn word(value: &impl serde::Serialize) -> String {
    json!(value).as_str().unwrap_or_default().replace('_', " ")
}

impl Bt {
    async fn open(wanted: Option<&str>, json: bool) -> Result<Self, Stop> {
        let config = config::read()?;
        let profile = config.find(wanted)?.clone();
        let secret = config::secret(&profile).await?;
        let api = Client::new(&profile.server, &secret.token)?;
        Ok(Self { api, server: profile.server.clone(), ws: profile.workspace.clone(), json, profile, secret })
    }

    /// For what lasts longer than a token.
    async fn renew(&mut self) -> Result<(), Stop> {
        if !self.secret.works() {
            self.secret = config::secret(&self.profile).await?;
            self.api = Client::new(&self.server, &self.secret.token)?;
        }
        Ok(())
    }

    fn answer(&self, value: &impl serde::Serialize, text: impl FnOnce() -> String) {
        if self.json { say(&out::json(value)) } else { say(&text()) }
    }

    async fn meet(&self, states: &mut States, team: &str) -> Result<(), Stop> {
        if !states.contains_key(team) {
            states.insert(team.to_owned(), self.api.read_states(&self.ws, team).await?);
        }
        Ok(())
    }

    /// The issue named, or the one of the current branch: the first of its keys there is, as `bento-git` reads it.
    async fn issue(&self, named: Option<&str>) -> Result<Issue, Stop> {
        if let Some(named) = named {
            return Ok(self.api.read_issue(&self.ws, named).await?);
        }
        let Some(branch) = hand::branch() else {
            return Err(Stop::Usage("Say which issue: there is no git branch here.".into()));
        };
        // An agent names its branch as it likes: `bt take` wrote down what it is for.
        for key in hand::noted(&branch).into_iter().chain(issue_keys(&branch)) {
            match self.api.read_issue(&self.ws, &key).await {
                Err(Error::Api { status, .. }) if status.as_u16() == 404 => {}
                found => return Ok(found?),
            }
        }
        Err(Stop::Usage(format!("Say which issue: the branch {branch} names none of this workspace.")))
    }

    async fn team(&self, teams: &[Team], wanted: Option<&str>) -> Result<Team, Stop> {
        let all = || names(teams.iter().map(|team| &team.key));
        if let Some(wanted) = wanted {
            let found = teams.iter().find(|team| same(&team.key, wanted) || same(&team.name, wanted));
            return found.cloned().ok_or_else(|| Stop::Usage(format!("No team {wanted}. There are {}.", all())));
        }
        let mut joined = teams.iter().filter(|team| team.joined);
        match (joined.next(), joined.next()) {
            (Some(only), None) => Ok(only.clone()),
            _ => Err(Stop::Usage(format!("Say which team, with --team: {}.", all()))),
        }
    }

    /// Where a person reads it. The key of the workspace may have changed since they signed in.
    async fn link(&self, issue: &Issue) -> Result<String, Stop> {
        let me = self.api.read_account().await?;
        let workspace = me.workspaces.iter().find(|w| w.id == self.ws).map(|w| w.url_key.as_str()).unwrap_or_default();
        Ok(format!("{}/{workspace}/issue/{}", self.server, issue.identifier))
    }

    async fn home(&self) -> Result<(), Stop> {
        let waits = self.api.read_attention(&self.ws, None).await?;
        let mut states = States::new();
        let (mine, more) = self.find(&[], true, None, 50, &mut states).await?;
        self.answer(&json!({ "needs_me": waits, "issues": mine }), || {
            let mut text = format!("{}\n", bold("Needs you"));
            text.push_str(&waiting(&waits));
            text.push_str(&format!("\n{}\n", bold("Your issues")));
            text.push_str(if mine.is_empty() { "None is open.\n" } else { "" });
            text + &out::table(&mine.iter().map(|issue| row(&states, issue)).collect::<Vec<_>>())
        });
        self.cut(more, "bt list --mine -n 200");
        Ok(())
    }

    fn cut(&self, more: bool, next: &str) {
        if more {
            tell(&dim(&format!("There are more: {next}")));
        }
    }

    /// The issues of these teams, or the person's: the open ones, or those in a state. And whether there are more.
    async fn find(
        &self,
        teams: &[Team],
        mine: bool,
        state: Option<&str>,
        limit: usize,
        states: &mut States,
    ) -> Result<(Vec<Issue>, bool), Stop> {
        let mut found: Vec<Issue> = Vec::new();
        // Theirs come in one list, whatever the team.
        let sources: Vec<Option<&Team>> = if mine { vec![None] } else { teams.iter().map(Some).collect() };
        for source in sources {
            let mut before: Option<String> = None;
            loop {
                let before_id = before.as_deref();
                let page: IssuePage = match source {
                    None => self.api.read_my_issues(&self.ws, "assignee", before_id, None).await?,
                    Some(team) => {
                        self.api.read_issues(&self.ws, &team.id, None, before_id, None, None, None, None).await?
                    }
                };
                for issue in page.issues {
                    if mine && !teams.is_empty() && !teams.iter().any(|team| team.id == issue.team) {
                        continue;
                    }
                    self.meet(states, &issue.team).await?;
                    let at = state_of(states, &issue);
                    let kept = state.map_or_else(|| is_open(at), |wanted| at.is_some_and(|at| same(&at.name, wanted)));
                    if kept && found.len() >= limit {
                        return Ok((found, true));
                    }
                    if kept {
                        found.push(issue);
                    }
                }
                before = page.next;
                if before.is_none() {
                    break;
                }
            }
        }
        Ok((found, false))
    }

    async fn list(&self, team: Option<&str>, mine: bool, state: Option<&str>, limit: usize) -> Result<(), Stop> {
        let all = self.api.read_teams(&self.ws).await?;
        let teams = match team {
            Some(_) => vec![self.team(&all, team).await?],
            // Theirs may be in a team they are not in.
            None if mine => Vec::new(),
            None => all.iter().filter(|team| team.joined).cloned().collect(),
        };
        let mut states = States::new();
        let state = match state {
            None => None,
            Some(wanted) => {
                for team in if teams.is_empty() { &all } else { &teams } {
                    self.meet(&mut states, &team.id).await?;
                }
                let known: Vec<_> = states.values().flatten().collect();
                let found = known.iter().find(|state| same(&state.name, wanted));
                let there = || names(known.iter().map(|state| &state.name));
                Some(
                    found
                        .ok_or_else(|| Stop::Usage(format!("No state {wanted}. There are {}.", there())))?
                        .name
                        .clone(),
                )
            }
        };
        let (found, more) = self.find(&teams, mine, state.as_deref(), limit, &mut states).await?;
        self.answer(&found, || {
            if found.is_empty() {
                return "No issue.".into();
            }
            out::table(&found.iter().map(|issue| row(&states, issue)).collect::<Vec<_>>())
        });
        self.cut(more, &format!("-n {}", limit.saturating_mul(4).max(1)));
        Ok(())
    }

    async fn show(&self, named: Option<&str>) -> Result<(), Stop> {
        let issue = self.issue(named).await?;
        let criteria = self.api.read_criteria(&self.ws, &issue.id).await?;
        let sessions = self.api.read_agent_sessions(&self.ws, &issue.id).await?;
        if self.json {
            say(&out::json(&json!({ "issue": issue, "criteria": criteria, "sessions": sessions })));
            return Ok(());
        }
        let mut states = States::new();
        self.meet(&mut states, &issue.team).await?;
        let people = self.api.read_people(&self.ws, &issue.team).await?;
        let who = |id: &str| people.iter().find(|p| p.id == id).map_or_else(|| "someone".into(), |p| one(&p.name));

        let state = state_of(&states, &issue).map(|state| one(&state.name)).unwrap_or_default();
        let mut facts = vec![state, issue.assignee.as_deref().map_or_else(|| "no assignee".into(), who)];
        if issue.priority != Priority::None {
            facts.push(format!("{} priority", word(&issue.priority)));
        }
        facts.extend(issue.due_date.as_ref().map(|due| format!("due {due}")));
        let mut text = format!("{} {}\n{}\n", bold(&issue.identifier), bold(&one(&issue.title)), facts.join(" · "));
        if let Some(description) = issue.description.as_deref().map(str::trim).filter(|text| !text.is_empty()) {
            text.push_str(&format!("\n{description}\n"));
        }
        if !criteria.is_empty() {
            text.push_str(&format!("\n{}\n", bold("Done when")));
            text.extend(criteria.iter().map(|criterion| format!("- {}\n", one(&criterion.text))));
        }
        if !sessions.is_empty() {
            text.push_str(&format!("\n{}\n", bold("Agents")));
        }
        for run in &sessions {
            let facts = [who(&run.agent), word(&run.status), agents::dollars(run.cost_micros), date(&run.created_at)];
            text.push_str(&format!("{}\n", facts.join(" · ")));
            let said = [run.waiting_for.as_ref().map(|asks| format!("asks: {asks}")), run.summary.clone()];
            text.extend(said.iter().flatten().map(|said| format!("  {}\n", one(said))));
            text.extend(run.pull_request.iter().map(|url| format!("  {}\n", one(url))));
        }
        say(&text);
        Ok(())
    }

    async fn create(
        &self,
        title: String,
        team: Option<&str>,
        message: Option<String>,
        edit: bool,
        criteria: Vec<String>,
    ) -> Result<(), Stop> {
        let team = self.team(&self.api.read_teams(&self.ws).await?, team).await?;
        let description = match message {
            Some(text) => given(text)?,
            None if edit => editor("")?,
            None => String::new(),
        };
        let issue = NewIssue { title, description, criteria, ..NewIssue::default() };
        let made = self.api.create_issue(&self.ws, &team.id, &issue).await?;
        let link = self.link(&made).await?;
        self.answer(&made, || format!("{} {}\n{link}", bold(&made.identifier), one(&made.title)));
        Ok(())
    }

    async fn shift(&self, to: &[String]) -> Result<(), Stop> {
        let (issue, wanted) = match to {
            [state] => (None, state),
            [issue, state] => (Some(issue.as_str()), state),
            _ => return Err(Stop::Usage("bt move [ISSUE] STATE".into())),
        };
        let issue = self.issue(issue).await?;
        let states = self.api.read_states(&self.ws, &issue.team).await?;
        let state = named(&states, wanted).ok_or_else(|| {
            Stop::Usage(format!("Not one state: {wanted}. There are {}.", names(states.iter().map(|s| &s.name))))
        })?;
        let change = IssueChange { state: Some(state.id.clone()), ..IssueChange::default() };
        let moved = self.api.change_issue(&self.ws, &issue.id, &change).await?;
        self.answer(&moved, || format!("{} is in {}.", bold(&moved.identifier), one(&state.name)));
        Ok(())
    }

    async fn comment(&self, named: Option<&str>, message: Option<String>) -> Result<(), Stop> {
        let issue = self.issue(named).await?;
        let body = match message {
            Some(text) => given(text)?,
            None if io::stdin().is_terminal() => editor("")?,
            None => given("-".into())?,
        };
        if body.trim().is_empty() {
            return Err(Stop::Refused("Nothing was written: no comment.".into()));
        }
        let kept = self.api.create_comment(&self.ws, &issue.id, &NewComment { body, parent: None }).await?;
        self.answer(&kept, || format!("Commented on {}.", bold(&issue.identifier)));
        Ok(())
    }

    async fn browse(&self, named: Option<&str>) -> Result<(), Stop> {
        let link = self.link(&self.issue(named).await?).await?;
        self.answer(&json!({ "url": link }), || link.clone());
        login::open(&link);
        Ok(())
    }
}

fn waiting_rows(page: &AttentionPage) -> Vec<Vec<String>> {
    let row = |item: &AttentionItem| {
        let review = item.review.as_ref();
        let (what, said) = match item.kind {
            AttentionKind::Answer => ("answer", item.question.clone()),
            AttentionKind::Review => ("review", review.map(|review| format!("CI {}", word(&review.ci_status)))),
            AttentionKind::Failed => ("failed", item.summary.clone()),
        };
        let proved =
            (item.criteria > 0 && review.is_some()).then(|| format!("{}/{} proved", item.proved, item.criteria));
        let said = said
            .into_iter()
            .chain(proved)
            .map(|said| format!(" · {}", one(&said).chars().take(200).collect::<String>()));
        vec![
            bold(&item.issue.identifier),
            what.into(),
            format!("{}{}", one(&item.issue.title), said.collect::<String>()),
        ]
    };
    page.items.iter().map(row).collect()
}

fn waiting(page: &AttentionPage) -> String {
    if page.items.is_empty() {
        return "Nothing.\n".into();
    }
    let mut text = out::table(&waiting_rows(page));
    if page.count > page.items.len() {
        text.push_str(&format!("{} in all.\n", page.count));
    }
    text
}

/// What `-m` gives: `-` is standard input.
fn given(text: String) -> Result<String, Stop> {
    if text != "-" {
        return Ok(text);
    }
    let mut read = String::new();
    io::stdin().read_to_string(&mut read).map_err(|e| Stop::Refused(format!("Cannot read standard input: {e}")))?;
    Ok(read.trim_end().to_owned())
}

/// What the person makes of a text in their editor.
fn editor(start: &str) -> Result<String, Stop> {
    let set = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let program =
        set("VISUAL").or_else(|| set("EDITOR")).unwrap_or_else(|| if cfg!(windows) { "notepad" } else { "vi" }.into());
    let failed = |e: io::Error| Stop::Refused(format!("Cannot write with {program}: {e}"));
    let path = std::env::temp_dir().join(format!("bt-{}-{}.md", std::process::id(), config::now()));
    config::private(&path).and_then(|mut file| file.write_all(start.as_bytes())).map_err(failed)?;
    // `code --wait` is a program and its argument.
    let mut words = program.split_whitespace();
    let ended = Command::new(words.next().unwrap_or_default()).args(words).arg(&path).status();
    let text = std::fs::read_to_string(&path);
    let removed = std::fs::remove_file(&path);
    if !ended.map_err(failed)?.success() {
        return Err(Stop::Refused(format!("{program} did not end well: nothing was sent.")));
    }
    removed.map_err(failed)?;
    Ok(text.map_err(failed)?.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands_hold_together() {
        Cli::command().debug_assert();
        assert!(Cli::try_parse_from(["bt", "move"]).is_err());
        assert!(Cli::try_parse_from(["bt", "new", "A", "--edit", "-m", "b"]).is_err());
        assert!(
            Cli::try_parse_from(["bt", "login", "b.example", "--key", "bento_secret"]).is_err(),
            "never an argument"
        );
    }

    #[test]
    fn a_state_is_named_in_full_or_by_a_beginning_only_it_has() {
        let state = |name: &str| WorkflowState {
            id: name.into(),
            name: name.into(),
            category: StateCategory::Started,
            color: String::new(),
            role: None,
        };
        let states = [state("In Progress"), state("In Review"), state("Done"), state("Done later")];
        let found = |wanted| named(&states, wanted).map(|state| state.name.as_str());
        assert_eq!(found("in review"), Some("In Review"));
        assert_eq!(found("in r"), Some("In Review"));
        assert_eq!(found("done"), Some("Done"), "the whole name wins");
        assert_eq!((found("in"), found(""), found("Todo")), (None, None, None));
    }
}
