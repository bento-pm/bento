use actix_web::{HttpRequest, HttpResponse, get, web};
use bento_api::rules::{self, COLORS};
use bento_domain::ports::StoreError;
use bento_domain::{User, Workspace, WorkspaceDetails, WorkspaceId};

use crate::Stores;
use crate::auth::current_user;
use crate::config::NamedWorkspace;
use crate::storage::{self, ImageChange, Storage, image_response};

/// The version changes with each edit, so the logo can be cached for good.
pub fn icon_path(ws: &Workspace) -> String {
    format!("/workspaces/{}/icon?v={}", ws.id, ws.version)
}

/// The workspace picked last, or the first one if that one is gone.
pub fn current<'a>(list: &'a [Workspace], user: &User) -> Option<&'a Workspace> {
    list.iter().find(|w| Some(w.id) == user.current_workspace_id).or(list.first())
}

pub fn public_url() -> String {
    crate::config::PUBLIC_URL.get().cloned().unwrap_or_else(|| "http://localhost:8080".into())
}

pub fn public_host() -> String {
    let url = public_url();
    let host = url.split("://").nth(1).unwrap_or(&url).trim_end_matches('/').to_string();
    format!("{host}/")
}

pub fn details(name: &str, url_key: &str, color: &str, join_domains: Vec<String>) -> WorkspaceDetails {
    let name = name.trim().to_string();
    let typed_key = url_key.trim().to_lowercase();
    let url_key = if typed_key.is_empty() { rules::url_key_of(&name) } else { typed_key };
    let color = if COLORS.contains(&color) { color } else { "indigo" }.to_string();
    WorkspaceDetails { name, url_key, color, join_domains }
}

/// `kept`: the workspace's URL now, which it may keep even if it became reserved.
pub fn check(details: &WorkspaceDetails, kept: Option<&str>) -> Result<(), &'static str> {
    if !rules::valid_name(&details.name) {
        return Err(rules::NAME_INVALID);
    }
    if !rules::valid_url_key(&details.url_key) {
        return Err(rules::URL_KEY_INVALID);
    }
    if rules::reserved_url_key(&details.url_key) && kept != Some(details.url_key.as_str()) {
        return Err(rules::URL_KEY_RESERVED);
    }
    Ok(())
}

/// Makes the workspaces of `bento.toml` whose URL is free. The others are left as they are: people change them in the app.
pub async fn ensure(stores: &Stores, named: &[NamedWorkspace]) -> Result<(), Box<dyn std::error::Error>> {
    if named.is_empty() {
        return Ok(());
    }
    let Some(owner) = stores.accounts.first_admin().await? else {
        tracing::warn!("the workspaces of bento.toml are not made: no instance admin to own them");
        return Ok(());
    };
    for details in named.iter().map(NamedWorkspace::details) {
        let team = crate::api::teams::details("", &details.name, false).map_err(|_| rules::TEAM_KEY_INVALID)?;
        match stores.workspaces.create(&details, &team, owner).await {
            Ok(_) => tracing::info!("workspace {} made from bento.toml", details.url_key),
            Err(StoreError::Conflict(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

pub const URL_TAKEN: &str = "This URL is already used by another workspace.";

pub async fn apply_icon(stores: &Stores, files: &Storage, icon: ImageChange, id: WorkspaceId) -> Result<(), String> {
    storage::apply_image(files, icon, &format!("workspaces/{id}"), async |image| {
        stores.workspaces.set_icon(id, image.as_ref()).await
    }).await
}

#[get("/workspaces/{id}/icon")]
async fn icon_file(req: HttpRequest, stores: web::Data<Stores>, files: web::Data<Storage>, id: web::Path<WorkspaceId>) -> HttpResponse {
    let Some(user) = current_user(&req, &stores).await else {
        return HttpResponse::NotFound().finish();
    };
    // Members only: someone else's workspace is a plain 404.
    let Some(image) = stores.workspaces.icon(*id, user.id).await.ok().flatten() else {
        return HttpResponse::NotFound().finish();
    };
    image_response(files.get(&image.key).await, &image.content_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reserved_url_is_refused_unless_kept() {
        let git = details("Git", "git", "red", vec![]);
        assert_eq!(check(&git, None), Err(rules::URL_KEY_RESERVED));
        assert_eq!(check(&git, Some("git")), Ok(()), "a workspace made before the rule keeps its URL");
        assert_eq!(check(&details("Git", "", "red", vec![]), None), Ok(()), "the suggested URL is never reserved");
    }
}
