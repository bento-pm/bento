//! Descriptions of issues and projects as Markdown. A new text is merged as a Yrs update from the version it was
//! written from, as over REST, so people writing live see it arrive and keep what they typed (ADR-0005).

use bento_api::{IssueChange, ProjectChange};
use bento_domain::{Description, ProjectId};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::work::{args, done, required};
use super::{Ctx, Done, Tool};
use crate::api::live::PROJECT;
use crate::api::teams::not_found;
use crate::api::{Refusal, issues, projects};

const DOCUMENT: &str = "An issue's identifier (ENG-42) or id, for its description; `project:<id>` for a project's.";

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "get_document",
            description: "Read the description of an issue or a project, in Markdown, with its version.",
            writes: false,
            input: || required(json!({ "document": { "type": "string", "description": DOCUMENT } }), &["document"]),
            run: |ctx, args| Box::pin(get_document(ctx, args)),
        },
        Tool {
            name: "edit_document",
            description: "Write the whole new Markdown of a description. It is merged with what others wrote since \
                          the version it was read at: only the paragraphs it changes are rewritten.",
            writes: true,
            input: || {
                required(
                    json!({
                        "document": { "type": "string", "description": DOCUMENT },
                        "markdown": { "type": "string", "description": "The whole text." },
                        "version": { "type": "integer", "description": "The `version` get_document gave." },
                    }),
                    &["document", "markdown", "version"],
                )
            },
            run: |ctx, args| Box::pin(edit_document(ctx, args)),
        },
    ]
}

enum Of {
    Issue(String),
    Project(ProjectId),
}

fn of(name: &str) -> Result<Of, Refusal> {
    match name.strip_prefix(PROJECT) {
        Some(id) => Uuid::try_parse(id).map(|id| Of::Project(ProjectId(id))).map_err(|_| not_found()),
        None => Ok(Of::Issue(name.to_owned())),
    }
}

#[derive(Serialize)]
struct Document {
    document: String,
    markdown: String,
    version: i64,
}

fn document_done(document: String, markdown: Option<String>, version: Option<i64>) -> Result<Done, Refusal> {
    let (markdown, version) = (markdown.unwrap_or_default(), version.unwrap_or_default());
    let text = format!("{document}, version {version}:\n{markdown}");
    done(text, Document { document, markdown, version })
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    document: String,
}

async fn get_document(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Named { document } = args(given)?;
    let (stores, workspace) = (&ctx.stores, &ctx.workspace);
    let (name, Description { text, version }) = match of(&document)? {
        Of::Issue(name) => {
            let (issue, description, _) = issues::find(stores, workspace, &name).await?;
            (issue.identifier(), description)
        }
        Of::Project(id) => (format!("{PROJECT}{id}"), projects::visible(stores, workspace, id).await?.1),
    };
    document_done(name, Some(text), Some(version))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Edited {
    document: String,
    markdown: String,
    version: i64,
}

async fn edit_document(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Edited { document, markdown, version } = args(given)?;
    let (stores, workspace) = (&ctx.stores, &ctx.workspace);
    let (description, description_version) = (Some(markdown), Some(version));
    match of(&document)? {
        Of::Issue(name) => {
            let change = IssueChange { description, description_version, ..IssueChange::default() };
            let issue = issues::change(stores, workspace, &name, change).await?.0;
            document_done(issue.identifier, issue.description, issue.description_version)
        }
        Of::Project(id) => {
            let change = ProjectChange { description, description_version, ..ProjectChange::default() };
            let project = projects::change(stores, workspace, id, change).await?.0;
            document_done(format!("{PROJECT}{id}"), project.description, project.description_version)
        }
    }
}
