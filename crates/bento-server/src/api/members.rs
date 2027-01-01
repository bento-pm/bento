//! Who is in a workspace, and who is asked to join.
//!
//! Owners and admins invite and change roles; only an owner names or touches another owner. Anyone may leave, but
//! the last owner. Guests do not see the list.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, HttpResponse, delete, get, patch, post, put};
use bento_api::{
    Account, Invitation, InvitationCreated, InvitationPreview, Member, MemberPermissions, NewInvitation, Problem, Role,
    RoleChange, SignUp, rules,
};
use bento_domain::ports::StoreError;
use bento_domain::{InvitationId, MemberId, TeamId, Workspace, WorkspaceId};
use chrono::{TimeDelta, Utc};

use super::issues::date;
use super::teams::{not_found, own_workspace};
use super::{Answer, Refusal, account_body, account_of, signed_in};
use crate::{Stores, auth};

/// How long the link of an invitation works.
const INVITATION_DAYS: i64 = 7;
const LAST_OWNER: &str = "A workspace needs an owner: name another one first.";
const EXPIRED: &str = "This invitation has expired or was already used. Ask for a new one.";

pub fn role(role: bento_domain::Role) -> Role {
    match role {
        bento_domain::Role::Owner => Role::Owner,
        bento_domain::Role::Admin => Role::Admin,
        bento_domain::Role::Member => Role::Member,
        bento_domain::Role::Guest => Role::Guest,
    }
}

pub fn domain_role(role: Role) -> bento_domain::Role {
    match role {
        Role::Owner => bento_domain::Role::Owner,
        Role::Admin => bento_domain::Role::Admin,
        Role::Member => bento_domain::Role::Member,
        Role::Guest => bento_domain::Role::Guest,
    }
}

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        StoreError::Invalid(why) if why == "last_owner" => Refusal::invalid(LAST_OWNER),
        StoreError::Invalid(_) => Refusal::invalid("A team was not found."),
        StoreError::Conflict(_) => Refusal::new(StatusCode::CONFLICT, "They are already in this workspace."),
        StoreError::Backend(_) => Refusal::failed(e),
    }
}

/// The workspace, if they may see who is in it.
async fn among(req: &HttpRequest, stores: &Stores, id: WorkspaceId) -> Result<Workspace, Refusal> {
    let workspace = own_workspace(req, stores, id).await?;
    not_guest(&workspace)?;
    Ok(workspace)
}

/// A guest does not see who is in the workspace.
pub(super) fn not_guest(workspace: &Workspace) -> Result<(), Refusal> {
    if workspace.is_guest() { Err(not_found()) } else { Ok(()) }
}

pub(super) async fn admin(req: &HttpRequest, stores: &Stores, id: WorkspaceId) -> Result<Workspace, Refusal> {
    signed_in(req, stores).await?;
    let workspace = among(req, stores, id).await?;
    if workspace.is_admin() {
        Ok(workspace)
    } else {
        Err(Refusal::new(StatusCode::FORBIDDEN, "Only an admin of this workspace can do this."))
    }
}

fn only_owners() -> Refusal {
    Refusal::new(StatusCode::FORBIDDEN, "Only an owner of this workspace can do this.")
}

/// Reads them again, so the answer shows what was really saved.
pub(super) async fn members(stores: &Stores, id: WorkspaceId) -> Answer<Vec<Member>> {
    let list = stores.members.members(id).await.map_err(|e| refusal(&e))?;
    Ok(Json(
        list.into_iter()
            .map(|m| Member {
                id: m.id.to_string(),
                user: m.user.to_string(),
                avatar: m.avatar_key.map(|key| auth::avatar_path(m.user, &key)),
                name: m.name,
                email: m.email,
                role: role(m.role),
                create_agents: m.create_agents,
                joined_at: date(m.joined_at),
            })
            .collect(),
    ))
}

fn invitation(i: bento_domain::Invitation) -> Invitation {
    Invitation {
        id: i.id.to_string(),
        email: i.email,
        role: role(i.role),
        teams: i.teams.iter().map(ToString::to_string).collect(),
        invited_by: i.invited_by,
        created_at: date(i.created_at),
        expires_at: date(i.expires_at),
    }
}

async fn invitations(stores: &Stores, id: WorkspaceId) -> Answer<Vec<Invitation>> {
    let list = stores.members.invitations(id).await.map_err(|e| refusal(&e))?;
    Ok(Json(list.into_iter().map(invitation).collect()))
}

/// The role of someone still in the workspace.
async fn role_of(stores: &Stores, id: WorkspaceId, member: MemberId) -> Result<bento_domain::Role, Refusal> {
    let list = stores.members.members(id).await.map_err(|e| refusal(&e))?;
    list.into_iter().find(|m| m.id == member).map(|m| m.role).ok_or_else(not_found)
}

/// List the people of a workspace
#[utoipa::path(tag = "members", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Everyone in it, by name", body = Vec<Member>),
    (status = 404, description = "Not a member of this workspace, or a guest", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/members")]
pub async fn read_members(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Member>> {
    among(&req, &stores, *id).await?;
    members(&stores, *id).await
}

/// Change someone's role
///
/// Only an owner names an owner, or changes the role of one.
#[utoipa::path(tag = "members", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("member" = String, Path, description = "Id of their membership"),
), responses(
    (status = 200, description = "Saved: everyone in the workspace", body = Vec<Member>),
    (status = 403, description = "Not allowed to give or take this role", body = Problem),
    (status = 404, description = "No such member", body = Problem),
    (status = 422, description = "It would leave the workspace without an owner", body = Problem),
), security(("session" = [])))]
#[patch("/api/v1/workspaces/{id}/members/{member}")]
pub async fn change_role(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MemberId)>,
    body: Json<RoleChange>,
) -> Answer<Vec<Member>> {
    let (id, member) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    let (old, new) = (role_of(&stores, id, member).await?, domain_role(body.role));
    if (old == bento_domain::Role::Owner || new == bento_domain::Role::Owner) && !workspace.is_owner() {
        return Err(only_owners());
    }
    stores.members.set_role(id, workspace.member, member, new).await.map_err(|e| refusal(&e))?;
    members(&stores, id).await
}

/// Let someone make agents, or no longer
///
/// The agents they made stay theirs.
#[utoipa::path(tag = "members", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("member" = String, Path, description = "Id of their membership"),
), responses(
    (status = 200, description = "Saved: everyone in the workspace", body = Vec<Member>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such member", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/workspaces/{id}/members/{member}/permissions")]
pub async fn change_permissions(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MemberId)>,
    body: Json<MemberPermissions>,
) -> Answer<Vec<Member>> {
    let (id, member) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    stores
        .members
        .set_create_agents(id, workspace.member, member, body.create_agents)
        .await
        .map_err(|e| refusal(&e))?;
    members(&stores, id).await
}

/// Take someone out of a workspace
///
/// They leave its teams too. What they wrote stays, under their name.
#[utoipa::path(tag = "members", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("member" = String, Path, description = "Id of their membership"),
), responses(
    (status = 200, description = "Removed: everyone in the workspace", body = Vec<Member>),
    (status = 403, description = "Not allowed to remove them", body = Problem),
    (status = 404, description = "No such member", body = Problem),
    (status = 422, description = "The last owner", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/members/{member}")]
pub async fn remove_member(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, MemberId)>,
) -> Answer<Vec<Member>> {
    let (id, member) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    if role_of(&stores, id, member).await? == bento_domain::Role::Owner && !workspace.is_owner() {
        return Err(only_owners());
    }
    stores.members.remove(id, workspace.member, member).await.map_err(|e| refusal(&e))?;
    members(&stores, id).await
}

/// Leave a workspace
#[utoipa::path(tag = "members", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Gone: the account", body = Account),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "The last owner", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/membership")]
pub async fn leave_workspace(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Account> {
    signed_in(&req, &stores).await?;
    let workspace = own_workspace(&req, &stores, *id).await?;
    stores.members.remove(*id, workspace.member, workspace.member).await.map_err(|e| refusal(&e))?;
    account_of(&req, &stores).await
}

/// List the invitations not accepted yet
#[utoipa::path(tag = "members", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "The last first", body = Vec<Invitation>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/invitations")]
pub async fn read_invitations(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
) -> Answer<Vec<Invitation>> {
    admin(&req, &stores, *id).await?;
    invitations(&stores, *id).await
}

/// The address this server is reached at, for the links it gives.
fn origin(req: &HttpRequest) -> String {
    match crate::config::PUBLIC_URL.get().filter(|url| !url.is_empty()) {
        Some(url) => url.trim_end_matches('/').to_owned(),
        None => {
            let info = req.connection_info();
            format!("{}://{}", info.scheme(), info.host())
        }
    }
}

/// Invite someone
///
/// The link works for 7 days, for their email only. Inviting the same email again replaces the first link.
#[utoipa::path(tag = "members", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Invited, with the link to send them", body = InvitationCreated),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 409, description = "Already in the workspace", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/invitations")]
pub async fn invite(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    body: Json<NewInvitation>,
) -> Answer<InvitationCreated> {
    let workspace = admin(&req, &stores, *id).await?;
    let email = body.email.trim().to_lowercase();
    if !rules::valid_email(&email) {
        return Err(Refusal::invalid(rules::EMAIL_INVALID));
    }
    if body.role == Role::Owner {
        return Err(Refusal::invalid("Invite them as an admin, then make them an owner."));
    }
    let teams: Option<Vec<TeamId>> = body.teams.iter().map(|team| team.parse().ok().map(TeamId)).collect();
    let Some(teams) = teams else { return Err(Refusal::invalid("A team was not found.")) };
    if body.role == Role::Guest && teams.is_empty() {
        return Err(Refusal::invalid("A guest needs a team to work in."));
    }
    let token = auth::random_token();
    let expires_at = Utc::now()
        .checked_add_signed(TimeDelta::days(INVITATION_DAYS))
        .ok_or_else(|| Refusal::failed(&StoreError::backend("date")))?;
    let new = bento_domain::NewInvitation {
        email,
        role: domain_role(body.role),
        teams,
        token_hash: auth::sha256(&token),
        expires_at,
    };
    let made = stores.members.invite(*id, workspace.member, &new).await.map_err(|e| refusal(&e))?;
    let list = stores.members.invitations(*id).await.map_err(|e| refusal(&e))?;
    let found = list.into_iter().find(|i| i.id == made).ok_or_else(not_found)?;
    Ok(Json(InvitationCreated { invitation: invitation(found), link: format!("{}/invite/{token}", origin(&req)) }))
}

/// Cancel an invitation
#[utoipa::path(tag = "members", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("invitation" = String, Path, description = "Id of the invitation"),
), responses(
    (status = 200, description = "Canceled: the invitations left", body = Vec<Invitation>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such invitation", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/invitations/{invitation}")]
pub async fn revoke_invitation(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, InvitationId)>,
) -> Answer<Vec<Invitation>> {
    let (id, invitation) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    stores.members.revoke(id, workspace.member, invitation).await.map_err(|e| refusal(&e))?;
    invitations(&stores, id).await
}

async fn preview(stores: &Stores, token: &str) -> Result<bento_domain::InvitationPreview, Refusal> {
    let found = stores.members.invitation(&auth::sha256(token)).await.map_err(|e| refusal(&e))?;
    found.ok_or_else(|| Refusal::new(StatusCode::NOT_FOUND, EXPIRED))
}

/// Read an invitation from its link
#[utoipa::path(tag = "members", params(("token" = String, Path, description = "The token of its link")), responses(
    (status = 200, description = "The invitation", body = InvitationPreview),
    (status = 404, description = "Expired, used, or never made", body = Problem),
), security(()))]
#[get("/api/v1/invitations/{token}")]
pub async fn read_invitation(stores: Data<Stores>, token: Path<String>) -> Answer<InvitationPreview> {
    let found = preview(&stores, &token).await?;
    Ok(Json(InvitationPreview {
        workspace: found.workspace.to_string(),
        workspace_name: found.workspace_name,
        email: found.email,
        role: role(found.role),
        invited_by: found.invited_by,
        has_account: found.has_account,
    }))
}

fn not_accepted(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => Refusal::new(StatusCode::NOT_FOUND, EXPIRED),
        StoreError::Invalid(_) => Refusal::new(
            StatusCode::FORBIDDEN,
            "This invitation is for another email. Sign in with the one it was sent to.",
        ),
        StoreError::Conflict(_) => {
            Refusal::new(StatusCode::CONFLICT, "An account already uses this email: sign in to accept the invitation.")
        }
        StoreError::Backend(_) => Refusal::failed(e),
    }
}

/// Accept an invitation, signed in
///
/// The account must have the email it was sent to. The workspace becomes their current one.
#[utoipa::path(tag = "members", params(("token" = String, Path, description = "The token of its link")), responses(
    (status = 200, description = "In: the account", body = Account),
    (status = 403, description = "The invitation is for another email", body = Problem),
    (status = 404, description = "Expired, used, or never made", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/invitations/{token}/acceptance")]
pub async fn accept_invitation(req: HttpRequest, stores: Data<Stores>, token: Path<String>) -> Answer<Account> {
    let user = signed_in(&req, &stores).await?;
    stores.members.accept(&auth::sha256(&token), user.id).await.map_err(|e| not_accepted(&e))?;
    account_of(&req, &stores).await
}

/// Accept an invitation with a new account
///
/// The account takes the email of the invitation, and is signed in.
#[utoipa::path(tag = "members", params(("token" = String, Path, description = "The token of its link")), responses(
    (status = 200, description = "Signed in: the account", body = Account),
    (status = 404, description = "Expired, used, or never made", body = Problem),
    (status = 409, description = "An account already has this email", body = Problem),
    (status = 422, description = "A field is not valid", body = Problem),
), security(()))]
#[post("/api/v1/invitations/{token}/account")]
pub async fn sign_up(
    req: HttpRequest,
    stores: Data<Stores>,
    token: Path<String>,
    body: Json<SignUp>,
) -> Result<HttpResponse, Refusal> {
    let name = body.name.trim();
    if !rules::valid_name(name) {
        return Err(Refusal::invalid(rules::NAME_INVALID));
    }
    if !rules::valid_password(&body.password) {
        return Err(Refusal::invalid(rules::PASSWORD_INVALID));
    }
    let hash = auth::hash_password(&body.password).map_err(|e| {
        tracing::error!("cannot hash a password: {e}");
        Refusal::failed(&StoreError::backend("hash"))
    })?;
    let user = stores.members.sign_up(&auth::sha256(&token), name, &hash).await.map_err(|e| not_accepted(&e))?;
    let (user, cookie) = auth::start_session(&req, &stores, user)
        .await
        .map_err(|e| Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let Json(account) = account_body(&user, &stores).await?;
    Ok(HttpResponse::Ok().cookie_0_18(cookie).json(account))
}
