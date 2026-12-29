//! The session tools: the runner protocol (ADR-0034) for the agent itself, with the `session` and `claim` its runner
//! hands it.

use actix_web::http::StatusCode;
use bento_api::{SessionEnd, SessionEvidence, SessionReport, SessionState, SessionStatus, SessionSteps, rules};
use bento_domain::AgentSessionId;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::work::with_criteria;
use super::{Ctx, Done, Tool, text};
use crate::api::Refusal;
use crate::api::agent_sessions::{self as runs, body, earlier, refusal, state};
use crate::api::issues::{criteria_of, find, full};

const AGENTS_ONLY: &str = "Only an agent's key reports a session.";
const CLAIM_INVALID: &str = "Send the `session` and the `claim` your runner gave you.";

fn held() -> Value {
    json!({
        "session": { "type": "string", "description": "The id of the session, from your runner" },
        "claim": { "type": "string", "description": "The claim of the session, from your runner" },
    })
}

fn usage() -> Value {
    json!({ "type": "object", "properties": {
        "input_tokens": { "type": "integer" },
        "output_tokens": { "type": "integer" },
        "cost_micros": { "type": "integer", "description": "Millionths of a US dollar" },
        "model": { "type": "string", "description": "The model you run on, if you know its name" },
    }})
}

/// The schema of a tool: `session`, `claim`, and its own fields.
fn input(mut fields: Value, required: &[&str]) -> Value {
    if let (Some(fields), Value::Object(held)) = (fields.as_object_mut(), held()) {
        fields.extend(held);
    }
    let required: Vec<&str> = ["session", "claim"].iter().chain(required).copied().collect();
    json!({ "type": "object", "properties": fields, "required": required })
}

/// A session tool is the agent's: its key, and the session and claim its runner took.
pub(super) fn claimed(ctx: &Ctx, args: &Value) -> Result<(AgentSessionId, uuid::Uuid), Refusal> {
    if ctx.key.user.is_some() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, AGENTS_ONLY));
    }
    let session = text(args, "session").parse().map(AgentSessionId).map_err(|_| Refusal::invalid(CLAIM_INVALID))?;
    let claim = text(args, "claim").parse().map_err(|_| Refusal::invalid(CLAIM_INVALID))?;
    Ok((session, claim))
}

/// The arguments as the body of the REST route; `session` and `claim` are ignored there.
fn sent<T: DeserializeOwned>(args: Value) -> Result<T, Refusal> {
    serde_json::from_value(args).map_err(|e| Refusal::invalid(format!("These arguments are not valid: {e}.")))
}

fn said(state: SessionState, text: String) -> Done {
    Done { text, data: json!(state) }
}

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "get_session",
            description: "For the agent that runs a session, with its claim; a person reads one with read_session. The \
                          session you run and its issue: the ask is the issue's title and description, and its \
                          criteria say when it is done. Its instructions say what to do this time. If it has a \
                          from_branch, check that branch out and go on from there: do not start over.",
            writes: true,
            input: || input(json!({}), &[]),
            run: |ctx, args| Box::pin(get_session(ctx, args)),
        },
        Tool {
            name: "report_step",
            description: "Show what you did on the issue: steps such as a message, a tool call or an error.",
            writes: true,
            input: || {
                let step = json!({ "type": "object", "required": ["kind"], "properties": {
                    "kind": { "type": "string", "description": "Lowercase, such as message, tool or error" },
                    "text": { "type": "string" },
                    "tool": { "type": "string", "description": "The tool called, for a tool step" },
                    "at": { "type": "string", "description": "When, RFC 3339. Left out: now" },
                }});
                let max = rules::STEPS_MAX;
                input(
                    json!({ "steps": { "type": "array", "items": step, "minItems": 1, "maxItems": max }, "usage": usage() }),
                    &["steps"],
                )
            },
            run: |ctx, args| Box::pin(report_step(ctx, args)),
        },
        Tool {
            name: "prove",
            description: "Before finish, say for each criterion of the issue whether it holds and what shows it: the \
                          command you ran and its last lines, a capture you attached, a page, a CI run. A person reads \
                          it as your word and checks it. Say not_checked, and why, rather than guess; say not_met when \
                          it is not. Prove again after a new commit: it replaces what you said of the same criterion.",
            writes: true,
            input: || {
                let proof = json!({ "type": "object", "required": ["criterion", "result", "kind", "text"], "properties": {
                    "criterion": { "type": "string", "description": "Its id, from get_session" },
                    "result": { "type": "string", "enum": ["met", "not_met", "not_checked"] },
                    "kind": { "type": "string", "enum": ["test", "capture", "page", "output", "note"] },
                    "text": { "type": "string", "description": "What you did and saw: the command, then its last lines. \
                                                                4 KiB at most" },
                    "attachment": { "type": "string", "description": "The id of an attachment of the issue, such as a \
                                                                      capture" },
                    "url": { "type": "string", "description": "A page or a CI run" },
                    "head": { "type": "string", "description": "The commit you checked: git rev-parse HEAD" },
                }});
                let list = json!({ "type": "array", "items": proof, "minItems": 1, "maxItems": rules::CRITERIA_MAX });
                input(json!({ "evidence": list }), &["evidence"])
            },
            run: |ctx, args| Box::pin(prove(ctx, args)),
        },
        Tool {
            name: "ask",
            description: "Ask the person who started the session a question: the session waits for them. Then call \
                          get_answer until it gives an answer.",
            writes: true,
            input: || {
                let choices = json!({ "type": "array", "items": { "type": "string" },
                    "description": "What they may answer, such as [\"Approve\", \"Reject\"]. Left out: any text" });
                input(json!({ "question": { "type": "string" }, "choices": choices }), &["question"])
            },
            run: |ctx, args| Box::pin(ask(ctx, args)),
        },
        Tool {
            name: "get_answer",
            description: "The answer to your question, if given yet. Getting it takes the session back to running.",
            writes: true,
            input: || input(json!({}), &[]),
            run: |ctx, args| Box::pin(get_answer(ctx, args)),
        },
        Tool {
            name: "finish",
            description: "End the session, once you called prove: succeeded or failed, what you did, the branch and pull request you \
                          made, and your decisions: only what would surprise who reads the code later, not a journal.",
            writes: true,
            input: || {
                let decision = json!({ "type": "object", "required": ["what", "why"], "properties": {
                    "what": { "type": "string", "description": "Such as: Retry only on 503" },
                    "why": { "type": "string", "description": "Such as: A 500 of this API is not safe to repeat" },
                    "instead_of": { "type": "string", "description": "What a reader would have expected, such as: Retry \
                                                                      on every 5xx" },
                }});
                let decisions = json!({ "type": "array", "items": decision, "maxItems": rules::DECISIONS_MAX,
                    "description": "1 KiB each. They are kept with the code for good, for whoever wonders why it is so. \
                                    None when nothing would surprise. Answers you got are kept already" });
                input(
                    json!({
                        "decisions": decisions,
                        "status": { "type": "string", "enum": ["succeeded", "failed"] },
                        "summary": { "type": "string" },
                        "branch": { "type": "string" },
                        "pull_request": { "type": "string", "description": "Its URL" },
                        "usage": usage(),
                    }),
                    &["status"],
                )
            },
            run: |ctx, args| Box::pin(finish(ctx, args)),
        },
    ]
}

async fn get_session(ctx: &Ctx, args: Value) -> Result<Done, Refusal> {
    let (session, claim) = claimed(ctx, &args)?;
    let now = state(&ctx.stores, &ctx.workspace, session, claim).await?.0;
    let open = ctx.stores.sessions.agent_sessions(ctx.workspace.id, ctx.workspace.member, None).await;
    let Some(found) = open.map_err(|e| refusal(&e))?.into_iter().find(|s| s.id == session) else {
        return Ok(said(now, "This session has ended: stop.".to_owned()));
    };
    let (issue, description, _) = find(&ctx.stores, &ctx.workspace, &found.issue.to_string()).await?;
    let criteria = criteria_of(&ctx.stores, &ctx.workspace, issue.id).await?.0;
    let issue = full(issue, description);
    let follows = earlier(&ctx.stores, &ctx.workspace, &found).await?;
    let session = body(found);
    let mut text =
        format!("{} {}\n\n{}", issue.identifier, issue.title, issue.description.as_deref().unwrap_or_default());
    for (what, value) in [
        ("This time, do this:\n", session.instructions.as_ref()),
        ("Start from the branch ", session.from_branch.as_ref()),
        ("Its pull request: ", follows.as_ref().and_then(|f| f.pull_request.as_ref())),
        ("The session before said:\n", follows.as_ref().and_then(|f| f.summary.as_ref())),
    ] {
        if let Some(value) = value {
            text = format!("{text}\n\n{what}{value}");
        }
    }
    let lease = now.lease_seconds;
    let done =
        Done { text, data: json!({ "session": session, "issue": issue, "follows": follows, "lease_seconds": lease }) };
    Ok(with_criteria(done, &criteria))
}

async fn report_step(ctx: &Ctx, args: Value) -> Result<Done, Refusal> {
    let (session, claim) = claimed(ctx, &args)?;
    let now = runs::add_steps(&ctx.stores, &ctx.workspace, session, claim, sent::<SessionSteps>(args)?).await?.0;
    Ok(said(now, "Shown on the issue.".to_owned()))
}

async fn prove(ctx: &Ctx, args: Value) -> Result<Done, Refusal> {
    let (session, claim) = claimed(ctx, &args)?;
    let now = runs::prove(&ctx.stores, &ctx.workspace, session, claim, sent::<SessionEvidence>(args)?).await?.0;
    Ok(said(now, "Kept as your word, for a person to check.".to_owned()))
}

async fn ask(ctx: &Ctx, args: Value) -> Result<Done, Refusal> {
    let (session, claim) = claimed(ctx, &args)?;
    let report = SessionReport {
        status: Some(SessionStatus::Waiting),
        waiting_for: Some(text(&args, "question").to_owned()),
        choices: args.get("choices").map(|c| sent(c.clone())).transpose()?,
        external_url: None,
    };
    let now = runs::report(&ctx.stores, &ctx.workspace, session, claim, &report).await?.0;
    Ok(said(now, "Asked: call get_answer for the answer.".to_owned()))
}

async fn get_answer(ctx: &Ctx, args: Value) -> Result<Done, Refusal> {
    let (session, claim) = claimed(ctx, &args)?;
    let now = state(&ctx.stores, &ctx.workspace, session, claim).await?.0;
    let Some(answer) = now.answer.clone() else {
        return Ok(said(now, "No answer yet: call again in a while.".to_owned()));
    };
    // As a runner does: saying it runs again takes the answer up.
    let running = SessionReport { status: Some(SessionStatus::Running), ..SessionReport::default() };
    let now = runs::report(&ctx.stores, &ctx.workspace, session, claim, &running).await?.0;
    Ok(Done { text: answer.clone(), data: json!({ "answer": answer, "status": now.status }) })
}

async fn finish(ctx: &Ctx, args: Value) -> Result<Done, Refusal> {
    let (session, claim) = claimed(ctx, &args)?;
    let now = runs::finish(&ctx.stores, &ctx.workspace, session, claim, sent::<SessionEnd>(args)?).await?.0;
    Ok(said(now, "Ended.".to_owned()))
}
