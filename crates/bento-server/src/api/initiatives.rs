//! Initiatives, goals above projects, and docs, the pages of the workspace (#167). Every member reads initiatives
//! and the docs that belong to no project; a project's docs are read by whoever sees the project. All but the
//! guests change them.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, HttpResponse, delete, get, patch, post};
use bento_api::{
    Doc, DocChange, Initiative, InitiativeChange, InitiativeStatus, NewDoc, NewInitiative, Problem, Progress, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{
    Description, DocId, DocParent, InitiativeDetails, InitiativeId, MemberId, ProjectId, Workspace, WorkspaceId,
};
use chrono::NaiveDate;
use uuid::Uuid;

use super::issues::date;
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal};
use crate::Stores;

const OWNER_INVALID: &str = "The owner must be an active person of the workspace.";
const PARENT_INVALID: &str = "A doc belongs to one project or initiative you see, at most.";
const VERSION_OLD: &str = "The text changed too much since this version: read it again.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Invalid(what) if what == "owner" => Refusal::invalid(OWNER_INVALID),
        StoreError::Invalid(what) if what == "parent" => Refusal::invalid(PARENT_INVALID),
        StoreError::Invalid(what) if what == "version" => Refusal::new(StatusCode::CONFLICT, VERSION_OLD),
        e => Refusal::failed(e),
    }
}

fn may_change(workspace: &Workspace) -> Result<(), Refusal> {
    if workspace.is_guest() { Err(Refusal::new(StatusCode::FORBIDDEN, "Guests only read.")) } else { Ok(()) }
}

fn status(status: InitiativeStatus) -> bento_domain::InitiativeStatus {
    match status {
        InitiativeStatus::Planned => bento_domain::InitiativeStatus::Planned,
        InitiativeStatus::Active => bento_domain::InitiativeStatus::Active,
        InitiativeStatus::Completed => bento_domain::InitiativeStatus::Completed,
        InitiativeStatus::Canceled => bento_domain::InitiativeStatus::Canceled,
    }
}

fn status_of(status: bento_domain::InitiativeStatus) -> InitiativeStatus {
    match status {
        bento_domain::InitiativeStatus::Planned => InitiativeStatus::Planned,
        bento_domain::InitiativeStatus::Active => InitiativeStatus::Active,
        bento_domain::InitiativeStatus::Completed => InitiativeStatus::Completed,
        bento_domain::InitiativeStatus::Canceled => InitiativeStatus::Canceled,
    }
}

fn name(name: &str) -> Result<String, Refusal> {
    let name = name.trim();
    if rules::valid_title(name) { Ok(name.to_owned()) } else { Err(Refusal::invalid(rules::TITLE_INVALID)) }
}

fn text(text: String) -> Result<String, Refusal> {
    if text.contains('\0') { Err(Refusal::invalid("The text holds a character that is not text.")) } else { Ok(text) }
}

fn written(text: Option<String>, version: Option<i64>) -> Result<Option<Description>, Refusal> {
    match (text, version) {
        (Some(text), Some(version)) => Ok(Some(Description { text: self::text(text)?, version })),
        (Some(_), None) => Err(Refusal::invalid("A text goes with the version it was written from.")),
        (None, _) => Ok(None),
    }
}

/// Only `2026-12-31`.
fn day(text: &str) -> Result<NaiveDate, Refusal> {
    let day = if text.len() == 10 { text.parse().ok() } else { None };
    day.ok_or_else(|| Refusal::invalid("A date must look like 2026-12-31."))
}

fn owner(id: &str) -> Result<MemberId, Refusal> {
    Uuid::try_parse(id).map(MemberId).map_err(|_| Refusal::invalid(OWNER_INVALID))
}

fn parsed<T>(id: &str, make: fn(Uuid) -> T) -> Result<T, Refusal> {
    Uuid::try_parse(id).map(make).map_err(|_| Refusal::invalid(PARENT_INVALID))
}

/// The projects they see, for the progress of initiatives and the docs of projects.
async fn projects(stores: &Stores, workspace: &Workspace) -> Result<Vec<bento_domain::Project>, Refusal> {
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| Refusal::failed(&e))?;
    let teams: Vec<_> = teams.into_iter().map(|team| team.id).collect();
    stores.projects.projects(workspace.id, &teams).await.map_err(|e| Refusal::failed(&e))
}

fn initiative_body(initiative: bento_domain::Initiative, seen: &[bento_domain::Project]) -> Initiative {
    let mine: Vec<_> = seen.iter().filter(|p| p.details.initiative == Some(initiative.id)).collect();
    let progress = mine.iter().fold(Progress::default(), |sum, p| Progress {
        issues: sum.issues.saturating_add(p.progress.issues),
        started: sum.started.saturating_add(p.progress.started),
        completed: sum.completed.saturating_add(p.progress.completed),
    });
    let details = initiative.details;
    Initiative {
        id: initiative.id.to_string(),
        name: details.name,
        status: status_of(details.status),
        owner: details.owner.map(|m| m.to_string()),
        target_date: details.target_date.map(|d| d.to_string()),
        creator: initiative.creator.map(|m| m.to_string()),
        projects: mine.iter().map(|p| p.id.to_string()).collect(),
        progress,
        description: None,
        description_version: None,
        created_at: date(initiative.created_at),
        updated_at: date(initiative.updated_at),
    }
}

pub(super) async fn initiative_answer(stores: &Stores, workspace: &Workspace, id: InitiativeId) -> Answer<Initiative> {
    let (initiative, Description { text, version }) =
        stores.initiatives.initiative(workspace.id, id).await.map_err(|e| refusal(&e))?;
    let seen = projects(stores, workspace).await?;
    Ok(Json(Initiative {
        description: Some(text),
        description_version: Some(version),
        ..initiative_body(initiative, &seen)
    }))
}

/// List the initiatives
#[utoipa::path(tag = "initiatives", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "All of them, by name", body = Vec<Initiative>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/initiatives")]
pub async fn read_initiatives(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
) -> Answer<Vec<Initiative>> {
    list_initiatives(&stores, &own_workspace(&req, &stores, *id).await?).await
}

pub(super) async fn list_initiatives(stores: &Stores, workspace: &Workspace) -> Answer<Vec<Initiative>> {
    let list = stores.initiatives.initiatives(workspace.id).await.map_err(|e| refusal(&e))?;
    let seen = projects(stores, workspace).await?;
    Ok(Json(list.into_iter().map(|i| initiative_body(i, &seen)).collect()))
}

/// Create an initiative
#[utoipa::path(tag = "initiatives", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Created, with its description", body = Initiative),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/initiatives")]
pub async fn create_initiative(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    new: Json<NewInitiative>,
) -> Answer<Initiative> {
    create_one(&stores, &own_workspace(&req, &stores, *id).await?, new.into_inner()).await
}

pub(super) async fn create_one(stores: &Stores, workspace: &Workspace, new: NewInitiative) -> Answer<Initiative> {
    may_change(workspace)?;
    let details = InitiativeDetails {
        name: name(&new.name)?,
        status: status(new.status),
        owner: new.owner.as_deref().map(owner).transpose()?,
        target_date: new.target_date.as_deref().map(day).transpose()?,
    };
    let description = text(new.description)?;
    let made = stores
        .initiatives
        .create_initiative(workspace.id, workspace.member, &details, &description)
        .await
        .map_err(|e| refusal(&e))?;
    initiative_answer(stores, workspace, made).await
}

/// Read an initiative
#[utoipa::path(tag = "initiatives", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("initiative" = String, Path, description = "Id of the initiative"),
), responses(
    (status = 200, description = "With its description", body = Initiative),
    (status = 404, description = "No such initiative", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/initiatives/{initiative}")]
pub async fn read_initiative(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, InitiativeId)>,
) -> Answer<Initiative> {
    let (id, initiative) = path.into_inner();
    initiative_answer(&stores, &own_workspace(&req, &stores, id).await?, initiative).await
}

/// Change an initiative
///
/// A new description is merged with what others wrote since `description_version`: the answer has the result.
#[utoipa::path(tag = "initiatives", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("initiative" = String, Path, description = "Id of the initiative"),
), responses(
    (status = 200, description = "Saved", body = Initiative),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "No such initiative", body = Problem),
    (status = 409, description = "The version is too old", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/initiatives/{initiative}")]
pub async fn change_initiative(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, InitiativeId)>,
    body: Json<InitiativeChange>,
) -> Answer<Initiative> {
    let (id, initiative) = path.into_inner();
    change_one(&stores, &own_workspace(&req, &stores, id).await?, initiative, body.into_inner()).await
}

pub(super) async fn change_one(
    stores: &Stores,
    workspace: &Workspace,
    initiative: InitiativeId,
    body: InitiativeChange,
) -> Answer<Initiative> {
    may_change(workspace)?;
    let change = bento_domain::InitiativeChange {
        name: body.name.as_deref().map(name).transpose()?,
        status: body.status.map(status),
        owner: body.owner.as_ref().map(|new| new.as_deref().map(owner).transpose()).transpose()?,
        target_date: body.target_date.as_ref().map(|new| new.as_deref().map(day).transpose()).transpose()?,
        description: written(body.description, body.description_version)?,
    };
    stores
        .initiatives
        .change_initiative(workspace.id, workspace.member, initiative, &change)
        .await
        .map_err(|e| refusal(&e))?;
    initiative_answer(stores, workspace, initiative).await
}

/// Delete an initiative
///
/// Its projects and docs stay, in no initiative.
#[utoipa::path(tag = "initiatives", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("initiative" = String, Path, description = "Id of the initiative"),
), responses(
    (status = 204, description = "Deleted"),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "No such initiative", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/initiatives/{initiative}")]
pub async fn delete_initiative(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, InitiativeId)>,
) -> Result<HttpResponse, Refusal> {
    let (id, initiative) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    may_change(&workspace)?;
    stores.initiatives.delete_initiative(workspace.id, workspace.member, initiative).await.map_err(|e| refusal(&e))?;
    Ok(HttpResponse::NoContent().finish())
}

fn doc_body(doc: bento_domain::Doc) -> Doc {
    let (project, initiative) = match doc.parent {
        DocParent::Workspace => (None, None),
        DocParent::Project(project) => (Some(project.to_string()), None),
        DocParent::Initiative(initiative) => (None, Some(initiative.to_string())),
    };
    Doc {
        id: doc.id.to_string(),
        title: doc.title,
        project,
        initiative,
        creator: doc.creator.map(|m| m.to_string()),
        content: None,
        content_version: None,
        created_at: date(doc.created_at),
        updated_at: date(doc.updated_at),
    }
}

/// Whether they see a doc that belongs to this: a project only if they see it.
pub(super) fn sees(parent: DocParent, seen: &[bento_domain::Project]) -> bool {
    match parent {
        DocParent::Project(project) => seen.iter().any(|p| p.id == project),
        DocParent::Workspace | DocParent::Initiative(_) => true,
    }
}

/// A doc they see; any other is a plain 404.
pub(super) async fn visible_doc(
    stores: &Stores,
    workspace: &Workspace,
    id: DocId,
) -> Result<(bento_domain::Doc, Description), Refusal> {
    let (doc, content) = stores.docs.doc(workspace.id, id).await.map_err(|e| refusal(&e))?;
    if sees(doc.parent, &projects(stores, workspace).await?) { Ok((doc, content)) } else { Err(not_found()) }
}

pub(super) async fn doc_answer(stores: &Stores, workspace: &Workspace, id: DocId) -> Answer<Doc> {
    let (doc, Description { text, version }) = visible_doc(stores, workspace, id).await?;
    Ok(Json(Doc { content: Some(text), content_version: Some(version), ..doc_body(doc) }))
}

/// A project they see, or an initiative; not both.
async fn parent(
    stores: &Stores,
    workspace: &Workspace,
    project: Option<&str>,
    initiative: Option<&str>,
) -> Result<DocParent, Refusal> {
    match (project, initiative) {
        (Some(_), Some(_)) => Err(Refusal::invalid(PARENT_INVALID)),
        (Some(project), None) => {
            let project = parsed(project, ProjectId)?;
            let parent = DocParent::Project(project);
            if sees(parent, &projects(stores, workspace).await?) {
                Ok(parent)
            } else {
                Err(Refusal::invalid(PARENT_INVALID))
            }
        }
        (None, Some(initiative)) => Ok(DocParent::Initiative(parsed(initiative, InitiativeId)?)),
        (None, None) => Ok(DocParent::Workspace),
    }
}

/// List the docs
#[utoipa::path(tag = "docs", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Those they see, the last changed first, without their text", body = Vec<Doc>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/docs")]
pub async fn read_docs(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Doc>> {
    list_docs(&stores, &own_workspace(&req, &stores, *id).await?).await
}

pub(super) async fn list_docs(stores: &Stores, workspace: &Workspace) -> Answer<Vec<Doc>> {
    let seen = projects(stores, workspace).await?;
    let list = stores.docs.docs(workspace.id).await.map_err(|e| refusal(&e))?;
    Ok(Json(list.into_iter().filter(|doc| sees(doc.parent, &seen)).map(doc_body).collect()))
}

/// Create a doc
#[utoipa::path(tag = "docs", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Created, with its text", body = Doc),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/docs")]
pub async fn create_doc(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    new: Json<NewDoc>,
) -> Answer<Doc> {
    new_doc(&stores, &own_workspace(&req, &stores, *id).await?, new.into_inner()).await
}

pub(super) async fn new_doc(stores: &Stores, workspace: &Workspace, new: NewDoc) -> Answer<Doc> {
    may_change(workspace)?;
    let title = name(&new.title)?;
    let parent = parent(stores, workspace, new.project.as_deref(), new.initiative.as_deref()).await?;
    let content = text(new.content)?;
    let made = stores
        .docs
        .create_doc(workspace.id, workspace.member, &title, parent, &content)
        .await
        .map_err(|e| refusal(&e))?;
    doc_answer(stores, workspace, made).await
}

/// Read a doc
#[utoipa::path(tag = "docs", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("doc" = String, Path, description = "Id of the doc"),
), responses(
    (status = 200, description = "With its text", body = Doc),
    (status = 404, description = "No such doc, or of a project they do not see", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/docs/{doc}")]
pub async fn read_doc(req: HttpRequest, stores: Data<Stores>, path: Path<(WorkspaceId, DocId)>) -> Answer<Doc> {
    let (id, doc) = path.into_inner();
    doc_answer(&stores, &own_workspace(&req, &stores, id).await?, doc).await
}

/// Change a doc
///
/// A new text is merged with what others wrote since `content_version`: the answer has the result.
#[utoipa::path(tag = "docs", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("doc" = String, Path, description = "Id of the doc"),
), responses(
    (status = 200, description = "Saved", body = Doc),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "No such doc", body = Problem),
    (status = 409, description = "The version is too old", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/docs/{doc}")]
pub async fn change_doc(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, DocId)>,
    body: Json<DocChange>,
) -> Answer<Doc> {
    let (id, doc) = path.into_inner();
    change_a_doc(&stores, &own_workspace(&req, &stores, id).await?, doc, body.into_inner()).await
}

pub(super) async fn change_a_doc(stores: &Stores, workspace: &Workspace, doc: DocId, body: DocChange) -> Answer<Doc> {
    let (old, _) = visible_doc(stores, workspace, doc).await?;
    may_change(workspace)?;
    let new_parent = match (&body.project, &body.initiative) {
        (None, None) => None,
        (project, initiative) => {
            let (old_project, old_initiative) = match old.parent {
                DocParent::Workspace => (None, None),
                DocParent::Project(p) => (Some(p.to_string()), None),
                DocParent::Initiative(i) => (None, Some(i.to_string())),
            };
            // One given takes the other out unless it is given too.
            let project = project.clone().unwrap_or(if initiative.is_some() { None } else { old_project });
            let initiative = initiative.clone().unwrap_or(if body.project.is_some() { None } else { old_initiative });
            Some(parent(stores, workspace, project.as_deref(), initiative.as_deref()).await?)
        }
    };
    let change = bento_domain::DocChange {
        title: body.title.as_deref().map(name).transpose()?,
        parent: new_parent,
        content: written(body.content, body.content_version)?,
    };
    stores.docs.change_doc(workspace.id, workspace.member, doc, &change).await.map_err(|e| refusal(&e))?;
    doc_answer(stores, workspace, doc).await
}

/// Delete a doc
#[utoipa::path(tag = "docs", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("doc" = String, Path, description = "Id of the doc"),
), responses(
    (status = 204, description = "Deleted"),
    (status = 403, description = "A guest", body = Problem),
    (status = 404, description = "No such doc", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/docs/{doc}")]
pub async fn delete_doc(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, DocId)>,
) -> Result<HttpResponse, Refusal> {
    let (id, doc) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    visible_doc(&stores, &workspace, doc).await?;
    may_change(&workspace)?;
    stores.docs.delete_doc(workspace.id, workspace.member, doc).await.map_err(|e| refusal(&e))?;
    Ok(HttpResponse::NoContent().finish())
}
