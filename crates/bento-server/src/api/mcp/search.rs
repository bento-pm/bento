//! The search over the whole workspace, as a tool.

use bento_api::{SearchKind, SearchPage, SearchResult};
use serde_json::{Value, json};
use uuid::Uuid;

use super::work::{args, done, lines, required};
use super::{Ctx, Done, Tool};
use crate::api::live::{DOC, INITIATIVE, PROJECT};
use crate::api::{Refusal, search};

pub fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "search",
        description: "Find issues, projects, docs and initiatives by their words, the best match first, 50 at a time. \
                      get_document reads the text of each by the name given here. To filter issues by state, \
                      assignee and so on, use search_issues.",
        writes: false,
        input: || {
            required(
                json!({
                    "text": { "type": "string", "description": "Words, in any order, or the identifier of an issue." },
                    "before": { "type": "string", "description": "The `next` of the page before." },
                }),
                &["text"],
            )
        },
        run: |ctx, args| Box::pin(everything(ctx, args)),
    }]
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Given {
    text: String,
    before: Option<Uuid>,
}

/// What it is, its title, and the name the other tools know it by.
fn line(found: &SearchResult) -> String {
    let SearchResult { id, title, .. } = found;
    match found.kind {
        SearchKind::Issue => {
            let state = found.state.as_ref().map(|state| state.name.as_str()).unwrap_or_default();
            format!("- issue {}: {title} [{state}]", found.identifier.as_deref().unwrap_or(id))
        }
        SearchKind::Project => format!("- {PROJECT}{id}: {title}"),
        SearchKind::Doc => format!("- {DOC}{id}: {title}"),
        SearchKind::Initiative => format!("- {INITIATIVE}{id}: {title}"),
    }
}

async fn everything(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Given { text, before } = args(given)?;
    let SearchPage { results, next } = search::everything(&ctx.stores, &ctx.workspace, &text, before).await?.0;
    let more = next.as_ref().map(|next| format!("More: search again with before {next}."));
    let text = lines(format!("{} results.", results.len()), results.iter().map(line).chain(more));
    done(text, SearchPage { results, next })
}
