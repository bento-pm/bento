//! The extensions of a workspace (#284): services beside Bento, or pages, that say what they are in a manifest. An
//! admin adds them, and says what each may ask people for.

use actix_web::HttpRequest;
use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{delete, get, post};
use bento_api::{
    ApproveScopes, Extension, ExtensionAction, ExtensionManifest, ExtensionScope, NewExtension, Problem, ReadExtension,
};
use bento_domain::ports::StoreError;
use bento_domain::{ExtensionId, Manifest, MemberId, Scopes, WorkspaceId, extension_version};
use reqwest::Url;
use serde::Deserialize;

use super::issues::date;
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal, extension_actions, oauth, workspace_admin};
use crate::{Stores, webhooks};

/// Where an extension serves its manifest, under its own address.
const WELL_KNOWN: &str = "/.well-known/bento-extension.json";
/// The major version of the API this server serves.
const API: &str = "1";
const EXTENSIONS_MAX: usize = 50;
pub(super) const MANIFEST_MAX: usize = 32 * 1024;
const ACTIONS_MAX: usize = 20;
const LABEL_MAX: usize = 64;
const URL_MAX: usize = 2000;

const THERE: &str = "This extension is already in the workspace.";
const TOO_MANY: &str = "A workspace has at most 50 extensions.";
const NOT_AN_ADDRESS: &str = "Enter the address of the extension, starting with https://.";
const UNREACHABLE: &str = "Bento finds no manifest at this address, or one longer than 32 KB.";
const UNREADABLE: &str = "Its manifest is not valid.";

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, THERE),
        e => Refusal::failed(e),
    }
}

/// Whether this is the manifest of a service under a path of its own on Bento's address (ADR-0032): the only one read
/// at an address that may be private, since whoever runs Bento put it there.
pub(super) fn beside_bento(url: &Url) -> bool {
    let own = Url::parse(&oauth::issuer()).is_ok_and(|own| own.origin() == url.origin());
    own && url.query().is_none() && url.path().strip_suffix(WELL_KNOWN).is_some_and(|name| name.len() > 1)
}

pub(super) fn is_manifest(url: &Url) -> bool {
    url.path().ends_with(WELL_KNOWN)
}

/// The URL of the manifest, from what an admin typed: the address of the extension, or the manifest's.
fn manifest_url(typed: &str) -> Result<Url, &'static str> {
    let typed = typed.trim();
    let full = if typed.ends_with(WELL_KNOWN) {
        typed.to_owned()
    } else {
        format!("{}{WELL_KNOWN}", typed.trim_end_matches('/'))
    };
    let url = Url::parse(&full).map_err(|_| NOT_AN_ADDRESS)?;
    if url.query().is_some() || url.fragment().is_some() || !is_manifest(&url) || full.len() > URL_MAX {
        return Err(NOT_AN_ADDRESS);
    }
    if !beside_bento(&url) && (url.scheme() != "https" || webhooks::url_problem(url.as_str()).is_some()) {
        return Err("Enter a public https:// address, or a path of Bento's own.");
    }
    Ok(url)
}

/// Bento's fields of the manifest. The others are those of an OAuth client.
#[derive(Deserialize)]
struct Document {
    #[serde(default)]
    scope: String,
    bento: Fields,
}

#[derive(Deserialize)]
struct Fields {
    version: String,
    api: String,
    #[serde(default)]
    actions: Vec<ExtensionAction>,
}

/// Why an action may not open this URL, or `None`. What fills it comes after the site: it never says where it goes.
fn action_problem(action: &ExtensionAction) -> Option<&'static str> {
    const ELSEWHERE: &str = "An action opens an https:// address, with its {values} after the name of the site.";
    let fixed = action.url.split('{').next().unwrap_or_default();
    let site_ends = fixed.split_once("://").is_some_and(|(_, rest)| rest.contains('/'));
    let (Ok(url), Ok(own)) = (Url::parse(&action.url), Url::parse(&oauth::issuer())) else { return Some(ELSEWHERE) };
    let safe = url.scheme() == "https" || (url.scheme() == "http" && url.origin() == own.origin());
    if !site_ends || !safe || !url.username().is_empty() || url.password().is_some() || action.url.len() > URL_MAX {
        return Some(ELSEWHERE);
    }
    let label = |text: &String| !text.trim().is_empty() && text.chars().count() <= LABEL_MAX;
    if !action.label.contains_key("en") || !action.label.values().all(label) {
        return Some("Each action has a label in English (en), and labels of at most 64 characters.");
    }
    extension_actions::problem(action)
}

/// What the manifest served at `url` says.
fn described(url: &Url, body: &[u8]) -> Result<Manifest, &'static str> {
    let doc: Document = serde_json::from_slice(body).map_err(|_| UNREADABLE)?;
    let names: Vec<&str> = doc.scope.split_whitespace().collect();
    if !names.iter().all(|name| Scopes::of(&[name]) != Scopes::default()) {
        return Err("It asks for a right that this version of Bento does not know.");
    }
    let mut scopes = Scopes::of(&names);
    // One reviews what one reads.
    scopes.read |= scopes.review;
    if doc.bento.api.split('.').next() != Some(API) {
        return Err("It needs another version of Bento's API than the one served here, which is 1.");
    }
    if extension_version(&doc.bento.version).is_none() {
        return Err("Its version is not three numbers, such as 1.2.0.");
    }
    if doc.bento.actions.len() > ACTIONS_MAX {
        return Err("It has more than 20 actions.");
    }
    if let Some(problem) = doc.bento.actions.iter().find_map(action_problem) {
        return Err(problem);
    }
    // One that asks for nothing never signs anyone in: it needs no address to go back to.
    let client = oauth::described(url, body, scopes != Scopes::default())?;
    Ok(Manifest {
        client_id: client.id,
        name: client.name,
        site: url.origin().ascii_serialization(),
        version: doc.bento.version,
        scopes,
        actions: serde_json::to_value(doc.bento.actions).map_err(|_| UNREADABLE)?,
    })
}

async fn read(url: &Url) -> Result<Manifest, &'static str> {
    let body = oauth::document(url, beside_bento(url), MANIFEST_MAX).await.map_err(|_| UNREACHABLE)?;
    described(url, &body)
}

/// Reads its manifest again. The daily reading does not go back to an older version: an admin who asks does.
pub(crate) async fn reread(
    stores: &Stores,
    known: &bento_domain::Extension,
    by: Option<MemberId>,
) -> Result<(), StoreError> {
    let manifest = match Url::parse(&known.manifest.client_id) {
        Ok(url) => read(&url).await,
        Err(_) => Err(NOT_AN_ADDRESS),
    };
    let older = |new: &Manifest| extension_version(&new.version) < extension_version(&known.manifest.version);
    let taken = match &manifest {
        Ok(new) if by.is_none() && older(new) => Err("It went back to an older version. Refresh it to take it."),
        Ok(new) => Ok(new),
        Err(why) => Err(*why),
    };
    stores.extensions.reread_extension(known.workspace, by, known.id, taken).await
}

fn scope_list(scopes: Scopes) -> Vec<ExtensionScope> {
    [
        (scopes.read, ExtensionScope::Read),
        (scopes.write, ExtensionScope::Write),
        (scopes.sessions, ExtensionScope::Sessions),
        (scopes.review, ExtensionScope::Review),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .map(|(_, scope)| scope)
    .collect()
}

fn scopes_of(list: &[ExtensionScope]) -> Scopes {
    Scopes {
        read: list.contains(&ExtensionScope::Read) || list.contains(&ExtensionScope::Write),
        write: list.contains(&ExtensionScope::Write),
        sessions: list.contains(&ExtensionScope::Sessions),
        review: list.contains(&ExtensionScope::Review),
    }
}

fn manifest_body(manifest: Manifest) -> Result<ExtensionManifest, Refusal> {
    Ok(ExtensionManifest {
        url: manifest.client_id,
        name: manifest.name,
        site: manifest.site,
        version: manifest.version,
        scopes: scope_list(manifest.scopes),
        actions: serde_json::from_value(manifest.actions).map_err(|e| Refusal::failed(&StoreError::backend(e)))?,
    })
}

async fn list(stores: &Stores, id: WorkspaceId) -> Answer<Vec<Extension>> {
    let body = |found: bento_domain::Extension| {
        let approved = scope_list(found.approved);
        let waiting = scope_list(found.manifest.scopes).into_iter().filter(|s| !approved.contains(s)).collect();
        Ok(Extension {
            id: found.id.to_string(),
            manifest: manifest_body(found.manifest)?,
            waiting,
            read_at: date(found.read_at),
            problem: found.problem,
        })
    };
    let found = stores.extensions.extensions(id).await.map_err(|e| refusal(&e))?;
    Ok(Json(found.into_iter().map(body).collect::<Result<_, Refusal>>()?))
}

/// The membership of an admin, signed in.
async fn admin(req: &HttpRequest, stores: &Stores, id: WorkspaceId) -> Result<MemberId, Refusal> {
    workspace_admin(req, stores, id).await?;
    Ok(own_workspace(req, stores, id).await?.member)
}

/// List the extensions
#[utoipa::path(tag = "extensions", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "By name", body = Vec<Extension>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/extensions")]
pub async fn read_extensions(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Extension>> {
    admin(&req, &stores, *id).await?;
    list(&stores, *id).await
}

/// Look at an extension before adding it
///
/// Reads its manifest and keeps nothing: what it is, what it asks for and where it shows.
#[utoipa::path(tag = "extensions", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Its manifest", body = ExtensionManifest),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 422, description = "No manifest there that Bento can take", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/extensions/read")]
pub async fn look_at_extension(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    sent: Json<ReadExtension>,
) -> Answer<ExtensionManifest> {
    admin(&req, &stores, *id).await?;
    let url = manifest_url(&sent.url).map_err(Refusal::invalid)?;
    Ok(Json(manifest_body(read(&url).await.map_err(Refusal::invalid)?)?))
}

/// Add an extension
///
/// Its manifest is read again. Of what it asks for, only the `scopes` sent are approved: the rest waits. Members then
/// allow it one by one, as any application, and never more than what is approved.
#[utoipa::path(tag = "extensions", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Added: all the extensions", body = Vec<Extension>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 409, description = "It is there already", body = Problem),
    (status = 422, description = "No manifest there that Bento can take, or too many extensions", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/extensions")]
pub async fn add_extension(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    sent: Json<NewExtension>,
) -> Answer<Vec<Extension>> {
    let by = admin(&req, &stores, *id).await?;
    if stores.extensions.extensions(*id).await.map_err(|e| refusal(&e))?.len() >= EXTENSIONS_MAX {
        return Err(Refusal::invalid(TOO_MANY));
    }
    let url = manifest_url(&sent.url).map_err(Refusal::invalid)?;
    let manifest = read(&url).await.map_err(Refusal::invalid)?;
    let approved = manifest.scopes.both(scopes_of(&sent.scopes));
    stores.extensions.add_extension(*id, by, &manifest, approved).await.map_err(|e| refusal(&e))?;
    list(&stores, *id).await
}

/// Read an extension's manifest again
///
/// Bento does it every day. New scopes wait for an approval. If it cannot be taken, the last one stays, with the
/// `problem`.
#[utoipa::path(tag = "extensions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("extension" = String, Path, description = "Id of the extension"),
), responses(
    (status = 200, description = "Read: all the extensions", body = Vec<Extension>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such extension", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/extensions/{extension}/refresh")]
pub async fn refresh_extension(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ExtensionId)>,
) -> Answer<Vec<Extension>> {
    let (id, extension) = path.into_inner();
    let by = admin(&req, &stores, id).await?;
    let all = stores.extensions.extensions(id).await.map_err(|e| refusal(&e))?;
    let known = all.iter().find(|e| e.id == extension).ok_or_else(not_found)?;
    reread(&stores, known, Some(by)).await.map_err(|e| refusal(&e))?;
    list(&stores, id).await
}

/// Approve what an extension asks for
///
/// Those it does not ask for are left out.
#[utoipa::path(tag = "extensions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("extension" = String, Path, description = "Id of the extension"),
), responses(
    (status = 200, description = "Approved: all the extensions", body = Vec<Extension>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such extension", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/extensions/{extension}/scopes")]
pub async fn approve_extension(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ExtensionId)>,
    sent: Json<ApproveScopes>,
) -> Answer<Vec<Extension>> {
    let (id, extension) = path.into_inner();
    let by = admin(&req, &stores, id).await?;
    let scopes = scopes_of(&sent.scopes);
    stores.extensions.approve_scopes(id, by, extension, scopes).await.map_err(|e| refusal(&e))?;
    list(&stores, id).await
}

/// Remove an extension
///
/// Every grant members of this workspace made to it stops at once.
#[utoipa::path(tag = "extensions", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("extension" = String, Path, description = "Id of the extension"),
), responses(
    (status = 200, description = "Removed: the extensions left", body = Vec<Extension>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such extension", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/extensions/{extension}")]
pub async fn remove_extension(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, ExtensionId)>,
) -> Answer<Vec<Extension>> {
    let (id, extension) = path.into_inner();
    let by = admin(&req, &stores, id).await?;
    stores.extensions.remove_extension(id, by, extension).await.map_err(|e| refusal(&e))?;
    list(&stores, id).await
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const AT: &str = "https://shell.example/.well-known/bento-extension.json";

    fn manifest(change: impl FnOnce(&mut Value)) -> Result<Manifest, &'static str> {
        let mut doc = json!({
            "client_id": AT, "client_name": "Shell", "redirect_uris": ["https://shell.example/cb"],
            "scope": "sessions",
            "bento": { "version": "1.2.0", "api": "1", "actions": [{
                "on": "agent_session", "when": { "mode": "interactive", "started_by": "me" },
                "label": { "en": "Open" }, "url": "https://shell.example/?session={session.id}",
            }] },
        });
        change(&mut doc);
        described(&Url::parse(AT).unwrap(), &serde_json::to_vec(&doc).unwrap())
    }

    #[test]
    fn a_manifest_says_what_it_asks_for_and_nothing_bento_does_not_know() {
        let good = manifest(|_| ()).unwrap();
        assert_eq!((good.scopes.names(), good.site.as_str()), (vec!["sessions"], "https://shell.example"));
        assert_eq!(good.actions[0]["open"], "tab");
        let nothing = |doc: &mut Value| (doc["scope"], doc["redirect_uris"]) = (json!(""), json!([]));
        assert!(manifest(nothing).is_ok(), "only actions");
        assert!(manifest(|doc| doc["bento"]["api"] = json!("1.4")).is_ok());

        type Change = fn(&mut Value);
        let bad: [(&str, Change); 13] = [
            ("another client_id", |doc| doc["client_id"] = json!("https://evil.example/c.json")),
            ("nowhere to go back to", |doc| doc["redirect_uris"] = json!([])),
            ("an unknown right", |doc| doc["scope"] = json!("sessions admin")),
            ("another API", |doc| doc["bento"]["api"] = json!("2")),
            ("a version", |doc| doc["bento"]["version"] = json!("latest")),
            ("a filter that is not known", |doc| doc["bento"]["actions"][0]["when"]["color"] = json!("red")),
            ("a state that a session never has", |doc| doc["bento"]["actions"][0]["when"]["state"] = json!("started")),
            ("a label, on a session", |doc| doc["bento"]["actions"][0]["when"]["label"] = json!("bug")),
            ("a mode, on an issue", |doc| {
                doc["bento"]["actions"][0]["on"] = json!("issue");
                doc["bento"]["actions"][0]["url"] = json!("https://a.example/");
            }),
            ("a value that is not known", |doc| {
                doc["bento"]["actions"][0]["url"] = json!("https://a.example/{issue.title}");
            }),
            ("an object that is not known", |doc| doc["bento"]["actions"][0]["on"] = json!("workspace")),
            ("no label in English", |doc| doc["bento"]["actions"][0]["label"] = json!({ "fr": "Ouvrir" })),
            ("no Bento fields", |doc| doc["bento"] = Value::Null),
        ];
        for (why, change) in bad {
            assert!(manifest(change).is_err(), "{why}");
        }
    }

    #[test]
    fn what_fills_an_action_never_says_where_it_goes() {
        let to = |url: &str| manifest(|doc| doc["bento"]["actions"][0]["url"] = json!(url));
        for ok in
            ["https://a.example/{issue.id}", "https://a.example/?q={issue.identifier}", "http://localhost:8080/x/"]
        {
            assert!(to(ok).is_ok(), "{ok}");
        }
        for bad in [
            "https://{issue.title}/",
            "https://a.example{issue.title}/",
            "https://a.example:{issue.title}/",
            "https://{issue.title}@a.example/",
            "https://me:secret@a.example/",
            "http://a.example/",
            "javascript:alert(1)//x/",
            "{issue.title}",
            "/shell/",
        ] {
            assert!(to(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_manifest_is_read_from_the_internet_or_from_a_path_of_bentos_own() {
        let url = |typed: &str| manifest_url(typed).map(String::from);
        assert_eq!(url(" https://shell.example/ ").as_deref(), Ok(AT));
        assert_eq!(url(AT).as_deref(), Ok(AT));
        assert_eq!(
            url("http://localhost:8080/shell").as_deref(),
            Ok("http://localhost:8080/shell/.well-known/bento-extension.json"),
            "Bento's own address"
        );
        for bad in [
            "http://localhost:8080",
            "http://localhost:9090/shell",
            "http://shell.example",
            "https://10.0.0.1/shell",
            "https://localhost/shell",
            "https://shell.example/?a=b",
            "https://shell.example/#a",
            "shell.example",
            "",
        ] {
            assert!(url(bad).is_err(), "{bad}");
        }
    }
}
