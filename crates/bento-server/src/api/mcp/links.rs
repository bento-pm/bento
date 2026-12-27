//! Links to what an agent published outside Bento, such as a Vitrine page, with a capture of it (#209).

use bento_api::{CiStatus, LinkKind, LinkProvider, LinkUpsert};
use serde_json::{Value, json};

use super::work::{ISSUE, args, done, required};
use super::{Ctx, Done, Tool, session};
use crate::api::{Refusal, agent_sessions, links};

pub fn tools() -> Vec<Tool> {
    vec![Tool {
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
                    "provider": { "enum": ["vitrine", "github", "gitlab", "forgejo", "other"],
                        "description": "Left out: guessed from the URL." },
                    "attachment": { "type": "string", "description": "Id of the capture, uploaded to this issue." },
                    "session": { "type": "string", "description": "The id of the session, from your runner" },
                    "claim": { "type": "string", "description": "The claim of the session, from your runner" },
                }),
                &["issue", "url"],
            )
        },
        run: |ctx, args| Box::pin(link_issue(ctx, args)),
    }]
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
    };
    let link = links::upsert(&ctx.stores, &ctx.files, &ctx.workspace, &issue, sent).await?.0;
    let capture = if link.attachment.is_some() { ", with its capture" } else { ", without a capture" };
    let on = if link.session.is_some() { " and its session" } else { "" };
    done(format!("Linked {} to {issue}{on}{capture}.", link.url), link)
}
