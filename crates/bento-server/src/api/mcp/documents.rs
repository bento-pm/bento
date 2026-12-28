//! Descriptions of issues, projects and initiatives, and the text of docs, as Markdown. A new text is merged as a Yrs update from the version it was
//! written from, as over REST, so people writing live see it arrive and keep what they typed (ADR-0005).

use bento_api::{DocChange, InitiativeChange, IssueChange, NewDoc, ProjectChange};
use bento_domain::{Description, DocId, InitiativeId, ProjectId};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::work::{args, done, required};
use super::{Ctx, Done, Tool};
use crate::api::live::{DOC, INITIATIVE, PROJECT};
use crate::api::teams::not_found;
use crate::api::{Refusal, initiatives, issues, projects};

const DOCUMENT: &str = "An issue's identifier (ENG-42) or id, for its description; `project:<id>` or \
                        `initiative:<id>` for theirs; `doc:<id>` for the text of a doc.";

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "get_document",
            description: "Read the description of an issue, a project or an initiative, or a doc, in Markdown, with \
                          its version.",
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
        Tool {
            name: "create_doc",
            description: "Write a new doc: of the whole workspace, or of one project or one initiative.",
            writes: true,
            input: || {
                required(
                    json!({
                        "title": { "type": "string" },
                        "markdown": { "type": "string", "description": "Its text." },
                        "project": { "type": "string", "description": "Id of a project. Not with `initiative`." },
                        "initiative": { "type": "string", "description": "Id of an initiative." },
                    }),
                    &["title"],
                )
            },
            run: |ctx, args| Box::pin(create_doc(ctx, args)),
        },
    ]
}

enum Of {
    Issue(String),
    Project(ProjectId),
    Initiative(InitiativeId),
    Doc(DocId),
}

fn of(name: &str) -> Result<Of, Refusal> {
    let id = |id: &str| Uuid::try_parse(id).map_err(|_| not_found());
    if let Some(project) = name.strip_prefix(PROJECT) {
        Ok(Of::Project(ProjectId(id(project)?)))
    } else if let Some(initiative) = name.strip_prefix(INITIATIVE) {
        Ok(Of::Initiative(InitiativeId(id(initiative)?)))
    } else if let Some(doc) = name.strip_prefix(DOC) {
        Ok(Of::Doc(DocId(id(doc)?)))
    } else {
        Ok(Of::Issue(name.to_owned()))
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
        Of::Initiative(id) => {
            let initiative = initiatives::initiative_answer(stores, workspace, id).await?.0;
            let (text, version) = (initiative.description.unwrap_or_default(), initiative.description_version);
            (format!("{INITIATIVE}{id}"), Description { text, version: version.unwrap_or_default() })
        }
        Of::Doc(id) => (format!("{DOC}{id}"), initiatives::visible_doc(stores, workspace, id).await?.1),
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
            let issue = issues::change(stores, workspace, &name, (change, false)).await?.0;
            document_done(issue.identifier, issue.description, issue.description_version)
        }
        Of::Project(id) => {
            let change = ProjectChange { description, description_version, ..ProjectChange::default() };
            let project = projects::change(stores, workspace, id, change).await?.0;
            document_done(format!("{PROJECT}{id}"), project.description, project.description_version)
        }
        Of::Initiative(id) => {
            let change = InitiativeChange { description, description_version, ..InitiativeChange::default() };
            let initiative = initiatives::change_one(stores, workspace, id, change).await?.0;
            document_done(format!("{INITIATIVE}{id}"), initiative.description, initiative.description_version)
        }
        Of::Doc(id) => {
            let change =
                DocChange { content: description, content_version: description_version, ..DocChange::default() };
            let doc = initiatives::change_a_doc(stores, workspace, id, change).await?.0;
            document_done(format!("{DOC}{id}"), doc.content, doc.content_version)
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NewOne {
    title: String,
    #[serde(default)]
    markdown: String,
    project: Option<String>,
    initiative: Option<String>,
}

async fn create_doc(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let NewOne { title, markdown, project, initiative } = args(given)?;
    let new = NewDoc { title, project, initiative, content: markdown };
    let doc = initiatives::new_doc(&ctx.stores, &ctx.workspace, new).await?.0;
    document_done(format!("{DOC}{}", doc.id), doc.content, doc.content_version)
}
