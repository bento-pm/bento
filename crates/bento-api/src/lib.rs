//! What travels between the server and its clients. Compiles to wasm.

mod conditions;
pub mod diff;
mod issue_templates;
pub mod net;
pub mod rules;
mod search;

use std::collections::BTreeMap;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::{Deserialize, Deserializer, Serialize};

pub use conditions::{Condition, ConditionGroup, Conditions, FILTER_FORMAT, Join, Operator, Property};
pub use issue_templates::{DefaultTemplate, NamedTemplate, NamedTemplateChange, NewNamedTemplate};
pub use search::{SearchKind, SearchPage, SearchResult, SearchState};

/// What a client needs to know before anyone signs in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Instance {
    /// Version of the server, such as `0.1.0`.
    pub version: String,
    /// Where workspaces live, such as `bento.example.com/`: goes before a workspace's URL key.
    pub host: String,
    /// Where people may sign in with an account they have elsewhere.
    #[serde(default)]
    pub providers: Vec<SignInProvider>,
    /// Whether it sends email: someone who forgot their password may then ask for a link to choose another.
    #[serde(default)]
    pub password_reset: bool,
    /// Whether people may ask for an account without an invitation, maybe for some email domains only.
    #[serde(default)]
    pub sign_up: bool,
}

/// Whether a replica can serve: each part is `ok` or `failed`. The cause is in the server's log, not here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Readiness {
    /// Postgres answers and has every migration of this version.
    pub database: String,
    /// The file storage answers a read.
    pub storage: String,
}

/// Opening `/auth/start/{id}` in a browser signs in with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SignInProvider {
    pub id: String,
    /// What the button says after "Continue with".
    pub name: String,
}

/// The providers of this server, as an instance admin sees them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IdentityProviders {
    /// The address each provider must accept to send people back to.
    pub redirect_uri: String,
    pub providers: Vec<IdentityProvider>,
}

/// An OpenID Connect provider. Its secret is never sent back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IdentityProvider {
    pub id: String,
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    pub link_by_email: bool,
    pub create_accounts: bool,
    /// Id of the workspace new accounts join.
    pub workspace: Option<String>,
    pub workspace_name: Option<String>,
    pub role: Role,
    pub password_off: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IdentityProviderDetails {
    pub name: String,
    /// Such as `https://accounts.google.com`: the rest is read from its `/.well-known/openid-configuration`.
    pub issuer: String,
    pub client_id: String,
    /// Empty keeps the current one, unless the issuer changes.
    #[serde(default)]
    pub client_secret: String,
    /// Take the account that has the same email as theirs, when the provider verified it.
    #[serde(default)]
    pub link_by_email: bool,
    /// Give an account to those who have none.
    #[serde(default)]
    pub create_accounts: bool,
    /// Id of the workspace new accounts join.
    #[serde(default)]
    pub workspace: Option<String>,
    /// What they are in it. Never `owner`.
    pub role: Role,
    /// Refuse the passwords of the accounts linked to it. Instance admins keep theirs.
    #[serde(default)]
    pub password_off: bool,
}

/// Every refusal has this body. The status says what kind of refusal it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Problem {
    /// A sentence to show to the person.
    pub message: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Credentials {
    pub email: String,
    pub password: String,
    /// The code of the second factor, or a recovery code, once the server answered 428.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// How the signed-in person signs in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Security {
    /// Whether they sign in with a password. Without one, a provider signs them in: there is nothing to change here.
    pub password: bool,
    /// Whether a code is asked after the password.
    pub two_factor: bool,
    /// Whether this server can keep the secret of a second factor: it needs `server.instance_key`.
    pub two_factor_ready: bool,
    /// How many recovery codes are left.
    pub recovery_codes: usize,
    /// Whether the server sends email: a new email is confirmed by a link sent to it.
    pub sends_email: bool,
    /// The email that waits for its link to be opened.
    pub pending_email: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PasswordChange {
    pub current: String,
    /// 8 to 256 characters.
    pub password: String,
}

/// Proves that who asks knows the password of the account.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PasswordProof {
    pub password: String,
    /// A code, or a recovery code, to turn the second factor off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// What an authenticator app needs. Shown once: the server never gives it again.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TwoFactorSecret {
    /// To type in the app, in base32.
    pub secret: String,
    /// The same as an `otpauth://` link.
    pub uri: String,
    /// The link as a QR code: each string is a line, `1` for a dark square.
    pub qr: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TwoFactorCode {
    /// The 6 digits the app shows.
    pub code: String,
}

/// Each signs in once, in place of a code. Shown once.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecoveryCodes {
    pub codes: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EmailAddressChange {
    pub email: String,
    /// The password of the account.
    pub password: String,
}

/// Asks for a link to choose a new password. The answer is the same whether the email has an account or not.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PasswordResetRequest {
    pub email: String,
}

/// The account a link to choose a new password is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PasswordReset {
    pub email: String,
    /// Whether a code is asked with the new password.
    #[serde(default)]
    pub two_factor: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewPassword {
    /// 8 to 256 characters.
    pub password: String,
    /// A code, or a recovery code, for an account with a second factor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// A first sign-in with a provider that waits, as an account already has this email.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PendingLink {
    /// The name of the provider.
    pub provider: String,
    pub email: String,
    /// `true`: an instance admin's account, which only its password links. `false`: nobody proved the email of the
    /// account, so linking it removes its password and closes its sessions, API keys and connected apps.
    pub asks_password: bool,
}

/// What agrees to link an account.
#[derive(Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkAnswer {
    /// The password of the account, when it is asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// A code, or a recovery code, once the server answered 428.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// Where the browser goes next.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GoTo {
    pub url: String,
}

/// What the desktop app opens its session with, once the browser is back from a provider.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SignInCode {
    /// What the browser brought. It works once, within a minute.
    pub code: String,
    /// What `challenge` was the SHA-256 of.
    pub secret: String,
}

/// The signed-in person, and the workspaces they belong to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Account {
    pub id: String,
    pub email: String,
    pub name: String,
    /// Manages instance-wide settings such as file storage.
    pub is_admin: bool,
    /// Path of the profile photo. It changes with each upload, so it can be cached for good.
    pub avatar: Option<String>,
    /// By name.
    pub workspaces: Vec<Workspace>,
    /// Id of the workspace picked last. None when they belong to none.
    pub current_workspace: Option<String>,
    /// How often what lands in their inbox is sent to them by email. `none` for an agent.
    #[serde(default)]
    pub email_notifications: EmailNotifications,
    /// The language of the app and of their emails, by id (`en`, `fr`). None follows their system.
    #[serde(default)]
    pub language: Option<String>,
}

/// Where the signed-in person is signed in. Not a session of an agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OpenSession {
    pub id: String,
    /// The browser it was opened with, such as `Firefox`, or `Bento` for its app. None: not known.
    pub app: Option<String>,
    /// Such as `Windows` or `iPhone`. None: not known.
    pub system: Option<String>,
    /// RFC 3339, in UTC. None: opened before this was recorded.
    pub opened_at: Option<String>,
    /// RFC 3339, in UTC, to within five minutes. None: not used since this is recorded.
    pub last_used_at: Option<String>,
    /// The one that asks.
    pub current: bool,
}

/// How often what lands in someone's inbox is sent to them by email, when the server sends email. Nothing already
/// read in the app is sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum EmailNotifications {
    /// An email for each notification.
    All,
    /// One email an hour at most, of what came since.
    #[default]
    Hourly,
    /// One email a day at most.
    Daily,
    None,
}

impl EmailNotifications {
    pub const ALL: [Self; 4] = [Self::All, Self::Hourly, Self::Daily, Self::None];
}

impl Account {
    pub fn current(&self) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| Some(&w.id) == self.current_workspace.as_ref())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Also deletes the workspace and names other owners. A workspace always has one.
    Owner,
    /// The settings of the workspace, its invitations, and the roles of all but the owners.
    Admin,
    Member,
    /// Only sees the teams they were added to.
    Guest,
}

impl Role {
    pub const ALL: [Self; 4] = [Self::Owner, Self::Admin, Self::Member, Self::Guest];

    pub fn name(self) -> &'static str {
        match self {
            Self::Owner => "Owner",
            Self::Admin => "Admin",
            Self::Member => "Member",
            Self::Guest => "Guest",
        }
    }
}

/// A workspace as one of its members sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub url_key: String,
    /// One of `rules::COLORS`.
    pub color: String,
    /// Path of the logo. It changes with each edit, so it can be cached for good.
    pub icon: Option<String>,
    /// Id of their membership.
    pub member: String,
    pub role: Role,
    /// They may make agents of their own, as admins always may.
    #[serde(default)]
    pub create_agents: bool,
    pub members: i64,
    /// The number of its last change: what is loaded after this can be followed from there.
    pub last_change: i64,
    /// Who signs up with an email at one of these domains joins it as a member.
    #[serde(default)]
    pub join_domains: Vec<String>,
    /// It still shows them, an admin, the steps to a first agent.
    #[serde(default)]
    pub first_steps: bool,
}

/// What happened, on the way to a workspace's first agent at work.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FirstSteps {
    /// Where a machine reaches this server.
    pub url: String,
    pub agent: Option<FirstAgent>,
    pub runner: Option<FirstRunner>,
    /// The identifier of the first issue given to an agent, such as `ENG-1`.
    pub issue: Option<String>,
    /// A person approved what an agent made, or closed its issue once the agent was done.
    pub approved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FirstAgent {
    /// Id of its membership.
    pub id: String,
    pub name: String,
    /// Id of a team it is in. None: no issue can be given to it yet.
    pub team: Option<String>,
}

/// A machine that runs agents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FirstRunner {
    pub name: String,
    /// It called at least once.
    pub seen: bool,
}

impl Workspace {
    /// Admins and owners, and the members they let.
    pub fn makes_agents(&self) -> bool {
        self.is_admin() || self.create_agents
    }

    /// Admins and owners.
    pub fn is_admin(&self) -> bool {
        matches!(self.role, Role::Admin | Role::Owner)
    }

    pub fn is_owner(&self) -> bool {
        self.role == Role::Owner
    }

    pub fn is_guest(&self) -> bool {
        self.role == Role::Guest
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Profile {
    /// 1 to 64 characters.
    pub name: String,
}

/// Who may ask for an account here without an invitation. Not `closed` only while the server sends email, as the
/// account works once its email is confirmed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SignUpMode {
    /// Only invitations, OpenID Connect providers that create accounts, and the first admin.
    #[default]
    Closed,
    Open,
    /// Only emails at one of `domains`.
    Domains,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SignUpSettings {
    pub mode: SignUpMode,
    /// Such as `example.com`. Kept with any mode, used with `domains`.
    #[serde(default)]
    pub domains: Vec<String>,
}

/// What someone asks an account with. They choose its password once they open the link sent to the email.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewSignUp {
    /// 1 to 64 characters.
    pub name: String,
    pub email: String,
    /// The language the emails, and then the account, speak, by id. English when left out or unknown.
    #[serde(default)]
    pub language: Option<String>,
}

/// What the signed-in person chose for themselves. What is left out stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Preferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_notifications: Option<EmailNotifications>,
    /// A language by id, or an empty one to follow the system again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WorkspaceDetails {
    /// 1 to 64 characters.
    pub name: String,
    /// 2 to 32 lowercase letters, digits and dashes. Empty: made from the name.
    pub url_key: String,
    /// One of `rules::COLORS`; anything else counts as `indigo`.
    pub color: String,
    /// Who signs up with an email at one of these domains joins it as a member, such as `example.com`.
    #[serde(default)]
    pub join_domains: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DeleteWorkspace {
    /// The workspace's name, typed by the person.
    pub confirm: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CurrentWorkspace {
    pub id: String,
}

/// Someone in a workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Member {
    /// Id of their membership.
    pub id: String,
    /// Id of their account.
    pub user: String,
    pub name: String,
    pub email: String,
    /// Path of the profile photo. It changes with each upload, so it can be cached for good.
    pub avatar: Option<String>,
    pub role: Role,
    /// They may make agents of their own. Admins and owners always may.
    pub create_agents: bool,
    /// RFC 3339, in UTC.
    pub joined_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RoleChange {
    pub role: Role,
}

/// What a member may do beyond their role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MemberPermissions {
    /// They may make agents of their own.
    pub create_agents: bool,
}

/// Someone asked to join a workspace, who has not yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Invitation {
    pub id: String,
    pub email: String,
    /// Never `owner`.
    pub role: Role,
    /// Ids of the teams they join; a guest joins only these.
    pub teams: Vec<String>,
    /// Their name, while they are still in the workspace.
    pub invited_by: Option<String>,
    /// RFC 3339, in UTC.
    pub created_at: String,
    /// RFC 3339, in UTC.
    pub expires_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewInvitation {
    pub email: String,
    /// `admin`, `member` or `guest`. Only an owner or an admin invites an admin.
    pub role: Role,
    /// Ids of teams of the workspace. A guest needs one at least.
    #[serde(default)]
    pub teams: Vec<String>,
}

/// An invitation just made, and the link to send them. The link is only given here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct InvitationCreated {
    pub invitation: Invitation,
    pub link: String,
}

/// What a key may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum KeyScope {
    Read,
    /// Reads too.
    Write,
    /// Only reports errors, which make issues. Never of an application.
    Errors,
}

/// Where a key that only reports errors makes its issues.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ErrorTarget {
    /// Id of a team its member is in.
    pub team: String,
    /// Id of a project.
    pub project: String,
}

/// What went wrong in a program.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewError {
    /// What makes it the same error or another: leave out ids and dates. Put on one line, and cut when too long.
    pub title: String,
    /// Markdown: the stack, the request. Everyone who sees the issue reads it.
    #[serde(default)]
    pub description: String,
}

/// The issue of an error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReportedError {
    /// Such as `ENG-123`.
    pub issue: String,
    /// False: it was open already, and is left as it is.
    pub created: bool,
}

/// A key a program calls the API with. It acts as its member, in this workspace only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ApiKey {
    pub id: String,
    pub name: String,
    pub scope: KeyScope,
    /// With the `errors` scope only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errors: Option<ErrorTarget>,
    /// Id of the membership it acts as.
    pub member: String,
    /// Their name.
    pub owner: String,
    /// RFC 3339, in UTC.
    pub created_at: String,
    /// RFC 3339, in UTC. None: it works until it is revoked.
    pub expires_at: Option<String>,
    pub expired: bool,
    /// RFC 3339, in UTC, to the minute.
    pub last_used_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewApiKey {
    /// What will use it.
    pub name: String,
    pub scope: KeyScope,
    /// How many days it works, from 1 to 365. None: until it is revoked.
    #[serde(default)]
    pub days: Option<u16>,
    /// With the `errors` scope, and only with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errors: Option<ErrorTarget>,
}

/// A key just made. Its token is only given here.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ApiKeyCreated {
    pub key: ApiKey,
    /// To send as `Authorization: Bearer <token>`.
    pub token: String,
}

/// What an application asks for over OAuth, as the consent page shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OAuthRequest {
    /// The URL of its metadata document, or the id it registered with.
    pub client_id: String,
    pub client_name: String,
    /// Where its metadata document was read from; for a client that registered itself, what it says.
    pub client_site: Option<String>,
    /// Where the browser goes back to.
    pub redirect_uri: String,
    /// It asks to read, or to read and write: the person picks which.
    pub access: bool,
    /// It asks to run the interactive agent sessions the person starts.
    pub sessions: bool,
    /// It asks to approve and merge code in the person's name. Left out unless they choose it.
    #[serde(default)]
    pub review: bool,
    /// Those the person is in: they choose one or several.
    pub workspaces: Vec<Workspace>,
}

/// What a person lets an application do: act as them in the workspaces they chose, the same in each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OAuthConsent {
    /// Ids of the workspaces, one at least.
    pub workspaces: Vec<String>,
    /// None when it does not ask for it.
    #[serde(default)]
    pub scope: Option<KeyScope>,
    /// To run the interactive agent sessions they start. Only when it asks for it.
    #[serde(default)]
    pub sessions: bool,
    /// To approve and merge code in their name. Only when it asks for it, and with a `scope`.
    #[serde(default)]
    pub review: bool,
}

/// Where to send the browser now: back to the application, with a code or an error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OAuthRedirect {
    pub redirect_to: String,
}

/// An application a member let act as them over OAuth, until they revoke it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OAuthGrant {
    pub id: String,
    pub client_name: String,
    pub client_site: Option<String>,
    /// Names of the other workspaces it works in: revoking ends it there too.
    #[serde(default)]
    pub others: Vec<String>,
    /// None: it neither reads nor writes the workspace.
    pub scope: Option<KeyScope>,
    /// It runs the interactive agent sessions the member starts, as their agent.
    #[serde(default)]
    pub sessions: bool,
    /// It approves and merges code in the member's name.
    #[serde(default)]
    pub review: bool,
    /// RFC 3339, in UTC.
    pub created_at: String,
    /// RFC 3339, in UTC, to the minute.
    pub last_used_at: Option<String>,
}

/// How an agent's sessions run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LaunchMode {
    /// A runner takes the session and goes on alone to the end.
    Headless,
    /// A person drives the session in an ADE.
    Interactive,
}

/// A member that is a program. It is assigned issues once it is in their team, and writes under its name with its key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Agent {
    /// Id of its membership: what `assignee` and `author` name.
    pub id: String,
    pub name: String,
    pub mode: LaunchMode,
    /// Handed to its runners as is. Bento reads only `runs_on`: the labels, or the runner, that may take its sessions.
    /// Empty for whoever does not manage it: only its owner and the admins read it.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// Member who made it and manages it as an admin does. None: the workspace's, managed by its admins.
    pub owner: Option<String>,
    pub on_owner_leave: OnOwnerLeave,
    /// Who else may start its sessions, besides its owner and the admins.
    pub grants: Vec<AgentGrant>,
    /// Whether the caller may start its sessions: launch it, or assign it an issue.
    pub may_start: bool,
    /// RFC 3339, in UTC.
    pub created_at: String,
}

/// What becomes of an agent when its owner leaves the workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum OnOwnerLeave {
    /// It passes to the workspace, its grants unchanged.
    #[default]
    Transfer,
    /// It is deactivated, and its keys revoked.
    Deactivate,
}

/// Whom an agent is granted to: a member, a team, or, with neither, the whole workspace. A grant lets them start
/// its sessions; it never widens what its key reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AgentGrant {
    /// Id of a member of the workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    /// Id of a team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
}

/// What an agent is made or changed into.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AgentDetails {
    pub name: String,
    pub mode: LaunchMode,
    /// A JSON object of 16 KB at most. Left out: none.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// Left out: `transfer`.
    #[serde(default)]
    pub on_owner_leave: OnOwnerLeave,
}

/// An agent just made, or given a new key. The token is only given here.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AgentKey {
    pub agent: Agent,
    /// To send as `Authorization: Bearer <token>`. It reads and writes.
    pub token: String,
}

/// Where a session is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    /// No runner took it yet.
    Pending,
    Running,
    /// It needs a person.
    Waiting,
    Succeeded,
    Failed,
    Canceled,
}

/// One run of an agent on an issue. Its steps are events of the issue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AgentSession {
    pub id: String,
    pub issue: String,
    /// Id of the agent's membership.
    pub agent: String,
    /// Who assigned the issue, or launched it. None: a scheduled tick of a recurring task opened it.
    pub started_by: Option<String>,
    /// Who answers it, with the admins and those `invited`: `started_by`, or for one a scheduled tick opened, who
    /// created the recurring task while they are still in the issue's team. None: only the admins.
    pub owner: Option<String>,
    /// Ids of the memberships its owner or an admin let answer it too.
    pub invited: Vec<String>,
    /// It suggests about the issue instead of working on it: the runner answers with `PUT …/suggestion`.
    #[serde(default)]
    pub suggest: bool,
    pub status: SessionStatus,
    /// The labels, or the name of the runner, that may take it. Empty: any runner of the agent.
    pub runs_on: Vec<String>,
    /// What to do this time, on top of the issue. Markdown.
    #[serde(default)]
    pub instructions: Option<String>,
    /// The branch to start from: check it out. `branch` is the one it made.
    #[serde(default)]
    pub from_branch: Option<String>,
    /// Id of the earlier session of the issue it goes on from.
    #[serde(default)]
    pub follows: Option<String>,
    /// The name the runner that took it gave itself.
    pub runner: Option<String>,
    /// The session in the runner.
    pub external_url: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    /// Millionths of a US dollar, as the runner reports it.
    pub cost_micros: i64,
    pub summary: Option<String>,
    pub branch: Option<String>,
    pub pull_request: Option<String>,
    /// What it waits for, while `waiting`.
    pub waiting_for: Option<String>,
    /// What a person may answer, while `waiting`. Empty: any text.
    #[serde(default)]
    pub choices: Vec<String>,
    /// A person's answer, until the runner takes it up.
    #[serde(default)]
    pub answer: Option<String>,
    /// Until when its runner holds it, while it runs. RFC 3339, in UTC.
    pub lease_until: Option<String>,
    /// RFC 3339, in UTC.
    pub created_at: String,
    pub updated_at: String,
    pub ended_at: Option<String>,
    /// What the agent says of the criteria of the issue, in their order. A criterion without any has no proof. Empty in
    /// the answer to a claim.
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    /// What was decided on the way, the oldest first. Kept for good, unlike the steps. Empty in the answer to a claim.
    #[serde(default)]
    pub decisions: Vec<Decision>,
}

/// The runs behind a merge request, the last first: those that made it, and those they go on from. `runs` are those of
/// its issue, the last first.
pub fn behind<'a>(runs: &'a [AgentSession], link: &ExternalLink) -> Vec<&'a AgentSession> {
    let mut wanted: Vec<&str> = link.session.as_deref().into_iter().collect();
    // A run comes before the one it follows.
    let mut found = Vec::new();
    for run in runs {
        if wanted.contains(&run.id.as_str()) || run.pull_request.as_deref() == Some(link.url.as_str()) {
            wanted.extend(run.follows.as_deref());
            found.push(run);
        }
    }
    found
}

/// What an agent chose, and why: 1 KiB in all.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewDecision {
    /// Such as "Retry only on 503".
    pub what: String,
    /// Such as "A 500 of this API is not safe to repeat".
    pub why: String,
    /// What a reader would have expected, such as "Retry on every 5xx".
    #[serde(default)]
    pub instead_of: Option<String>,
}

/// Something decided while an agent worked: by the agent, in its words, or by a person who answered it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Decision {
    /// What was decided. For a person's answer: the answer.
    pub what: String,
    /// None for a person's answer.
    pub why: Option<String>,
    pub instead_of: Option<String>,
    /// For a person's answer: what the agent asked.
    pub question: Option<String>,
    /// Id of the membership of who answered. None: the agent decided.
    pub answered_by: Option<String>,
    /// RFC 3339, in UTC.
    pub created_at: String,
}

/// Whether a criterion holds, as the agent says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum EvidenceResult {
    Met,
    NotMet,
    NotChecked,
}

/// What shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    /// A test that ran.
    Test,
    /// A capture of the screen.
    Capture,
    /// A page, such as one published on Vitrine.
    Page,
    /// What a command wrote.
    Output,
    Note,
}

/// What an agent says of one criterion of its issue. It is its word: Bento checked nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Evidence {
    /// Id of the criterion.
    pub criterion: String,
    /// The criterion as it was worded when this was sent.
    pub wording: String,
    pub result: EvidenceResult,
    pub kind: EvidenceKind,
    pub text: String,
    /// Id of one of the issue's attachments.
    pub attachment: Option<String>,
    pub url: Option<String>,
    /// The commit it was taken on.
    pub head: Option<String>,
    /// The criterion was reworded since, or taken off: this is for an earlier wording.
    pub reworded: bool,
    /// The merge request of the session is at another commit than `head` now.
    pub outdated: bool,
    /// RFC 3339, in UTC.
    pub updated_at: String,
}

/// What a run says of one criterion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Proof {
    /// Id of the criterion.
    pub criterion: String,
    /// `not_checked` rather than a guess.
    pub result: EvidenceResult,
    pub kind: EvidenceKind,
    /// What was done and seen, such as the command and its last lines: 1 byte to 4 KiB.
    pub text: String,
    /// Id of one of the issue's attachments, such as a capture uploaded first.
    #[serde(default)]
    pub attachment: Option<String>,
    /// A page or a CI run, http or https.
    #[serde(default)]
    pub url: Option<String>,
    /// The commit it was taken on, in full or its first 7 characters at least. A merge rule only takes it in full.
    #[serde(default)]
    pub head: Option<String>,
}

/// What a run says of the criteria of its issue: each replaces what it said of the same criterion, the others stay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionEvidence {
    /// 1 to 20, each about another criterion.
    pub evidence: Vec<Proof>,
}

/// What happened in a session: its steps, and where it went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionLogEntry {
    pub id: String,
    /// RFC 3339, in UTC: when the runner saw it, or when Bento got it.
    pub at: String,
    /// A step's own kind, such as `message` or `tool`; `status` when the session moved, with the status as `text`.
    pub kind: String,
    pub text: Option<String>,
    pub tool: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionLogPage {
    /// The oldest first, 100 at most.
    pub entries: Vec<SessionLogEntry>,
    /// Send it as `after` to get the following ones. None on the last page.
    pub next: Option<String>,
    /// Send it as `before` to get the ones before. None on the first page.
    pub earlier: Option<String>,
}

/// Who claims a session: with the agent's key, a runner gives its name and labels, and Bento lists it among the
/// agent's runners. With a registered runner's key, neither is read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Claim {
    /// The runner's name, such as the machine's: a session whose `runs_on` names it goes to it. Left out with a
    /// registered runner's key.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub labels: Vec<String>,
    /// Only this session, such as the one a person picked in an editor.
    #[serde(default)]
    pub session: Option<String>,
    /// Seconds to wait for a session when there is none, up to 30. Left out: 30.
    #[serde(default)]
    pub wait: Option<u8>,
}

/// The session another one goes on from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EarlierSession {
    pub id: String,
    pub summary: Option<String>,
    pub branch: Option<String>,
    pub pull_request: Option<String>,
}

/// A session a runner took, and what it needs to run it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ClaimedSession {
    /// Send it as `claim` with every call about the session: only this claim may report on it.
    pub claim: String,
    pub session: AgentSession,
    pub issue: Issue,
    /// What must be true for the issue to be done, in order: what the agent proves.
    #[serde(default)]
    pub criteria: Vec<Criterion>,
    /// What the session it follows made, to go on from.
    #[serde(default)]
    pub follows: Option<EarlierSession>,
    /// The names behind the ids of the session and its issue: a registered runner's key reads none of them itself.
    #[serde(default)]
    pub names: ClaimedNames,
    /// What a session that suggests may name, as `id` and `name` or `title`: `labels`, `people` and `open_issues` of the
    /// team. None for any other session.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub suggest_from: Option<serde_json::Map<String, serde_json::Value>>,
    /// The agent's settings, for the runner.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// Call again within this many seconds, or the session goes back to pending.
    pub lease_seconds: u16,
}

/// The names behind the ids of a claim.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct ClaimedNames {
    /// What the addresses of the workspace start with: `/{url_key}/issue/{identifier}`.
    pub url_key: String,
    pub agent: String,
    pub project: Option<String>,
    /// In the order of the issue's `labels`.
    pub labels: Vec<String>,
    pub started_by: Option<String>,
}

/// A session of the agent whose key calls, and its issue, without its description.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionWithIssue {
    pub session: AgentSession,
    pub issue: Issue,
}

/// Where a session is, after a runner's call. `canceled`: stop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionState {
    pub status: SessionStatus,
    pub lease_seconds: u16,
    /// A person's answer to what it waits for: hand it to the agent, then say where the session is (`PATCH`), which
    /// takes it up.
    #[serde(default)]
    pub answer: Option<String>,
}

/// A person's answer to a waiting session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionAnswer {
    /// One of its `choices`, or any text when it has none.
    pub answer: String,
}

/// Someone to let answer a session too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionInvite {
    /// Id of a membership that sees the issue.
    pub member: String,
}

/// A runner that says it is there, without taking a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunnerPresence {
    pub name: String,
    #[serde(default)]
    pub labels: Vec<String>,
}

/// One thing the agent did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionStep {
    /// Lowercase, such as `message`, `tool` or `error`.
    pub kind: String,
    #[serde(default)]
    pub text: Option<String>,
    /// The tool it called, for a `tool` step.
    #[serde(default)]
    pub tool: Option<String>,
    /// When it happened, RFC 3339. Left out: when Bento got it.
    #[serde(default)]
    pub at: Option<String>,
}

/// Tokens and cost to add to a session's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionUsage {
    #[serde(default)]
    pub input_tokens: u32,
    #[serde(default)]
    pub output_tokens: u32,
    /// Millionths of a US dollar.
    #[serde(default)]
    pub cost_micros: u32,
    /// The model behind the agent, such as `claude-opus-5-6`, in 100 characters at most: the results tell two of them
    /// apart. Left out: as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Steps of a session, with what they used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionSteps {
    pub steps: Vec<SessionStep>,
    #[serde(default)]
    pub usage: SessionUsage,
}

/// What a runner says of a session while it runs. A field left out stays.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionReport {
    /// `running` or `waiting` only.
    #[serde(default)]
    pub status: Option<SessionStatus>,
    /// What it waits for, such as a question, while `waiting`.
    #[serde(default)]
    pub waiting_for: Option<String>,
    /// What a person may answer from Bento, with `waiting`, such as `["Allow", "Deny"]`. Left out: any text.
    #[serde(default)]
    pub choices: Option<Vec<String>>,
    /// The session in the runner, such as hooked's page for it.
    #[serde(default)]
    pub external_url: Option<String>,
}

/// How a session ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionEnd {
    /// `succeeded` or `failed` only.
    pub status: SessionStatus,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub pull_request: Option<String>,
    /// Added to what the steps used.
    #[serde(default)]
    pub usage: SessionUsage,
    /// 10 at most: what would surprise who reads the code later, not a journal.
    #[serde(default)]
    pub decisions: Vec<NewDecision>,
}

/// A runner Bento heard from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Runner {
    /// Id of the agent's membership.
    pub agent: String,
    pub name: String,
    pub labels: Vec<String>,
    /// RFC 3339, in UTC.
    pub last_seen_at: String,
    /// Its sessions running or waiting.
    pub running: i64,
    /// Heard from in the last 90 seconds.
    pub online: bool,
}

/// A machine an admin registered to run agents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RegisteredRunner {
    pub id: String,
    pub name: String,
    pub labels: Vec<String>,
    /// Ids of the memberships of the agents it runs.
    pub agents: Vec<String>,
    /// RFC 3339, in UTC.
    pub created_at: String,
    /// None: it never called.
    pub last_seen_at: Option<String>,
    /// Heard from in the last 90 seconds.
    pub online: bool,
}

/// What an extension asks for, or got. `write` comes with `read`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ExtensionScope {
    Read,
    Write,
    /// Runs the interactive sessions their person started, and reads nothing else.
    Sessions,
    /// Approves and merges code in a person's name.
    Review,
}

/// What an action is shown on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ActionTarget {
    Issue,
    AgentSession,
    Project,
}

/// Where an action opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ActionOpen {
    #[default]
    Tab,
    /// In the web client's dock, where there is one. A tab otherwise.
    Panel,
}

/// Who started a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum StartedBy {
    Me,
}

/// When an action is shown: all that is said must hold.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ActionWhen {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<StartedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<LaunchMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Where an extension shows in the client: a label that opens a URL.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ExtensionAction {
    pub on: ActionTarget,
    #[serde(default)]
    pub when: ActionWhen,
    /// By language, always with `en`.
    pub label: BTreeMap<String, String>,
    /// Values such as `{session.id}` come after the address of the site, never in it.
    pub url: String,
    #[serde(default)]
    pub open: ActionOpen,
}

/// An action that applies to an object for who asks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectAction {
    /// The name of the extension.
    pub extension: String,
    pub on: ActionTarget,
    /// Id of the issue, session or project.
    pub object: String,
    /// By language, always with `en`.
    pub label: BTreeMap<String, String>,
    /// Ready to open.
    pub url: String,
    pub open: ActionOpen,
}

/// What an extension says of itself, in the manifest it serves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ExtensionManifest {
    /// URL of the manifest, which is its OAuth client id.
    pub url: String,
    pub name: String,
    /// `https://example.com`: where it is served from.
    pub site: String,
    pub version: String,
    /// What it asks for.
    pub scopes: Vec<ExtensionScope>,
    pub actions: Vec<ExtensionAction>,
}

/// An extension of a workspace, as its manifest was last read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Extension {
    pub id: String,
    pub manifest: ExtensionManifest,
    /// Of what it asks for, what no admin approved yet: nobody can give it that.
    pub waiting: Vec<ExtensionScope>,
    /// RFC 3339, in UTC.
    pub read_at: String,
    /// Why its manifest could not be taken since. None: it was.
    pub problem: Option<String>,
}

/// The extension to look at, before it is added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReadExtension {
    /// Its address, or that of its manifest.
    pub url: String,
}

/// The extension to add.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewExtension {
    /// Its address, or that of its manifest.
    pub url: String,
    /// What the admin saw it ask for, and approves. If it asks for more by then, the rest waits.
    pub scopes: Vec<ExtensionScope>,
}

/// What an admin approves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ApproveScopes {
    pub scopes: Vec<ExtensionScope>,
}

/// What an admin says of a runner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunnerDetails {
    /// Unique in the workspace, without spaces: a session whose `runs_on` names it goes to it.
    pub name: String,
    /// Up to 16, without spaces, such as `gpu`: a session whose `runs_on` names one may go to it.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Ids of the memberships of the agents it runs. Their own keys no longer claim sessions.
    #[serde(default)]
    pub agents: Vec<String>,
}

/// A runner just registered. Its key is shown this once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunnerCreated {
    pub runner: RegisteredRunner,
    pub token: String,
}

/// The runner whose key calls, as it was registered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunnerSelf {
    pub name: String,
    pub labels: Vec<String>,
    /// Id of its workspace.
    pub workspace: String,
    /// Empty while it runs no agent.
    pub workspace_name: String,
    /// By name.
    pub agents: Vec<RunnerAgent>,
}

/// An agent a runner runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunnerAgent {
    /// Id of its membership.
    pub id: String,
    pub name: String,
}

/// A session to open by hand: to run an issue again, or with another agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewAgentSession {
    /// Id of the agent's membership.
    pub agent: String,
    /// The labels, or the name of the runner, that may take it. Empty or left out: the agent's own `runs_on`.
    #[serde(default)]
    pub runs_on: Vec<String>,
    /// What to do this time, on top of the issue. Markdown, 16 KiB at most. They show in the issue's activity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// The branch to start from. Left out: the one of the session it `follows`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Id of an ended session of the same issue to go on from, of this agent or another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ExportStatus {
    /// Waiting for the server to start it.
    Queued,
    /// Being made.
    Running,
    /// Its archive can be downloaded.
    Done,
    Failed,
}

/// What asks for an export: `{}`. A JSON body, so that a form of another site cannot ask for one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewExport {}

/// An archive of the whole workspace (wiki/Export.md), made in the background. Dates are RFC 3339, in UTC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WorkspaceExport {
    pub id: String,
    pub status: ExportStatus,
    /// Id of the membership of who asked for it.
    pub requested_by: String,
    pub created_at: String,
    pub finished_at: Option<String>,
    /// When it is deleted: a few days after it is finished.
    pub expires_at: Option<String>,
    /// Of the archive, in bytes, once done.
    pub size: Option<i64>,
    /// Why it failed.
    pub error: Option<String>,
}

/// How a workspace is connected to GitHub, checked with GitHub when it is asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GitHub {
    /// The instance has the `server.instance_key` that keys are sealed with. Without it, nothing can be connected.
    pub ready: bool,
    /// `None`: not connected yet.
    pub app: Option<GitHubApp>,
    /// The steps in their order, each waiting for the one before. Empty when not connected.
    pub checks: Vec<GitHubCheck>,
    /// The accounts the app is installed on.
    pub accounts: Vec<GitHubAccount>,
}

/// The GitHub App of a workspace. Its keys are never given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GitHubApp {
    pub name: String,
    /// Its page on GitHub.
    pub url: String,
    /// Where it is installed on an account, and its repositories chosen.
    pub install_url: String,
    /// RFC 3339, in UTC.
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GitHubCheck {
    pub step: GitHubStep,
    pub status: GitHubStatus,
    /// Why it failed or is skipped.
    pub problem: Option<GitHubProblem>,
    /// More about it, such as a missing permission or the answer of a server.
    pub detail: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GitHubStep {
    /// GitHub knows the app, and takes its key.
    App,
    /// It is installed on an account.
    Installed,
    /// It may read issues.
    Permissions,
    /// It sees at least one repository.
    Repositories,
    /// What GitHub sends arrives.
    Webhooks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GitHubStatus {
    Done,
    /// Someone has something to do on GitHub, or an earlier step is not done.
    Waiting,
    Failed,
    /// It works without.
    Skipped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GitHubProblem {
    /// The key was sealed with another instance key: connect again.
    KeyUnreadable,
    /// GitHub does not know the app or its key any more: connect again.
    AppGone,
    /// GitHub did not answer as expected: `detail` says how.
    Unreachable,
    /// The account suspended the app.
    Suspended,
    /// `detail` names the permission the account has yet to accept.
    PermissionMissing,
    NoRepository,
    /// The app has no webhook, as GitHub cannot reach this server: changes are asked for instead.
    NoWebhook,
    /// The last thing GitHub sent did not arrive: `detail` is the answer it got.
    DeliveryFailed,
}

/// An account the app is installed on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GitHubAccount {
    pub login: String,
    /// Where its repositories are chosen on GitHub.
    pub url: String,
    /// How many repositories the app sees there.
    pub total: u64,
    /// The first 100 of them.
    pub repositories: Vec<GitHubRepository>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GitHubRepository {
    /// With its owner, such as `bento-pm/bento`.
    pub name: String,
    pub private: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewGitHubApp {
    /// The organization on GitHub whose repositories to read. Left out: those of the person.
    #[serde(default)]
    pub organization: Option<String>,
}

/// The page where a GitHub App starts, for a browser to open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GitHubSetup {
    /// It works for an hour.
    pub url: String,
}

/// Where the events of a workspace are sent, signed with its secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Webhook {
    pub id: String,
    pub url: String,
    /// Empty: all of them.
    pub events: Vec<String>,
    /// RFC 3339, in UTC.
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewWebhook {
    /// `https://` or `http://`, outside of any private network.
    pub url: String,
    /// Names of events, such as `issue.created`. Empty or left out: all of them.
    #[serde(default)]
    pub events: Vec<String>,
}

/// A webhook just made. Its secret is only given here.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WebhookCreated {
    pub webhook: Webhook,
    /// What `Bento-Signature` is signed with.
    pub secret: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    /// Not sent yet, or to be tried again.
    Pending,
    Delivered,
    /// Every try failed.
    Failed,
}

/// One event sent to a webhook.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WebhookDelivery {
    /// Also sent as `Bento-Delivery`.
    pub id: String,
    /// Id of the event.
    pub event: String,
    /// Such as `issue.created`.
    pub event_name: String,
    pub status: DeliveryStatus,
    pub attempts: u16,
    /// RFC 3339, in UTC.
    pub created_at: String,
    /// RFC 3339, in UTC.
    pub last_attempt_at: Option<String>,
    /// RFC 3339, in UTC. Pending only.
    pub next_attempt_at: Option<String>,
    /// The HTTP status of the last answer.
    pub response_status: Option<u16>,
    /// Why the last try failed.
    pub error: Option<String>,
}

/// What the link of an invitation shows to whoever opens it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct InvitationPreview {
    pub workspace: String,
    pub workspace_name: String,
    pub email: String,
    pub role: Role,
    pub invited_by: Option<String>,
    /// An account has this email: they sign in to accept it, rather than make one.
    pub has_account: bool,
}

/// A new account, made from an invitation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SignUp {
    /// 1 to 64 characters.
    pub name: String,
    /// 8 to 256 characters.
    pub password: String,
}

/// A team as one member of its workspace sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Team {
    pub id: String,
    /// The `ENG` of `ENG-123`.
    pub key: String,
    pub name: String,
    /// Only its members and the admins of the workspace see it.
    pub private: bool,
    pub members: i64,
    /// Whether the signed-in person is in it.
    pub joined: bool,
    /// Whether it works in cycles.
    #[serde(default)]
    pub cycles: bool,
    /// Whether what people outside it create waits in its triage queue. They may create issues in it then.
    #[serde(default)]
    pub triage: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TeamDetails {
    /// 1 to 7 letters and digits, starting with a letter. Empty: made from the name.
    pub key: String,
    /// 1 to 64 characters.
    pub name: String,
    pub private: bool,
}

/// Someone of the workspace, and whether they are in the team.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TeamPerson {
    /// Id of their membership in the workspace.
    pub id: String,
    /// Id of their account. None for an agent or an integration.
    pub user: Option<String>,
    pub name: String,
    /// Path of the profile photo. It changes with each upload, so it can be cached for good.
    pub avatar: Option<String>,
    pub joined: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum StateCategory {
    Backlog,
    Unstarted,
    Started,
    Completed,
    Canceled,
}

/// What Bento itself does with a state, whatever its name and its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum StateRole {
    /// Where an issue goes when an agent opens a merge request for it: a `started` state.
    Review,
    /// Where an issue goes when its merge request is merged, or its run had nothing to do: a `completed` state.
    Done,
}

/// A step the issues of a team go through.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WorkflowState {
    pub id: String,
    pub name: String,
    /// What the state means, whatever its name.
    pub category: StateCategory,
    /// `#rrggbb`.
    pub color: String,
    /// One state of the team has each.
    #[serde(default)]
    pub role: Option<StateRole>,
}

/// A state to add to a team, last of its category.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewWorkflowState {
    /// 1 to 64 characters, unique in the team whatever its case.
    pub name: String,
    /// It does not change afterwards.
    pub category: StateCategory,
    /// `#rrggbb`.
    pub color: String,
}

/// Fields left out keep their value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct WorkflowStateChange {
    /// The saved views of the team that name the state follow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Its place among the states of its category, from 0. Past the end: last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<u32>,
    /// Taken from the state that had it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<StateRole>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    #[default]
    None,
    Urgent,
    High,
    Medium,
    Low,
}

/// Dates are RFC 3339, in UTC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Issue {
    pub id: String,
    /// Such as `ENG-123`. It changes with the issue's team and the team's key; the old ones still find the issue.
    pub identifier: String,
    /// Id of its team.
    pub team: String,
    pub title: String,
    /// Markdown. None in a list.
    pub description: Option<String>,
    /// Send it back with a new description. None in a list.
    pub description_version: Option<i64>,
    /// Id of one of the team's states.
    pub state: String,
    pub priority: Priority,
    pub estimate: Option<u8>,
    /// Such as `2026-12-31`.
    pub due_date: Option<String>,
    /// Id of a membership in the workspace. None: a scheduled tick of its recurring task created it.
    pub creator: Option<String>,
    /// Id of a membership in the workspace.
    pub assignee: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub canceled_at: Option<String>,
    /// When it went to the trash. It is deleted for good 30 days later.
    pub trashed_at: Option<String>,
    /// Ids of its labels.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Id of the issue it is a sub-issue of.
    #[serde(default)]
    pub parent: Option<String>,
    /// Id of its project.
    #[serde(default)]
    pub project: Option<String>,
    /// Id of a milestone of its project.
    #[serde(default)]
    pub milestone: Option<String>,
    /// Id of a cycle of its team.
    #[serde(default)]
    pub cycle: Option<String>,
    /// Id of the recurring task that created it.
    #[serde(default)]
    pub recurring_task: Option<String>,
    /// It waits in its team's triage queue: someone outside the team made it, and no member took it in yet.
    #[serde(default)]
    pub triage: bool,
    /// When its team's deadline for its priority runs out, while it is open.
    #[serde(default)]
    pub sla_due_at: Option<String>,
    /// The worst CI status of its open merge requests. `none` without any.
    #[serde(default)]
    pub ci_status: CiStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IssuePage {
    /// The last created first, 100 at most.
    pub issues: Vec<Issue>,
    /// Send it as `before` to get the following ones. None on the last page.
    pub next: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewIssue {
    /// 1 to 255 characters, on one line. Only with a `template` may it be left out.
    #[serde(default)]
    pub title: String,
    /// Markdown.
    #[serde(default)]
    pub description: String,
    /// Id of one of the team's states. None: the first one.
    pub state: Option<String>,
    #[serde(default)]
    pub priority: Priority,
    pub estimate: Option<u8>,
    /// Such as `2026-12-31`.
    pub due_date: Option<String>,
    /// Id of a membership in the workspace, of a member of the team.
    pub assignee: Option<String>,
    /// Ids of labels shared by the workspace or of the team, one of each group at most.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Id of the issue it is a sub-issue of, in any team they see.
    #[serde(default)]
    pub parent: Option<String>,
    /// Id of a project they see. The team joins it.
    #[serde(default)]
    pub project: Option<String>,
    /// Id of a milestone of that project.
    #[serde(default)]
    pub milestone: Option<String>,
    /// Id of a cycle of its team, not over yet.
    #[serde(default)]
    pub cycle: Option<String>,
    /// What must be true for it to be done, in order: up to 20 lines of Markdown, of 500 characters each.
    #[serde(default)]
    pub criteria: Vec<String>,
    /// Id of a template of its team or of the workspace. It gives the title, description, priority, assignee, labels
    /// and criteria that are left out or empty here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
}

/// One thing that must be true for an issue to be done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Criterion {
    /// It stays when the criterion is reworded or moved.
    pub id: String,
    /// Markdown, on one line.
    pub text: String,
    /// Id of a membership: who worded it last. None: a recurring task, on its schedule.
    pub author: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CriterionDraft {
    /// Id of the criterion that stays. None: a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Markdown, 1 to 500 characters, on one line.
    pub text: String,
}

/// Fields left out keep their value. `null` empties an estimate, a due date or an assignee.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct IssueChange {
    /// 1 to 255 characters, on one line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Id of the team to move it to. It gets a new identifier there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// Id of one of the team's states. Left out when moving: the closest one there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<u8>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub estimate: Option<Option<u8>>,
    /// Such as `2026-12-31`.
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub due_date: Option<Option<String>>,
    /// Id of a membership in the workspace, of a member of the team.
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub assignee: Option<Option<String>>,
    /// All its labels: those left out are taken off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    /// Id of the issue it becomes a sub-issue of, never one of its own. `null`: none.
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub parent: Option<Option<String>>,
    /// Id of a project they see; the team joins it. Another project takes it out of its milestone.
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub project: Option<Option<String>>,
    /// Id of a milestone of the project it has then.
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub milestone: Option<Option<String>>,
    /// Id of a cycle of the team it has then, not over yet. Another team takes it out of its cycle.
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub cycle: Option<Option<String>>,
    /// Markdown, the whole text. It is merged with what others changed since `description_version`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The one read with the text that was changed. Required with a description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description_version: Option<i64>,
    /// `false` takes it in from triage, `true` puts it back there. Only members of its team.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triage: Option<bool>,
}

/// An issue that comes back on a schedule: one per project of its team each time, unless the last one there is
/// still open. Dates are RFC 3339, in UTC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecurringTask {
    pub id: String,
    /// Id of its team.
    pub team: String,
    pub name: String,
    /// Ids of projects of the team. Empty: all of them, those it joins later too.
    pub projects: Vec<String>,
    /// What each of its issues starts as.
    pub template: IssueTemplate,
    pub schedule: Schedule,
    pub paused: bool,
    /// None when paused.
    pub next_run_at: Option<String>,
    /// The next 5, none when paused.
    pub next_runs: Vec<String>,
    /// Ids of the memberships told of what it does.
    pub subscribers: Vec<String>,
    /// Id of a membership: who made it.
    pub created_by: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct IssueTemplate {
    /// 1 to 255 characters, on one line.
    pub title: String,
    /// Markdown.
    #[serde(default)]
    pub description: String,
    /// Ids of labels shared by the workspace or of the team, one of each group at most.
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub priority: Priority,
    /// Id of a membership, of a member of the team. An agent opens a session on each issue.
    #[serde(default)]
    pub assignee: Option<String>,
    /// What must be true for each issue to be done: up to 20 lines of Markdown, of 500 characters each.
    #[serde(default)]
    pub criteria: Vec<String>,
}

/// When a recurring task fires.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    /// 5 fields: minute, hour, day of the month, month, day of the week, such as `0 9 * * 1` for Mondays at 9:00.
    pub cron: String,
    /// An IANA name, such as `Europe/Paris`. A time the clock skips runs at the end of the gap; one it goes through
    /// twice runs once.
    pub time_zone: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewRecurringTask {
    /// 1 to 255 characters, on one line.
    pub name: String,
    /// Ids of projects of the team. Empty or left out: all of them, those it joins later too.
    #[serde(default)]
    pub projects: Vec<String>,
    pub template: IssueTemplate,
    pub schedule: Schedule,
    #[serde(default)]
    pub paused: bool,
    /// Ids of memberships in the workspace. Left out: who makes it.
    #[serde(default)]
    pub subscribers: Option<Vec<String>>,
}

/// Fields left out keep their value; `template` and `schedule` are given whole.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct RecurringTaskChange {
    /// 1 to 255 characters, on one line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// All of them. Empty: all those of the team.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projects: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<IssueTemplate>,
    /// A new one moves the next run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Schedule>,
    /// `true` pauses it; `false` resumes it from now, without the runs it missed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    /// All of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscribers: Option<Vec<String>>,
}

/// Why a recurring task ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RunTrigger {
    /// Its schedule came.
    Schedule,
    /// Someone pressed Run now.
    RunNow,
}

/// An issue a run of a recurring task created, or the open one that made it skip a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunIssue {
    /// Id of the project.
    pub project: String,
    /// Id of the issue.
    pub issue: String,
    /// Such as `ENG-123`. None when the issue is gone, or moved to another team.
    pub identifier: Option<String>,
    pub title: Option<String>,
}

/// One run of a recurring task: what it created, and the projects it skipped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecurringTaskRun {
    /// RFC 3339, in UTC.
    pub at: String,
    pub trigger: RunTrigger,
    /// Id of the membership that ran it. None for its schedule.
    pub by: Option<String>,
    pub created: Vec<RunIssue>,
    /// Projects where the last issue of the task is still open: the one there.
    pub skipped: Vec<RunIssue>,
}

/// Tells `null` from a field left out, which serde reads the same way.
fn given<'de, T: Deserialize<'de>, D: Deserializer<'de>>(value: D) -> Result<Option<Option<T>>, D::Error> {
    Option::deserialize(value).map(Some)
}

/// What happened to an issue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Activity {
    pub id: String,
    /// RFC 3339, in UTC.
    pub at: String,
    /// Id of a membership in the workspace. None: the server did it.
    pub actor: Option<String>,
    pub action: Action,
    /// What an `updated` changed.
    pub changes: Vec<FieldChange>,
    /// The pull request it followed.
    #[serde(default)]
    pub pull_request: Option<MovedBy>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Created,
    Updated,
    Trashed,
    Restored,
}

/// Values are written as in `Issue`: ids for a team, a state and an assignee. None: there was none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FieldChange {
    pub field: IssueField,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum IssueField {
    Team,
    /// It changes with the team.
    Identifier,
    Title,
    State,
    Priority,
    Estimate,
    DueDate,
    Assignee,
    /// Without its texts.
    Description,
    /// Values are JSON lists of ids, such as `["…","…"]`.
    Labels,
    /// This and those below: identifiers, such as `ENG-12`, as they were then.
    Parent,
    Blocks,
    BlockedBy,
    Relates,
    Duplicates,
    DuplicatedBy,
    /// Values are ids of projects.
    Project,
    /// Values are ids of milestones.
    Milestone,
    /// Values are ids of cycles.
    Cycle,
    /// Values are file names: an attachment added, or deleted.
    Attachments,
    /// `true` in triage, `false` taken in.
    Triage,
    /// Values are JSON lists of texts: what must be true for it to be done.
    Criteria,
    /// What an agent launched on it was told to do. There is no value before.
    Instructions,
}

/// How an issue stands to another, said from the first one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    Blocks,
    BlockedBy,
    Relates,
    Duplicates,
    DuplicatedBy,
}

impl RelationKind {
    pub const ALL: [Self; 5] = [Self::Blocks, Self::BlockedBy, Self::Relates, Self::Duplicates, Self::DuplicatedBy];

    /// As in the path of a relation, such as `blocked_by`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Blocks => "blocks",
            Self::BlockedBy => "blocked_by",
            Self::Relates => "relates",
            Self::Duplicates => "duplicates",
            Self::DuplicatedBy => "duplicated_by",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RelatedIssue {
    pub kind: RelationKind,
    /// Without its description.
    pub issue: Issue,
}

/// The issues an issue is linked to, in teams they see and out of the trash, without their descriptions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IssueLinks {
    pub parent: Option<Issue>,
    /// The first created first.
    pub children: Vec<Issue>,
    pub relations: Vec<RelatedIssue>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewRelation {
    pub kind: RelationKind,
    /// Id or identifier of the other issue, in a team they see.
    pub issue: String,
}

/// A tag on issues.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Label {
    pub id: String,
    /// Id of its team. None: the whole workspace shares it.
    pub team: Option<String>,
    /// Id of its group: an issue holds one label of a group at most.
    pub group: Option<String>,
    pub name: String,
    /// Such as `#5e6ad2`.
    pub color: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LabelGroup {
    pub id: String,
    /// Id of its team. None: the whole workspace shares it.
    pub team: Option<String>,
    pub name: String,
}

/// The labels one may see: those shared by the workspace, and those of the teams one sees.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Labels {
    /// By name.
    pub groups: Vec<LabelGroup>,
    /// By name.
    pub labels: Vec<Label>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewLabel {
    /// 1 to 64 characters, unique among those of the team, or among the shared ones.
    pub name: String,
    /// Such as `#5e6ad2`.
    pub color: String,
    /// Id of its team. None: shared by the workspace, which only its admins do.
    #[serde(default)]
    pub team: Option<String>,
    /// Id of a group of the same team, or a shared one for a shared label.
    #[serde(default)]
    pub group: Option<String>,
}

/// Fields left out keep their value. `"group": null` takes it out of its group.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct LabelChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub group: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewLabelGroup {
    /// 1 to 64 characters, unique among the groups of the team, or among the shared ones.
    pub name: String,
    /// Id of its team. None: shared by the workspace, which only its admins do.
    #[serde(default)]
    pub team: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LabelGroupChange {
    pub name: String,
}

/// A named filter over the issues of a team, as its list shows them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SavedView {
    pub id: String,
    /// Id of the team whose issues it shows.
    pub team: String,
    pub name: String,
    /// Id of the membership that made it: the only one to see it when it is personal.
    pub owner: String,
    /// Seen by whoever sees the team. Otherwise personal.
    pub shared: bool,
    pub filter: ViewFilter,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewSavedView {
    /// Id of a team they see. Sharing with it is for its members and the admins of the workspace.
    pub team: String,
    /// 1 to 64 characters.
    pub name: String,
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub filter: ViewFilter,
}

/// Fields left out keep their value. Its owner changes it, and the admins of the workspace a shared one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct SavedViewChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared: Option<bool>,
    /// The whole filter: it replaces the one saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<ViewFilter>,
}

/// Which issues of the team a view keeps, and how it shows them: what the filter and display menus of an issue list
/// hold. Fields left out take their default, so that a filter saved before a field existed still reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ViewFilter {
    /// Without any, every issue is kept.
    #[serde(skip_serializing_if = "Conditions::is_empty")]
    pub conditions: Conditions,
    pub tab: IssueTab,
    /// Done and canceled issues are left out.
    pub hide_closed: bool,
    pub group: IssueGrouping,
    pub order: IssueOrdering,
    /// Columns of states instead of lines.
    pub board: bool,
    /// What gathers the issues of each group again. `none` and the grouping itself are kept as `null`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_group: Option<IssueGrouping>,
    /// The order, upside down.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reverse: bool,
    /// Grouped by state, those no issue is in show too.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub empty_groups: bool,
}

impl ViewFilter {
    /// Without a sub-grouping that gathers nothing, nor an empty group of conditions.
    #[must_use]
    pub fn tidy(mut self) -> Self {
        self.conditions = self.conditions.tidy();
        let group = self.group;
        self.sub_group = self.sub_group.filter(|sub| *sub != IssueGrouping::None && *sub != group);
        self
    }
}

/// The tabs of a team's issues.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum IssueTab {
    #[default]
    All,
    /// Started or not yet.
    Active,
    Backlog,
    /// What waits to be taken in.
    Triage,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum IssueGrouping {
    #[default]
    State,
    Priority,
    Assignee,
    None,
    /// The CI status of their open merge requests.
    Ci,
    Project,
    Cycle,
    /// The first label they hold.
    Label,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum IssueOrdering {
    #[default]
    Priority,
    /// The last created first.
    Created,
    /// The last updated first.
    Updated,
    /// The soonest first, those without one last.
    DueDate,
}

/// A file added to an issue, or to one of its comments. Download it from
/// `/api/v1/workspaces/{workspace}/attachments/{id}`; an image `rules::has_preview` takes is also shown at
/// `…/{id}/preview`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Attachment {
    pub id: String,
    pub issue: String,
    /// The comment it was added with, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub file_name: String,
    /// From the extension of its name; `application/octet-stream` when unknown.
    pub content_type: String,
    /// In bytes.
    pub size: u64,
    pub uploaded_by: String,
    pub created_at: String,
}

/// What a link points to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    MergeRequest,
    Issue,
    Pipeline,
    /// A page, such as one published on Vitrine. It has no state.
    Page,
}

/// Where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LinkProvider {
    Github,
    Gitlab,
    /// Codeberg is one.
    Forgejo,
    Gitea,
    Bitbucket,
    Vitrine,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    Open,
    Draft,
    Merged,
    Closed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CiStatus {
    #[default]
    None,
    Pending,
    Running,
    Success,
    Failure,
    Canceled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Approved,
    ChangesRequested,
}

/// Which version of the file the line of a note is of.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// As it was before the change.
    Old,
    #[default]
    New,
}

/// A remark on a line of the diff.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReviewNote {
    pub path: String,
    /// From 1.
    pub line: i32,
    #[serde(default)]
    pub side: Side,
    pub text: String,
}

/// What a person decided on a merge request, at one commit. It counts while it is neither `outdated` nor `replaced`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Review {
    pub id: String,
    /// The URL of the merge request, as in the links of the issue.
    pub url: String,
    /// The session behind the merge request at the time, if any.
    pub session: Option<String>,
    /// The commit they read.
    pub head: String,
    /// Id of the attachment they read, the diff at that commit. None once the merge request is merged or closed.
    pub diff: Option<String>,
    /// Id of the member. None: a rule approved it, and nobody looked: `rule`.
    pub author: Option<String>,
    #[serde(default)]
    pub rule: Option<RuleSignature>,
    pub verdict: Verdict,
    /// Markdown, maybe empty.
    pub text: String,
    pub notes: Vec<ReviewNote>,
    /// RFC 3339, in UTC.
    pub created_at: String,
    /// The merge request is at another commit now, or is no longer linked.
    pub outdated: bool,
    /// A later review is of the same commit.
    pub replaced: bool,
    /// The application they decided through, by its name. None: Bento itself.
    #[serde(default)]
    pub via: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewReview {
    /// The URL of a merge request linked to the issue.
    pub url: String,
    /// The commit that was read: the `head` of the link.
    pub head: String,
    pub verdict: Verdict,
    /// Markdown. To ask for changes, a text or a note is needed.
    #[serde(default)]
    pub text: String,
    /// 100 at most. With the text, 16 KiB at most.
    #[serde(default)]
    pub notes: Vec<ReviewNote>,
}

/// Why the agent behind a merge request was not launched again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum NotSentBack {
    /// The reviewer may not start this agent.
    NotGranted,
    /// It has a session open on the issue already.
    Busy,
    /// It is deactivated, or no longer sees the issue.
    Gone,
    /// What agents may spend this month is spent, or this one says no cost where one is wanted.
    OverBudget,
}

/// A review was kept. Neither `session` nor `not_sent_back`: it approved, or no agent made the merge request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReviewSubmitted {
    /// Those of the issue, the last first.
    pub reviews: Vec<Review>,
    /// The session the agent goes on in.
    pub session: Option<String>,
    pub not_sent_back: Option<NotSentBack>,
}

/// Something outside Bento attached to an issue, and maybe to one of its sessions: a merge request, a pipeline, a
/// page. Its URL is unique on the issue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ExternalLink {
    pub issue: String,
    /// The session that made it, if any.
    pub session: Option<String>,
    pub kind: LinkKind,
    pub provider: LinkProvider,
    pub url: String,
    pub title: Option<String>,
    /// None for a `page`.
    pub state: Option<LinkState>,
    /// The commit a merge request is at: its CI and its diff are of this one. None when who wrote it did not say.
    pub head: Option<String>,
    pub ci_status: CiStatus,
    /// The run of the CI.
    pub ci_url: Option<String>,
    /// One of the issue's attachments: the diff of a merge request, the capture of a page.
    pub attachment: Option<String>,
    /// When its attachment was uploaded, RFC 3339 in UTC.
    pub attachment_at: Option<String>,
    /// It can be merged from Bento, once approved.
    #[serde(default)]
    pub mergeable: bool,
    /// The last merge someone asked for.
    #[serde(default)]
    pub merge: Option<LinkMerge>,
    pub updated_at: String,
}

/// Where a merge someone asked for is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MergeState {
    /// The integration that writes the link is to do it.
    Asked,
    /// Called off: the merge request moved or closed before it was done, or changes were asked for.
    Outdated,
    /// The forge said no: `refusal`. It is not tried again until someone asks again.
    Refused,
}

/// A merge someone asked for, of the commit that was approved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkMerge {
    /// The only commit to merge.
    pub head: String,
    /// The member who asked. None: a rule did, `rule`.
    pub by: Option<String>,
    #[serde(default)]
    pub rule: Option<RuleSignature>,
    /// Of a rule only: the SHA-256, in hex, of the diff it read. Merge nothing if the diff is not this one any more, nor
    /// without a CI that succeeded.
    #[serde(default)]
    pub diff_sha256: Option<String>,
    /// RFC 3339 in UTC.
    pub at: String,
    /// What the merge commit is to say: who asked, and the issue.
    pub message: String,
    pub state: MergeState,
    /// Why not, in the words of the forge.
    pub refusal: Option<String>,
    /// The application it was asked through, by its name. None: Bento itself.
    #[serde(default)]
    pub via: Option<String>,
}

/// The rule that decided in place of a person (ADR-0040).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RuleSignature {
    /// Its name then.
    pub name: String,
    /// Id of the member who had written it.
    pub author: String,
}

/// What may merge without a person: all of it must hold, with a CI that succeeded, a proof for each criterion of the
/// issue, and no path that needs a person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MergeRuleDetails {
    pub name: String,
    /// Ids of agents: one of them made the merge request.
    pub agents: Vec<String>,
    /// Ids of labels: the issue has them all, and a person put them there.
    pub labels: Vec<String>,
    /// Every file is one of these: `docs/**`, `**/*.md`, `Cargo.toml`. `*` stays in a folder, `**` goes through them.
    pub paths: Vec<String>,
    /// The most lines, added and removed.
    pub max_lines: i32,
    /// It may change the files that pin dependencies, such as `Cargo.lock`.
    #[serde(default)]
    pub lock_files: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MergeRule {
    pub id: String,
    pub details: MergeRuleDetails,
    /// Otherwise it is in dry run: it only says what it would have done.
    pub on: bool,
    /// Id of the member who wrote it last.
    pub author: String,
    /// How many times it would have approved a commit that a person decided on, since it was last written.
    pub tried: i64,
    /// Of those, how many the person approved.
    pub agreed: i64,
}

/// What holds for all the rules of a workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MergeRuling {
    /// No rule approves anything, whether it is on or not.
    pub stopped: bool,
    /// Id of the agent whose key `bento-git` uses, the only one the rules believe. None: they look at nothing.
    pub forge: Option<String>,
    /// These need a person whatever the rules say, with all there is under them. A name without `/` holds at any depth.
    pub person_paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MergeRules {
    pub ruling: MergeRuling,
    /// The oldest first.
    pub rules: Vec<MergeRule>,
    /// How many times a rule is compared to a person before it may be turned on.
    pub trials: i64,
}

/// Turns a rule on or off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SwitchMergeRule {
    pub on: bool,
}

/// Why a rule leaves a merge request to a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MergeDoubt {
    /// A draft, or `bento-git` may not merge there.
    NotReady,
    /// Its CI did not succeed, or there is none.
    Ci,
    /// Linked to other issues too.
    OtherIssues,
    /// No person put a label there.
    Label,
    /// No criterion, or one that no person wrote.
    Criteria,
    /// A criterion without a proof at this commit.
    Unproved,
    /// No diff of this commit from `bento-git`.
    NoDiff,
    /// The diff is too large.
    Cut,
    /// A binary file, a symbolic link, a strange name.
    Unreadable,
    PersonPath,
    LockFile,
    /// A path the rule does not allow.
    Path,
    Lines,
}

/// What a rule says of a merge request at a commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MergeRuleSaid {
    /// Id of the rule.
    pub rule: String,
    pub name: String,
    /// Of the link.
    pub url: String,
    pub head: String,
    /// None: it would approve it, or did.
    pub doubt: Option<MergeDoubt>,
    /// What it is about: a path, a criterion, a number of lines.
    pub about: Option<String>,
}

/// Asks for a merge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AskMerge {
    /// Of the link.
    pub url: String,
    /// The commit that was approved.
    pub head: String,
}

/// Says that a merge was not done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RefuseMerge {
    /// Of the link.
    pub url: String,
    /// The commit it was asked for.
    pub head: String,
    /// The words of the forge, 1000 characters at most.
    pub reason: String,
}

/// A link to add to an issue, or to change: the one at its URL.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkUpsert {
    pub url: String,
    pub kind: LinkKind,
    /// None: guessed from the URL, `other` when it does not tell.
    pub provider: Option<LinkProvider>,
    pub title: Option<String>,
    /// Not for a `page`.
    pub state: Option<LinkState>,
    /// The commit a merge request is at, whose CI and diff these are.
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub ci_status: CiStatus,
    pub ci_url: Option<String>,
    /// A session of this issue.
    pub session: Option<String>,
    /// An attachment of this issue: it replaces the one the link had, which is deleted. None: it keeps it.
    pub attachment: Option<String>,
    /// Once merged, the commits it brought to its target branch, 300 at most, instead of those the link had. Empty:
    /// it keeps them.
    #[serde(default)]
    pub commits: Vec<String>,
    /// There were too many commits: `commits` only has the one it was merged as.
    #[serde(default)]
    pub commits_partial: bool,
    /// Whoever writes it merges it when `merge` asks for it. None: as before.
    #[serde(default)]
    pub mergeable: Option<bool>,
    /// Once merged, another merge request reverted it. None: as before.
    #[serde(default)]
    pub undone: Option<bool>,
    /// A merge request moves the issue as its team chose, and this says whether its merge closes the issue. None: the
    /// issue stays where it is, as for one merged long ago.
    #[serde(default)]
    pub closes: Option<bool>,
}

/// Where the issues of a team go along with the pull requests linked to them: ids of its states. None: they stay. An
/// issue never goes back, nor moves once completed or canceled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PullRequestStates {
    pub draft: Option<String>,
    pub open: Option<String>,
    /// Once the last pull request of the issue is over, if one of them was merged.
    pub merged: Option<String>,
    /// In place of `merged`: a merge that says it closes the issue moves it to the first completed state. So it is for a
    /// team that chose nothing.
    pub merged_completes: bool,
}

/// The pull request that moved an issue, as it was then.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MovedBy {
    pub url: String,
    pub title: Option<String>,
    pub state: LinkState,
}

/// A link that brought a commit to its target branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CommitLink {
    pub link: ExternalLink,
    /// It had too many commits: the others do not lead to it.
    pub partial: bool,
}

/// What agents may spend. Money is in millionths of a US dollar, as the runners say it. A limit left out: none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Budget {
    /// Past it, a session is canceled.
    #[serde(default)]
    pub session_micros: Option<i64>,
    /// Past it, no session opens nor starts until the next month, in UTC.
    #[serde(default)]
    pub month_micros: Option<i64>,
    /// How many sessions run at once: the others wait.
    #[serde(default)]
    pub running: Option<i32>,
    /// Refuses an agent whose last session that succeeded said no cost.
    #[serde(default)]
    pub priced_only: bool,
}

/// A budget, with what counts against it now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BudgetUse {
    pub budget: Budget,
    /// By the sessions opened this month, in UTC.
    pub spent_micros: i64,
    pub running: i64,
}

/// What became of the work of the agents of a team. No figure is about a person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AgentResults {
    /// How far back: the issues an agent first worked on since then.
    pub days: u16,
    /// By name, then model: agents do not get the same issues, so this is no ranking.
    pub agents: Vec<AgentResult>,
}

/// The results of an agent with one model. A merge request counts for each agent with a session behind it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AgentResult {
    /// Id of the agent's membership.
    pub agent: String,
    pub name: String,
    /// As its runner says. None: it did not.
    pub model: Option<String>,
    /// 10 finished issues or more. Under that, a share says nothing: show the counts.
    pub enough: bool,
    /// Its sessions, by how they ended. `open`: not yet.
    pub open: u32,
    pub succeeded: u32,
    pub failed: u32,
    pub canceled: u32,
    /// Sessions that ended without their runner saying a cost: not free, not known.
    pub without_cost: u32,
    /// Issues it worked on.
    pub issues: u32,
    /// Those with no open session of its, nor open merge request.
    pub finished: u32,
    /// Finished, with a merge request merged.
    pub merged: u32,
    /// Finished, without any merge request.
    pub without_request: u32,
    /// Its merge requests that were reviewed in Bento.
    pub reviewed: u32,
    /// Those the first review approved.
    pub approved_first: u32,
    /// How many reviews until the approval, the median.
    pub rounds: Option<f32>,
    /// What its finished issues cost, those not merged too, by issue merged. Millionths of a US dollar, as the runners
    /// say. An issue with a session `without_cost` is not in it. None: no issue of known cost was merged.
    pub cost_per_merged_micros: Option<i64>,
    /// From the launch to the first review, the median.
    pub review_hours: Option<f32>,
    /// How long the sessions of its finished issues waited for an answer, in all.
    pub waited_hours: f32,
    /// Its merged merge requests that were reverted.
    pub undone: u32,
    /// Its finished issues by label, the most frequent first.
    pub labels: Vec<LabelResult>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LabelResult {
    /// Id of the label.
    pub label: String,
    pub name: String,
    pub finished: u32,
    pub merged: u32,
}

/// Why commits are there: the merge request that brought them, and what was asked, decided and approved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Why {
    /// Those asked about that it brought.
    pub commits: Vec<String>,
    /// It had too many commits: the others do not lead to it.
    pub partial: bool,
    pub link: ExternalLink,
    /// Id of the issue: its discussion is read with it.
    pub issue: String,
    /// Such as `ENG-123`.
    pub identifier: String,
    pub title: String,
    pub criteria: Vec<Criterion>,
    /// The agent's sessions behind it, the first round first. Empty: a person made it.
    pub sessions: Vec<WhySession>,
    /// The review that approved its last commit. None: no one did in Bento.
    pub approval: Option<Review>,
}

/// A session behind a merge request: what it did, and what was decided.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WhySession {
    pub id: String,
    /// Id of the agent's membership.
    pub agent: String,
    pub started_by: Option<String>,
    pub summary: Option<String>,
    pub decisions: Vec<Decision>,
}

/// Where an issue is on a forge: the number of an issue of a repository. Unique in a workspace: sync finds the Bento
/// issue behind a forge issue by it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ExternalRef {
    pub provider: LinkProvider,
    /// Such as `owner/name`.
    pub repository: String,
    pub number: u64,
}

/// A forge or a page host on a domain of its own, such as a self-hosted Forgejo: links to it are known to be its.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Forge {
    /// Such as `git.example.com`, without a port.
    pub host: String,
    /// Not `other`.
    pub provider: LinkProvider,
}

/// What someone said about an issue, in Markdown. A reply answers a comment that is not itself a reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Comment {
    pub id: String,
    /// Id of the issue.
    pub issue: String,
    pub parent: Option<String>,
    /// Id of a membership in the workspace.
    pub author: String,
    /// Empty once deleted.
    pub body: String,
    /// RFC 3339, in UTC, as the other dates.
    pub created_at: String,
    pub edited_at: Option<String>,
    /// A deleted comment is still shown when someone answered it.
    pub deleted_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewComment {
    pub body: String,
    /// The comment it answers.
    #[serde(default)]
    pub parent: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CommentChange {
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ActivityPage {
    /// The oldest first, 100 at most.
    pub activity: Vec<Activity>,
    /// Send it as `after` to get the following ones. None on the last page.
    pub next: Option<String>,
}

/// What the server tells about a workspace, as it changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LiveMessage {
    /// Load the workspace again: the first time, after a long absence, or when they see other teams than before.
    /// What changes after `last` follows.
    Reload { last: i64 },
    /// In order. `last` is the number to connect again with. Empty: what changed is not for them.
    Changes { last: i64, changes: Vec<Change> },
    /// The answer to `open`. `update` is what they lack, `has` what the server holds, for them to send back what
    /// it lacks. `edits` follow.
    Document { issue: String, update: Bytes, has: Bytes },
    /// What was written in an open document, by them too: their own edit is saved once it comes back.
    Edits { issue: String, updates: Vec<Bytes> },
    /// They may not open this document, or write in it any more, or it cannot take what they sent: that is lost.
    DocumentClosed { issue: String },
    /// Someone else has the document open, or moved in it. Forget them after `gone`, or once the connection is lost.
    Here { issue: String, person: Viewer },
    /// The `connection` of someone who left.
    Gone { issue: String, connection: String },
}

/// Someone who has a document open. One person may have several connections.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Viewer {
    pub connection: String,
    /// Id of their membership in the workspace.
    pub member: String,
    pub name: String,
    /// None: they only read.
    pub selection: Option<Selection>,
}

/// Where someone writes. Both ends are Yjs relative positions, encoded as v1; `focus` is the one with the caret.
/// Empty: the start of the document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Selection {
    pub anchor: Bytes,
    pub focus: Bytes,
}

/// What a client asks on the same connection, to write a description with others. Documents are Yjs documents,
/// whose text named `markdown` is the description; updates and state vectors are encoded as v1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LiveRequest {
    /// Follow the description of an issue. `has`: the state vector of the copy they hold.
    Open {
        issue: String,
        #[serde(default)]
        has: Option<Bytes>,
    },
    /// Write in an open document. The whole message takes 2 MiB at most.
    Edit {
        issue: String,
        update: Bytes,
    },
    Close {
        issue: String,
    },
    /// Tell the others where they are in an open document. It is never stored.
    Here {
        issue: String,
        #[serde(default)]
        selection: Option<Selection>,
    },
}

/// Written in base64.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(value_type = String, format = Byte))]
#[serde(into = "String", try_from = "String")]
pub struct Bytes(pub Vec<u8>);

impl From<Bytes> for String {
    fn from(bytes: Bytes) -> Self {
        BASE64_STANDARD.encode(bytes.0)
    }
}

impl TryFrom<String> for Bytes {
    type Error = base64::DecodeError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        BASE64_STANDARD.decode(text).map(Self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// What an issue has become, in the trash or not, without its description.
    Issue(Box<Issue>),
    /// Deleted for good, or moved to a team they do not see.
    IssueGone { id: String },
    /// What a team has become, or who is in it.
    Team(Team),
    /// A comment was written, edited or deleted.
    Comment(Box<Comment>),
    /// Labels or their groups changed: read them again.
    Labels,
    /// Projects they see changed, or their milestones: read them again.
    Projects,
    /// Their inbox changed: load it again.
    Inbox,
    /// What needs them may have changed: load it again.
    Attention,
    /// The cycles of a team changed, or how it schedules them: read them again.
    Cycles { team: String },
    /// A session of an agent on this issue changed, or did something: read them again.
    AgentSessions { issue: String },
    /// Saved views they see changed: read them again.
    Views,
    /// The links of this issue changed: read them again.
    Links { issue: String },
    /// The AI suggestion about this issue changed: read it again.
    Suggestion { issue: String },
    /// The initiatives changed: read them again.
    Initiatives,
    /// Docs they see changed: read them again.
    Docs,
    /// The states of a team changed: read them again.
    States { team: String },
}

/// Why someone is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    /// The issue was assigned to them.
    Assigned,
    /// Someone commented on an issue they follow.
    Commented,
    /// An issue they follow moved to another state: `from`, `to`.
    StateChanged,
    /// An issue of a recurring task they follow was closed by itself, its run having nothing to do: `comment` says
    /// what the run found.
    AutoClosed,
    /// An agent's session on the issue waits for an answer they may give: they own it, or were invited to.
    AnswerWanted,
    /// A session they own ended with a merge request to review.
    ReviewWanted,
    /// The forge refused a merge they asked for: the issue's links say why.
    MergeRefused,
    /// The deadline of an issue they are assigned to, or of their team's when it has none, is near: `due_at`.
    SlaNear,
    /// That deadline was missed: `due_at`.
    SlaMissed,
    /// 80 % of what agents may spend this month is spent. For the admins.
    BudgetNear,
    /// Someone named them, with `@`, in a comment, then in `comment`, or in the description of the issue.
    Mentioned,
    /// They asked to be reminded of the issue.
    Reminder,
}

/// Something someone is told about, in their inbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Notification {
    pub id: String,
    pub kind: NotificationKind,
    /// Who did it. None: the server.
    pub actor: Option<NotificationActor>,
    pub issue: Option<NotificationIssue>,
    /// The comment, while it is not deleted.
    pub comment: Option<String>,
    /// The state before, for `state_changed`.
    pub from: Option<String>,
    /// The state after, for `state_changed`.
    pub to: Option<String>,
    /// RFC 3339, in UTC.
    pub created_at: String,
    /// None: unread.
    pub read_at: Option<String>,
    /// Out of the inbox until then. RFC 3339, in UTC.
    #[serde(default)]
    pub snoozed_until: Option<String>,
    /// When it last came back from being snoozed.
    #[serde(default)]
    pub returned_at: Option<String>,
}

/// When a snoozed notification comes back, or a reminder arrives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Snooze {
    /// RFC 3339, with any offset, such as `2026-12-31T09:00:00+01:00`. In the future.
    pub until: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotificationActor {
    /// Id of their membership.
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
}

/// Enough of the issue to show it in the inbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotificationIssue {
    pub id: String,
    /// `ENG-123`.
    pub identifier: String,
    pub title: String,
    pub state: String,
    pub category: StateCategory,
    pub color: String,
}

/// Why something waits for a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AttentionKind {
    /// A session waits for an answer they may give.
    Answer,
    /// An open merge request, of a session or an issue of theirs, that no one reviewed at its commit. One whose CI
    /// still runs is not there yet.
    Review,
    /// A session of theirs failed, and none came after it on the issue.
    Failed,
}

/// A merge request to review.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ToReview {
    pub url: String,
    pub title: Option<String>,
    /// The commit it is at, to send with the review.
    pub head: String,
    pub ci_status: CiStatus,
    pub ci_url: Option<String>,
    /// The size of its diff, in bytes, when Bento has it.
    pub diff_bytes: Option<i64>,
}

/// Something that waits for them, with enough to decide.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AttentionItem {
    pub id: String,
    pub kind: AttentionKind,
    /// RFC 3339, in UTC.
    pub since: String,
    pub issue: NotificationIssue,
    pub session: Option<String>,
    /// None: a person made the merge request.
    pub agent: Option<NotificationActor>,
    /// For an answer: what the agent asks.
    pub question: Option<String>,
    /// The answers to pick from; empty: any text.
    pub choices: Vec<String>,
    /// How the session ended, in its words.
    pub summary: Option<String>,
    /// For a review: the merge request.
    pub review: Option<ToReview>,
    /// How many criteria the issue has.
    pub criteria: i64,
    /// How many of them the agent says are met, as they are worded now and at this commit.
    pub proved: i64,
    /// Of the session, in millionths of a dollar.
    pub cost_micros: i64,
}

/// Answers first, then the reviews whose CI is green, then the rest; the oldest first in each.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AttentionPage {
    /// 50 at most.
    pub items: Vec<AttentionItem>,
    /// How many there are in all.
    pub count: usize,
    /// To send as `after` for the next ones. None: these are the last.
    pub next: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReadChange {
    pub read: bool,
}

/// Whether someone hears of what happens to an issue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Subscription {
    pub subscribed: bool,
}

/// Whether someone follows a recurring task, and how.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecurringTaskSubscription {
    /// Told when one of its issues closes by itself.
    pub subscribed: bool,
    /// Also follows every issue it creates, from the next one.
    pub occurrences: bool,
}

/// How to follow a recurring task.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecurringTaskFollow {
    /// Every issue it creates too, not only its auto-closes.
    pub occurrences: bool,
}

/// Where uploaded files are kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Storage {
    /// One line, such as `S3 · bucket bento on http://localhost:9000`.
    pub description: String,
    /// Why the storage does not answer. None when it works.
    pub error: Option<String>,
    pub files: u64,
    pub settings: Vec<StorageSetting>,
}

impl Storage {
    pub fn setting(&self, key: &str) -> Option<&StorageSetting> {
        self.settings.iter().find(|s| s.key == key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StorageSetting {
    /// `backend`, `fs_path`, `s3_endpoint`, `s3_region`, `s3_bucket`, `s3_access_key_id`, `s3_secret_access_key` or
    /// `attachment_max_mb`.
    pub key: String,
    /// Always empty for a secret.
    pub value: String,
    pub is_set: bool,
    /// The environment variable that sets it, and locks it here.
    pub set_by: Option<String>,
}

/// Settings left out keep their value.
#[derive(Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct StorageChange {
    /// `fs` or `s3`.
    pub backend: Option<String>,
    pub fs_path: Option<String>,
    pub s3_endpoint: Option<String>,
    pub s3_region: Option<String>,
    pub s3_bucket: Option<String>,
    pub s3_access_key_id: Option<String>,
    /// Empty keeps the current one.
    pub s3_secret_access_key: Option<String>,
    /// The size limit of an attachment, in MB, from 1 to 1024.
    pub attachment_max_mb: Option<String>,
    /// `on`: an attachment is downloaded straight from the bucket, by a link signed for 5 minutes.
    /// The bucket must be reachable from where people are. `off` by default.
    pub s3_direct_downloads: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StorageSaved {
    /// Files copied to the new storage.
    pub copied: u64,
    pub storage: Storage,
}

/// How the server sends email: to reset passwords.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Email {
    /// A host and an address to send from are set.
    pub configured: bool,
    /// Why the server does not answer, or refuses the credentials. None when it works, or nothing is set.
    pub error: Option<String>,
    /// `smtp_host`, `smtp_port`, `smtp_security`, `smtp_username`, `smtp_password` and `smtp_from`.
    pub settings: Vec<StorageSetting>,
}

impl Email {
    pub fn setting(&self, key: &str) -> Option<&StorageSetting> {
        self.settings.iter().find(|s| s.key == key)
    }
}

/// Settings left out keep their value. All empty turns email off.
#[derive(Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct EmailChange {
    pub smtp_host: Option<String>,
    /// 587 by default.
    pub smtp_port: Option<String>,
    /// `starttls` (the default), `tls`, or `none` on a trusted network only.
    pub smtp_security: Option<String>,
    pub smtp_username: Option<String>,
    /// Empty keeps the current one.
    pub smtp_password: Option<String>,
    /// Who the email is from, such as `Bento <bento@example.com>`.
    pub smtp_from: Option<String>,
}

/// Where a project is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    #[default]
    Backlog,
    Planned,
    Started,
    Paused,
    Completed,
    Canceled,
}

impl ProjectStatus {
    /// In the order of the lists.
    pub const ALL: [Self; 6] =
        [Self::Backlog, Self::Planned, Self::Started, Self::Paused, Self::Completed, Self::Canceled];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Backlog => "Backlog",
            Self::Planned => "Planned",
            Self::Started => "In Progress",
            Self::Paused => "Paused",
            Self::Completed => "Completed",
            Self::Canceled => "Canceled",
        }
    }
}

/// How far some issues went. Canceled ones are not counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Progress {
    pub issues: u32,
    /// Started and not completed.
    pub started: u32,
    pub completed: u32,
}

impl Progress {
    /// From 0 to 100, rounded down.
    pub fn percent(self) -> u32 {
        self.completed.saturating_mul(100).checked_div(self.issues).unwrap_or(0)
    }
}

/// How a team schedules its cycles. Cycles start at midnight UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CycleSettings {
    /// How long one lasts, 1 to 8.
    pub weeks: u8,
    /// Weeks between two, 0 to 4.
    pub cooldown: u8,
    /// 0 is Monday, 6 Sunday.
    pub start_day: u8,
    /// How many are planned ahead, 1 to 8.
    pub upcoming: u8,
}

impl Default for CycleSettings {
    fn default() -> Self {
        Self { weeks: 2, cooldown: 0, start_day: 0, upcoming: 2 }
    }
}

/// Weeks a team works in. Its unfinished issues go to the next one when it ends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Cycle {
    pub id: String,
    pub team: String,
    /// 1 for the first of the team.
    pub number: u32,
    /// `None`: it goes by its number.
    pub name: Option<String>,
    pub starts_at: String,
    /// The moment it ends, the next day at midnight.
    pub ends_at: String,
    /// Its first and last days, such as `2026-12-21` and `2027-01-03`.
    pub starts_on: String,
    pub ends_on: String,
    /// Where it stands when it was read.
    pub state: CycleState,
    /// Days until it ends, today included, while it runs; 0 otherwise.
    pub days_left: u32,
    /// When its unfinished issues went to the next one.
    pub closed_at: Option<String>,
    /// How many went then.
    pub moved: u32,
    pub progress: Progress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CycleState {
    Past,
    Current,
    Upcoming,
}

impl Cycle {
    /// Its name, or `Cycle 3`.
    pub fn title(&self) -> String {
        self.name.clone().unwrap_or_else(|| format!("Cycle {}", self.number))
    }
}

/// How AI suggestions are made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AiMode {
    #[default]
    Off,
    /// A session of an agent, which one of its runners takes.
    Agent,
    /// The server calls the model the workspace set.
    Llm,
}

/// Minutes to finish an issue of each priority. Left out: no deadline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Slas {
    pub urgent: Option<u32>,
    pub high: Option<u32>,
    pub medium: Option<u32>,
    pub low: Option<u32>,
}

/// How a team handles its flow of issues: triage, deadlines, AI.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct TeamFlow {
    /// What people outside the team create waits in its triage queue.
    pub triage: bool,
    /// 1 minute to a year each. A new deadline counts for the issues changed from then.
    pub slas: Slas,
    /// `None`: as the workspace says.
    pub ai: Option<AiMode>,
    /// Id of the agent that suggests when it runs as `agent`. `None`: the workspace's.
    pub ai_agent: Option<String>,
}

/// How a workspace makes AI suggestions, unless a team chose otherwise.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WorkspaceAi {
    pub mode: AiMode,
    /// Id of the agent that suggests when it runs as `agent`.
    pub agent: Option<String>,
    /// An OpenAI-compatible chat completions URL, such as `https://api.openai.com/v1/chat/completions`, or Anthropic's,
    /// `https://api.anthropic.com/v1/messages`.
    pub llm_url: Option<String>,
    pub llm_model: Option<String>,
    /// Whether a key is kept. It is never shown again.
    pub llm_key_set: bool,
}

/// What to change. A key left out keeps the one kept, unless the URL goes to another host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct WorkspaceAiChange {
    pub mode: AiMode,
    pub agent: Option<String>,
    /// http:// or https://, of a public address.
    pub llm_url: Option<String>,
    pub llm_model: Option<String>,
    /// Sent once: stored sealed with the instance key. Empty takes it away.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub llm_key: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SuggestionStatus {
    Pending,
    Ready,
    /// It could not be made: `error` says why, or the agent's session ended without it.
    Failed,
}

/// What an agent or a model suggests about an issue. Nothing changes the issue until a person applies it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct SuggestionAnswer {
    /// A few sentences, at most 2000 characters.
    pub summary: Option<String>,
    /// Ids of issues it may duplicate, the likeliest first, 5 at most.
    pub duplicates: Vec<String>,
    pub priority: Option<Priority>,
    /// Ids of labels shared by the workspace or of the team.
    pub labels: Vec<String>,
    /// Id of a member of the team.
    pub assignee: Option<String>,
    /// What must be true for it to be done, that its criteria do not say yet: as `rules::CRITERIA_INVALID` wants them.
    pub criteria: Vec<String>,
    /// It could not suggest: why. The rest is then left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The last suggestion asked about an issue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Suggestion {
    pub issue: String,
    pub status: SuggestionStatus,
    /// `agent` or `llm`.
    pub via: AiMode,
    /// The agent's session, when `via` is `agent`.
    pub session: Option<String>,
    /// Who asked. None: the server, when the issue came in triage.
    pub asked_by: Option<String>,
    pub asked_at: String,
    pub summary: Option<String>,
    pub duplicates: Vec<String>,
    pub priority: Option<Priority>,
    pub labels: Vec<String>,
    pub assignee: Option<String>,
    #[serde(default)]
    pub criteria: Vec<String>,
    pub error: Option<String>,
}

/// What a draft is of, and what the model reads for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DraftKind {
    /// An issue being written: `title` and `text`, said better.
    Issue,
    /// A piece of Markdown, such as a comment or a block of a description: `text`, said better.
    #[default]
    Text,
    /// What an agent is told to do next on the issue `about`: from `text`, the last run and the reviews.
    Instructions,
    /// What was said on the issue `about`, in short.
    Discussion,
    /// The sub-issues the issue `about` could be split into.
    Split,
    /// How the project `about` goes.
    Project,
    /// How the cycle `about` goes.
    Cycle,
    /// Where to start reading the open merge request of the issue `about`, at `url` when it has several.
    Review,
    /// What the numbers of the team's charts, in `text`, say.
    Insights,
}

/// Asks the model of the workspace to write something, for a person to read, change and save themselves.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewDraft {
    pub kind: DraftKind,
    /// Id of what it is about. An issue may go by its identifier.
    #[serde(default)]
    pub about: Option<String>,
    /// Id of the team the text is for, whose choice of AI counts. Left out: the workspace's.
    #[serde(default)]
    pub team: Option<String>,
    #[serde(default)]
    pub title: String,
    /// At most 20,000 characters.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub url: Option<String>,
    /// `en` or `fr`: what a summary is written in. Left out: the language of what it is about.
    #[serde(default)]
    pub language: Option<String>,
}

/// What the model wrote. Bento keeps nothing of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Draft {
    /// Of an issue.
    pub title: Option<String>,
    /// Markdown. Empty for a split.
    pub text: String,
    /// Of a split, 10 at most.
    pub issues: Vec<DraftIssue>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DraftIssue {
    pub title: String,
    pub description: String,
}

/// The cycles of a team, first first, and how it schedules them: `None` when it has none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TeamCycles {
    pub settings: Option<CycleSettings>,
    pub cycles: Vec<Cycle>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CycleChange {
    /// Empty or `null`: it goes by its number again.
    pub name: Option<String>,
}

/// What some issues held at a moment, by count and by estimate. Canceled ones are not counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Tally {
    pub issues: u32,
    /// The sum of their estimates.
    pub points: u32,
    pub done: u32,
    pub done_points: u32,
}

/// One day of a cycle, counted at its end, or now for today.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BurnupDay {
    /// Such as `2026-12-21`.
    pub day: String,
    pub tally: Tally,
}

/// The scope of a cycle and what was done, day by day, up to today.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Burnup {
    pub days: Vec<BurnupDay>,
}

/// A cycle as it was at its end, or now for the one that runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CycleVelocity {
    pub cycle: String,
    pub number: u32,
    pub tally: Tally,
}

/// The last cycles of a team, oldest first, the one that runs last.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Velocity {
    pub cycles: Vec<CycleVelocity>,
}

/// How long the issues a team closed in a week took, from Monday.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CycleTimeWeek {
    /// Its Monday, such as `2026-12-21`.
    pub week: String,
    /// Moved to a completed state, each time one was.
    pub closed: u32,
    /// Their median, in days, from when they were started. `None`: none of them had been.
    pub cycle_days: Option<f32>,
    /// Their median, in days, from when they were created.
    pub lead_days: Option<f32>,
}

/// The last weeks of a team, oldest first, this one last.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CycleTime {
    pub weeks: Vec<CycleTimeWeek>,
}

/// The issues a team created and closed in a week, from Monday.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FlowWeek {
    /// Its Monday, such as `2026-12-21`.
    pub week: String,
    pub created: u32,
    /// Moved to a completed state, each time one was.
    pub closed: u32,
}

/// The last weeks of a team, oldest first, this one last.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreatedClosed {
    pub weeks: Vec<FlowWeek>,
}

/// Work across teams. Seen by whoever sees one of its teams.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Project {
    pub id: String,
    pub name: String,
    /// One line, under the name.
    pub summary: String,
    /// Such as `#5e6ad2`.
    pub color: String,
    pub status: ProjectStatus,
    /// Id of a membership in the workspace.
    pub lead: Option<String>,
    /// Such as `2026-12-31`.
    pub start_date: Option<String>,
    pub target_date: Option<String>,
    /// Ids of its teams, one at least.
    pub teams: Vec<String>,
    /// Id of the membership of who created it.
    pub creator: Option<String>,
    pub progress: Progress,
    /// That of its latest update. None: nobody posted one.
    #[serde(default)]
    pub health: Option<Health>,
    /// Markdown. Only with one project.
    pub description: Option<String>,
    pub description_version: Option<i64>,
    /// In order. Only with one project.
    pub milestones: Option<Vec<Milestone>>,
    /// Id of the initiative it serves.
    #[serde(default)]
    pub initiative: Option<String>,
    /// Its git repositories, in order.
    #[serde(default)]
    pub repositories: Vec<ProjectRepository>,
    /// RFC 3339, in UTC.
    pub created_at: String,
    pub updated_at: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub canceled_at: Option<String>,
}

/// Where the code of a project is. Only a link: Bento never calls it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProjectRepository {
    /// As it was given, to clone it: by HTTPS or SSH.
    pub address: String,
    /// The forge, as its host tells. `other` when it does not.
    pub provider: LinkProvider,
}

/// A step of a project. Its issues are those that name it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Milestone {
    pub id: String,
    pub name: String,
    /// Such as `2026-12-31`.
    pub target_date: Option<String>,
    pub progress: Progress,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewProject {
    /// 1 to 255 characters, on one line.
    pub name: String,
    /// Up to 255 characters, on one line.
    #[serde(default)]
    pub summary: String,
    /// Such as `#5e6ad2`. None: the accent.
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub status: ProjectStatus,
    /// Id of a membership in the workspace.
    #[serde(default)]
    pub lead: Option<String>,
    /// Such as `2026-12-31`.
    #[serde(default)]
    pub start_date: Option<String>,
    #[serde(default)]
    pub target_date: Option<String>,
    /// Ids of teams they are in; one at least.
    pub teams: Vec<String>,
    /// Id of the initiative it serves.
    #[serde(default)]
    pub initiative: Option<String>,
    /// Addresses of its git repositories, 20 at most: `https://host/owner/name`, `git@host:owner/name.git` or
    /// `ssh://git@host/owner/name.git`, without a password or a token.
    #[serde(default)]
    pub repositories: Vec<String>,
    /// Markdown.
    #[serde(default)]
    pub description: String,
}

/// Fields left out keep their value. `null` empties a lead or a date.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ProjectChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<ProjectStatus>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub lead: Option<Option<String>>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub start_date: Option<Option<String>>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub target_date: Option<Option<String>>,
    /// All its teams. A team that still has issues in the project stays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub teams: Option<Vec<String>>,
    /// Id of an initiative, or `null` for none.
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub initiative: Option<Option<String>>,
    /// Addresses of all its git repositories, as in a new project: the list replaces the one it has, and an empty one
    /// takes them all off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repositories: Option<Vec<String>>,
    /// Markdown, the whole text, merged with what others changed since `description_version`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description_version: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewMilestone {
    /// 1 to 255 characters, on one line.
    pub name: String,
    #[serde(default)]
    pub target_date: Option<String>,
}

/// Fields left out keep their value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct MilestoneChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub target_date: Option<Option<String>>,
    /// Where it goes, from 0. The others make room.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<u32>,
}

/// How a project goes, as its people see it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Health {
    #[default]
    OnTrack,
    AtRisk,
    OffTrack,
}

impl Health {
    pub const ALL: [Self; 3] = [Self::OnTrack, Self::AtRisk, Self::OffTrack];

    pub const fn name(self) -> &'static str {
        match self {
            Self::OnTrack => "On track",
            Self::AtRisk => "At risk",
            Self::OffTrack => "Off track",
        }
    }
}

/// What someone said of how a project goes, on a day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProjectUpdate {
    pub id: String,
    /// Id of the project.
    pub project: String,
    /// Id of a membership in the workspace.
    pub author: String,
    pub health: Health,
    /// Markdown.
    pub body: String,
    /// RFC 3339, in UTC.
    pub created_at: String,
    pub edited_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewProjectUpdate {
    pub health: Health,
    /// Markdown, 1 to 10,000 characters.
    pub body: String,
}

/// Fields left out keep their value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ProjectUpdateChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health: Option<Health>,
    /// Markdown, 1 to 10,000 characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

/// Where an initiative is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum InitiativeStatus {
    #[default]
    Planned,
    Active,
    Completed,
    Canceled,
}

impl InitiativeStatus {
    pub const ALL: [Self; 4] = [Self::Planned, Self::Active, Self::Completed, Self::Canceled];

    pub fn name(self) -> &'static str {
        match self {
            Self::Planned => "Planned",
            Self::Active => "Active",
            Self::Completed => "Completed",
            Self::Canceled => "Canceled",
        }
    }
}

/// A goal above projects. Every member of the workspace sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Initiative {
    pub id: String,
    pub name: String,
    pub status: InitiativeStatus,
    /// Id of a membership in the workspace.
    pub owner: Option<String>,
    /// Such as `2026-12-31`.
    pub target_date: Option<String>,
    pub creator: Option<String>,
    /// Ids of its projects that the reader sees, by name.
    pub projects: Vec<String>,
    /// Of the issues of those projects.
    pub progress: Progress,
    /// Markdown. Only with one initiative.
    pub description: Option<String>,
    pub description_version: Option<i64>,
    /// RFC 3339, in UTC.
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewInitiative {
    /// 1 to 255 characters, on one line.
    pub name: String,
    #[serde(default)]
    pub status: InitiativeStatus,
    /// Id of a membership in the workspace.
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub target_date: Option<String>,
    /// Markdown.
    #[serde(default)]
    pub description: String,
}

/// Fields left out keep their value. `null` empties an owner or a date.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct InitiativeChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<InitiativeStatus>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub owner: Option<Option<String>>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub target_date: Option<Option<String>>,
    /// Markdown, the whole text, merged with what others changed since `description_version`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description_version: Option<i64>,
}

/// A page of the workspace. One of a project is seen by whoever sees the project; the others by every member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Doc {
    pub id: String,
    pub title: String,
    /// Id of the project it belongs to, if any.
    pub project: Option<String>,
    /// Id of the initiative it belongs to, if any.
    pub initiative: Option<String>,
    pub creator: Option<String>,
    /// Markdown. Only with one doc.
    pub content: Option<String>,
    pub content_version: Option<i64>,
    /// RFC 3339, in UTC.
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewDoc {
    /// 1 to 255 characters, on one line.
    pub title: String,
    /// Id of a project, or none. Not with `initiative`.
    #[serde(default)]
    pub project: Option<String>,
    /// Id of an initiative, or none.
    #[serde(default)]
    pub initiative: Option<String>,
    /// Markdown.
    #[serde(default)]
    pub content: String,
}

/// Fields left out keep their value. `null` takes it out of a project or an initiative.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct DocChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub project: Option<Option<String>>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub initiative: Option<Option<String>>,
    /// Markdown, the whole text, merged with what others changed since `content_version`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_version: Option<i64>,
}

/// How the reading of a repository goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GitHubSyncStatus {
    Waiting,
    Running,
    Done,
    Failed,
}

/// Why a repository could not be read. One that is followed is tried again by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GitHubSyncProblem {
    /// The app does not see the repository, or may not read its issues.
    NoAccess,
    /// GitHub did not answer, or refused.
    Unreachable,
    /// The project left the team its issues go to.
    Team,
    /// Bento could not do its part.
    Failed,
}

/// The repositories of a project whose issues come from GitHub.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProjectGitHub {
    /// The workspace has a GitHub App.
    pub connected: bool,
    pub syncs: Vec<GitHubSync>,
}

/// A repository whose issues come into a project, once or for good.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GitHubSync {
    /// The one of the project.
    pub address: String,
    /// `owner/name`.
    pub repository: String,
    /// Id of the team its new issues go to.
    pub team: String,
    /// What changes on GitHub after the first reading comes too.
    pub follow: bool,
    pub status: GitHubSyncStatus,
    pub problem: Option<GitHubSyncProblem>,
    /// Issues it has on GitHub, when GitHub said so.
    pub total: Option<i32>,
    /// Those of them that are in Bento.
    pub issues: i64,
    /// Issues and comments that Bento could not keep.
    pub skipped: i32,
    /// When it was last read to the end: RFC 3339, in UTC.
    pub read_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewGitHubSync {
    /// One of the project's, on github.com.
    pub address: String,
    /// Id of a team of the project. Left out: its first one.
    #[serde(default)]
    pub team: Option<String>,
    /// Goes on after the first reading.
    #[serde(default)]
    pub follow: bool,
}
