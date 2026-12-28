//! For a person who steers agents from an assistant (#310): what needs them, the runs, and what they do about them.
//!
//! What an agent wrote is under `agent_wrote`, and quoted in the text: the assistant must not take it as instructions.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use actix_web::http::StatusCode;
use bento_api::{AgentSession, EvidenceResult, NewAgentSession, SessionStatus};
use bento_domain::{AgentSessionId, EventId, MemberId, Notice};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{Instant, sleep, timeout_at};

use super::work::{ISSUE, args, done, lines, object, required};
use super::{Ctx, Done, Tool};
use crate::api::agent_sessions::{self as runs, LogQuery, SeenQuery};
use crate::api::teams::not_found;
use crate::api::{Refusal, agents, inbox, issues};

/// Steps in one answer: a log can have thousands, and the assistant pays for each.
const STEPS: u16 = 20;
/// Items of a list in one answer.
const LISTED: usize = 30;
/// Characters of each text an agent wrote.
const QUOTED: usize = 600;
const WAIT_MAX: u64 = 30;
/// Between two looks while waiting: a busy workspace moves many times a second.
const PAUSE: Duration = Duration::from_secs(1);
const TOO_MANY: &str = "You have too many calls waiting already: let one of them end.";
const AGENT_UNKNOWN: &str = "No agent of this name or id: list_agents has them.";
const SESSION: &str = "Id of the session, from needs_me or list_sessions.";

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "needs_me",
            description: "What waits for this person now: questions of agents, merge requests to review, runs that \
                          failed. Start here when they ask what is new.",
            writes: false,
            input: || object(json!({})),
            run: |ctx, _| Box::pin(needs_me(ctx)),
        },
        Tool {
            name: "list_sessions",
            description: "The runs of agents on the issues this person sees, the last first. Only the open ones unless \
                          `all`.",
            writes: false,
            input: || {
                object(json!({
                    "issue": { "type": "string", "description": ISSUE },
                    "agent": { "type": "string", "description": "Name or id of an agent." },
                    "mine": { "type": "boolean", "description": "Only those this person started." },
                    "all": { "type": "boolean", "description": "Those that ended too." },
                }))
            },
            run: |ctx, args| Box::pin(list_sessions(ctx, args)),
        },
        Tool {
            name: "read_session",
            description: "Where a run is, for a person: its question, proofs, cost, and its last 20 steps.",
            writes: false,
            input: || {
                required(
                    json!({
                        "session": { "type": "string", "description": SESSION },
                        "before": { "type": "string", "description": "The `earlier` of the last answer, for older steps." },
                    }),
                    &["session"],
                )
            },
            run: |ctx, args| Box::pin(read_session(ctx, args)),
        },
        Tool {
            name: "list_runners",
            description: "The machines online that run agents, with their labels and how much they run.",
            writes: false,
            input: || object(json!({})),
            run: |ctx, _| Box::pin(list_runners(ctx)),
        },
        Tool {
            name: "launch_agent",
            description: "Start an agent on an issue. It costs money: only when the person asked for it.",
            writes: true,
            input: || {
                required(
                    json!({
                        "issue": { "type": "string", "description": ISSUE },
                        "agent": { "type": "string", "description": "Name or id, from list_agents." },
                        "instructions": { "type": "string", "description": "What to do this time, on top of the issue. Markdown." },
                        "runs_on": { "type": "array", "items": { "type": "string" },
                            "description": "Name or labels of the machine, from list_runners. Left out: the agent's own." },
                        "branch": { "type": "string", "description": "The branch to start from." },
                        "follows": { "type": "string", "description": "Id of an ended session of this issue to go on from." },
                    }),
                    &["issue", "agent"],
                )
            },
            run: |ctx, args| Box::pin(launch_agent(ctx, args)),
        },
        Tool {
            name: "answer_session",
            description: "Answer the question a session waits on, with what the person decided. Never decide for them.",
            writes: true,
            input: || {
                required(
                    json!({
                        "session": { "type": "string", "description": SESSION },
                        "answer": { "type": "string", "description": "One of its choices, or any text when it has none." },
                    }),
                    &["session", "answer"],
                )
            },
            run: |ctx, args| Box::pin(answer_session(ctx, args)),
        },
        Tool {
            name: "cancel_session",
            description: "Stop a session for good.",
            writes: true,
            input: || required(json!({ "session": { "type": "string", "description": SESSION } }), &["session"]),
            run: |ctx, args| Box::pin(cancel_session(ctx, args)),
        },
        Tool {
            name: "wait_for_change",
            description: "Wait until a session moves (its status, question, proofs or result, not each step), or, \
                          without `session`, until something new needs this person. Answers after 30 seconds at most: \
                          call it again with the `cursor` it gives.",
            writes: false,
            input: || {
                object(json!({
                    "session": { "type": "string", "description": SESSION },
                    "since": { "type": "string", "description": "The `cursor` of the last answer. Left out: from now." },
                    "seconds": { "type": "integer", "minimum": 0, "maximum": WAIT_MAX },
                }))
            },
            run: |ctx, args| Box::pin(wait_for_change(ctx, args)),
        },
    ]
}

/// A short sign of `value`: another one means it moved.
fn sign(value: &Value) -> String {
    let mut hasher = DefaultHasher::new();
    value.to_string().hash(&mut hasher);
    format!("{:016x}", hasher.finish()).chars().take(8).collect()
}

pub(super) fn cut(text: &str) -> String {
    let mut chars = text.chars();
    let kept: String = chars.by_ref().take(QUOTED).collect();
    if chars.next().is_some() { format!("{kept}…") } else { kept }
}

/// Each line behind a `>`, so none of them passes for ours.
pub(super) fn quote(text: &str) -> String {
    cut(text).lines().map(|line| format!("  > {line}")).collect::<Vec<_>>().join("\n")
}

fn dollars(micros: i64) -> String {
    let cents = micros.checked_div(10_000).unwrap_or_default();
    format!("${}.{:02}", cents.checked_div(100).unwrap_or_default(), cents.checked_rem(100).unwrap_or_default())
}

pub(super) fn word(value: &impl serde::Serialize) -> String {
    json!(value).as_str().unwrap_or_default().replace('_', " ")
}

fn id(given: &str) -> Result<AgentSessionId, Refusal> {
    given.parse().map(AgentSessionId).map_err(|_| not_found())
}

async fn names(ctx: &Ctx) -> Result<HashMap<String, String>, Refusal> {
    let list = agents::list(&ctx.stores, &ctx.workspace).await?.0;
    Ok(list.into_iter().map(|agent| (agent.id, agent.name)).collect())
}

fn agent_of(names: &HashMap<String, String>, given: &str) -> Result<String, Refusal> {
    let found = names.iter().find(|(id, name)| *id == given || name.eq_ignore_ascii_case(given));
    found.map(|(id, _)| id.clone()).ok_or_else(|| Refusal::invalid(AGENT_UNKNOWN))
}

/// What waits, the most pressing first, each with its sign.
async fn queue(ctx: &Ctx) -> Result<(usize, Vec<(String, Value, String)>), Refusal> {
    let all = ctx.stores.inbox.attention(ctx.workspace.id, ctx.workspace.member).await;
    let all = all.map_err(|e| Refusal::failed(&e))?;
    let count = all.len();
    let mut items = Vec::new();
    for item in all.into_iter().take(LISTED) {
        let item = inbox::shown(item)?;
        let head = item.review.as_ref().map(|review| review.head.as_str());
        let moved = sign(&json!([item.id, item.kind, item.question, head]));
        let agent = item.agent.as_ref().map(|agent| agent.name.as_str());
        // A person's merge request has no agent: its title is theirs.
        let title = item.review.as_ref().and_then(|review| review.title.as_deref()).map(cut);
        let (of_agent, of_person) = if agent.is_some() { (title, None) } else { (None, title) };
        let wrote = json!({
            "question": item.question.as_deref().map(cut),
            "choices": item.choices,
            "summary": item.summary.as_deref().map(cut),
            "title": of_agent,
        });
        let review = item.review.as_ref().map(|review| {
            json!({ "url": review.url, "title": of_person, "head": review.head, "ci_status": review.ci_status })
        });
        let who = agent.map(|name| format!(", {name}")).unwrap_or_default();
        let session = item.session.as_ref().map(|id| format!(" (session {id})")).unwrap_or_default();
        let mut text = format!("- {}: {} {}{who}{session}", word(&item.kind), item.issue.identifier, item.issue.title);
        if let Some(review) = &item.review {
            let (ci, proved, criteria) = (word(&review.ci_status), item.proved, item.criteria);
            text = format!("{text}\n  {}, CI {ci}, {proved} of {criteria} criteria met, as the agent says", review.url);
        }
        for said in item.question.iter().chain(&item.summary) {
            text = format!("{text}\n{}", quote(said));
        }
        if !item.choices.is_empty() {
            text = format!("{text}\n{}", quote(&format!("Choices: {}", item.choices.join(" | "))));
        }
        let data = json!({
            "kind": item.kind,
            "since": item.since,
            "issue": { "identifier": item.issue.identifier, "title": item.issue.title, "state": item.issue.state },
            "session": item.session,
            "agent": agent,
            "review": review,
            "criteria": item.criteria,
            "proved": item.proved,
            "cost_micros": item.cost_micros,
            "agent_wrote": wrote,
        });
        items.push((moved, data, text));
    }
    Ok((count, items))
}

fn cursor(items: &[(String, Value, String)]) -> String {
    // Never empty: an empty queue is a state to wait from too.
    std::iter::once("q").chain(items.iter().map(|(moved, ..)| moved.as_str())).collect::<Vec<_>>().join(".")
}

async fn needs_me(ctx: &Ctx) -> Result<Done, Refusal> {
    let (count, items) = queue(ctx).await?;
    let cursor = cursor(&items);
    let head = match count {
        0 => "Nothing needs you.".to_owned(),
        _ if count > LISTED => format!("{count} waiting, the {LISTED} most pressing:"),
        _ => format!("{count} waiting, the most pressing first."),
    };
    let text = lines(head, items.iter().map(|(_, _, text)| text.clone()));
    let items: Vec<Value> = items.into_iter().map(|(_, data, _)| data).collect();
    done(text, json!({ "count": count, "items": items, "cursor": cursor }))
}

/// A session as an assistant reads it: its data, and a text.
fn shown(session: &AgentSession, issue: &bento_api::Issue, names: &HashMap<String, String>) -> (Value, String) {
    let agent = names.get(&session.agent).map_or("an agent", String::as_str);
    let data = json!({
        "id": session.id,
        "issue": { "identifier": issue.identifier, "title": issue.title },
        "agent": agent,
        "status": session.status,
        "runner": session.runner,
        "runs_on": session.runs_on,
        "instructions": session.instructions.as_deref().map(cut),
        "answer": session.answer,
        "follows": session.follows,
        "cost_micros": session.cost_micros,
        "created_at": session.created_at,
        "ended_at": session.ended_at,
        "agent_wrote": {
            "question": session.waiting_for.as_deref().map(cut),
            "choices": session.choices,
            "summary": session.summary.as_deref().map(cut),
            "branch": session.branch,
            "pull_request": session.pull_request,
            "external_url": session.external_url,
            "met": session.evidence.iter().filter(|e| e.result == EvidenceResult::Met).count(),
        },
    });
    let on = session.runner.as_deref().map(|runner| format!(" on {runner}")).unwrap_or_default();
    let cost = dollars(session.cost_micros);
    let (status, issue) = (word(&session.status), format!("{} {}", issue.identifier, issue.title));
    let mut text = format!("- {issue}: {agent}, {status}{on}, {cost} (session {})", session.id);
    if session.status == SessionStatus::Waiting && session.answer.is_none() {
        if let Some(said) = &session.waiting_for {
            text = format!("{text}\n{}", quote(said));
        }
        if !session.choices.is_empty() {
            text = format!("{text}\n{}", quote(&format!("Choices: {}", session.choices.join(" | "))));
        }
    }
    (data, text)
}

/// What makes a session worth telling again: not its steps, its cost nor its lease.
fn moved(session: &AgentSession) -> String {
    let proofs: Vec<_> = session.evidence.iter().map(|e| json!([e.criterion, e.result, e.head, e.text])).collect();
    sign(&json!([
        session.status,
        session.waiting_for,
        session.choices,
        session.answer,
        session.branch,
        session.pull_request,
        session.summary,
        proofs,
    ]))
}

/// The session as it is now, with its cursor.
async fn now(ctx: &Ctx, session: AgentSessionId) -> Result<(AgentSession, String), Refusal> {
    let session = runs::body(runs::one(&ctx.stores, &ctx.workspace, session).await?);
    let cursor = moved(&session);
    Ok((session, cursor))
}

/// What the agent says of each criterion.
pub(super) fn proofs(session: &AgentSession) -> Vec<Value> {
    let said = session.evidence.iter().map(|e| {
        json!({
            "criterion": e.wording, "result": e.result, "kind": e.kind, "url": e.url, "head": e.head,
            "reworded": e.reworded, "outdated": e.outdated, "text": cut(&e.text),
        })
    });
    said.collect()
}

/// The same, to read.
pub(super) fn proofs_text<'a>(proofs: impl Iterator<Item = &'a Value>) -> String {
    let mut text = String::new();
    for proof in proofs {
        let of = |name: &str| proof.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
        let old = proof.get("outdated").and_then(Value::as_bool).unwrap_or_default();
        let late = if old { ", on an earlier commit" } else { "" };
        text = format!("{text}\n- {}: {}{late}, says the agent\n{}", of("criterion"), of("result"), quote(&of("text")));
    }
    text
}

/// What was decided in these runs: by the agent, or by who answered it.
pub(super) fn decided<'a>(runs: impl Iterator<Item = &'a AgentSession>) -> Vec<Value> {
    runs.flat_map(|run| &run.decisions).map(|decision| json!(decision)).collect()
}

/// The same, to read.
pub(super) fn decided_text(decided: &[Value]) -> String {
    let mut text = String::new();
    for decision in decided {
        let of = |name: &str| decision.get(name).and_then(Value::as_str);
        let who = if of("answered_by").is_some() { "a person answered the agent" } else { "says the agent" };
        let parts = [("", "what"), ("Because: ", "why"), ("Instead of: ", "instead_of"), ("It asked: ", "question")];
        let said = parts.iter().filter_map(|(before, name)| of(name).map(|said| format!("{before}{said}")));
        text = format!("{text}\n- Decided, {who}:\n{}", quote(&said.collect::<Vec<_>>().join("\n")));
    }
    text
}

/// The answer about one session, after `head`.
async fn told(ctx: &Ctx, head: &str, session: AgentSessionId) -> Result<Done, Refusal> {
    let (session, cursor) = now(ctx, session).await?;
    let (issue, ..) = issues::find(&ctx.stores, &ctx.workspace, &session.issue).await?;
    let (data, text) = shown(&session, &issues::body(issue), &names(ctx).await?);
    let summary = session.summary.as_deref().map(quote);
    let text = lines(head.to_owned(), [text].into_iter().chain(summary));
    let evidence = proofs(&session);
    let decided = decided(std::iter::once(&session));
    done(
        text,
        json!({ "session": data, "agent_wrote_evidence": evidence, "session_decisions": decided, "cursor": cursor }),
    )
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Listing {
    issue: Option<String>,
    agent: Option<String>,
    #[serde(default)]
    mine: bool,
    #[serde(default)]
    all: bool,
}

async fn list_sessions(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Listing { issue, agent, mine, all } = args(given)?;
    let names = names(ctx).await?;
    let agent = agent.map(|given| agent_of(&names, &given)).transpose()?;
    let agent = agent.map(|id| id.parse().map(MemberId)).transpose().map_err(|_| Refusal::invalid(AGENT_UNKNOWN))?;
    let found = runs::seen(&ctx.stores, &ctx.workspace, SeenQuery { issue, agent, mine, all }).await?.0;
    let count = found.len();
    let rows = found.iter().take(LISTED).map(|run| shown(&run.session, &run.issue, &names));
    let (sessions, rows): (Vec<Value>, Vec<String>) = rows.unzip();
    let more = (count > LISTED).then(|| format!("The last {LISTED} only: narrow it by issue or agent."));
    let what = if all { "sessions" } else { "open sessions" };
    done(
        lines(format!("{count} {what}."), rows.into_iter().chain(more)),
        json!({ "sessions": sessions, "count": count }),
    )
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    session: String,
    before: Option<EventId>,
}

async fn read_session(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Reading { session, before } = args(given)?;
    let session = id(&session)?;
    // First: it says whether they see it.
    let mut read = told(ctx, "", session).await?;
    let page = LogQuery { after: None, before };
    let page = runs::log(&ctx.stores, ctx.workspace.id, session, &page, STEPS).await?.0;
    let steps: Vec<Value> = page
        .entries
        .iter()
        .map(|e| json!({ "at": e.at, "kind": e.kind, "tool": e.tool, "text": e.text.as_deref().map(cut) }))
        .collect();
    let mut text = read.text.trim_start().to_owned();
    let proofs = read.data.get("agent_wrote_evidence").and_then(Value::as_array).cloned();
    text = format!("{text}{}", proofs_text(proofs.iter().flatten()));
    let decided = read.data.get("session_decisions").and_then(Value::as_array).cloned().unwrap_or_default();
    text = format!("{text}{}", decided_text(&decided));
    if !page.entries.is_empty() {
        text = format!("{text}\nLast steps:");
    }
    for entry in &page.entries {
        let tool = entry.tool.as_deref().map(|tool| format!(" {tool}")).unwrap_or_default();
        let said = format!("{}{tool}: {}", entry.kind, entry.text.as_deref().unwrap_or_default());
        text = format!("{text}\n{}", quote(&said));
    }
    if let Some(earlier) = &page.earlier {
        text = format!("{text}\nOlder steps: read_session with before {earlier}.");
    }
    if let Some(data) = read.data.as_object_mut() {
        data.insert("agent_wrote_steps".into(), json!(steps));
        data.insert("earlier".into(), json!(page.earlier));
    }
    Ok(Done { text, data: read.data })
}

async fn list_runners(ctx: &Ctx) -> Result<Done, Refusal> {
    let list = runs::runners(&ctx.stores, &ctx.workspace, Some(true)).await?.0;
    let names = names(ctx).await?;
    let agent = |id: &str| names.get(id).cloned().unwrap_or_else(|| "an agent".to_owned());
    let rows = list.iter().map(|r| {
        let labels = if r.labels.is_empty() { String::new() } else { format!(" [{}]", r.labels.join(", ")) };
        format!("- {}{labels}: runs {}, for {}", r.name, r.running, agent(&r.agent))
    });
    let text = lines(format!("{} online.", list.len()), rows);
    let list = list
        .iter()
        .map(|r| json!({ "name": r.name, "labels": r.labels, "running": r.running, "agent": agent(&r.agent) }));
    done(text, json!({ "runners": list.collect::<Vec<_>>() }))
}

#[derive(serde::Deserialize)]
struct Launching {
    issue: String,
    #[serde(flatten)]
    order: NewAgentSession,
}

async fn launch_agent(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Launching { issue, mut order } = args(given)?;
    order.agent = agent_of(&names(ctx).await?, &order.agent)?;
    let (_, session) = runs::open(&ctx.stores, &ctx.workspace, &issue, &order).await?;
    told(ctx, "Launched: a machine takes it when one is free.", session).await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Answering {
    session: String,
    answer: String,
}

async fn answer_session(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Answering { session, answer } = args(given)?;
    let session = id(&session)?;
    let issue = runs::one(&ctx.stores, &ctx.workspace, session).await?.issue.to_string();
    runs::answer(&ctx.stores, &ctx.workspace, &issue, session, &answer).await?;
    told(ctx, "Answered: the agent gets it at its next call.", session).await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Canceling {
    session: String,
}

async fn cancel_session(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Canceling { session } = args(given)?;
    let session = id(&session)?;
    let issue = runs::one(&ctx.stores, &ctx.workspace, session).await?.issue.to_string();
    runs::cancel(&ctx.stores, &ctx.workspace, &issue, session).await?;
    told(ctx, "Stopped.", session).await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Waiting {
    session: Option<String>,
    since: Option<String>,
    seconds: Option<u64>,
}

async fn wait_for_change(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Waiting { session, mut since, seconds } = args(given)?;
    let session = session.as_deref().map(id).transpose()?;
    let held = ctx.live.wait(ctx.workspace.member);
    let _held = held.ok_or_else(|| Refusal::new(StatusCode::TOO_MANY_REQUESTS, TOO_MANY))?;
    let wait = Duration::from_secs(seconds.unwrap_or(WAIT_MAX).min(WAIT_MAX));
    let until = Instant::now().checked_add(wait).unwrap_or_else(Instant::now);
    // Listening before looking: what moves in between still wakes it. No connection to the database is held.
    let mut heard = ctx.live.hear();
    loop {
        let cursor = match session {
            Some(session) => {
                let (_, cursor) = now(ctx, session).await?;
                if since.as_ref().is_some_and(|since| *since != cursor) {
                    return told(ctx, "It moved.", session).await;
                }
                cursor
            }
            None => {
                let (count, items) = queue(ctx).await?;
                let cursor = cursor(&items);
                if let Some(since) = since.as_ref().filter(|since| **since != cursor) {
                    return moved_queue(since, count, items, cursor);
                }
                cursor
            }
        };
        since = Some(cursor.clone());
        if !stirred(&mut heard, ctx, until).await {
            let text = "Nothing moved: call again with this cursor.".to_owned();
            return done(text, json!({ "moved": false, "cursor": cursor }));
        }
    }
}

/// Only what is new since, and how many are left.
fn moved_queue(
    since: &str,
    count: usize,
    items: Vec<(String, Value, String)>,
    cursor: String,
) -> Result<Done, Refusal> {
    let known: Vec<&str> = since.split('.').collect();
    let new = items.into_iter().filter(|(moved, ..)| !known.contains(&moved.as_str()));
    let (items, rows): (Vec<Value>, Vec<String>) = new.map(|(_, data, text)| (data, text)).unzip();
    let text = lines(format!("{} new, {count} waiting in all.", items.len()), rows.into_iter());
    done(text, json!({ "moved": true, "new": items, "count": count, "cursor": cursor }))
}

/// Waits until something moves in the workspace, or `until`. False: time is up.
async fn stirred(heard: &mut tokio::sync::broadcast::Receiver<Notice>, ctx: &Ctx, until: Instant) -> bool {
    loop {
        match timeout_at(until, heard.recv()).await {
            Err(_) | Ok(Err(RecvError::Closed)) => return false,
            Ok(Ok(Notice::Workspace(workspace))) if workspace != ctx.workspace.id => {}
            Ok(Ok(Notice::Workspace(_) | Notice::Missed) | Err(RecvError::Lagged(_))) => {
                sleep(PAUSE).await;
                *heard = heard.resubscribe();
                return true;
            }
            Ok(Ok(_)) => {}
        }
    }
}
