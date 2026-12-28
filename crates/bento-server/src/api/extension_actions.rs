//! Where the extensions of a workspace show (#286): of the actions in their manifests, those that apply to an object,
//! with their URL filled in. The client only draws them.

use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, get};
use bento_api::{ActionTarget, ActionWhen, ExtensionAction, LaunchMode, ObjectAction, Problem};
use bento_domain::ports::StoreError;
use bento_domain::{MemberId, ProjectId, ProjectStatus, SessionStatus, StateCategory, Workspace, WorkspaceId};

use super::agents::mode;
use super::issues::find;
use super::projects::visible;
use super::teams::own_workspace;
use super::{Answer, Refusal};
use crate::Stores;

/// The values an action of each kind of object may have in its URL. Only what names the object: a title would hand the
/// extension what no one allowed it to read.
fn names(on: ActionTarget) -> &'static [&'static str] {
    match on {
        ActionTarget::Issue => &["workspace.id", "issue.id", "issue.identifier"],
        ActionTarget::AgentSession => &["workspace.id", "issue.id", "issue.identifier", "session.id"],
        ActionTarget::Project => &["workspace.id", "project.id"],
    }
}

/// `None`: it has a value that is not known.
fn fill(url: &str, value: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut parts = url.split('{');
    let mut filled = parts.next()?.to_owned();
    for part in parts {
        let (name, rest) = part.split_once('}')?;
        for byte in value(name)?.bytes() {
            match byte {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => filled.push(char::from(byte)),
                _ => filled.push_str(&format!("%{byte:02X}")),
            }
        }
        filled.push_str(rest);
    }
    Some(filled)
}

/// Why an action would never show, or open nothing, or `None`.
pub(super) fn problem(action: &ExtensionAction) -> Option<&'static str> {
    let ActionWhen { started_by, mode, runs_on, state, label } = &action.when;
    let known = |name: &str| names(action.on).contains(&name).then(String::new);
    if fill(&action.url, known).is_none() {
        return Some("The address of an action has a {value} that this version of Bento does not know.");
    }
    let of_a_session = started_by.is_some() || mode.is_some() || runs_on.is_some();
    let state_known = |state: &String| match action.on {
        ActionTarget::Issue => StateCategory::parse(state).is_some(),
        ActionTarget::AgentSession => SessionStatus::parse(state).is_some(),
        ActionTarget::Project => ProjectStatus::parse(state).is_some(),
    };
    if (of_a_session && action.on != ActionTarget::AgentSession)
        || (label.is_some() && action.on != ActionTarget::Issue)
        || !state.as_ref().is_none_or(state_known)
    {
        return Some("An action is shown when something holds that its object never has.");
    }
    None
}

/// What the filters of an action look at. What an object does not have holds for none.
#[derive(Default)]
struct Object {
    on: Option<ActionTarget>,
    id: String,
    issue: Option<(String, String)>,
    state: Option<&'static str>,
    labels: Vec<String>,
    started_by: Option<MemberId>,
    mode: Option<LaunchMode>,
    runs_on: Vec<String>,
}

impl Object {
    fn shows(&self, action: &ExtensionAction, me: MemberId) -> bool {
        let ActionWhen { started_by, mode, runs_on, state, label } = &action.when;
        self.on == Some(action.on)
            && (started_by.is_none() || self.started_by == Some(me))
            && (mode.is_none() || *mode == self.mode)
            && runs_on.as_ref().is_none_or(|one| self.runs_on.contains(one))
            && state.as_ref().is_none_or(|state| self.state == Some(state.as_str()))
            && label.as_ref().is_none_or(|label| self.labels.contains(&label.to_lowercase()))
    }

    fn value(&self, name: &str, workspace: WorkspaceId) -> Option<String> {
        let issue = self.issue.as_ref();
        match name {
            "workspace.id" => Some(workspace.to_string()),
            "issue.id" => issue.map(|(id, _)| id.clone()),
            "issue.identifier" => issue.map(|(_, identifier)| identifier.clone()),
            "session.id" if self.on == Some(ActionTarget::AgentSession) => Some(self.id.clone()),
            "project.id" if self.on == Some(ActionTarget::Project) => Some(self.id.clone()),
            _ => None,
        }
    }
}

type Actions = Vec<(String, ExtensionAction)>;

/// The actions on one of these, with the name of their extension.
async fn actions(stores: &Stores, id: WorkspaceId, on: &[ActionTarget]) -> Result<Actions, Refusal> {
    let mut found = Vec::new();
    for extension in stores.extensions.extensions(id).await.map_err(|e| Refusal::failed(&e))? {
        let manifest = extension.manifest;
        let list: Vec<ExtensionAction> =
            serde_json::from_value(manifest.actions).map_err(|e| Refusal::failed(&StoreError::backend(e)))?;
        found.extend(list.into_iter().filter(|a| on.contains(&a.on)).map(|a| (manifest.name.clone(), a)));
    }
    Ok(found)
}

fn shown(actions: &Actions, objects: &[Object], workspace: &Workspace) -> Vec<ObjectAction> {
    let one = |object: &Object, (extension, action): &(String, ExtensionAction)| {
        let url = fill(&action.url, |name| object.value(name, workspace.id))?;
        Some(ObjectAction {
            extension: extension.clone(),
            on: action.on,
            object: object.id.clone(),
            label: action.label.clone(),
            url,
            open: action.open,
        })
    };
    let of = |object| {
        actions
            .iter()
            .filter(move |(_, a)| Object::shows(object, a, workspace.member))
            .filter_map(move |a| one(object, a))
    };
    objects.iter().flat_map(of).collect()
}

/// List the extension actions of an issue
///
/// Those that show on it and on its agent sessions for the caller, with their URL filled in. A client opens it in a
/// tab, or in its dock if it has one and `open` asks for it.
#[utoipa::path(tag = "extensions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "By object, then by extension", body = Vec<ObjectAction>),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/extension-actions")]
pub async fn read_issue_actions(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<Vec<ObjectAction>> {
    let (id, name) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (issue, ..) = find(&stores, &workspace, &name).await?;
    let actions = actions(&stores, id, &[ActionTarget::Issue, ActionTarget::AgentSession]).await?;
    // Most workspaces have none: nothing more to read.
    if actions.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let failed = |e: StoreError| Refusal::failed(&e);
    let named = Some((issue.id.to_string(), issue.identifier()));
    let states = stores.teams.states(id, issue.team).await.map_err(failed)?;
    let (_, labels) = stores.labels.labels(id, &[issue.team]).await.map_err(failed)?;
    let mut objects = vec![Object {
        on: Some(ActionTarget::Issue),
        id: issue.id.to_string(),
        issue: named.clone(),
        state: states.iter().find(|state| state.id == issue.state).map(|state| state.category.as_str()),
        labels: labels
            .iter()
            .filter(|label| issue.labels.contains(&label.id))
            .map(|label| label.details.name.to_lowercase())
            .collect(),
        ..Object::default()
    }];
    if actions.iter().any(|(_, action)| action.on == ActionTarget::AgentSession) {
        let agents = stores.agents.agents(id, workspace.member).await.map_err(failed)?;
        let sessions = stores.sessions.sessions(id, issue.id).await.map_err(failed)?;
        objects.extend(sessions.into_iter().map(|session| Object {
            on: Some(ActionTarget::AgentSession),
            id: session.id.to_string(),
            issue: named.clone(),
            state: Some(session.status.as_str()),
            started_by: session.started_by,
            mode: agents.iter().find(|agent| agent.id == session.agent).map(|agent| mode(agent.mode)),
            runs_on: session.runs_on,
            ..Object::default()
        }));
    }
    Ok(Json(shown(&actions, &objects, &workspace)))
}

/// List the extension actions of a project
///
/// Those that show on it for the caller, with their URL filled in.
#[utoipa::path(tag = "extensions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("project" = String, Path, description = "Id of the project"),
), responses(
    (status = 200, description = "By extension", body = Vec<ObjectAction>),
    (status = 404, description = "No such project", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/projects/{project}/extension-actions")]
pub async fn read_project_actions(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ProjectId)>,
) -> Answer<Vec<ObjectAction>> {
    let (id, project) = path.into_inner();
    let workspace = own_workspace(&req, &stores, id).await?;
    let (project, ..) = visible(&stores, &workspace, project).await?;
    let object = Object {
        on: Some(ActionTarget::Project),
        id: project.id.to_string(),
        state: Some(project.details.status.as_str()),
        ..Object::default()
    };
    Ok(Json(shown(&actions(&stores, id, &[ActionTarget::Project]).await?, &[object], &workspace)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_fills_an_address_is_encoded() {
        let value = |name: &str| (name == "a").then(|| "é/?&#../ x".to_owned());
        assert_eq!(fill("https://x/{a}?q={a}#", value).unwrap(), {
            let one = "%C3%A9%2F%3F%26%23..%2F%20x";
            format!("https://x/{one}?q={one}#")
        });
        for bad in ["https://x/{b}", "https://x/{a", "https://x/{}"] {
            assert_eq!(fill(bad, value), None, "{bad}");
        }
    }
}
