//! Links to what an agent published outside Bento, such as a Vitrine page, with a capture of it (#209); and from a
//! commit to its reasons (#317).

use bento_api::{CiStatus, LinkKind, LinkProvider, LinkUpsert};
use serde_json::{Value, json};

use super::steer::{decided_text, quote};
use super::work::{ISSUE, args, done, required};
use super::{Ctx, Done, Tool, session};
use crate::api::{Refusal, agent_sessions, links, why};

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "link_issue",
            description: "Link a page you published outside Bento, or anything else at a URL, to an issue, with a capture \
                      of it. Upload the capture first, an image of at most 4 MB: POST \
                      /api/v1/workspaces/{workspace}/issues/{issue}/attachments?name=capture.webp, the image as the \
                      body and your API key as `Authorization: Bearer`, the workspace's id from whoami. Then give the \
                      `id` it answers as `attachment`. The same URL again changes the link: what is left out is \
                      cleared but the capture, which only a new attachment replaces. In a session, send its \
                      `session` and `claim` too: the link shows on the session.",
            writes: true,
            input: || {
                required(
                    json!({
                        "issue": { "type": "string", "description": ISSUE },
                        "url": { "type": "string", "description": "http or https." },
                        "title": { "type": "string" },
                        "kind": { "enum": ["page", "merge_request", "issue", "pipeline"], "description": "Left out: page." },
                        "provider": { "enum": ["vitrine", "github", "gitlab", "forgejo", "gitea", "bitbucket", "other"],
                            "description": "Left out: guessed from the URL." },
                        "attachment": { "type": "string", "description": "Id of the capture, uploaded to this issue." },
                        "session": { "type": "string", "description": "The id of the session, from your runner" },
                        "claim": { "type": "string", "description": "The claim of the session, from your runner" },
                    }),
                    &["issue", "url"],
                )
            },
            run: |ctx, args| Box::pin(link_issue(ctx, args)),
        },
        Tool {
            name: "why",
            description: "Why code is there: the issue behind a commit, what was decided on the way and who approved. Ask \
                      before you remove, simplify or rewrite code that looks odd. In the repository, `git blame \
                      --porcelain -L 118,118 -- src/client.rs` starts with the whole id of the commit of line 118; add \
                      `--ignore-revs-file .git-blame-ignore-revs` when there is that file. Send only the ids. Where \
                      `bt` is installed, `bt why src/client.rs:118 --json` does both.",
            writes: false,
            input: || {
                required(
                    json!({ "commits": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 20,
                    "description": "Whole ids of commits." } }),
                    &["commits"],
                )
            },
            run: |ctx, args| Box::pin(why_there(ctx, args)),
        },
    ]
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    commits: Vec<String>,
}

async fn why_there(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Asked { commits } = args(given)?;
    let commits: Vec<_> = commits.iter().map(String::as_str).collect();
    let found = why::why(&ctx.stores, &ctx.workspace, &commits).await?.0;
    let mut text = String::new();
    for why in &found {
        text = format!("{text}{} {}\n{}\nBrought: {}", why.identifier, why.title, why.link.url, why.commits.join(", "));
        text.extend(why.criteria.iter().map(|criterion| format!("\nDone when: {}", criterion.text)));
        for summary in why.sessions.iter().filter_map(|run| run.summary.as_deref()) {
            text = format!("{text}\nAn agent said of its work:\n{}", quote(summary));
        }
        let decided: Vec<_> = why.sessions.iter().flat_map(|run| &run.decisions).map(|made| json!(made)).collect();
        text.push_str(if decided.is_empty() { "\nNo decision was written down." } else { "" });
        text.push_str(&decided_text(&decided));
        text.push_str(if why.approval.is_some() { "\nA person approved it.\n\n" } else { "\n\n" });
    }
    let known = |sha: &str| found.iter().any(|why| why.commits.iter().any(|known| known == sha));
    let unknown: Vec<_> = commits.into_iter().filter(|sha| !known(sha)).collect();
    if !unknown.is_empty() {
        text = format!("{text}Bento does not know why for {}: do not guess a reason.", unknown.join(", "));
    }
    done(text.trim_end().to_owned(), json!({ "why": found, "unknown": unknown }))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Linked {
    issue: String,
    url: String,
    title: Option<String>,
    kind: Option<LinkKind>,
    provider: Option<LinkProvider>,
    attachment: Option<String>,
}

async fn link_issue(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    // A session is the agent's own: its claim says so, as for the other session tools.
    let session = match given.get("session").or_else(|| given.get("claim")) {
        Some(_) => {
            let (session, claim) = session::claimed(ctx, &given)?;
            agent_sessions::state(&ctx.stores, &ctx.workspace, session, claim).await?;
            Some(session.to_string())
        }
        None => None,
    };
    if let Some(given) = given.as_object_mut() {
        given.remove("session");
        given.remove("claim");
    }
    let Linked { issue, url, title, kind, provider, attachment } = args(given)?;
    let sent = LinkUpsert {
        url,
        kind: kind.unwrap_or(LinkKind::Page),
        provider,
        title,
        state: None,
        head: None,
        ci_status: CiStatus::None,
        ci_url: None,
        session,
        attachment,
        commits: Vec::new(),
        commits_partial: false,
        mergeable: None,
        undone: None,
        closes: None,
    };
    let link = links::upsert(&ctx.stores, &ctx.files, &ctx.workspace, &issue, sent).await?.0;
    let capture = if link.attachment.is_some() { ", with its capture" } else { ", without a capture" };
    let on = if link.session.is_some() { " and its session" } else { "" };
    done(format!("Linked {} to {issue}{on}{capture}.", link.url), link)
}
