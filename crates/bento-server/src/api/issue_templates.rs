//! Templates of issues (ADR-0053). Whoever sees a team reads its templates, and everyone those of the workspace; the
//! members of the team and the admins, but guests, change the first, and the admins the others.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, delete, get, patch, post, put};
use bento_api::{DefaultTemplate, NamedTemplate, NamedTemplateChange, NewIssue, NewNamedTemplate, Priority, Problem};
use bento_domain::ports::StoreError;
use bento_domain::{IssueTemplateId, MemberId, TeamId, Workspace, WorkspaceId};
use uuid::Uuid;

use super::recurring_tasks::{name, template, template_body};
use super::teams::{may_change, not_found, own_workspace, seen};
use super::{Answer, Refusal};
use crate::Stores;

const TEMPLATE_INVALID: &str = "This template is not one of the issue's team, nor of the workspace.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Invalid(what) if what == "template" => Refusal::invalid(TEMPLATE_INVALID),
        StoreError::Invalid(what) if what == "assignee" => {
            Refusal::invalid("The assignee is not a member of this team, or of the workspace for a shared template.")
        }
        StoreError::Invalid(what) if what == "labels" => Refusal::invalid(
            "A label is not shared nor one of this team's, or two are of the same group. \
             A template of the workspace only takes shared labels.",
        ),
        e => Refusal::failed(e),
    }
}

fn body(saved: bento_domain::NamedTemplate) -> NamedTemplate {
    NamedTemplate {
        id: saved.id.to_string(),
        team: saved.team.map(|team| team.to_string()),
        name: saved.name,
        template: template_body(saved.template),
        default_for: saved.default_for.iter().map(ToString::to_string).collect(),
    }
}

/// Those they see.
async fn all(stores: &Stores, workspace: &Workspace) -> Result<Vec<bento_domain::NamedTemplate>, Refusal> {
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| refusal(&e))?;
    let teams: Vec<TeamId> = teams.iter().map(|team| team.id).collect();
    stores.templates.issue_templates(workspace.id, &teams).await.map_err(|e| refusal(&e))
}

async fn list(stores: &Stores, workspace: &Workspace) -> Answer<Vec<NamedTemplate>> {
    Ok(Json(all(stores, workspace).await?.into_iter().map(body).collect()))
}

/// One they see: any other is a plain 404.
async fn find(
    stores: &Stores,
    workspace: &Workspace,
    id: IssueTemplateId,
) -> Result<bento_domain::NamedTemplate, Refusal> {
    all(stores, workspace).await?.into_iter().find(|saved| saved.id == id).ok_or_else(not_found)
}

async fn writable(stores: &Stores, workspace: &Workspace, team: Option<TeamId>) -> Result<(), Refusal> {
    let Some(team) = team else {
        let refused = "Only the admins of the workspace manage its templates.";
        return if workspace.is_admin() { Ok(()) } else { Err(Refusal::new(StatusCode::FORBIDDEN, refused)) };
    };
    may_change(workspace, &seen(stores, workspace, team).await?)?;
    if workspace.is_guest() {
        return Err(Refusal::new(StatusCode::FORBIDDEN, "Guests cannot change templates."));
    }
    Ok(())
}

/// `new` with what its template says where it says nothing itself. Someone outside the team, who files a request,
/// assigns nobody; nor does a template of the workspace that names someone who is not in this team.
pub(super) async fn fill(
    stores: &Stores,
    workspace: &Workspace,
    team: &bento_domain::Team,
    mut new: NewIssue,
) -> Result<NewIssue, Refusal> {
    let Some(asked) = new.template.take() else { return Ok(new) };
    let invalid = || Refusal::invalid(TEMPLATE_INVALID);
    let asked = Uuid::try_parse(&asked).map(IssueTemplateId).map_err(|_| invalid())?;
    let found = all(stores, workspace).await?.into_iter().find(|saved| saved.id == asked);
    let found = found.filter(|saved| saved.team.is_none_or(|of| of == team.id)).ok_or_else(invalid)?;
    if let Some(assignee) = found.template.assignee.filter(|_| new.assignee.is_none() && team.joined) {
        let people = stores.teams.people(workspace.id, team.id).await.map_err(|e| refusal(&e))?;
        let joined = |id: MemberId| people.iter().any(|person| person.id == id && person.joined);
        new.assignee = Some(assignee).filter(|id| joined(*id)).map(|id| id.to_string());
    }
    let from = template_body(found.template);
    if new.title.trim().is_empty() {
        new.title = from.title;
    }
    if new.description.trim().is_empty() {
        new.description = from.description;
    }
    if new.priority == Priority::None {
        new.priority = from.priority;
    }
    if new.labels.is_empty() {
        new.labels = from.labels;
    }
    if new.criteria.is_empty() {
        new.criteria = from.criteria;
    }
    Ok(new)
}

/// List the templates of issues
#[utoipa::path(tag = "issue-templates", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Those of the workspace and of the teams one sees, by name", body = Vec<NamedTemplate>),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issue-templates")]
pub async fn read_issue_templates(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
) -> Answer<Vec<NamedTemplate>> {
    list(&stores, &own_workspace(&req, &stores, *id).await?).await
}

/// Create a template of issues
///
/// To create an issue from it, give its id as the `template` of the new issue.
#[utoipa::path(tag = "issue-templates", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Created", body = NamedTemplate),
    (status = 403, description = "Not a member of the team, nor an admin, or a guest; not an admin for one of the workspace", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[post("/api/v1/workspaces/{id}/issue-templates")]
pub async fn create_issue_template(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    sent: Json<NewNamedTemplate>,
) -> Answer<NamedTemplate> {
    let workspace = own_workspace(&req, &stores, *id).await?;
    let sent = sent.into_inner();
    let team =
        sent.team.as_deref().map(|team| Uuid::try_parse(team).map(TeamId).map_err(|_| not_found())).transpose()?;
    writable(&stores, &workspace, team).await?;
    let made = stores
        .templates
        .create_issue_template(workspace.id, workspace.member, team, &name(&sent.name)?, &template(sent.template)?)
        .await
        .map_err(|e| refusal(&e))?;
    Ok(Json(body(find(&stores, &workspace, made).await?)))
}

/// Change a template of issues
///
/// The issues made from it stay as they are.
#[utoipa::path(tag = "issue-templates", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("template" = String, Path, description = "Id of the template"),
), responses(
    (status = 200, description = "Saved", body = NamedTemplate),
    (status = 403, description = "Not a member of its team, nor an admin, or a guest; not an admin for one of the workspace", body = Problem),
    (status = 404, description = "No such template", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[patch("/api/v1/workspaces/{id}/issue-templates/{template}")]
pub async fn change_issue_template(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, IssueTemplateId)>,
    sent: Json<NamedTemplateChange>,
) -> Answer<NamedTemplate> {
    let (workspace, id) = path.into_inner();
    let workspace = own_workspace(&req, &stores, workspace).await?;
    let old = find(&stores, &workspace, id).await?;
    writable(&stores, &workspace, old.team).await?;
    let sent = sent.into_inner();
    let name = sent.name.as_deref().map(name).transpose()?.unwrap_or(old.name);
    let template = sent.template.map(template).transpose()?.unwrap_or(old.template);
    stores
        .templates
        .change_issue_template(workspace.id, workspace.member, id, &name, &template)
        .await
        .map_err(|e| refusal(&e))?;
    Ok(Json(body(find(&stores, &workspace, id).await?)))
}

/// Delete a template of issues
///
/// The issues made from it stay. A team that started from it starts from an empty issue.
#[utoipa::path(tag = "issue-templates", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("template" = String, Path, description = "Id of the template"),
), responses(
    (status = 200, description = "Deleted: the templates left", body = Vec<NamedTemplate>),
    (status = 403, description = "Not a member of its team, nor an admin, or a guest; not an admin for one of the workspace", body = Problem),
    (status = 404, description = "No such template", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[delete("/api/v1/workspaces/{id}/issue-templates/{template}")]
pub async fn delete_issue_template(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, IssueTemplateId)>,
) -> Answer<Vec<NamedTemplate>> {
    let (workspace, id) = path.into_inner();
    let workspace = own_workspace(&req, &stores, workspace).await?;
    let old = find(&stores, &workspace, id).await?;
    writable(&stores, &workspace, old.team).await?;
    stores.templates.delete_issue_template(workspace.id, workspace.member, id).await.map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}

/// Choose the template new issues of a team start from
///
/// The app fills its form with it. An issue the API creates takes a template only when it names one.
#[utoipa::path(tag = "issue-templates", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("team" = String, Path, description = "Id of the team"),
), responses(
    (status = 200, description = "Saved: the templates one sees", body = Vec<NamedTemplate>),
    (status = 403, description = "Not a member of the team, nor an admin, or a guest", body = Problem),
    (status = 404, description = "No such team", body = Problem),
    (status = 422, description = "The template is not one of the team nor of the workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[put("/api/v1/workspaces/{id}/teams/{team}/default-template")]
pub async fn set_default_template(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, TeamId)>,
    sent: Json<DefaultTemplate>,
) -> Answer<Vec<NamedTemplate>> {
    let (workspace, team) = path.into_inner();
    let workspace = own_workspace(&req, &stores, workspace).await?;
    writable(&stores, &workspace, Some(team)).await?;
    let id = |id: &str| Uuid::try_parse(id).map(IssueTemplateId).map_err(|_| Refusal::invalid(TEMPLATE_INVALID));
    let template = sent.template.as_deref().map(id).transpose()?;
    stores
        .templates
        .set_default_template(workspace.id, workspace.member, team, template)
        .await
        .map_err(|e| refusal(&e))?;
    list(&stores, &workspace).await
}
