//! The real routes over stores kept in memory.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use actix_web::body::MessageBody;
use actix_web::dev::{Service, ServiceResponse};
use actix_web::http::Method;
use actix_web::test::{TestRequest, init_service, read_body};
use actix_web::{App, Error};
use async_trait::async_trait;
use bento_domain::ports::{
    AccountStore, AgentSessionStore, AgentStore, ApiKeyStore, AttachmentStore, ChangeLog, CommentStore, CycleStore,
    DocumentStore, EventStore, ExtensionStore, IdentityStore, InboxStore, InstanceStore, IssueStore, LabelStore,
    LinkStore, Mailer, MemberStore, MergeRuleStore, OAuthStore, OpenIdClient, ProjectStore, RecurringTaskStore, Result,
    ReviewStore, RunnerStore, SavedViewStore, SuggestionStore, TeamStore, WebhookStore, WorkspaceStore,
};
use bento_domain::{
    ApiKeyId, Attachment, AttachmentId, Change, ChangeOp, Changes, Comment, CommentId, Credentials, Cycle, CycleId,
    CycleSettings, Description, DocumentId, Event, EventId, EventSubject, ExternalIdentity, Granted, GroupRole,
    GroupRules, IdentityProvider, IdentityProviderDetails, IdentityProviderId, Invitation, InvitationId,
    InvitationPreview, Issue, IssueChange, IssueFilter, IssueId, IssueRef, KeyBearer, Label, LabelDetails, LabelGroup,
    LabelGroupId, LabelId, LinkAsks, MemberId, Milestone, MilestoneChange, MilestoneId, NewIssue, Notice, Presence,
    Progress, Project, ProjectChange, ProjectDetails, ProjectId, PurgedIssues, Relation, Role, SavedView,
    SavedViewDetails, SavedViewId, Scopes, Sign, SignInAttempt, SignedIn, StateCategory, StoredImage, Team,
    TeamDetails, TeamId, TeamPerson, User, UserId, WebhookId, WorkflowState, WorkflowStateId, Workspace,
    WorkspaceDetails, WorkspaceId, attachment_key, preview_key,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use utoipa_actix_web::AppExt;

use bento_api::{Bytes, LiveRequest};
use bento_collab::Document;

use super::*;

/// A PNG of one pixel.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x02\0\0\0\x90wS\xde\0\0\0\x0cIDATx\x9cc```\0\0\0\x04\0\x01\xf6\x178U\0\0\0\0IEND\xaeB`\x82";

/// A black PNG of this size.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::DynamicImage::new_rgb8(width, height)
        .write_with_encoder(image::codecs::png::PngEncoder::new(&mut out))
        .unwrap();
    out
}
/// 32 bytes of zeros, in base64.
const TEST_KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

/// The hash of a code, and what it opens.
type Code = (String, bento_domain::Allowed);
type WorkspaceRow = (Workspace, Vec<(UserId, Role)>, Option<StoredImage>);

type Memberships = Vec<(WorkspaceId, MemberId)>;

#[derive(Default)]
struct Rows {
    users: Vec<(User, String)>,
    sessions: HashMap<String, UserId>,
    /// What is shown of each, by the same hash.
    opened: HashMap<String, bento_domain::OpenSession>,
    workspaces: Vec<WorkspaceRow>,
    teams: Vec<(WorkspaceId, TeamId, TeamDetails, Vec<MemberId>)>,
    /// Of the teams that changed theirs.
    states: HashMap<TeamId, Vec<WorkflowState>>,
    issues: Vec<(WorkspaceId, Issue, String)>,
    events: Vec<Event>,
    /// The first one has the number 1.
    changes: Vec<Change>,
    /// What is written in each description after its first text, which has the number 0.
    updates: Vec<(IssueId, Vec<u8>)>,
    /// Who said where they are.
    told: Vec<Presence>,
    comments: Vec<Comment>,
    attachments: Vec<(WorkspaceId, Attachment)>,
    external_links: Vec<(WorkspaceId, bento_domain::ExternalLink)>,
    reviews: Vec<bento_domain::Review>,
    merge_ruling: bento_domain::MergeRuling,
    merge_rules: Vec<bento_domain::MergeRule>,
    judged: Vec<bento_domain::MergeCandidate>,
    link_commits: HashMap<(IssueId, String), bento_domain::LinkCommits>,
    external_refs: Vec<(WorkspaceId, IssueId, bento_domain::ExternalRef)>,
    forges: Vec<(WorkspaceId, bento_domain::Forge)>,
    labels: Vec<Label>,
    groups: Vec<LabelGroup>,
    views: Vec<SavedView>,
    relations: Vec<Relation>,
    /// The identifiers issues had in other teams.
    aliases: Vec<(String, IssueId)>,
    criteria: HashMap<IssueId, Vec<bento_domain::Criterion>>,
    photos: HashMap<UserId, StoredImage>,
    settings: HashMap<String, String>,
    invitations: Vec<(WorkspaceId, Invitation, String)>,
    /// Who is told, what, and whether it was archived.
    inbox: Vec<(MemberId, bento_domain::Notification, bool)>,
    subscriptions: Vec<(MemberId, IssueId)>,
    attention: Vec<(MemberId, bento_domain::AttentionItem)>,
    projects: Vec<(Project, String)>,
    milestones: Vec<Milestone>,
    cycle_settings: HashMap<TeamId, CycleSettings>,
    cycles: Vec<Cycle>,
    providers: Vec<IdentityProvider>,
    /// Who signs in at the provider: the issuer and subject, once they are linked to an account.
    links: Vec<(String, String, UserId)>,
    codes: Vec<(String, UserId, String)>,
    /// Accounts nobody proved the email of.
    unproven: Vec<UserId>,
    /// By the last sign-in with a provider.
    granted: Granted,
    pending_links: HashMap<String, bento_domain::PendingLink>,
    keys: Vec<(WorkspaceId, bento_domain::ApiKey, String)>,
    /// A person's membership has the id of their account, but in the workspaces a test names here.
    seats: Vec<(WorkspaceId, UserId, MemberId)>,
    oauth_clients: Vec<bento_domain::OAuthClient>,
    /// By the hash of their token, with the hash of their code once allowed.
    oauth_requests: Vec<(String, bento_domain::AuthRequest, Option<Code>)>,
    /// Who it acts as in each workspace, the client, and whether it was revoked.
    grants: Vec<(Memberships, bento_domain::OAuthGrant, String, bool)>,
    /// The hash, its grant, whether it refreshes, and whether it was traded.
    oauth_tokens: Vec<(String, bento_domain::OAuthGrantId, bool, bool)>,
    /// Those deactivated are gone.
    agents: Vec<(WorkspaceId, bento_domain::Agent)>,
    /// Who may make agents of their own.
    agent_makers: Vec<MemberId>,
    runs: Vec<(WorkspaceId, bento_domain::AgentSession)>,
    runners: Vec<(WorkspaceId, bento_domain::Runner)>,
    /// With the hash of their key.
    registered: Vec<(bento_domain::RegisteredRunner, String)>,
    extensions: Vec<bento_domain::Extension>,
    /// The registered runner that took each session.
    taken: HashMap<bento_domain::AgentSessionId, bento_domain::RunnerId>,
    /// The claim that holds each session.
    claims: HashMap<bento_domain::AgentSessionId, uuid::Uuid>,
    /// Whether a person's application made each claim.
    by_person: Vec<bool>,
    /// With their sealed secret.
    webhooks: Vec<(WorkspaceId, bento_domain::Webhook, Vec<u8>)>,
    github: HashMap<WorkspaceId, bento_domain::GitHubApp>,
    github_syncs: Vec<bento_domain::GitHubSync>,
    /// What came, in order. What becomes of it is tested with the database.
    from_github: Vec<bento_domain::GitHubIssue>,
    said_on_github: Vec<bento_domain::GitHubComment>,
    exports: Vec<bento_domain::Export>,
    recurring: Vec<bento_domain::RecurringTask>,
    templates: Vec<(WorkspaceId, bento_domain::NamedTemplate)>,
    /// The followers of a task who follow its every issue.
    every_occurrence: Vec<(bento_domain::RecurringTaskId, MemberId)>,
    /// The links to choose a new password, by the hash of their token.
    resets: Vec<(String, UserId)>,
    /// By the hash of their token: the email, name and password hash.
    sign_ups: Vec<(String, String, String)>,
    /// With the last step used and the hashes of the recovery codes.
    two_factor: HashMap<UserId, (bento_domain::TwoFactor, i64, Vec<String>)>,
    /// The hash of the token and the new email.
    email_changes: HashMap<UserId, (String, String)>,
    /// Who the provider says came back.
    coming: Option<ExternalIdentity>,
    flows: HashMap<TeamId, bento_domain::TeamFlow>,
    pull_request_states: HashMap<TeamId, bento_domain::PullRequestStates>,
    ai: HashMap<WorkspaceId, bento_domain::WorkspaceAi>,
    budgets: HashMap<(WorkspaceId, Option<TeamId>), bento_domain::Budget>,
    suggestions: Vec<(WorkspaceId, bento_domain::Suggestion)>,
    initiatives: Vec<(bento_domain::Initiative, String)>,
    docs: Vec<(bento_domain::Doc, String)>,
    /// The latest last.
    project_updates: Vec<bento_domain::ProjectUpdate>,
}

impl Rows {
    fn typed(&self, issue: IssueId) -> Vec<Vec<u8>> {
        self.updates.iter().filter(|(id, _)| *id == issue).map(|(_, update)| update.clone()).collect()
    }
}

#[derive(Default)]
struct Memory(Mutex<Rows>);

impl Memory {
    fn data(&self) -> MutexGuard<'_, Rows> {
        self.0.lock().unwrap()
    }

    fn add_user(&self, email: &str, is_admin: bool) -> UserId {
        let id = UserId::new();
        let user = User {
            id,
            email: email.into(),
            name: "Ann".into(),
            current_workspace_id: None,
            is_admin,
            avatar_key: None,
            email_notifications: bento_domain::EmailNotifications::default(),
            language: None,
        };
        self.data().users.push((user, auth::hash_password("right").unwrap()));
        id
    }
}

#[async_trait]
impl AccountStore for Memory {
    async fn has_users(&self) -> Result<bool> {
        Ok(true)
    }
    async fn create_first_admin(&self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    async fn first_admin(&self) -> Result<Option<UserId>> {
        Ok(self.data().users.first().map(|(u, _)| u.id))
    }
    async fn credentials(&self, email: &str) -> Result<Option<Credentials>> {
        Ok(self
            .data()
            .users
            .iter()
            .find(|(u, _)| u.email == email)
            .map(|(u, hash)| Credentials { user: u.id, password_hash: hash.clone() }))
    }
    async fn open_session(
        &self,
        token_hash: &str,
        user: UserId,
        device: &bento_domain::Device,
        _: DateTime<Utc>,
    ) -> Result<()> {
        let opened = bento_domain::OpenSession {
            id: bento_domain::SessionId::new(),
            device: device.clone(),
            opened_at: Some(Utc::now()),
            last_used_at: Some(Utc::now()),
            current: false,
        };
        let mut data = self.data();
        data.opened.insert(token_hash.into(), opened);
        data.sessions.insert(token_hash.into(), user);
        Ok(())
    }
    async fn session_user(&self, token_hash: &str) -> Result<Option<User>> {
        let data = self.data();
        let id = data.sessions.get(token_hash);
        Ok(data.users.iter().find(|(u, _)| Some(&u.id) == id).map(|(u, _)| u.clone()))
    }
    async fn close_session(&self, token_hash: &str) -> Result<()> {
        self.data().sessions.remove(token_hash);
        Ok(())
    }
    async fn open_sessions(&self, user: UserId, current: &str) -> Result<Vec<bento_domain::OpenSession>> {
        let data = self.data();
        let own = data.sessions.iter().filter(|(_, of)| **of == user);
        let mut list: Vec<_> = own
            .map(|(hash, _)| bento_domain::OpenSession { current: hash == current, ..data.opened[hash].clone() })
            .collect();
        list.sort_by_key(|session| !session.current);
        Ok(list)
    }
    async fn close_open_session(&self, user: UserId, id: bento_domain::SessionId) -> Result<()> {
        let mut data = self.data();
        let hash = data.opened.iter().find(|(_, open)| open.id == id).map(|(hash, _)| hash.clone());
        let hash = hash.filter(|hash| data.sessions.get(hash) == Some(&user)).ok_or(StoreError::NotFound)?;
        data.sessions.remove(&hash);
        Ok(())
    }
    async fn close_other_sessions(&self, user: UserId, current: &str) -> Result<()> {
        self.data().sessions.retain(|hash, of| *of != user || hash == current);
        Ok(())
    }
    async fn ask_reset(&self, email: &str, token_hash: &str) -> Result<Option<(String, Option<String>)>> {
        let mut data = self.data();
        let found =
            data.users.iter().find(|(u, _)| u.email == email).map(|(u, _)| (u.id, u.name.clone(), u.language.clone()));
        let Some((user, name, language)) = found else {
            return Ok(None);
        };
        data.resets.retain(|(_, of)| *of != user);
        data.resets.push((token_hash.into(), user));
        Ok(Some((name, language)))
    }
    async fn reset_email(&self, token_hash: &str) -> Result<Option<String>> {
        let data = self.data();
        let user = data.resets.iter().find(|(hash, _)| hash == token_hash).map(|(_, user)| *user);
        Ok(data.users.iter().find(|(u, _)| Some(u.id) == user).map(|(u, _)| u.email.clone()))
    }
    async fn reset_password(&self, token_hash: &str, password_hash: &str) -> Result<UserId> {
        let mut data = self.data();
        let at = data.resets.iter().position(|(hash, _)| hash == token_hash).ok_or(StoreError::NotFound)?;
        let (_, user) = data.resets.remove(at);
        data.users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(_, hash)| *hash = password_hash.into());
        data.sessions.retain(|_, of| *of != user);
        Ok(user)
    }
    async fn change_password(&self, user: UserId, password_hash: &str, current: &str) -> Result<()> {
        let mut data = self.data();
        data.users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(_, hash)| *hash = password_hash.into());
        data.sessions.retain(|hash, of| *of != user || hash == current);
        data.resets.retain(|(_, of)| *of != user);
        data.email_changes.remove(&user);
        Ok(())
    }
    async fn two_factor(&self, user: UserId) -> Result<Option<bento_domain::TwoFactor>> {
        let data = self.data();
        let kept = data.two_factor.get(&user);
        Ok(kept.map(|(kept, _, codes)| bento_domain::TwoFactor { recovery_left: codes.len(), ..kept.clone() }))
    }
    async fn start_two_factor(&self, user: UserId, secret: &[u8]) -> Result<()> {
        let mut data = self.data();
        if data.two_factor.get(&user).is_some_and(|(kept, ..)| kept.enabled) {
            return Err(StoreError::Conflict("two_factor".into()));
        }
        let kept = bento_domain::TwoFactor { secret: secret.into(), enabled: false, recovery_left: 0 };
        data.two_factor.insert(user, (kept, 0, Vec::new()));
        Ok(())
    }
    async fn enable_two_factor(&self, user: UserId, step: i64, hashes: &[String]) -> Result<()> {
        let mut data = self.data();
        let kept = data.two_factor.get_mut(&user).filter(|(kept, ..)| !kept.enabled).ok_or(StoreError::NotFound)?;
        kept.0.enabled = true;
        (kept.1, kept.2) = (step, hashes.to_vec());
        Ok(())
    }
    async fn use_step(&self, user: UserId, step: i64) -> Result<bool> {
        let mut data = self.data();
        let Some(kept) = data.two_factor.get_mut(&user).filter(|(_, last, _)| *last < step) else { return Ok(false) };
        kept.1 = step;
        Ok(true)
    }
    async fn use_recovery(&self, user: UserId, hash: &str) -> Result<bool> {
        let mut data = self.data();
        let Some((_, _, codes)) = data.two_factor.get_mut(&user) else { return Ok(false) };
        let Some(at) = codes.iter().position(|kept| kept == hash) else { return Ok(false) };
        codes.remove(at);
        Ok(true)
    }
    async fn remove_two_factor(&self, user: UserId) -> Result<()> {
        self.data().two_factor.remove(&user);
        Ok(())
    }
    async fn ask_email_change(&self, user: UserId, email: &str, token_hash: &str) -> Result<bool> {
        let mut data = self.data();
        data.email_changes.insert(user, (token_hash.into(), email.into()));
        Ok(!data.users.iter().any(|(u, _)| u.email == email))
    }
    async fn pending_email(&self, user: UserId) -> Result<Option<String>> {
        Ok(self.data().email_changes.get(&user).map(|(_, email)| email.clone()))
    }
    async fn confirm_email_change(&self, user: UserId, token_hash: &str) -> Result<()> {
        let mut data = self.data();
        let found = data.email_changes.get(&user).filter(|(hash, _)| hash == token_hash).cloned();
        let (_, email) = found.ok_or(StoreError::NotFound)?;
        data.email_changes.remove(&user);
        data.users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(u, _)| u.email = email.clone());
        Ok(())
    }
    async fn rename(&self, user: UserId, name: &str) -> Result<()> {
        self.data().users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(u, _)| u.name = name.into());
        Ok(())
    }
    async fn ask_sign_up(
        &self,
        email: &str,
        name: &str,
        token: &str,
        _: DateTime<Utc>,
        _: Option<&str>,
    ) -> Result<bool> {
        let mut data = self.data();
        if data.users.iter().any(|(u, _)| u.email == email) {
            return Ok(false);
        }
        data.sign_ups.retain(|(_, e, _)| e != email);
        data.sign_ups.push((token.into(), email.into(), name.into()));
        Ok(true)
    }
    async fn confirm_sign_up(&self, token: &str, hash: &str) -> Result<UserId> {
        let mut data = self.data();
        let at = data.sign_ups.iter().position(|(t, ..)| t == token).ok_or(StoreError::NotFound)?;
        let (_, email, name) = data.sign_ups.remove(at);
        if data.users.iter().any(|(u, _)| u.email == email) {
            return Err(StoreError::NotFound);
        }
        let id = UserId::new();
        let domain = email.rsplit_once('@').map(|(_, d)| d.to_owned()).unwrap_or_default();
        for (w, members, _) in data.workspaces.iter_mut().filter(|(w, _, _)| w.join_domains.contains(&domain)) {
            members.push((id, Role::Member));
            w.members = w.members.saturating_add(1);
        }
        let user = User {
            id,
            email,
            name,
            current_workspace_id: None,
            is_admin: false,
            avatar_key: None,
            email_notifications: bento_domain::EmailNotifications::default(),
            language: None,
        };
        data.users.push((user, hash.into()));
        Ok(id)
    }
    async fn purge_sign_ups(&self, _: DateTime<Utc>) -> Result<u64> {
        Ok(0)
    }
    async fn set_email_notifications(&self, user: UserId, choice: bento_domain::EmailNotifications) -> Result<()> {
        self.data().users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(u, _)| u.email_notifications = choice);
        Ok(())
    }
    async fn set_language(&self, user: UserId, language: Option<&str>) -> Result<()> {
        let language = language.map(str::to_owned);
        self.data().users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(u, _)| u.language = language.clone());
        Ok(())
    }
    /// The token is the id of the account.
    async fn unsubscribe(&self, token: &str) -> Result<()> {
        let mut data = self.data();
        let (user, _) = data.users.iter_mut().find(|(u, _)| u.id.to_string() == token).ok_or(StoreError::NotFound)?;
        user.email_notifications = bento_domain::EmailNotifications::None;
        Ok(())
    }
    async fn set_avatar(&self, user: UserId, image: Option<&StoredImage>) -> Result<Option<String>> {
        let mut data = self.data();
        let old = match image {
            Some(image) => data.photos.insert(user, image.clone()),
            None => data.photos.remove(&user),
        };
        let key = image.map(|i| i.key.clone());
        data.users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(u, _)| u.avatar_key = key.clone());
        Ok(old.map(|i| i.key))
    }
    async fn avatar(&self, user: UserId, _: UserId) -> Result<Option<StoredImage>> {
        Ok(self.data().photos.get(&user).cloned())
    }

    async fn purge_sessions(&self, _: DateTime<Utc>) -> Result<u64> {
        Ok(0)
    }
}

impl Rows {
    fn seat(&self, workspace: WorkspaceId, user: UserId) -> MemberId {
        let named = self.seats.iter().find(|(w, u, _)| (*w, *u) == (workspace, user));
        named.map_or(MemberId(user.0), |(_, _, member)| *member)
    }

    fn person(&self, member: MemberId) -> UserId {
        self.seats.iter().find(|(_, _, m)| *m == member).map_or(UserId(member.0), |(_, user, _)| *user)
    }
}

#[async_trait]
impl WorkspaceStore for Memory {
    async fn of(&self, user: UserId) -> Result<Vec<Workspace>> {
        let data = self.data();
        Ok(data
            .workspaces
            .iter()
            .filter_map(|(w, members, icon)| {
                let role = members.iter().find(|(id, _)| *id == user)?.1;
                let create_agents = data.agent_makers.contains(&MemberId(user.0));
                let member = data.seat(w.id, user);
                Some(Workspace { role, member, has_icon: icon.is_some(), create_agents, ..w.clone() })
            })
            .collect())
    }
    async fn of_member(&self, member: MemberId) -> Result<Option<Workspace>> {
        let agent = self.data().agents.iter().find(|(_, a)| a.id == member).map(|(w, _)| *w);
        if let Some(id) = agent {
            let data = self.data();
            let found = data.workspaces.iter().find(|(w, _, _)| w.id == id);
            return Ok(found.map(|(w, _, icon)| Workspace {
                role: Role::Member,
                member,
                has_icon: icon.is_some(),
                ..w.clone()
            }));
        }
        let user = self.data().person(member);
        Ok(self.of(user).await?.into_iter().find(|w| w.member == member))
    }
    async fn create(&self, d: &WorkspaceDetails, team: &TeamDetails, admin: UserId) -> Result<WorkspaceId> {
        let mut data = self.data();
        if data.workspaces.iter().any(|(w, _, _)| w.url_key == d.url_key) {
            return Err(StoreError::Conflict("url_key".into()));
        }
        let id = WorkspaceId::new();
        let workspace = Workspace {
            id,
            name: d.name.clone(),
            url_key: d.url_key.clone(),
            color: d.color.clone(),
            has_icon: false,
            version: 1,
            member: MemberId(admin.0),
            role: Role::Owner,
            create_agents: false,
            members: 1,
            last_change: 0,
            join_domains: d.join_domains.clone(),
            first_steps: true,
        };
        data.workspaces.push((workspace, vec![(admin, Role::Owner)], None));
        data.teams.push((id, TeamId::new(), team.clone(), vec![MemberId(admin.0)]));
        data.users.iter_mut().filter(|(u, _)| u.id == admin).for_each(|(u, _)| u.current_workspace_id = Some(id));
        Ok(id)
    }
    async fn update(&self, id: WorkspaceId, d: &WorkspaceDetails) -> Result<()> {
        let mut data = self.data();
        if data.workspaces.iter().any(|(w, _, _)| w.url_key == d.url_key && w.id != id) {
            return Err(StoreError::Conflict("url_key".into()));
        }
        for (w, _, _) in data.workspaces.iter_mut().filter(|(w, _, _)| w.id == id) {
            (w.name, w.url_key, w.color) = (d.name.clone(), d.url_key.clone(), d.color.clone());
            w.join_domains = d.join_domains.clone();
        }
        Ok(())
    }
    async fn delete(&self, id: WorkspaceId) -> Result<Vec<String>> {
        let mut data = self.data();
        data.workspaces.retain(|(w, _, _)| w.id != id);
        let keys = data.attachments.iter().filter(|(w, _)| *w == id).map(|(w, a)| attachment_key(*w, a.id)).collect();
        data.attachments.retain(|(w, _)| *w != id);
        Ok(keys)
    }
    async fn switch(&self, user: UserId, to: WorkspaceId) -> Result<()> {
        if self.of(user).await?.iter().any(|w| w.id == to) {
            let mut data = self.data();
            data.users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(u, _)| u.current_workspace_id = Some(to));
        }
        Ok(())
    }
    async fn set_icon(&self, id: WorkspaceId, image: Option<&StoredImage>) -> Result<Option<String>> {
        let mut data = self.data();
        let found = data.workspaces.iter_mut().find(|(w, _, _)| w.id == id).ok_or(StoreError::NotFound)?;
        Ok(std::mem::replace(&mut found.2, image.cloned()).map(|i| i.key))
    }
    async fn icon(&self, id: WorkspaceId, _: UserId) -> Result<Option<StoredImage>> {
        Ok(self.data().workspaces.iter().find(|(w, _, _)| w.id == id).and_then(|(_, _, i)| i.clone()))
    }
    /// The agent only: the rest is tested with the database.
    async fn first_steps(&self, id: WorkspaceId) -> Result<bento_domain::FirstSteps> {
        let agent = self.data().agents.iter().find(|(w, _)| *w == id).map(|(_, agent)| bento_domain::FirstAgent {
            id: agent.id,
            name: agent.name.clone(),
            team: None,
        });
        Ok(bento_domain::FirstSteps { agent, ..Default::default() })
    }
    async fn end_first_steps(&self, id: WorkspaceId) -> Result<()> {
        self.data().workspaces.iter_mut().filter(|(w, _, _)| w.id == id).for_each(|(w, _, _)| w.first_steps = false);
        Ok(())
    }
}

/// A person's membership has the id of their account here.
#[async_trait]
impl TeamStore for Memory {
    async fn list(&self, workspace: WorkspaceId, viewer: MemberId) -> Result<Vec<Team>> {
        let theirs = self.of(UserId(viewer.0)).await?.into_iter().find(|w| w.id == workspace);
        let (admin, guest) = theirs.map_or((false, false), |w| (w.is_admin(), w.is_guest()));
        let data = self.data();
        Ok(data
            .teams
            .iter()
            .filter(|(ws, _, d, members)| {
                *ws == workspace && (members.contains(&viewer) || admin || !d.private && !guest)
            })
            .map(|(_, id, details, members)| Team {
                id: *id,
                details: details.clone(),
                members: members.len().try_into().unwrap(),
                joined: members.contains(&viewer),
                cycles: data.cycle_settings.contains_key(id),
                triage: data.flows.get(id).is_some_and(|flow| flow.triage),
            })
            .collect())
    }
    async fn create(&self, workspace: WorkspaceId, by: MemberId, details: &TeamDetails) -> Result<TeamId> {
        let mut data = self.data();
        if data.teams.iter().any(|(ws, _, d, _)| *ws == workspace && d.key == details.key) {
            return Err(StoreError::Conflict("key".into()));
        }
        let id = TeamId::new();
        data.teams.push((workspace, id, details.clone(), vec![by]));
        Ok(id)
    }
    async fn change(&self, _: WorkspaceId, _: MemberId, team: TeamId, details: &TeamDetails) -> Result<()> {
        self.data().teams.iter_mut().filter(|t| t.1 == team).for_each(|t| t.2 = details.clone());
        Ok(())
    }
    async fn people(&self, workspace: WorkspaceId, team: TeamId) -> Result<Vec<TeamPerson>> {
        let data = self.data();
        let joined = &data.teams.iter().find(|t| t.1 == team).ok_or(StoreError::NotFound)?.3;
        let (_, people, _) = data.workspaces.iter().find(|w| w.0.id == workspace).ok_or(StoreError::NotFound)?;
        let person = |id: UserId| TeamPerson {
            id: MemberId(id.0),
            user: Some(id),
            name: "Ann".into(),
            avatar_key: Some("users/x/y".into()),
            joined: joined.contains(&MemberId(id.0)),
        };
        Ok(people.iter().map(|(id, _)| person(*id)).collect())
    }
    /// At first one state, which has the id of the team.
    async fn states(&self, _: WorkspaceId, team: TeamId) -> Result<Vec<WorkflowState>> {
        let (id, name, color) = (WorkflowStateId(team.0), "Doing".into(), "#f2c94c".into());
        let first = WorkflowState { id, name, category: StateCategory::Started, color, role: None };
        Ok(self.data().states.entry(team).or_insert_with(|| vec![first]).clone())
    }
    // Enough for the routes: the order, the roles and the issues are tested with the database.
    async fn add_state(&self, ws: WorkspaceId, _: MemberId, team: TeamId, new: &bento_domain::NewState) -> Result<()> {
        let mut states = self.states(ws, team).await?;
        if states.iter().any(|state| state.name.eq_ignore_ascii_case(&new.name)) {
            return Err(StoreError::Conflict("name".into()));
        }
        let bento_domain::NewState { name, category, color } = new.clone();
        states.push(WorkflowState { id: WorkflowStateId::new(), name, category, color, role: None });
        self.data().states.insert(team, states);
        Ok(())
    }
    async fn change_state(
        &self,
        ws: WorkspaceId,
        _: MemberId,
        team: TeamId,
        state: WorkflowStateId,
        change: &bento_domain::StateChange,
    ) -> Result<()> {
        let mut states = self.states(ws, team).await?;
        let found = states.iter_mut().find(|s| s.id == state).ok_or(StoreError::NotFound)?;
        if change.role.is_some_and(|role| role.category() != found.category) {
            return Err(StoreError::Invalid("role".into()));
        }
        let bento_domain::StateChange { name, color, role, .. } = change.clone();
        found.name = name.unwrap_or_else(|| found.name.clone());
        found.color = color.unwrap_or_else(|| found.color.clone());
        found.role = role.or(found.role);
        self.data().states.insert(team, states);
        Ok(())
    }
    async fn delete_state(
        &self,
        ws: WorkspaceId,
        _: MemberId,
        team: TeamId,
        state: WorkflowStateId,
        to: WorkflowStateId,
    ) -> Result<()> {
        let mut states = self.states(ws, team).await?;
        let old = states.iter().find(|s| s.id == state).cloned().ok_or(StoreError::NotFound)?;
        if to == state || !states.iter().any(|s| s.id == to) {
            return Err(StoreError::Invalid("to".into()));
        }
        states.retain(|s| s.id != state);
        if !states.iter().any(|s| s.category == old.category) {
            return Err(StoreError::Invalid("last".into()));
        }
        self.data().states.insert(team, states);
        Ok(())
    }
    async fn join(&self, _: WorkspaceId, _: MemberId, team: TeamId, member: MemberId) -> Result<()> {
        self.data().teams.iter_mut().filter(|t| t.1 == team).for_each(|t| t.3.push(member));
        Ok(())
    }
    async fn leave(&self, _: WorkspaceId, _: MemberId, team: TeamId, member: MemberId) -> Result<()> {
        self.data().teams.iter_mut().filter(|t| t.1 == team).for_each(|t| t.3.retain(|m| *m != member));
        Ok(())
    }
    async fn flow(&self, _: WorkspaceId, team: TeamId) -> Result<bento_domain::TeamFlow> {
        Ok(self.data().flows.get(&team).cloned().unwrap_or_default())
    }
    async fn set_flow(&self, _: WorkspaceId, _: MemberId, team: TeamId, flow: &bento_domain::TeamFlow) -> Result<()> {
        let mut data = self.data();
        if flow.ai_agent.is_some_and(|agent| !data.agents.iter().any(|(_, a)| a.id == agent)) {
            return Err(StoreError::Invalid("agent".into()));
        }
        data.flows.insert(team, flow.clone());
        Ok(())
    }
}

/// The rules that hold whoever asks are tested with the database; here, enough for the routes.
#[async_trait]
impl MemberStore for Memory {
    async fn members(&self, workspace: WorkspaceId) -> Result<Vec<bento_domain::Member>> {
        let data = self.data();
        let (_, people, _) = data.workspaces.iter().find(|w| w.0.id == workspace).ok_or(StoreError::NotFound)?;
        Ok(people
            .iter()
            .filter_map(|(id, role)| {
                let (user, _) = data.users.iter().find(|(u, _)| u.id == *id)?;
                Some(bento_domain::Member {
                    id: data.seat(workspace, *id),
                    user: *id,
                    name: user.name.clone(),
                    email: user.email.clone(),
                    avatar_key: None,
                    role: *role,
                    create_agents: data.agent_makers.contains(&MemberId(id.0)),
                    joined_at: DateTime::UNIX_EPOCH,
                })
            })
            .collect())
    }
    async fn set_role(&self, workspace: WorkspaceId, _: MemberId, member: MemberId, role: Role) -> Result<()> {
        let mut data = self.data();
        let people = &mut data.workspaces.iter_mut().find(|w| w.0.id == workspace).ok_or(StoreError::NotFound)?.1;
        let owners = people.iter().filter(|(id, r)| *r == Role::Owner && id.0 != member.0).count();
        let found = people.iter_mut().find(|(id, _)| id.0 == member.0).ok_or(StoreError::NotFound)?;
        if found.1 == Role::Owner && owners == 0 {
            return Err(StoreError::Invalid("last_owner".into()));
        }
        found.1 = role;
        Ok(())
    }
    async fn set_create_agents(&self, _: WorkspaceId, _: MemberId, member: MemberId, on: bool) -> Result<()> {
        let mut data = self.data();
        data.agent_makers.retain(|m| *m != member);
        if on {
            data.agent_makers.push(member);
        }
        Ok(())
    }
    async fn remove(&self, workspace: WorkspaceId, _: MemberId, member: MemberId) -> Result<()> {
        let mut data = self.data();
        for grant in &mut data.grants {
            grant.0.retain(|seat| *seat != (workspace, member));
            grant.3 |= grant.0.is_empty();
        }
        let user = data.person(member);
        let people = &mut data.workspaces.iter_mut().find(|w| w.0.id == workspace).ok_or(StoreError::NotFound)?.1;
        let owners = people.iter().filter(|(id, r)| *r == Role::Owner && *id != user).count();
        if people.iter().any(|(id, r)| *id == user && *r == Role::Owner) && owners == 0 {
            return Err(StoreError::Invalid("last_owner".into()));
        }
        people.retain(|(id, _)| *id != user);
        data.teams.iter_mut().filter(|t| t.0 == workspace).for_each(|t| t.3.retain(|m| *m != member));
        Ok(())
    }
    async fn invitations(&self, workspace: WorkspaceId) -> Result<Vec<Invitation>> {
        let data = self.data();
        Ok(data.invitations.iter().rev().filter(|i| i.0 == workspace).map(|i| i.1.clone()).collect())
    }
    async fn invite(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        new: &bento_domain::NewInvitation,
    ) -> Result<InvitationId> {
        if self.members(workspace).await?.iter().any(|m| m.email == new.email) {
            return Err(StoreError::Conflict("member".into()));
        }
        let mut data = self.data();
        data.invitations.retain(|i| !(i.0 == workspace && i.1.email == new.email));
        let id = InvitationId::new();
        let invitation = Invitation {
            id,
            email: new.email.clone(),
            role: new.role,
            teams: new.teams.clone(),
            invited_by: Some("Ann".into()),
            created_at: Utc::now(),
            expires_at: new.expires_at,
        };
        data.invitations.push((workspace, invitation, new.token_hash.clone()));
        Ok(id)
    }
    async fn revoke(&self, workspace: WorkspaceId, _: MemberId, invitation: InvitationId) -> Result<()> {
        let mut data = self.data();
        let before = data.invitations.len();
        data.invitations.retain(|i| !(i.0 == workspace && i.1.id == invitation));
        if data.invitations.len() == before { Err(StoreError::NotFound) } else { Ok(()) }
    }
    async fn invitation(&self, token_hash: &str) -> Result<Option<InvitationPreview>> {
        let data = self.data();
        Ok(data.invitations.iter().find(|i| i.2 == token_hash).map(|(workspace, i, _)| InvitationPreview {
            workspace: *workspace,
            workspace_name: data
                .workspaces
                .iter()
                .find(|w| w.0.id == *workspace)
                .map(|w| w.0.name.clone())
                .unwrap_or_default(),
            email: i.email.clone(),
            role: i.role,
            invited_by: i.invited_by.clone(),
            has_account: data.users.iter().any(|(u, _)| u.email == i.email),
        }))
    }
    async fn accept(&self, token_hash: &str, user: UserId) -> Result<WorkspaceId> {
        let mut data = self.data();
        let at = data.invitations.iter().position(|i| i.2 == token_hash).ok_or(StoreError::NotFound)?;
        let email = &data.users.iter().find(|(u, _)| u.id == user).ok_or(StoreError::NotFound)?.0.email;
        if *email != data.invitations[at].1.email {
            return Err(StoreError::Invalid("email".into()));
        }
        let (workspace, invitation, _) = data.invitations.remove(at);
        let row = data.workspaces.iter_mut().find(|w| w.0.id == workspace).ok_or(StoreError::NotFound)?;
        if !row.1.iter().any(|(id, _)| *id == user) {
            row.1.push((user, invitation.role));
            for team in data.teams.iter_mut().filter(|t| t.0 == workspace) {
                if invitation.teams.contains(&team.1) || !team.2.private && invitation.role != Role::Guest {
                    team.3.push(MemberId(user.0));
                }
            }
        }
        data.users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(u, _)| u.current_workspace_id = Some(workspace));
        Ok(workspace)
    }
    async fn sign_up(&self, token_hash: &str, name: &str, password_hash: &str) -> Result<UserId> {
        let email = {
            let data = self.data();
            data.invitations.iter().find(|i| i.2 == token_hash).ok_or(StoreError::NotFound)?.1.email.clone()
        };
        if self.credentials(&email).await?.is_some() {
            return Err(StoreError::Conflict("email".into()));
        }
        let id = UserId::new();
        let user = User {
            id,
            email,
            name: name.into(),
            current_workspace_id: None,
            is_admin: false,
            avatar_key: None,
            email_notifications: bento_domain::EmailNotifications::default(),
            language: None,
        };
        self.data().users.push((user, password_hash.into()));
        self.accept(token_hash, id).await?;
        Ok(id)
    }

    async fn purge_invitations(&self, _: DateTime<Utc>) -> Result<u64> {
        Ok(0)
    }
}

/// The rules of who is told are tested with the database; here, what the routes need.
#[async_trait]
impl InboxStore for Memory {
    async fn notifications(&self, _: WorkspaceId, member: MemberId, _: u16) -> Result<Vec<bento_domain::Notification>> {
        let data = self.data();
        let here = |(to, n, gone): &&(MemberId, bento_domain::Notification, bool)| {
            *to == member && !gone && n.snoozed_until.is_none()
        };
        Ok(data.inbox.iter().rev().filter(here).map(|(_, n, _)| n.clone()).collect())
    }
    async fn set_read(
        &self,
        _: WorkspaceId,
        member: MemberId,
        id: bento_domain::NotificationId,
        read: bool,
    ) -> Result<()> {
        let mut data = self.data();
        let found = data.inbox.iter_mut().find(|(to, n, gone)| *to == member && n.id == id && !gone);
        let (_, n, _) = found.ok_or(StoreError::NotFound)?;
        n.read_at = read.then(Utc::now);
        Ok(())
    }
    async fn archive(&self, _: WorkspaceId, member: MemberId, id: bento_domain::NotificationId) -> Result<()> {
        let mut data = self.data();
        let found = data.inbox.iter_mut().find(|(to, n, gone)| *to == member && n.id == id && !gone);
        found.ok_or(StoreError::NotFound)?.2 = true;
        Ok(())
    }
    async fn attention(&self, _: WorkspaceId, member: MemberId) -> Result<Vec<bento_domain::AttentionItem>> {
        let data = self.data();
        let mut items: Vec<_> = data.attention.iter().filter(|(to, _)| *to == member).map(|(_, i)| i.clone()).collect();
        items.sort_by_key(bento_domain::AttentionItem::rank);
        Ok(items)
    }
    async fn dismiss(&self, _: WorkspaceId, member: MemberId, session: bento_domain::AgentSessionId) -> Result<()> {
        let mut data = self.data();
        let failed = bento_domain::AttentionKind::Failed;
        let at =
            data.attention.iter().position(|(to, i)| *to == member && i.kind == failed && i.session == Some(session));
        data.attention.remove(at.ok_or(StoreError::NotFound)?);
        Ok(())
    }
    async fn read_all(&self, _: WorkspaceId, member: MemberId) -> Result<()> {
        let mut data = self.data();
        data.inbox.iter_mut().filter(|(to, n, _)| *to == member && n.read_at.is_none()).for_each(|(_, n, _)| {
            n.read_at = Some(Utc::now());
        });
        Ok(())
    }
    async fn snoozed(&self, _: WorkspaceId, member: MemberId, _: u16) -> Result<Vec<bento_domain::Notification>> {
        let data = self.data();
        let mut list: Vec<_> = data.inbox.iter().filter(|(to, _, gone)| *to == member && !gone).collect();
        list.retain(|(_, n, _)| n.snoozed_until.is_some());
        list.sort_by_key(|(_, n, _)| n.snoozed_until);
        Ok(list.into_iter().map(|(_, n, _)| n.clone()).collect())
    }
    async fn snooze(
        &self,
        _: WorkspaceId,
        member: MemberId,
        id: bento_domain::NotificationId,
        until: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let mut data = self.data();
        let found = data.inbox.iter_mut().find(|(to, n, gone)| *to == member && n.id == id && !gone);
        let (_, n, _) = found.ok_or(StoreError::NotFound)?;
        if until.is_none() && n.snoozed_until.is_none() {
            return Err(StoreError::NotFound);
        }
        n.snoozed_until = until;
        Ok(())
    }
    async fn remind(&self, _: WorkspaceId, member: MemberId, issue: IssueId, at: DateTime<Utc>) -> Result<()> {
        let mut data = self.data();
        let (_, issue, _) = data.issues.iter().find(|(_, i, _)| i.id == issue).ok_or(StoreError::NotFound)?;
        let about = bento_domain::IssueSummary {
            id: issue.id,
            identifier: "COR-1".into(),
            title: issue.title.clone(),
            state: "Doing".into(),
            category: StateCategory::Started,
            color: "#f2c94c".into(),
        };
        let reminder = bento_domain::Notification {
            id: bento_domain::NotificationId::new(),
            kind: bento_domain::Kind::Reminder,
            actor: None,
            issue: Some(about),
            comment: None,
            payload: json!({}),
            created_at: Utc::now(),
            read_at: None,
            snoozed_until: Some(at),
            returned_at: None,
        };
        data.inbox.push((member, reminder, false));
        Ok(())
    }
    async fn wake(&self, _: DateTime<Utc>) -> Result<u64> {
        Ok(0)
    }
    async fn subscribed(&self, _: WorkspaceId, member: MemberId, issue: IssueId) -> Result<bool> {
        Ok(self.data().subscriptions.contains(&(member, issue)))
    }
    async fn subscribe(&self, _: WorkspaceId, member: MemberId, issue: IssueId, on: bool) -> Result<()> {
        let mut data = self.data();
        data.subscriptions.retain(|s| *s != (member, issue));
        if on {
            data.subscriptions.push((member, issue));
        }
        Ok(())
    }

    async fn purge_archived(&self, _: DateTime<Utc>) -> Result<u64> {
        Ok(0)
    }
    async fn take_mailings(&self, _: DateTime<Utc>, _: u16) -> Result<Vec<bento_domain::Mailing>> {
        Ok(Vec::new())
    }
    async fn untake_mailing(&self, _: &[bento_domain::NotificationId]) -> Result<()> {
        Ok(())
    }
}

impl Memory {
    fn edit(&self, id: IssueId, edit: impl FnOnce(&mut Issue)) -> Result<()> {
        let mut data = self.data();
        edit(&mut data.issues.iter_mut().find(|(_, i, _)| i.id == id).ok_or(StoreError::NotFound)?.1);
        Ok(())
    }
}

/// Plans as the database does, without moving those planned: the job is tested with the database.
#[async_trait]
impl CycleStore for Memory {
    async fn cycles(&self, _: WorkspaceId, team: TeamId) -> Result<(Option<CycleSettings>, Vec<Cycle>)> {
        let data = self.data();
        Ok((data.cycle_settings.get(&team).copied(), data.cycles.iter().filter(|c| c.team == team).cloned().collect()))
    }
    async fn set_cycles(
        &self,
        _: WorkspaceId,
        _: MemberId,
        team: TeamId,
        settings: Option<&CycleSettings>,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let mut data = self.data();
        let Some(settings) = settings else {
            data.cycle_settings.remove(&team);
            return Ok(());
        };
        if !settings.valid() {
            return Err(StoreError::Invalid("settings".into()));
        }
        data.cycle_settings.insert(team, *settings);
        if data.cycles.iter().all(|c| c.team != team) {
            for (number, (starts_at, ends_at)) in (1..).zip(settings.plan(now, None)) {
                let progress = Progress::default();
                let cycle = Cycle {
                    id: CycleId::new(),
                    team,
                    number,
                    name: None,
                    starts_at,
                    ends_at,
                    closed_at: None,
                    moved: 0,
                    progress,
                };
                data.cycles.push(cycle);
            }
        }
        Ok(())
    }
    async fn rename_cycle(&self, _: WorkspaceId, _: MemberId, id: CycleId, name: Option<&str>) -> Result<()> {
        let mut data = self.data();
        let cycle = data.cycles.iter_mut().find(|c| c.id == id).ok_or(StoreError::NotFound)?;
        cycle.name = name.map(Into::into);
        Ok(())
    }
    async fn team_of(&self, _: WorkspaceId, id: CycleId) -> Result<TeamId> {
        self.data().cycles.iter().find(|c| c.id == id).map(|c| c.team).ok_or(StoreError::NotFound)
    }
    async fn roll(&self, _: DateTime<Utc>) -> Result<u64> {
        Ok(0)
    }
}

/// The rules of the database are tested with the database: no progress, nor teams taken in.
#[async_trait]
impl ProjectStore for Memory {
    async fn projects(&self, _: WorkspaceId, teams: &[TeamId]) -> Result<Vec<Project>> {
        let data = self.data();
        let seen = data.projects.iter().filter(|(p, _)| p.details.teams.iter().any(|team| teams.contains(team)));
        Ok(seen.map(|(p, _)| p.clone()).collect())
    }
    async fn project(&self, _: WorkspaceId, id: ProjectId) -> Result<(Project, Description, Vec<Milestone>)> {
        let data = self.data();
        let (project, text) = data.projects.iter().find(|(p, _)| p.id == id).ok_or(StoreError::NotFound)?;
        let milestones = data.milestones.iter().filter(|m| m.project == id).cloned().collect();
        Ok((project.clone(), Description { text: text.clone(), version: 0 }, milestones))
    }
    async fn create_project(&self, _: WorkspaceId, by: MemberId, d: &ProjectDetails, text: &str) -> Result<ProjectId> {
        let project = Project {
            id: ProjectId::new(),
            details: d.clone(),
            creator: Some(by),
            progress: Progress::default(),
            health: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            started_at: None,
            completed_at: None,
            canceled_at: None,
        };
        let id = project.id;
        self.data().projects.push((project, text.into()));
        Ok(id)
    }
    async fn change_project(&self, _: WorkspaceId, _: MemberId, id: ProjectId, change: &ProjectChange) -> Result<()> {
        let mut data = self.data();
        let (project, _) = data.projects.iter_mut().find(|(p, _)| p.id == id).ok_or(StoreError::NotFound)?;
        project.details = project.details.changed(change);
        Ok(())
    }
    async fn delete_project(&self, _: WorkspaceId, _: MemberId, id: ProjectId) -> Result<()> {
        let mut data = self.data();
        data.projects.retain(|(p, _)| p.id != id);
        data.milestones.retain(|m| m.project != id);
        for (_, issue, _) in data.issues.iter_mut().filter(|(_, i, _)| i.project == Some(id)) {
            (issue.project, issue.milestone) = (None, None);
        }
        Ok(())
    }
    async fn create_milestone(
        &self,
        _: WorkspaceId,
        _: MemberId,
        project: ProjectId,
        name: &str,
        target_date: Option<chrono::NaiveDate>,
    ) -> Result<MilestoneId> {
        let mut data = self.data();
        let position = u32::try_from(data.milestones.iter().filter(|m| m.project == project).count()).unwrap();
        let id = MilestoneId::new();
        let progress = Progress::default();
        data.milestones.push(Milestone { id, project, name: name.into(), target_date, position, progress });
        Ok(id)
    }
    async fn change_milestone(
        &self,
        _: WorkspaceId,
        _: MemberId,
        id: MilestoneId,
        change: &MilestoneChange,
    ) -> Result<()> {
        let mut data = self.data();
        let milestone = data.milestones.iter_mut().find(|m| m.id == id).ok_or(StoreError::NotFound)?;
        milestone.name = change.name.clone().unwrap_or(milestone.name.clone());
        milestone.target_date = change.target_date.unwrap_or(milestone.target_date);
        Ok(())
    }
    async fn delete_milestone(
        &self,
        _: WorkspaceId,
        _: MemberId,
        id: MilestoneId,
        to: Option<MilestoneId>,
    ) -> Result<()> {
        let mut data = self.data();
        if to.is_some_and(|to| to == id || data.milestones.iter().all(|m| m.id != to)) {
            return Err(StoreError::Invalid("move_to".into()));
        }
        data.milestones.retain(|m| m.id != id);
        for (_, issue, _) in data.issues.iter_mut().filter(|(_, i, _)| i.milestone == Some(id)) {
            issue.milestone = to;
        }
        Ok(())
    }
    async fn project_of(&self, _: WorkspaceId, milestone: MilestoneId) -> Result<ProjectId> {
        self.data().milestones.iter().find(|m| m.id == milestone).map(|m| m.project).ok_or(StoreError::NotFound)
    }
    async fn document(&self, _: WorkspaceId, id: ProjectId) -> Result<DocumentId> {
        Ok(DocumentId(id.0))
    }
    async fn edit(&self, _: WorkspaceId, _: MemberId, _: ProjectId, _: &[u8]) -> Result<()> {
        Ok(())
    }
    async fn settle(&self, _: WorkspaceId, _: ProjectId) -> Result<()> {
        Ok(())
    }
}

#[async_trait]
impl bento_domain::ports::InitiativeStore for Memory {
    async fn initiatives(&self, _: WorkspaceId) -> Result<Vec<bento_domain::Initiative>> {
        Ok(self.data().initiatives.iter().map(|(i, _)| i.clone()).collect())
    }
    async fn initiative(
        &self,
        _: WorkspaceId,
        id: bento_domain::InitiativeId,
    ) -> Result<(bento_domain::Initiative, Description)> {
        let data = self.data();
        let (found, text) = data.initiatives.iter().find(|(i, _)| i.id == id).ok_or(StoreError::NotFound)?;
        Ok((found.clone(), Description { text: text.clone(), version: 0 }))
    }
    async fn create_initiative(
        &self,
        _: WorkspaceId,
        by: MemberId,
        details: &bento_domain::InitiativeDetails,
        text: &str,
    ) -> Result<bento_domain::InitiativeId> {
        let id = bento_domain::InitiativeId::new();
        let (created_at, updated_at) = (Utc::now(), Utc::now());
        let made = bento_domain::Initiative { id, details: details.clone(), creator: Some(by), created_at, updated_at };
        self.data().initiatives.push((made, text.into()));
        Ok(id)
    }
    async fn change_initiative(
        &self,
        _: WorkspaceId,
        _: MemberId,
        id: bento_domain::InitiativeId,
        change: &bento_domain::InitiativeChange,
    ) -> Result<()> {
        let mut data = self.data();
        let (found, text) = data.initiatives.iter_mut().find(|(i, _)| i.id == id).ok_or(StoreError::NotFound)?;
        found.details = found.details.changed(change);
        if let Some(description) = &change.description {
            text.clone_from(&description.text);
        }
        Ok(())
    }
    async fn delete_initiative(&self, _: WorkspaceId, _: MemberId, id: bento_domain::InitiativeId) -> Result<()> {
        let mut data = self.data();
        data.initiatives.retain(|(i, _)| i.id != id);
        for (project, _) in data.projects.iter_mut().filter(|(p, _)| p.details.initiative == Some(id)) {
            project.details.initiative = None;
        }
        Ok(())
    }
    async fn document(&self, _: WorkspaceId, id: bento_domain::InitiativeId) -> Result<DocumentId> {
        Ok(DocumentId(id.0))
    }
    async fn edit(&self, _: WorkspaceId, _: MemberId, _: bento_domain::InitiativeId, _: &[u8]) -> Result<()> {
        Ok(())
    }
    async fn settle(&self, _: WorkspaceId, _: bento_domain::InitiativeId) -> Result<()> {
        Ok(())
    }
}

#[async_trait]
impl bento_domain::ports::DocStore for Memory {
    async fn docs(&self, _: WorkspaceId) -> Result<Vec<bento_domain::Doc>> {
        Ok(self.data().docs.iter().rev().map(|(d, _)| d.clone()).collect())
    }
    async fn doc(&self, _: WorkspaceId, id: bento_domain::DocId) -> Result<(bento_domain::Doc, Description)> {
        let data = self.data();
        let (found, text) = data.docs.iter().find(|(d, _)| d.id == id).ok_or(StoreError::NotFound)?;
        Ok((found.clone(), Description { text: text.clone(), version: 0 }))
    }
    async fn create_doc(
        &self,
        _: WorkspaceId,
        by: MemberId,
        title: &str,
        parent: bento_domain::DocParent,
        text: &str,
    ) -> Result<bento_domain::DocId> {
        let id = bento_domain::DocId::new();
        let (created_at, updated_at) = (Utc::now(), Utc::now());
        let doc = bento_domain::Doc { id, title: title.into(), parent, creator: Some(by), created_at, updated_at };
        self.data().docs.push((doc, text.into()));
        Ok(id)
    }
    async fn change_doc(
        &self,
        _: WorkspaceId,
        _: MemberId,
        id: bento_domain::DocId,
        change: &bento_domain::DocChange,
    ) -> Result<()> {
        let mut data = self.data();
        let (doc, text) = data.docs.iter_mut().find(|(d, _)| d.id == id).ok_or(StoreError::NotFound)?;
        doc.title = change.title.clone().unwrap_or(doc.title.clone());
        doc.parent = change.parent.unwrap_or(doc.parent);
        if let Some(content) = &change.content {
            text.clone_from(&content.text);
        }
        Ok(())
    }
    async fn delete_doc(&self, _: WorkspaceId, _: MemberId, id: bento_domain::DocId) -> Result<()> {
        self.data().docs.retain(|(d, _)| d.id != id);
        Ok(())
    }
    async fn document(&self, _: WorkspaceId, id: bento_domain::DocId) -> Result<DocumentId> {
        Ok(DocumentId(id.0))
    }
    async fn edit(&self, _: WorkspaceId, _: MemberId, _: bento_domain::DocId, _: &[u8]) -> Result<()> {
        Ok(())
    }
    async fn settle(&self, _: WorkspaceId, _: bento_domain::DocId) -> Result<()> {
        Ok(())
    }
}

/// The rules of the database are tested with the database.
#[async_trait]
impl IssueStore for Memory {
    async fn create(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, new: &NewIssue) -> Result<IssueId> {
        if new.state.is_some_and(|state| state.0 != team.0) {
            return Err(StoreError::Invalid("state".into()));
        }
        let mut data = self.data();
        let outside = !data.teams.iter().any(|t| t.1 == team && t.3.contains(&by));
        let triage = outside && data.flows.get(&team).is_some_and(|flow| flow.triage);
        let issue = Issue {
            triage,
            sla_due_at: None,
            ci_status: bento_domain::CiStatus::None,
            id: IssueId::new(),
            team,
            key: data.teams.iter().find(|t| t.1 == team).unwrap().2.key.clone(),
            number: i64::try_from(data.issues.len().saturating_add(1)).unwrap(),
            title: new.title.clone(),
            state: WorkflowStateId(team.0),
            priority: new.priority,
            estimate: new.estimate,
            due_date: new.due_date,
            creator: Some(by),
            assignee: new.assignee,
            labels: new.labels.clone(),
            parent: new.parent,
            project: new.project,
            cycle: new.cycle,
            milestone: new.milestone,
            recurring_task: new.recurring_task,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            started_at: None,
            completed_at: None,
            canceled_at: None,
            trashed_at: None,
        };
        let id = issue.id;
        data.issues.push((workspace, issue, new.description.clone()));
        let given = new.criteria.iter().map(|text| bento_domain::Criterion {
            id: bento_domain::CriterionId::new(),
            text: text.clone(),
            author: Some(by),
        });
        data.criteria.insert(id, given.collect());
        Ok(id)
    }
    async fn read(&self, workspace: WorkspaceId, name: &IssueRef) -> Result<(Issue, Description)> {
        let data = self.data();
        let named = |i: &Issue| match name {
            IssueRef::Id(id) => i.id == *id,
            IssueRef::Identifier(key, number) => {
                (i.key == *key && i.number == *number) || data.aliases.contains(&(format!("{key}-{number}"), i.id))
            }
        };
        let (_, issue, text) =
            data.issues.iter().find(|(ws, i, _)| *ws == workspace && named(i)).ok_or(StoreError::NotFound)?;
        let typed = data.typed(issue.id);
        // What was typed live is the text once there is some, each update one version after the 7th.
        let text = if typed.is_empty() {
            text.clone()
        } else {
            Document::from_updates(typed.iter().map(Vec::as_slice)).unwrap().markdown()
        };
        Ok((issue.clone(), Description { text, version: i64::try_from(typed.len()).unwrap().saturating_add(7) }))
    }
    async fn list(&self, _: WorkspaceId, f: &IssueFilter, before: Option<IssueId>, n: u16) -> Result<Vec<Issue>> {
        let data = self.data();
        let issues = data.issues.iter().rev().map(|(_, i, _)| i);
        let text = f.text.as_deref().map(str::to_lowercase);
        let wanted = issues.filter(|i| {
            f.teams.contains(&i.team)
                && i.trashed_at.is_some() == f.trashed
                && (f.assignee.is_none() || i.assignee == f.assignee)
                && f.creator.is_none_or(|member| i.creator == Some(member))
                && f.project.is_none_or(|project| i.project == Some(project))
                && f.cycle.is_none_or(|cycle| i.cycle == Some(cycle))
                && f.recurring_task.is_none_or(|task| i.recurring_task == Some(task))
                && (!f.recurring || i.recurring_task.is_some())
                && f.state.is_none_or(|state| i.state == state)
                && f.label.is_none_or(|label| i.labels.contains(&label))
                && before.is_none_or(|before| i.id.0 < before.0)
                && f.parent.is_none_or(|parent| i.parent == Some(parent))
                && f.triage.is_none_or(|triage| i.triage == triage)
                && f.among.as_ref().is_none_or(|ids| ids.contains(&i.id))
                // `filters` tests them, on Postgres.
                && f.conditions.groups.is_empty()
                && text.as_deref().is_none_or(|text| {
                    i.title.to_lowercase().contains(text) || i.identifier().to_lowercase().contains(text)
                })
        });
        Ok(wanted.take(n.into()).cloned().collect())
    }
    async fn change(&self, _: WorkspaceId, _: MemberId, issue: IssueId, change: &IssueChange) -> Result<()> {
        if change.assignee.flatten().is_some_and(|member| !self.data().teams.iter().any(|t| t.3.contains(&member))) {
            return Err(StoreError::Invalid("assignee".into()));
        }
        if self.data().issues.iter().any(|(_, i, _)| i.id == issue && i.trashed_at.is_some()) {
            return Err(StoreError::NotFound);
        }
        if let Some(new) = &change.description {
            let mut data = self.data();
            let typed = data.typed(issue);
            let since = usize::try_from(new.version.saturating_sub(7))
                .ok()
                .filter(|_| new.version >= 7)
                .filter(|since| *since <= typed.len());
            let since = since.ok_or_else(|| StoreError::Invalid("version".into()))?;
            if typed.is_empty() {
                data.issues.iter_mut().find(|(_, i, _)| i.id == issue).unwrap().2 = new.text.clone();
            } else {
                // As Postgres does: the text is written on the version it was read at, then merged.
                let read = Document::from_updates(typed[..since].iter().map(Vec::as_slice)).unwrap();
                data.updates.push((issue, read.set_markdown(&new.text)));
            }
        }
        if let Some(to) = change.team {
            if change.state.is_some_and(|state| state.0 != to.0) {
                return Err(StoreError::Invalid("state".into()));
            }
            let mut data = self.data();
            let key = data.teams.iter().find(|t| t.1 == to).unwrap().2.key.clone();
            let number = i64::try_from(data.issues.len().saturating_add(data.aliases.len()).saturating_add(1)).unwrap();
            let (_, moved, _) = data.issues.iter_mut().find(|(_, i, _)| i.id == issue).unwrap();
            if moved.team != to {
                let before = moved.identifier();
                (moved.key, moved.number, moved.state) = (key, number, WorkflowStateId(to.0));
                data.aliases.push((before, issue));
            }
        }
        self.edit(issue, |i| {
            i.title = change.title.clone().unwrap_or(i.title.clone());
            i.team = change.team.unwrap_or(i.team);
            i.estimate = change.estimate.unwrap_or(i.estimate);
            i.due_date = change.due_date.unwrap_or(i.due_date);
            i.assignee = change.assignee.unwrap_or(i.assignee);
            i.labels = change.labels.clone().unwrap_or(i.labels.clone());
            i.parent = change.parent.unwrap_or(i.parent);
            i.project = change.project.unwrap_or(i.project);
            i.milestone = change.milestone.unwrap_or(if change.project.is_some() { None } else { i.milestone });
            i.cycle = change.cycle.unwrap_or(if change.team.is_some() { None } else { i.cycle });
            i.triage = change.triage.unwrap_or(i.triage);
        })
    }
    async fn alert_slas(&self, _: DateTime<Utc>) -> Result<u64> {
        Ok(0)
    }
    async fn relations(&self, _: WorkspaceId, issue: IssueId) -> Result<Vec<Relation>> {
        Ok(self.data().relations.iter().filter(|r| r.issue == issue || r.related == issue).copied().collect())
    }
    async fn relate(&self, _: WorkspaceId, _: MemberId, relation: Relation) -> Result<()> {
        let mut data = self.data();
        if !data.relations.contains(&relation) {
            data.relations.push(relation);
        }
        Ok(())
    }
    async fn unrelate(&self, _: WorkspaceId, _: MemberId, relation: Relation) -> Result<()> {
        self.data().relations.retain(|kept| *kept != relation);
        Ok(())
    }
    async fn criteria(&self, _: WorkspaceId, issue: IssueId) -> Result<Vec<bento_domain::Criterion>> {
        Ok(self.data().criteria.get(&issue).cloned().unwrap_or_default())
    }
    async fn set_criteria(
        &self,
        _: WorkspaceId,
        (by, _): (MemberId, bool),
        issue: IssueId,
        wanted: &[(Option<bento_domain::CriterionId>, String)],
    ) -> Result<()> {
        let mut data = self.data();
        if data.agents.iter().any(|(_, agent)| agent.id == by) {
            return Err(StoreError::Invalid("agent".into()));
        }
        let old = data.criteria.get(&issue).cloned().unwrap_or_default();
        let new = wanted.iter().map(|(id, text)| {
            let id = match id {
                Some(id) if old.iter().any(|known| known.id == *id) => *id,
                Some(_) => return Err(StoreError::Invalid("criterion".into())),
                None => bento_domain::CriterionId::new(),
            };
            Ok(bento_domain::Criterion { id, text: text.clone(), author: Some(by) })
        });
        let new = new.collect::<Result<_>>()?;
        data.criteria.insert(issue, new);
        Ok(())
    }
    async fn document(&self, _: WorkspaceId, issue: IssueId) -> Result<DocumentId> {
        Ok(DocumentId(issue.0))
    }
    async fn edit(&self, _: WorkspaceId, _: MemberId, issue: IssueId, update: &[u8]) -> Result<()> {
        bento_collab::Document::default().apply(update).map_err(|e| StoreError::Invalid(e.to_string()))?;
        self.data().updates.push((issue, update.to_vec()));
        Ok(())
    }
    async fn settle(&self, _: WorkspaceId, _: IssueId) -> Result<()> {
        Ok(())
    }
    async fn trash(&self, _: WorkspaceId, _: MemberId, issue: IssueId) -> Result<()> {
        self.edit(issue, |i| i.trashed_at = Some(Utc::now()))
    }
    async fn restore(&self, _: WorkspaceId, _: MemberId, issue: IssueId) -> Result<()> {
        self.edit(issue, |i| i.trashed_at = None)
    }
    async fn purge_trash(&self, _: DateTime<Utc>) -> Result<PurgedIssues> {
        Ok(PurgedIssues::default())
    }
}

#[async_trait]
impl DocumentStore for Memory {
    async fn create(&self, _: WorkspaceId, _: &str) -> Result<DocumentId> {
        Ok(DocumentId::new())
    }
    async fn markdown(&self, _: WorkspaceId, _: DocumentId) -> Result<String> {
        Err(StoreError::NotFound)
    }
    async fn updates(&self, _: WorkspaceId, id: DocumentId, _: i64) -> Result<(Vec<Vec<u8>>, i64)> {
        let data = self.data();
        let updates = data.updates.iter().filter(|(issue, _)| issue.0 == id.0);
        Ok((updates.map(|(_, update)| update.clone()).collect(), 0))
    }
}

#[async_trait]
impl EventStore for Memory {
    async fn about(&self, _: WorkspaceId, id: uuid::Uuid, after: Option<EventId>, n: u16) -> Result<Vec<Event>> {
        let data = self.data();
        let events = data.events.iter().filter(|e| e.subject.id == id && after.is_none_or(|after| e.id.0 > after.0));
        Ok(events.take(n.into()).cloned().collect())
    }
    async fn before(&self, _: WorkspaceId, id: uuid::Uuid, before: Option<EventId>, n: u16) -> Result<Vec<Event>> {
        let data = self.data();
        let events: Vec<Event> =
            data.events.iter().filter(|e| e.subject.id == id && before.is_none_or(|b| e.id.0 < b.0)).cloned().collect();
        Ok(events[events.len().saturating_sub(n.into())..].to_vec())
    }
    async fn issue_history(
        &self,
        _: WorkspaceId,
        within: bento_domain::Within,
        since: Option<DateTime<Utc>>,
    ) -> Result<Vec<Event>> {
        let data = self.data();
        let (field, id) = within.field();
        let id = json!(id);
        let names =
            |e: &Event| [&e.payload[field], &e.payload["after"][field], &e.payload["before"][field]].contains(&&id);
        let issues = |e: &&Event| e.subject.kind == "issue";
        let within: Vec<_> = data.events.iter().filter(issues).filter(|e| names(e)).map(|e| e.subject.id).collect();
        let lately: Vec<_> = data
            .events
            .iter()
            .filter(|e| since.is_none_or(|since| e.occurred_at >= since))
            .map(|e| e.subject.id)
            .collect();
        let theirs = data
            .events
            .iter()
            .filter(issues)
            .filter(|e| within.contains(&e.subject.id) && lately.contains(&e.subject.id));
        let mut theirs: Vec<Event> = theirs.cloned().collect();
        theirs.sort_by_key(|e| e.occurred_at);
        Ok(theirs)
    }
    async fn purge_before(&self, _: DateTime<Utc>) -> Result<u64> {
        Ok(0)
    }
}

#[async_trait]
impl ChangeLog for Memory {
    async fn since(&self, _: WorkspaceId, seq: i64, n: u16) -> Result<Changes> {
        let data = self.data();
        let last = i64::try_from(data.changes.len()).unwrap();
        if !(0..=last).contains(&seq) {
            return Ok(Changes::Expired);
        }
        Ok(Changes::Next(data.changes.iter().filter(|c| c.seq > seq).take(n.into()).cloned().collect()))
    }
    async fn last(&self, _: WorkspaceId) -> Result<i64> {
        Ok(self.data().changes.len().try_into().unwrap())
    }
    async fn tell(&self, presence: &Presence) -> Result<()> {
        self.data().told.push(presence.clone());
        Ok(())
    }
    async fn watch(&self, _: &(dyn Fn(Notice) + Send + Sync)) -> Result<()> {
        std::future::pending().await
    }
    async fn purge_before(&self, _: DateTime<Utc>) -> Result<u64> {
        Ok(0)
    }
}

#[async_trait]
impl LabelStore for Memory {
    async fn labels(&self, _: WorkspaceId, teams: &[TeamId]) -> Result<(Vec<LabelGroup>, Vec<Label>)> {
        let data = self.data();
        let seen = |team: &Option<TeamId>| team.is_none_or(|team| teams.contains(&team));
        let groups = data.groups.iter().filter(|g| seen(&g.team)).cloned().collect();
        Ok((groups, data.labels.iter().filter(|l| seen(&l.team)).cloned().collect()))
    }
    async fn label(&self, _: WorkspaceId, id: LabelId) -> Result<Label> {
        self.data().labels.iter().find(|l| l.id == id).cloned().ok_or(StoreError::NotFound)
    }
    async fn group(&self, _: WorkspaceId, id: LabelGroupId) -> Result<LabelGroup> {
        self.data().groups.iter().find(|g| g.id == id).cloned().ok_or(StoreError::NotFound)
    }
    async fn create_label(
        &self,
        _: WorkspaceId,
        _: MemberId,
        team: Option<TeamId>,
        details: &LabelDetails,
    ) -> Result<LabelId> {
        let mut data = self.data();
        if data.labels.iter().any(|l| l.team == team && l.details.name == details.name) {
            return Err(StoreError::Conflict("name".into()));
        }
        let label = Label { id: LabelId::new(), team, details: details.clone() };
        data.labels.push(label.clone());
        Ok(label.id)
    }
    async fn change_label(&self, _: WorkspaceId, _: MemberId, id: LabelId, details: &LabelDetails) -> Result<()> {
        let mut data = self.data();
        let label = data.labels.iter_mut().find(|l| l.id == id).ok_or(StoreError::NotFound)?;
        label.details = details.clone();
        Ok(())
    }
    async fn delete_label(&self, _: WorkspaceId, _: MemberId, id: LabelId) -> Result<()> {
        self.data().labels.retain(|l| l.id != id);
        Ok(())
    }
    async fn create_group(
        &self,
        _: WorkspaceId,
        _: MemberId,
        team: Option<TeamId>,
        name: &str,
    ) -> Result<LabelGroupId> {
        let group = LabelGroup { id: LabelGroupId::new(), team, name: name.into() };
        self.data().groups.push(group.clone());
        Ok(group.id)
    }
    async fn rename_group(&self, _: WorkspaceId, _: MemberId, id: LabelGroupId, name: &str) -> Result<()> {
        let mut data = self.data();
        data.groups.iter_mut().find(|g| g.id == id).ok_or(StoreError::NotFound)?.name = name.into();
        Ok(())
    }
    async fn delete_group(&self, _: WorkspaceId, _: MemberId, id: LabelGroupId) -> Result<()> {
        self.data().groups.retain(|g| g.id != id);
        Ok(())
    }
}

#[async_trait]
impl SavedViewStore for Memory {
    async fn views(&self, _: WorkspaceId, owner: MemberId, teams: &[TeamId]) -> Result<Vec<SavedView>> {
        let data = self.data();
        let seen = |v: &&SavedView| v.owner == owner || (v.details.shared && teams.contains(&v.team));
        Ok(data.views.iter().filter(seen).cloned().collect())
    }
    async fn view(&self, _: WorkspaceId, id: SavedViewId) -> Result<SavedView> {
        self.data().views.iter().find(|v| v.id == id).cloned().ok_or(StoreError::NotFound)
    }
    async fn create_view(
        &self,
        _: WorkspaceId,
        by: MemberId,
        team: TeamId,
        details: &SavedViewDetails,
    ) -> Result<SavedViewId> {
        let now = Utc::now();
        let view = SavedView {
            id: SavedViewId::new(),
            team,
            owner: by,
            details: details.clone(),
            created_at: now,
            updated_at: now,
        };
        self.data().views.push(view.clone());
        Ok(view.id)
    }
    async fn change_view(
        &self,
        _: WorkspaceId,
        _: MemberId,
        id: SavedViewId,
        details: &SavedViewDetails,
    ) -> Result<()> {
        let mut data = self.data();
        let view = data.views.iter_mut().find(|v| v.id == id).ok_or(StoreError::NotFound)?;
        (view.details, view.updated_at) = (details.clone(), Utc::now());
        Ok(())
    }
    async fn delete_view(&self, _: WorkspaceId, _: MemberId, id: SavedViewId) -> Result<()> {
        self.data().views.retain(|v| v.id != id);
        Ok(())
    }
}

#[async_trait]
impl CommentStore for Memory {
    async fn list(&self, _: WorkspaceId, issue: IssueId) -> Result<Vec<Comment>> {
        Ok(self.data().comments.iter().filter(|c| c.issue == issue).cloned().collect())
    }
    async fn read(&self, _: WorkspaceId, id: CommentId) -> Result<Comment> {
        self.data().comments.iter().find(|c| c.id == id).cloned().ok_or(StoreError::NotFound)
    }
    async fn create(
        &self,
        _: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        parent: Option<CommentId>,
        body: &str,
    ) -> Result<CommentId> {
        let mut data = self.data();
        let answerable =
            |id| data.comments.iter().any(|c: &Comment| c.id == id && c.issue == issue && c.parent.is_none());
        if parent.is_some_and(|id| !answerable(id)) {
            return Err(StoreError::Invalid("parent".into()));
        }
        let comment = Comment {
            id: CommentId::new(),
            issue,
            parent,
            author: by,
            body: body.into(),
            created_at: Utc::now(),
            edited_at: None,
            deleted_at: None,
        };
        data.comments.push(comment.clone());
        Ok(comment.id)
    }
    async fn edit(&self, _: WorkspaceId, _: MemberId, id: CommentId, body: &str) -> Result<()> {
        let mut data = self.data();
        let comment = data.comments.iter_mut().find(|c| c.id == id).ok_or(StoreError::NotFound)?;
        (comment.body, comment.edited_at) = (body.into(), Some(Utc::now()));
        Ok(())
    }
    async fn delete(&self, _: WorkspaceId, _: MemberId, id: CommentId) -> Result<Vec<AttachmentId>> {
        let mut data = self.data();
        let comment = data.comments.iter_mut().find(|c| c.id == id).ok_or(StoreError::NotFound)?;
        (comment.body, comment.deleted_at) = (String::new(), Some(Utc::now()));
        let files = data.attachments.iter().filter(|(_, a)| a.comment == Some(id)).map(|(_, a)| a.id).collect();
        data.attachments.retain(|(_, a)| a.comment != Some(id));
        Ok(files)
    }
}

#[async_trait]
impl InstanceStore for Memory {
    async fn settings(&self) -> Result<HashMap<String, String>> {
        Ok(self.data().settings.clone())
    }
    async fn save_settings(&self, settings: &HashMap<String, String>) -> Result<()> {
        self.data().settings.extend(settings.clone());
        Ok(())
    }
    async fn files(&self) -> Result<Vec<String>> {
        let data = self.data();
        let attachments = data.attachments.iter().map(|(w, a)| attachment_key(*w, a.id));
        Ok(data.photos.values().map(|i| i.key.clone()).chain(attachments).collect())
    }
    async fn ready(&self) -> Result<()> {
        Ok(())
    }
    async fn gauges(&self) -> Result<bento_domain::ports::DatabaseGauges> {
        Ok(bento_domain::ports::DatabaseGauges::default())
    }
}

#[async_trait]
impl AttachmentStore for Memory {
    async fn list(&self, _: WorkspaceId, issue: IssueId) -> Result<Vec<Attachment>> {
        Ok(self.data().attachments.iter().filter(|(_, a)| a.issue == issue).map(|(_, a)| a.clone()).collect())
    }
    async fn read(&self, workspace: WorkspaceId, id: AttachmentId) -> Result<Attachment> {
        let data = self.data();
        let found = data.attachments.iter().find(|(w, a)| *w == workspace && a.id == id);
        found.map(|(_, a)| a.clone()).ok_or(StoreError::NotFound)
    }
    async fn create(&self, workspace: WorkspaceId, _: MemberId, attachment: &Attachment) -> Result<()> {
        self.data().attachments.push((workspace, attachment.clone()));
        Ok(())
    }
    async fn delete(&self, workspace: WorkspaceId, _: MemberId, id: AttachmentId) -> Result<Attachment> {
        let gone = AttachmentStore::read(self, workspace, id).await?;
        self.data().attachments.retain(|(_, a)| a.id != id);
        Ok(gone)
    }
}

#[async_trait]
impl LinkStore for Memory {
    async fn list(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<bento_domain::ExternalLink>> {
        let data = self.data();
        Ok(data
            .external_links
            .iter()
            .filter(|(w, l)| *w == workspace && l.issue == issue)
            .map(|(_, l)| l.clone())
            .collect())
    }
    async fn upsert(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        link: &bento_domain::ExternalLink,
        (commits, _): (Option<&bento_domain::LinkCommits>, Option<bool>),
    ) -> Result<(bento_domain::ExternalLink, Vec<AttachmentId>)> {
        let mut data = self.data();
        let attachment_at = match link.attachment {
            Some(id) => {
                match data.attachments.iter().find(|(w, a)| *w == workspace && a.id == id && a.issue == link.issue) {
                    Some((_, a)) => Some(a.created_at),
                    None => return Err(StoreError::Invalid("attachment".into())),
                }
            }
            None => None,
        };
        let at =
            data.external_links.iter().position(|(w, l)| *w == workspace && l.issue == link.issue && l.url == link.url);
        let old = at.map(|at| data.external_links.remove(at).1);
        let kept = old.as_ref().filter(|_| link.attachment.is_none());
        let new = bento_domain::ExternalLink {
            session: link.session.or(old.as_ref().and_then(|o| o.session)),
            attachment: link.attachment.or(kept.and_then(|o| o.attachment)),
            attachment_at: attachment_at.or(kept.and_then(|o| o.attachment_at)),
            mergeable: link.mergeable.or(old.as_ref().and_then(|o| o.mergeable)),
            undone: link.undone.or(old.as_ref().and_then(|o| o.undone)),
            merge: old.as_ref().and_then(|o| o.merge.clone()),
            ..link.clone()
        };
        let replaced = old.and_then(|o| o.attachment).filter(|a| link.attachment.is_some_and(|new| new != *a));
        let replaced = replaced.filter(|a| !data.reviews.iter().any(|review| review.diff == Some(*a)));
        data.attachments.retain(|(_, a)| Some(a.id) != replaced);
        data.external_links.push((workspace, new.clone()));
        if let Some(commits) = commits {
            data.link_commits.insert((link.issue, link.url.clone()), commits.clone());
        }
        Ok((new, replaced.into_iter().collect()))
    }
    async fn ask_merge(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        (issue, url, head): (IssueId, &str, &str),
        (message, via): (&str, Option<&str>),
    ) -> Result<bento_domain::ExternalLink> {
        let mut data = self.data();
        let approved = data.reviews.iter().rfind(|r| r.said.issue == issue && r.said.url == url && r.said.head == head);
        let approved = approved.is_some_and(|r| r.said.verdict == bento_domain::Verdict::Approved);
        let link = data.external_links.iter_mut().find(|(w, l)| *w == workspace && l.issue == issue && l.url == url);
        let link = &mut link.ok_or_else(|| StoreError::Invalid("link".into()))?.1;
        if link.mergeable != Some(true) {
            return Err(StoreError::Invalid("mergeable".into()));
        }
        if !approved {
            return Err(StoreError::Invalid("review".into()));
        }
        link.merge = Some(bento_domain::LinkMerge {
            head: head.into(),
            by: Some(by),
            rule: None,
            diff: None,
            at: DateTime::UNIX_EPOCH,
            message: message.into(),
            state: bento_domain::MergeState::Asked,
            refusal: None,
            via: via.map(Into::into),
        });
        Ok(link.clone())
    }
    async fn refuse_merge(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        (issue, url, head): (IssueId, &str, &str),
        why: &str,
    ) -> Result<()> {
        let mut data = self.data();
        let link = data.external_links.iter_mut().find(|(w, l)| *w == workspace && l.issue == issue && l.url == url);
        let link = &mut link.ok_or(StoreError::NotFound)?.1;
        if let Some(merge) = link.merge.as_mut().filter(|merge| merge.head == head) {
            (merge.state, merge.refusal) = (bento_domain::MergeState::Refused, Some(why.into()));
        }
        Ok(())
    }
    async fn links_of_commit(
        &self,
        workspace: WorkspaceId,
        sha: &str,
    ) -> Result<Vec<(bento_domain::ExternalLink, bool)>> {
        let data = self.data();
        let of = |l: &bento_domain::ExternalLink| data.link_commits.get(&(l.issue, l.url.clone()));
        let links = data.external_links.iter().filter(|(w, _)| *w == workspace);
        let brought = links.filter_map(|(_, l)| of(l).filter(|c| c.shas.iter().any(|s| s == sha)).map(|c| (l, c)));
        Ok(brought.map(|(l, c)| (l.clone(), c.partial)).collect())
    }
    async fn delete(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        issue: IssueId,
        url: &str,
    ) -> Result<Vec<AttachmentId>> {
        let mut data = self.data();
        let at = data.external_links.iter().position(|(w, l)| *w == workspace && l.issue == issue && l.url == url);
        let gone = data.external_links.remove(at.ok_or(StoreError::NotFound)?).1.attachment;
        data.attachments.retain(|(_, a)| Some(a.id) != gone);
        Ok(gone.into_iter().collect())
    }
    async fn external_ref(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Option<bento_domain::ExternalRef>> {
        let data = self.data();
        Ok(data.external_refs.iter().find(|(w, i, _)| *w == workspace && *i == issue).map(|(.., r)| r.clone()))
    }
    async fn set_external_ref(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        issue: IssueId,
        external_ref: Option<&bento_domain::ExternalRef>,
    ) -> Result<()> {
        let mut data = self.data();
        if data.external_refs.iter().any(|(w, i, r)| *w == workspace && *i != issue && Some(r) == external_ref) {
            return Err(StoreError::Conflict("issue_external_refs".into()));
        }
        data.external_refs.retain(|(w, i, _)| !(*w == workspace && *i == issue));
        data.external_refs.extend(external_ref.map(|r| (workspace, issue, r.clone())));
        Ok(())
    }
    async fn find_external_ref(
        &self,
        workspace: WorkspaceId,
        external_ref: &bento_domain::ExternalRef,
    ) -> Result<IssueId> {
        let data = self.data();
        let found = data.external_refs.iter().find(|(w, _, r)| *w == workspace && r == external_ref);
        found.map(|(_, i, _)| *i).ok_or(StoreError::NotFound)
    }
    async fn forges(&self, workspace: WorkspaceId) -> Result<Vec<bento_domain::Forge>> {
        Ok(self.data().forges.iter().filter(|(w, _)| *w == workspace).map(|(_, f)| f.clone()).collect())
    }
    async fn pull_request_states(&self, _: WorkspaceId, team: TeamId) -> Result<bento_domain::PullRequestStates> {
        Ok(self.data().pull_request_states.get(&team).cloned().unwrap_or_default())
    }
    async fn set_pull_request_states(
        &self,
        _: WorkspaceId,
        _: MemberId,
        team: TeamId,
        states: &bento_domain::PullRequestStates,
    ) -> Result<()> {
        // The one state of a team has its id.
        if [states.draft, states.open, states.merged].into_iter().flatten().any(|state| state.0 != team.0) {
            return Err(StoreError::Invalid("state".into()));
        }
        self.data().pull_request_states.insert(team, states.clone());
        Ok(())
    }
    async fn set_forges(&self, workspace: WorkspaceId, _: MemberId, forges: &[bento_domain::Forge]) -> Result<()> {
        let mut data = self.data();
        data.forges.retain(|(w, _)| *w != workspace);
        data.forges.extend(forges.iter().map(|f| (workspace, f.clone())));
        Ok(())
    }
}

#[async_trait]
impl ReviewStore for Memory {
    async fn reviews(&self, _: WorkspaceId, issue: IssueId) -> Result<Vec<bento_domain::Review>> {
        let data = self.data();
        let own: Vec<_> = data.reviews.iter().filter(|r| r.said.issue == issue).collect();
        let head = |url: &str| {
            let link = data.external_links.iter().find(|(_, l)| l.issue == issue && l.url == url);
            link.and_then(|(_, l)| l.head.clone())
        };
        let marked = own.iter().enumerate().map(|(at, r)| bento_domain::Review {
            outdated: head(&r.said.url).as_ref() != Some(&r.said.head),
            replaced: own.iter().skip(at).skip(1).any(|n| n.said.url == r.said.url && n.said.head == r.said.head),
            ..(*r).clone()
        });
        Ok(marked.rev().collect())
    }
    async fn review(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        new: &bento_domain::NewReview,
    ) -> Result<bento_domain::SentBack> {
        use bento_domain::SentBack;
        let found = LinkStore::list(self, workspace, new.issue).await?.into_iter().find(|l| l.url == new.url);
        let link = found.ok_or_else(|| StoreError::Invalid("link".into()))?;
        if link.state == Some(bento_domain::LinkState::Merged) {
            return Err(StoreError::Invalid("closed".into()));
        }
        if link.head.as_ref() != Some(&new.head) {
            return Err(StoreError::Invalid("head".into()));
        }
        self.data().reviews.push(bento_domain::Review {
            id: bento_domain::ReviewId::new(),
            author: Some(by),
            rule: None,
            session: link.session,
            said: new.clone(),
            diff: link.attachment,
            created_at: DateTime::UNIX_EPOCH,
            outdated: false,
            replaced: false,
        });
        let agent = self.data().runs.iter().find(|(_, s)| Some(s.id) == link.session).map(|(_, s)| s.agent);
        let (Some(agent), bento_domain::Verdict::ChangesRequested) = (agent, new.verdict) else {
            return Ok(SentBack::No);
        };
        let order = bento_domain::SessionOrder {
            instructions: Some(new.instructions()),
            follows: link.session,
            ..Default::default()
        };
        match self.launch_with(workspace, by, new.issue, agent, &order).await {
            Ok(next) => Ok(SentBack::To(next)),
            Err(StoreError::Invalid(what)) if what == "granted" => Ok(SentBack::NotGranted),
            Err(StoreError::Conflict(_)) => Ok(SentBack::Busy),
            Err(e) => Err(e),
        }
    }
}

/// One workspace; `judge` only keeps what it was given.
#[async_trait]
impl MergeRuleStore for Memory {
    async fn merge_ruling(&self, _: WorkspaceId) -> Result<bento_domain::MergeRuling> {
        Ok(self.data().merge_ruling.clone())
    }
    async fn set_merge_ruling(&self, _: WorkspaceId, _: MemberId, new: &bento_domain::MergeRuling) -> Result<()> {
        self.data().merge_ruling = new.clone();
        Ok(())
    }
    async fn merge_rules(&self, _: WorkspaceId) -> Result<Vec<bento_domain::MergeRule>> {
        Ok(self.data().merge_rules.clone())
    }
    async fn write_merge_rule(
        &self,
        _: WorkspaceId,
        by: MemberId,
        id: Option<bento_domain::MergeRuleId>,
        details: &bento_domain::MergeRuleDetails,
    ) -> Result<bento_domain::MergeRuleId> {
        let mut data = self.data();
        let id = id.unwrap_or_else(bento_domain::MergeRuleId::new);
        data.merge_rules.retain(|rule| rule.id != id);
        let details = details.clone();
        data.merge_rules.push(bento_domain::MergeRule { id, details, on: false, author: by, tried: 0, agreed: 0 });
        Ok(id)
    }
    async fn turn_merge_rule(
        &self,
        _: WorkspaceId,
        _: MemberId,
        id: bento_domain::MergeRuleId,
        on: bool,
    ) -> Result<()> {
        let mut data = self.data();
        let rule = data.merge_rules.iter_mut().find(|rule| rule.id == id).ok_or(StoreError::NotFound)?;
        if on && rule.tried < bento_domain::MERGE_RULE_TRIALS {
            return Err(StoreError::Invalid("tried".into()));
        }
        rule.on = on;
        Ok(())
    }
    async fn delete_merge_rule(&self, _: WorkspaceId, _: MemberId, id: bento_domain::MergeRuleId) -> Result<()> {
        self.data().merge_rules.retain(|rule| rule.id != id);
        Ok(())
    }
    async fn merge_rules_say(&self, _: WorkspaceId, _: IssueId) -> Result<Vec<bento_domain::MergeRuleSaid>> {
        Ok(Vec::new())
    }
    async fn judge(&self, _: WorkspaceId, candidate: &bento_domain::MergeCandidate) -> Result<()> {
        self.data().judged.push(candidate.clone());
        Ok(())
    }
}

/// An instance admin `ann@b.c` and a member `bob@b.c`, whose files live in `dir`.
async fn fixture(dir: &std::path::Path) -> (Arc<Memory>, Data<Stores>, Data<Storage>) {
    let memory = Arc::new(Memory::default());
    memory.add_user("ann@b.c", true);
    memory.add_user("bob@b.c", false);
    memory.data().settings.insert("fs_path".into(), dir.join("one").to_string_lossy().into());
    let stores = Data::new(Stores {
        accounts: memory.clone(),
        workspaces: memory.clone(),
        members: memory.clone(),
        inbox: memory.clone(),
        teams: memory.clone(),
        issues: memory.clone(),
        comments: memory.clone(),
        attachments: memory.clone(),
        links: memory.clone(),
        reviews: memory.clone(),
        merge_rules: memory.clone(),
        labels: memory.clone(),
        views: memory.clone(),
        projects: memory.clone(),
        project_updates: memory.clone(),
        initiatives: memory.clone(),
        docs: memory.clone(),
        search: memory.clone(),
        cycles: memory.clone(),
        recurring: memory.clone(),
        templates: memory.clone(),
        events: memory.clone(),
        changes: memory.clone(),
        documents: memory.clone(),
        instance: memory.clone(),
        identities: memory.clone(),
        keys: memory.clone(),
        oauth: memory.clone(),
        webhooks: memory.clone(),
        github: memory.clone(),
        exports: memory.clone(),
        agents: memory.clone(),
        sessions: memory.clone(),
        runners: memory.clone(),
        extensions: memory.clone(),
        suggestions: memory.clone(),
        openid: memory.clone(),
    });
    let files = Data::new(Storage::start(memory.as_ref()).await.unwrap());
    (memory, stores, files)
}

/// What the server sent by email: to whom, and what it said.
#[derive(Default)]
struct Outbox(Mutex<Vec<(String, String)>>);

#[async_trait]
impl Mailer for Outbox {
    async fn check(&self) -> Result<()> {
        Ok(())
    }
    async fn send(&self, to: &str, _: &str, text: &str, _: Option<&str>) -> Result<()> {
        self.0.lock().unwrap().push((to.into(), text.into()));
        Ok(())
    }
}

/// A server that sends no email, or that sends it to `$mail`.
/// What the configuration file says of the provider of the tests.
fn group_rules() -> Vec<GroupRules> {
    let dev = GroupRole { group: "dev".into(), workspace: "umami".into(), role: bento_domain::Role::Member };
    vec![GroupRules { issuer: "https://id.b.c".into(), claim: "groups".into(), admins: Vec::new(), roles: vec![dev] }]
}

#[actix_web::test]
async fn a_workspace_of_the_file_is_made_once_and_then_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, _) = fixture(dir.path()).await;
    let ann = memory.data().users[0].0.id;
    let named = |name: &str| [crate::config::NamedWorkspace { key: "umami".into(), name: name.into() }];
    for name in ["Umami", "Other"] {
        crate::workspace::ensure(&stores, &named(name)).await.unwrap();
        let list = stores.workspaces.of(ann).await.unwrap();
        let made: Vec<_> = list.iter().filter(|w| w.url_key == "umami").collect();
        assert_eq!((made.len(), made[0].name.as_str(), made[0].is_owner()), (1, "Umami", true));
    }
}

macro_rules! app {
    ($stores:expr, $files:expr) => {
        app!($stores, $files, crate::mail::Mail::with(None))
    };
    ($stores:expr, $files:expr, $mail:expr) => {
        // Nothing listens there: no test asks the real one.
        app!($stores, $files, $mail, crate::github::GitHub::at("http://127.0.0.1:1".into()))
    };
    ($stores:expr, $files:expr, $mail:expr, $github:expr) => {
        init_service(
            App::new()
                .into_utoipa_app()
                .configure(crate::openapi::routes)
                .into_app()
                .configure(crate::api::mcp::routes)
                .configure(crate::api::oauth::routes)
                .app_data($stores.clone())
                .app_data($files.clone())
                .app_data(Data::new($mail))
                .app_data(Data::new($github))
                .app_data(Data::new(crate::limits::Limiter::default()))
                .app_data(Data::new(group_rules()))
                .app_data(Data::new(live::Live::new()))
                .app_data(Data::new(Some(crate::webhooks::Seal::new(TEST_KEY).unwrap())))
                .app_data(Data::new(crate::webhooks::Allowed::default()))
                .app_data(Data::new(crate::export::ExportQueue::default())),
        )
        .await
    };
}

/// The lists filtered by conditions, on Postgres.
mod filters;
mod security;

struct Client<'a, S> {
    app: &'a S,
    cookie: Cookie<'static>,
}

impl<S, B> Client<'_, S>
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    async fn send(&self, request: TestRequest) -> (u16, Value) {
        let response = self.app.call(request.cookie_0_18(self.cookie.clone()).to_request()).await.unwrap();
        let status = response.status().as_u16();
        let body = read_body(response).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    async fn json(&self, method: Method, path: &str, body: Value) -> (u16, Value) {
        self.send(TestRequest::with_uri(path).method(method).set_json(body)).await
    }

    async fn bytes(&self, method: Method, path: &str, body: &[u8]) -> (u16, Value) {
        self.send(TestRequest::with_uri(path).method(method).set_payload(body.to_vec())).await
    }
}

async fn sign_in_as<'a, S, B>(app: &'a S, email: &str) -> Client<'a, S>
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let body = json!({ "email": email, "password": "right" });
    let response = app.call(TestRequest::post().uri("/api/v1/session").set_json(body).to_request()).await.unwrap();
    assert_eq!(response.status(), 200);
    let cookie = response.response().cookies_0_18().next().unwrap().into_owned();
    Client { app, cookie }
}

#[actix_web::test]
async fn signing_in_and_out() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };

    for (email, password) in [("ann@b.c", "wrong"), ("who@b.c", "right")] {
        let body = json!({ "email": email, "password": password });
        let (status, problem) = nobody.json(Method::POST, "/api/v1/session", body).await;
        assert_eq!((status, &problem["message"]), (401, &json!("Incorrect email or password.")));
    }
    assert_eq!(nobody.send(TestRequest::with_uri("/api/v1/me")).await.0, 401);

    let ann = sign_in_as(&app, " ANN@b.c ").await;
    assert_eq!(ann.cookie.http_only(), Some(true));
    assert_eq!(ann.cookie.same_site(), Some(actix_web::cookie_0_18::SameSite::Lax));
    let (status, me) = ann.send(TestRequest::with_uri("/api/v1/me")).await;
    assert_eq!((status, &me["email"], &me["current_workspace"]), (200, &json!("ann@b.c"), &Value::Null));
    assert!(!me.to_string().contains(ann.cookie.value()), "the token stays in the cookie");

    assert_eq!(ann.send(TestRequest::delete().uri("/api/v1/session")).await.0, 204);
    assert_eq!(ann.send(TestRequest::with_uri("/api/v1/me")).await.0, 401);
}

#[actix_web::test]
async fn health_and_readiness_need_no_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };

    assert_eq!(nobody.send(TestRequest::with_uri("/health")).await.0, 204);
    let ready = nobody.send(TestRequest::with_uri("/ready")).await;
    assert_eq!(ready, (200, json!({ "database": "ok", "storage": "ok" })));

    // The upload folder becomes a file: nothing can be written there any more.
    let uploads = dir.path().join("one");
    std::fs::remove_dir_all(&uploads).unwrap();
    std::fs::write(&uploads, "").unwrap();
    let ready = nobody.send(TestRequest::with_uri("/ready")).await;
    assert_eq!(ready, (503, json!({ "database": "ok", "storage": "failed" })));
    assert_eq!(nobody.send(TestRequest::with_uri("/health")).await.0, 204);
}

#[actix_web::test]
async fn metrics_are_off_until_a_token_is_set_then_behind_it() {
    use crate::metrics::{Token, scrape, track};
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, _) = fixture(dir.path()).await;
    let off = init_service(App::new().app_data(stores.clone()).app_data(Data::new(Token(None))).service(scrape)).await;
    let nobody = Client { app: &off, cookie: Cookie::new("none", "") };
    assert_eq!(nobody.send(TestRequest::with_uri("/metrics")).await.0, 404);

    let on = init_service(
        App::new()
            .wrap_fn(track)
            .app_data(stores.clone())
            .app_data(Data::new(Token(Some("s3cret".into()))))
            .service(scrape)
            .route("/things/{id}", actix_web::web::get().to(actix_web::HttpResponse::NoContent)),
    )
    .await;
    let scraper = Client { app: &on, cookie: Cookie::new("none", "") };
    assert_eq!(scraper.send(TestRequest::with_uri("/things/ann-s-thing")).await.0, 204);
    for auth in [None, Some("Bearer wrong"), Some("s3cret")] {
        let ask =
            auth.into_iter().fold(TestRequest::with_uri("/metrics"), |r, a| r.insert_header(("Authorization", a)));
        assert_eq!(scraper.send(ask).await.0, 401, "{auth:?}");
    }
    let ask = TestRequest::with_uri("/metrics").insert_header(("Authorization", "Bearer s3cret")).to_request();
    let answer = on.call(ask).await.unwrap();
    assert_eq!(answer.status(), 200);
    let text = String::from_utf8(read_body(answer).await.to_vec()).unwrap();
    assert!(
        text.contains(r#"bento_http_request_duration_seconds_count{method="GET",route="/things/{id}",status="204"} 1"#),
        "{text}"
    );
    assert!(!text.contains("ann-s-thing"), "templates, not paths");
    for line in
        ["bento_database_up 1", "# TYPE bento_live_connections gauge", "bento_database_connections{state=\"idle\"} 0"]
    {
        assert!(text.contains(line), "{line} in {text}");
    }
}

#[actix_web::test]
async fn wrong_passwords_and_reset_requests_are_limited() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files, crate::mail::Mail::with(Some(Arc::new(Outbox::default()))));
    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };
    let wrong = json!({ "email": "Ann@b.c", "password": "wrong" });
    for _ in 0..5 {
        sign_in_as(&app, "ann@b.c").await;
    }
    for _ in 0..10 {
        assert_eq!(nobody.json(Method::POST, "/api/v1/session", wrong.clone()).await.0, 401);
    }
    let right = json!({ "email": "ann@b.c", "password": "right" });
    let (status, problem) = nobody.json(Method::POST, "/api/v1/session", right).await;
    assert_eq!((status, &problem["message"]), (429, &json!("Too many attempts. Try again in 15 minutes.")));
    sign_in_as(&app, "bob@b.c").await;

    let ask = json!({ "email": "who@b.c" });
    for _ in 0..3 {
        assert_eq!(nobody.json(Method::POST, "/api/v1/password-resets", ask.clone()).await.0, 202);
    }
    let (status, problem) = nobody.json(Method::POST, "/api/v1/password-resets", ask).await;
    assert_eq!((status, &problem["message"]), (429, &json!("Too many attempts. Try again in 60 minutes.")));
}

#[actix_web::test]
async fn a_forgotten_password_is_reset_by_email() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let outbox = Arc::new(Outbox::default());
    let app = app!(stores, files, crate::mail::Mail::with(Some(outbox.clone())));
    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };
    let (_, server) = nobody.send(TestRequest::with_uri("/api/v1/instance")).await;
    assert_eq!(server["password_reset"], json!(true));
    let phone = sign_in_as(&app, "ann@b.c").await;

    let (status, problem) = nobody.json(Method::POST, "/api/v1/password-resets", json!({ "email": "ann" })).await;
    assert_eq!((status, &problem["message"]), (422, &json!(rules::EMAIL_INVALID)));
    for email in ["who@b.c", " ANN@b.c "] {
        let (status, body) = nobody.json(Method::POST, "/api/v1/password-resets", json!({ "email": email })).await;
        assert_eq!((status, body), (202, Value::Null), "the same for both");
    }
    // Sent after the answer.
    for _ in 0..100 {
        if !outbox.0.lock().unwrap().is_empty() {
            break;
        }
        actix_web::rt::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let (to, text) = outbox.0.lock().unwrap().pop().unwrap();
    assert_eq!(to, "ann@b.c");
    assert!(text.starts_with("Hi Ann,"), "{text}");
    let token = text.split("/reset-password/").nth(1).unwrap().split_whitespace().next().unwrap().to_owned();
    let path = format!("/api/v1/password-resets/{token}");

    let (status, reset) = nobody.send(TestRequest::with_uri(&path)).await;
    assert_eq!((status, &reset["email"]), (200, &json!("ann@b.c")));
    let (status, problem) = nobody.json(Method::PUT, &path, json!({ "password": "short" })).await;
    assert_eq!((status, &problem["message"]), (422, &json!(rules::PASSWORD_INVALID)));
    let response = app
        .call(TestRequest::put().uri(&path).set_json(json!({ "password": "a new one" })).to_request())
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let cookie = response.response().cookies_0_18().next().unwrap().into_owned();
    let ann = Client { app: &app, cookie };
    assert_eq!(ann.send(TestRequest::with_uri("/api/v1/me")).await.0, 200, "signed in here");
    assert_eq!(phone.send(TestRequest::with_uri("/api/v1/me")).await.0, 401, "and nowhere else");

    let (status, problem) = nobody.send(TestRequest::with_uri(&path)).await;
    assert_eq!((status, &problem["message"]), (404, &json!(mail::LINK_GONE)));
    assert_eq!(nobody.json(Method::PUT, &path, json!({ "password": "and again" })).await.0, 404, "once");
    let body = json!({ "email": "ann@b.c", "password": "a new one" });
    assert_eq!(nobody.json(Method::POST, "/api/v1/session", body).await.0, 200);
}

#[actix_web::test]
async fn sign_up_opens_to_some_domains_and_says_nothing_of_who_has_an_account() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let outbox = Arc::new(Outbox::default());
    let app = app!(stores, files, crate::mail::Mail::with(Some(outbox.clone())));
    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let ask = |email: &str| json!({ "name": "Cy", "email": email });
    let (status, problem) = nobody.json(Method::POST, "/api/v1/sign-ups", ask("cy@acme.test")).await;
    assert_eq!((status, &problem["message"]), (403, &json!("Accounts are made by invitation on this server.")));
    assert_eq!(nobody.send(TestRequest::with_uri("/api/v1/instance")).await.1["sign_up"], json!(false));

    // Settings → Sign-in, instance admins only.
    let settings = "/api/v1/admin/sign-up";
    assert_eq!(bob.json(Method::PUT, settings, json!({ "mode": "open" })).await.0, 404);
    let (status, _) = ann.json(Method::PUT, settings, json!({ "mode": "domains", "domains": [] })).await;
    assert_eq!(status, 422, "which domains?");
    let (status, saved) =
        ann.json(Method::PUT, settings, json!({ "mode": "domains", "domains": ["@Acme.test"] })).await;
    assert_eq!((status, saved), (200, json!({ "mode": "domains", "domains": ["acme.test"] })));
    assert_eq!(nobody.send(TestRequest::with_uri("/api/v1/instance")).await.1["sign_up"], json!(true));

    // A URL that is one of Bento's own paths, or a service's beside it, is refused.
    let details = json!({ "name": "Settings", "url_key": "settings", "color": "red" });
    let (status, problem) = ann.json(Method::POST, "/api/v1/workspaces", details).await;
    assert_eq!((status, &problem["message"]), (422, &json!(rules::URL_KEY_RESERVED)));

    // A workspace lets in the domain.
    let details = json!({ "name": "Acme", "url_key": "acme", "color": "red" });
    let me = ann.json(Method::POST, "/api/v1/workspaces", details).await.1;
    let ws = me["current_workspace"].as_str().unwrap().to_owned();
    let details = json!({ "name": "Acme", "url_key": "acme", "color": "red", "join_domains": ["nope"] });
    assert_eq!(ann.json(Method::PATCH, &format!("/api/v1/workspaces/{ws}"), details).await.0, 422);
    let details = json!({ "name": "Acme", "url_key": "acme", "color": "red", "join_domains": ["ACME.test"] });
    let (status, _) = ann.json(Method::PATCH, &format!("/api/v1/workspaces/{ws}"), details).await;
    assert_eq!(status, 200);

    let (status, problem) = nobody.json(Method::POST, "/api/v1/sign-ups", ask("cy@else.test")).await;
    assert_eq!((status, &problem["message"]), (403, &json!(rules::DOMAIN_REFUSED)));
    assert_eq!(nobody.json(Method::POST, "/api/v1/sign-ups", ask(" CY@acme.test")).await, (202, Value::Null));
    let sent = async || {
        for _ in 0..100 {
            if let Some(mail) = outbox.0.lock().unwrap().pop() {
                return mail;
            }
            actix_web::rt::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("nothing sent");
    };
    let (to, text) = sent().await;
    assert_eq!(to, "cy@acme.test");
    let token = text.split("/sign-up/").nth(1).unwrap().split_whitespace().next().unwrap().to_owned();

    // Open to all: an email with an account gets the same answer, and an email that says so.
    ann.json(Method::PUT, settings, json!({ "mode": "open" })).await;
    assert_eq!(nobody.json(Method::POST, "/api/v1/sign-ups", ask("bob@b.c")).await, (202, Value::Null));
    let (to, text) = sent().await;
    assert!(to == "bob@b.c" && text.contains("you already have one"), "{text}");

    let path = format!("/api/v1/sign-ups/{token}");
    assert_eq!(nobody.json(Method::PUT, &path, json!({ "password": "short" })).await.0, 422, "the link still works");
    let chosen = json!({ "password": "long enough" });
    let response = app.call(TestRequest::put().uri(&path).set_json(&chosen).to_request()).await.unwrap();
    assert_eq!(response.status(), 200);
    let cookie = response.response().cookies_0_18().next().unwrap().into_owned();
    let cy = Client { app: &app, cookie };
    let me = cy.send(TestRequest::with_uri("/api/v1/me")).await.1;
    assert_eq!((&me["email"], &me["workspaces"][0]["id"]), (&json!("cy@acme.test"), &json!(ws)), "joined");
    assert_eq!(nobody.json(Method::PUT, &path, chosen).await.0, 404, "once");
}

#[actix_web::test]
async fn sign_up_cannot_open_without_email() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let (status, problem) = ann.json(Method::PUT, "/api/v1/admin/sign-up", json!({ "mode": "open" })).await;
    assert_eq!(status, 422);
    assert!(problem["message"].as_str().unwrap().contains("email"));
}

#[actix_web::test]
async fn email_is_set_by_an_instance_admin_and_tested_first() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let (_, server) = bob.send(TestRequest::with_uri("/api/v1/instance")).await;
    assert_eq!(server["password_reset"], json!(false));
    let (status, problem) = bob.json(Method::POST, "/api/v1/password-resets", json!({ "email": "bob@b.c" })).await;
    assert_eq!((status, &problem["message"]), (503, &json!(mail::NO_EMAIL)));

    assert_eq!(bob.send(TestRequest::with_uri("/api/v1/admin/email")).await.0, 404);
    let (status, email) = ann.send(TestRequest::with_uri("/api/v1/admin/email")).await;
    assert_eq!((status, &email["configured"], &email["error"]), (200, &json!(false), &Value::Null));
    assert_eq!(email["settings"][1], json!({ "key": "smtp_port", "value": "587", "is_set": true, "set_by": null }));

    let (status, problem) = ann.json(Method::PUT, "/api/v1/admin/email", json!({ "smtp_host": "smtp.b.c" })).await;
    assert_eq!(status, 422);
    assert!(problem["message"].as_str().unwrap().contains("address to send from"), "{problem}");
    let closed =
        json!({ "smtp_host": "127.0.0.1", "smtp_port": "1", "smtp_security": "none", "smtp_from": "bento@b.c" });
    let (status, problem) = ann.json(Method::PUT, "/api/v1/admin/email", closed).await;
    assert_eq!(status, 422);
    assert!(problem["message"].as_str().unwrap().contains("nothing was changed"), "{problem}");
    assert!(memory.data().settings.keys().all(|key| !key.starts_with("smtp")), "nothing saved");
}

/// What a page of another site can send without asking: these content types, with GET or POST.
#[actix_web::test]
async fn a_form_of_another_site_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let own = json!({ "name": "Own", "url_key": "own", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", own).await;
    let spec = serde_json::to_value(crate::openapi::document()).unwrap();
    let paths = spec["paths"].as_object().unwrap();
    let posts: Vec<_> = paths.iter().filter(|(_, item)| item["post"].is_object()).map(|(path, _)| path).collect();
    assert!(posts.len() >= 4, "only {posts:?}: the check is broken");
    for path in posts {
        for kind in ["text/plain", "application/x-www-form-urlencoded", "multipart/form-data; boundary=x"] {
            let body = json!({ "email": "ann@b.c", "password": "right", "name": "X", "url_key": "xx", "color": "red",
                "key": "XX", "private": false, "title": "X" });
            let path = path.replace("{id}", me["current_workspace"].as_str().unwrap());
            let path = path.replace("{team}", &memory.data().teams[0].1.to_string());
            let request = TestRequest::post().uri(&path).insert_header(("content-type", kind));
            let (status, _) = ann.send(request.set_payload(body.to_string())).await;
            assert!((400..500).contains(&status), "{path} took {kind}: {status}");
        }
    }
    let data = memory.data();
    assert_eq!((data.workspaces.len(), data.teams.len(), data.issues.len(), data.sessions.len()), (1, 1, 0, 1));
}

#[actix_web::test]
async fn email_notifications_are_chosen_and_stopped_in_a_click() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let me = ann.send(TestRequest::with_uri("/api/v1/me")).await.1;
    assert_eq!(me["email_notifications"], "hourly", "a digest by default");

    let (status, me) = ann.json(Method::PATCH, "/api/v1/me/preferences", json!({ "email_notifications": "all" })).await;
    assert_eq!((status, &me["email_notifications"]), (200, &json!("all")));
    let (status, me) = ann.json(Method::PATCH, "/api/v1/me/preferences", json!({})).await;
    assert_eq!((status, &me["email_notifications"]), (200, &json!("all")), "left out, kept");
    let (status, _) =
        ann.json(Method::PATCH, "/api/v1/me/preferences", json!({ "email_notifications": "weekly" })).await;
    assert_eq!(status, 400);

    // The mail client posts the form of RFC 8058, signed in or not.
    let token = memory.data().users.iter().find(|(u, _)| u.email == "ann@b.c").unwrap().0.id.to_string();
    let click = |token: &str| {
        TestRequest::post()
            .uri(&format!("/api/v1/unsubscribe/{token}"))
            .insert_header(("content-type", "application/x-www-form-urlencoded"))
            .set_payload("List-Unsubscribe=One-Click")
            .to_request()
    };
    assert_eq!(app.call(click(&token)).await.unwrap().status(), 204);
    assert_eq!(app.call(click("nope")).await.unwrap().status(), 404);
    let me = ann.send(TestRequest::with_uri("/api/v1/me")).await.1;
    assert_eq!(me["email_notifications"], "none");
}

#[actix_web::test]
async fn a_language_is_chosen_among_those_the_server_speaks() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let me = ann.send(TestRequest::with_uri("/api/v1/me")).await.1;
    assert_eq!(me["language"], Value::Null, "the system's by default");

    let (status, me) = ann.json(Method::PATCH, "/api/v1/me/preferences", json!({ "language": "fr" })).await;
    assert_eq!((status, &me["language"]), (200, &json!("fr")));
    let (status, me) = ann.json(Method::PATCH, "/api/v1/me/preferences", json!({ "language": "klingon" })).await;
    assert_eq!((status, me["message"].as_str()), (422, Some(bento_api::rules::LANGUAGE_UNKNOWN)));
    let (status, me) = ann.json(Method::PATCH, "/api/v1/me/preferences", json!({ "language": "" })).await;
    assert_eq!((status, &me["language"]), (200, &Value::Null), "the system's again");
}

#[actix_web::test]
async fn profile() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;

    let (status, me) = ann.json(Method::PATCH, "/api/v1/me", json!({ "name": "  Ann Lee " })).await;
    assert_eq!((status, &me["name"]), (200, &json!("Ann Lee")));
    for bad in [" ".to_string(), "x".repeat(65)] {
        let (status, problem) = ann.json(Method::PATCH, "/api/v1/me", json!({ "name": bad })).await;
        assert_eq!((status, &problem["message"]), (422, &json!(rules::NAME_INVALID)));
    }

    let (status, me) = ann.bytes(Method::PUT, "/api/v1/me/avatar", PNG).await;
    assert_eq!(status, 200);
    assert!(me["avatar"].as_str().unwrap().starts_with("/users/"));
    let (status, problem) = ann.bytes(Method::PUT, "/api/v1/me/avatar", b"<svg onload=alert(1)>").await;
    assert_eq!((status, &problem["message"]), (422, &json!(rules::IMAGE_UNKNOWN)));
    let (status, problem) = ann.bytes(Method::PUT, "/api/v1/me/avatar", b"\x89PNG\r\n\x1a\nbroken").await;
    assert_eq!((status, &problem["message"]), (422, &json!(rules::IMAGE_UNKNOWN)), "named a PNG, but not one");
    assert_eq!(ann.bytes(Method::PUT, "/api/v1/me/avatar", &png(1000, 500)).await.0, 200);
    let key = memory.data().users.iter().find_map(|(u, _)| u.avatar_key.clone()).unwrap();
    assert!(key.ends_with(".jpeg"), "{key}");
    let photo = image::load_from_memory(&files.get(&key).await.unwrap()).unwrap();
    assert_eq!((photo.width(), photo.height()), (128, 64), "kept as small as it is drawn");
    let mut big = PNG.to_vec();
    big.resize(rules::IMAGE_MAX, 0);
    assert_eq!(ann.bytes(Method::PUT, "/api/v1/me/avatar", &big).await.0, 200);
    big.push(0);
    let (status, problem) = ann.bytes(Method::PUT, "/api/v1/me/avatar", &big).await;
    assert_eq!((status, &problem["message"]), (413, &json!(rules::IMAGE_TOO_BIG)));
    let (status, me) = ann.bytes(Method::DELETE, "/api/v1/me/avatar", b"").await;
    assert_eq!((status, &me["avatar"]), (200, &Value::Null));
}

#[actix_web::test]
async fn workspaces_belong_to_their_admins() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let details = |name: &str, key: &str| json!({ "name": name, "url_key": key, "color": "puce" });

    let (status, me) = ann.json(Method::POST, "/api/v1/workspaces", details("My Team!", "")).await;
    assert_eq!(status, 200);
    let one = me["workspaces"][0].clone();
    assert_eq!((&one["url_key"], &one["color"], &one["role"]), (&json!("my-team"), &json!("indigo"), &json!("owner")));
    assert_eq!(me["current_workspace"], one["id"]);
    let path = format!("/api/v1/workspaces/{}", one["id"].as_str().unwrap());

    let (status, problem) = ann.json(Method::POST, "/api/v1/workspaces", details("Other", "my-team")).await;
    assert_eq!((status, &problem["message"]), (409, &json!(workspace::URL_TAKEN)));
    let (status, problem) = ann.json(Method::POST, "/api/v1/workspaces", details("Other", "-no")).await;
    assert_eq!((status, &problem["message"]), (422, &json!(rules::URL_KEY_INVALID)));

    // Bob is first a stranger, then a plain member.
    for role in [None, Some(Role::Member)] {
        if let Some(role) = role {
            let bob = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
            memory.data().workspaces[0].1.push((bob, role));
        }
        assert_eq!(bob.json(Method::PATCH, &path, details("Mine", "mine")).await.0, 403);
        assert_eq!(bob.json(Method::DELETE, &path, json!({ "confirm": "My Team!" })).await.0, 403);
        assert_eq!(bob.bytes(Method::PUT, &format!("{path}/icon"), PNG).await.0, 403);
        assert_eq!(bob.bytes(Method::DELETE, &format!("{path}/icon"), b"").await.0, 403);
    }

    let (status, me) = ann.bytes(Method::PUT, &format!("{path}/icon"), PNG).await;
    assert_eq!(status, 200);
    assert!(me["workspaces"][0]["icon"].as_str().unwrap().starts_with("/workspaces/"));
    assert_eq!(ann.json(Method::PATCH, &path, details("Team", "team")).await.1["workspaces"][0]["name"], "Team");

    ann.json(Method::POST, "/api/v1/workspaces", details("Two", "two")).await;
    let (status, me) = ann.json(Method::PUT, "/api/v1/me/current-workspace", json!({ "id": one["id"] })).await;
    assert_eq!((status, &me["current_workspace"]), (200, &one["id"]));

    let (status, problem) = ann.json(Method::DELETE, &path, json!({ "confirm": "team" })).await;
    assert_eq!((status, &problem["message"]), (422, &json!("The name did not match, nothing was deleted.")));
    let (status, me) = ann.json(Method::DELETE, &path, json!({ "confirm": "Team" })).await;
    assert_eq!((status, me["workspaces"].as_array().unwrap().len()), (200, 1));
}

#[actix_web::test]
async fn storage_is_for_instance_admins_and_keeps_its_secret() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    memory.data().settings.insert(SECRET.into(), "hunter2".into());
    let files =
        Data::new(Storage::start(memory.as_ref()).await.unwrap_or_else(|_| panic!("{}", files.config().describe())));
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    const PATH: &str = "/api/v1/admin/storage";

    assert_eq!(bob.send(TestRequest::with_uri(PATH)).await.0, 404);
    assert_eq!(bob.json(Method::PUT, PATH, json!({ "backend": "fs" })).await.0, 404);

    ann.bytes(Method::PUT, "/api/v1/me/avatar", PNG).await;
    let (status, body) = ann.send(TestRequest::with_uri(PATH)).await;
    assert_eq!((status, &body["files"], &body["error"]), (200, &json!(1), &Value::Null));
    assert!(!body.to_string().contains("hunter2"), "the secret never leaves the server");
    let secret = body["settings"].as_array().unwrap().iter().find(|s| s["key"] == SECRET).unwrap();
    assert_eq!((&secret["value"], &secret["is_set"]), (&json!(""), &json!(true)));

    let (status, problem) = ann.json(Method::PUT, PATH, json!({ "backend": "s3" })).await;
    assert_eq!((status, &problem["message"]), (422, &json!("Bucket is required for S3.")));

    let two = dir.path().join("two");
    let (status, body) = ann.json(Method::PUT, PATH, json!({ "fs_path": two, SECRET: "" })).await;
    assert_eq!((status, &body["copied"]), (200, &json!(1)));
    assert_eq!(memory.data().settings[SECRET], "hunter2", "empty keeps the secret");

    let (status, problem) = ann.json(Method::PUT, PATH, json!({ "s3_direct_downloads": "yes" })).await;
    assert_eq!((status, &problem["message"]), (422, &json!("Direct downloads are on or off.")));
    let (status, body) = ann.json(Method::PUT, PATH, json!({ "s3_direct_downloads": "on" })).await;
    assert_eq!((status, &body["copied"]), (200, &json!(0)), "the files stay where they are");
}

#[actix_web::test]
async fn teams_are_changed_by_their_people_and_the_admins() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Équipe", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let teams = format!("/api/v1/workspaces/{}/teams", me["current_workspace"].as_str().unwrap());
    let details = |key: &str, name: &str, private: bool| json!({ "key": key, "name": name, "private": private });
    let one = |list: &Value, key: &str| {
        let found = list.as_array().unwrap().iter().find(|t| t["key"] == key).unwrap();
        format!("{teams}/{}", found["id"].as_str().unwrap())
    };

    let (status, list) = ann.send(TestRequest::with_uri(&teams)).await;
    assert_eq!((status, &list[0]["key"], &list[0]["name"]), (200, &json!("EQU"), &json!("Équipe")), "the first team");
    let first = one(&list, "EQU");

    // A stranger sees nothing, whatever they ask.
    assert_eq!(bob.send(TestRequest::with_uri(&teams)).await.0, 404);
    assert_eq!(bob.json(Method::POST, &teams, details("", "Mine", false)).await.0, 404);
    assert_eq!(bob.json(Method::PATCH, &first, details("", "Mine", false)).await.0, 404);

    let [ann_id, bob_id] = ["ann@b.c", "bob@b.c"].map(|email| {
        let data = memory.data();
        data.users.iter().find(|(u, _)| u.email == email).unwrap().0.id
    });
    memory.data().workspaces[0].1.push((bob_id, Role::Member));

    // A plain member sees the open team, and cannot change it until they join.
    assert_eq!(bob.json(Method::PATCH, &first, details("EQU", "Mine", false)).await.0, 403);
    assert_eq!(bob.bytes(Method::DELETE, &format!("{first}/members/{ann_id}"), b"").await.0, 403);
    let (status, list) = bob.bytes(Method::PUT, &format!("{first}/members/{bob_id}"), b"").await;
    assert_eq!((status, &list[0]["joined"], &list[0]["members"]), (200, &json!(true), &json!(2)));
    assert_eq!(bob.json(Method::PATCH, &first, details(" dev", "Dev", false)).await.1[0]["key"], "DEV");
    let (status, people) = bob.send(TestRequest::with_uri(&format!("{first}/members"))).await;
    assert_eq!((status, people.as_array().unwrap().len()), (200, 2));
    assert_eq!(people[0]["avatar"], format!("/users/{ann_id}/avatar?v=y"));

    for (key, name, why) in [("1A", "X", rules::TEAM_KEY_INVALID), ("", " ", rules::NAME_INVALID)] {
        let (status, problem) = bob.json(Method::POST, &teams, details(key, name, false)).await;
        assert_eq!((status, &problem["message"]), (422, &json!(why)));
    }
    assert_eq!(bob.json(Method::POST, &teams, details("DEV", "Again", false)).await.0, 409);

    // Ann is not in Bob's private team: she sees it as an admin. The other way round, Bob does not.
    let (_, list) = bob.json(Method::POST, &teams, details("", "Quiet", true)).await;
    assert_eq!(ann.json(Method::PATCH, &one(&list, "QUI"), details("QUI", "Quieter", true)).await.0, 200);
    let (_, list) = ann.json(Method::POST, &teams, details("", "Secret", true)).await;
    let secret = one(&list, "SEC");
    assert_eq!(bob.send(TestRequest::with_uri(&teams)).await.1.as_array().unwrap().len(), 2);
    assert_eq!(bob.send(TestRequest::with_uri(&format!("{secret}/members"))).await.0, 404);
    assert_eq!(bob.bytes(Method::PUT, &format!("{secret}/members/{bob_id}"), b"").await.0, 404);
    let (status, list) = bob.bytes(Method::DELETE, &format!("{}/members/{bob_id}", one(&list, "QUI")), b"").await;
    assert_eq!((status, list.as_array().unwrap().len()), (200, 1), "left a private team: out of sight");
}

#[actix_web::test]
async fn comments_are_written_by_the_team_and_changed_by_their_author() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await;
    let team = teams[0]["id"].as_str().unwrap().to_owned();
    let (_, issue) = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "Ship" })).await;
    let comments = format!("{ws}/issues/COR-1/comments");

    let (status, first) = ann.json(Method::POST, &comments, json!({ "body": "  **Ready?**\n " })).await;
    assert_eq!((status, &first["body"], &first["issue"]), (200, &json!("**Ready?**"), &issue["id"]));
    let first_id = first["id"].as_str().unwrap();
    let mine = format!("{comments}/{first_id}");
    for wrong in [json!({ "body": " " }), json!({ "body": "x".repeat(10_001) }), json!({ "body": "x", "parent": "no" })]
    {
        assert_eq!(ann.json(Method::POST, &comments, wrong).await.0, 422);
    }
    assert_eq!(ann.json(Method::POST, &comments, json!({ "body": "x".repeat(10_000) })).await.0, 200, "the limit");

    // A stranger sees nothing; a member of the workspace reads, but writes only once in the team.
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    assert_eq!(bob.send(TestRequest::with_uri(&comments)).await.0, 404);
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let (status, list) = bob.send(TestRequest::with_uri(&comments)).await;
    assert_eq!((status, list.as_array().unwrap().len()), (200, 2));
    assert_eq!(bob.json(Method::POST, &comments, json!({ "body": "Me too" })).await.0, 403);
    assert_eq!(bob.bytes(Method::PUT, &format!("{ws}/teams/{team}/members/{bob_id}"), b"").await.0, 200);
    let (status, reply) = bob.json(Method::POST, &comments, json!({ "body": "Yes", "parent": first_id })).await;
    assert_eq!((status, &reply["parent"]), (200, &json!(first_id)));
    let reply_id = reply["id"].as_str().unwrap();
    let deeper = json!({ "body": "No", "parent": reply_id });
    assert_eq!(ann.json(Method::POST, &comments, deeper).await.0, 422, "a reply is not answered");

    // Only the author changes a comment, even an admin may not.
    let theirs = format!("{comments}/{reply_id}");
    assert_eq!(ann.json(Method::PATCH, &theirs, json!({ "body": "No" })).await.0, 403);
    assert_eq!(ann.bytes(Method::DELETE, &theirs, b"").await.0, 403);
    assert_eq!(bob.json(Method::PATCH, &mine, json!({ "body": "No" })).await.0, 403);
    let (status, edited) = ann.json(Method::PATCH, &mine, json!({ "body": "Ready." })).await;
    assert_eq!((status, &edited["body"]), (200, &json!("Ready.")));
    assert!(edited["edited_at"].is_string());
    let elsewhere = format!("{ws}/issues/{}/comments/{first_id}", issue["id"].as_str().unwrap());
    assert_eq!(ann.json(Method::PATCH, &elsewhere, json!({ "body": "Same issue" })).await.0, 200);
    let (_, other) = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "Other" })).await;
    let wrong_issue = format!("{ws}/issues/{}/comments/{first_id}", other["identifier"].as_str().unwrap());
    assert_eq!(ann.json(Method::PATCH, &wrong_issue, json!({ "body": "No" })).await.0, 404);

    let (status, deleted) = ann.bytes(Method::DELETE, &mine, b"").await;
    assert_eq!((status, &deleted["body"]), (200, &json!("")));
    assert!(deleted["deleted_at"].is_string());
    assert_eq!(ann.bytes(Method::DELETE, &mine, b"").await.0, 404, "once");
    assert_eq!(ann.json(Method::PATCH, &mine, json!({ "body": "Back" })).await.0, 404);

    // The trash keeps what was said, and nobody adds to it.
    assert_eq!(ann.bytes(Method::DELETE, &format!("{ws}/issues/COR-1"), b"").await.0, 200);
    assert_eq!(bob.send(TestRequest::with_uri(&comments)).await.0, 200);
    assert_eq!(bob.json(Method::POST, &comments, json!({ "body": "Late" })).await.0, 403);
    assert_eq!(bob.json(Method::PATCH, &theirs, json!({ "body": "Late" })).await.0, 403);
}

#[actix_web::test]
async fn shared_labels_are_the_admins_and_a_teams_labels_its_members() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    let (_, teams) = ann.json(Method::POST, &format!("{ws}/teams"), hidden).await;
    let team = |n: usize| teams[n]["id"].as_str().unwrap().to_owned();
    let labels = format!("{ws}/labels");

    let (status, kind) = ann.json(Method::POST, &format!("{ws}/label-groups"), json!({ "name": " Kind " })).await;
    assert_eq!((status, &kind["name"], &kind["team"]), (200, &json!("Kind"), &Value::Null));
    let bug = json!({ "name": "Bug", "color": "#EB5757", "group": kind["id"] });
    let (status, bug) = ann.json(Method::POST, &labels, bug).await;
    assert_eq!((status, &bug["color"], &bug["group"]), (200, &json!("#eb5757"), &kind["id"]));
    for wrong in [
        json!({ "name": "", "color": "#eb5757" }),
        json!({ "name": "Red", "color": "red" }),
        json!({ "name": "Red", "color": "#eb5757", "group": "nope" }),
    ] {
        assert_eq!(ann.json(Method::POST, &labels, wrong).await.0, 422);
    }
    assert_eq!(ann.json(Method::POST, &labels, json!({ "name": "Bug", "color": "#eb5757" })).await.0, 409);
    let secret = json!({ "name": "Secret", "color": "#26b5ce", "team": team(1) });
    let (_, secret) = ann.json(Method::POST, &labels, secret).await;

    // A plain member: reads what they see, manages only the labels of the teams they are in.
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    assert_eq!(bob.send(TestRequest::with_uri(&labels)).await.0, 404);
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let (status, seen) = bob.send(TestRequest::with_uri(&labels)).await;
    assert_eq!(
        (status, seen["labels"].as_array().unwrap().len(), seen["groups"].as_array().unwrap().len()),
        (200, 1, 1)
    );
    let bug_path = format!("{labels}/{}", bug["id"].as_str().unwrap());
    assert_eq!(bob.json(Method::POST, &labels, json!({ "name": "Mine", "color": "#eb5757" })).await.0, 403);
    assert_eq!(bob.json(Method::PATCH, &bug_path, json!({ "name": "Defect" })).await.0, 403);
    assert_eq!(bob.bytes(Method::DELETE, &bug_path, b"").await.0, 403);
    let secret_path = format!("{labels}/{}", secret["id"].as_str().unwrap());
    assert_eq!(bob.json(Method::PATCH, &secret_path, json!({ "name": "Seen" })).await.0, 404);
    let ours = json!({ "name": "Backend", "color": "#4cb782", "team": team(0) });
    assert_eq!(bob.json(Method::POST, &labels, ours.clone()).await.0, 403, "not in the team yet");
    assert_eq!(bob.bytes(Method::PUT, &format!("{ws}/teams/{}/members/{bob_id}", team(0)), b"").await.0, 200);
    let (status, ours) = bob.json(Method::POST, &labels, ours).await;
    assert_eq!((status, &ours["team"]), (200, &json!(team(0))));
    assert_eq!(memory.data().labels.len(), 3);

    // The admin renames and regroups; an issue takes the labels it may.
    let (status, changed) = ann.json(Method::PATCH, &bug_path, json!({ "name": "Defect", "group": null })).await;
    assert_eq!(
        (status, &changed["name"], &changed["group"], &changed["color"]),
        (200, &json!("Defect"), &Value::Null, &json!("#eb5757"))
    );
    let issues = format!("{ws}/teams/{}/issues", team(0));
    let both = json!({ "title": "Ship", "labels": [bug["id"], ours["id"]] });
    let (status, issue) = bob.json(Method::POST, &issues, both).await;
    assert_eq!((status, issue["labels"].as_array().unwrap().len()), (200, 2));
    let wrong = json!({ "labels": ["not-an-id"] });
    assert_eq!(bob.json(Method::PATCH, &format!("{ws}/issues/COR-1"), wrong).await.0, 422);
    let (status, issue) = bob.json(Method::PATCH, &format!("{ws}/issues/COR-1"), json!({ "labels": [] })).await;
    assert_eq!((status, &issue["labels"]), (200, &json!([])));
    let group_path = format!("{ws}/label-groups/{}", kind["id"].as_str().unwrap());
    assert_eq!(bob.json(Method::PATCH, &group_path, json!({ "name": "Type" })).await.0, 403);
    assert_eq!(ann.json(Method::PATCH, &group_path, json!({ "name": "Type" })).await.0, 200);
    assert_eq!(bob.bytes(Method::DELETE, &format!("{labels}/{}", ours["id"].as_str().unwrap()), b"").await.0, 200);
    assert_eq!(ann.bytes(Method::DELETE, &group_path, b"").await.0, 200);
    assert_eq!(ann.bytes(Method::DELETE, &group_path, b"").await.0, 404);
}

#[actix_web::test]
async fn a_view_is_seen_by_its_owner_or_once_shared_by_the_team() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    let (_, teams) = ann.json(Method::POST, &format!("{ws}/teams"), hidden).await;
    let team = |n: usize| teams[n]["id"].as_str().unwrap().to_owned();
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let views = format!("{ws}/views?format=2");
    let path = |view: &Value| format!("{ws}/views/{}?format=2", view["id"].as_str().unwrap());
    let new = |name: &str, team: String, shared: bool, filter: Value| json!({ "name": name, "team": team, "shared": shared, "filter": filter });

    let (status, mine) = ann.json(Method::POST, &views, new(" Mine ", team(0), false, json!({}))).await;
    assert_eq!((status, &mine["name"], &mine["shared"]), (200, &json!("Mine"), &json!(false)));
    assert_eq!(mine["filter"]["group"], "state", "what is left out takes its default");
    let (_, states) = ann.send(TestRequest::with_uri(&format!("{ws}/teams/{}/states", team(0)))).await;
    let all = |conditions: Value| json!({ "conditions": { "groups": [{ "conditions": conditions }] } });
    let any_of =
        |property: &str, values: Value| all(json!([{ "property": property, "op": "any_of", "values": values }]));
    let mut urgent = all(json!([
        { "property": "priority", "op": "is", "values": ["urgent"] },
        { "property": "state", "op": "is_not", "values": [states[0]["id"]] },
        { "property": "assignee", "op": "any_of", "values": [null, bob_id] },
        { "property": "creator", "op": "is", "values": [me["id"]] },
    ]));
    (urgent["group"], urgent["order"]) = (json!("priority"), json!("due_date"));
    let (status, ours) = ann.json(Method::POST, &views, new("Urgent", team(0), true, urgent.clone())).await;
    assert_eq!((status, &ours["owner"]), (200, &me["id"]), "{ours}");
    let kept = &ours["filter"]["conditions"]["groups"][0];
    assert_eq!((&kept["join"], &kept["conditions"]), (&json!("and"), &urgent["conditions"]["groups"][0]["conditions"]));

    // How it shows the issues is kept too, but for a sub-grouping that gathers nothing.
    for (sub, kept) in [("label", json!("label")), ("project", Value::Null), ("none", Value::Null)] {
        let shown = json!({ "group": "project", "sub_group": sub, "reverse": true, "empty_groups": true });
        let (status, view) = ann.json(Method::POST, &views, new("Shown", team(0), false, shown)).await;
        let filter = &view["filter"];
        assert_eq!((status, &filter["group"], &filter["sub_group"]), (200, &json!("project"), &kept), "{sub}");
        assert_eq!((&filter["reverse"], &filter["empty_groups"]), (&json!(true), &json!(true)));
        ann.bytes(Method::DELETE, &path(&view), b"").await;
    }

    // Nothing in a filter is left out unseen.
    let label = memory.data().labels.len();
    for (wrong, status) in [
        (new("", team(0), false, json!({})), 422),
        (new("X", team(0), false, json!({ "recurring": true })), 400),
        (new("X", team(0), false, any_of("priority", json!(["soon"]))), 422),
        (new("X", team(0), false, json!({ "priorities": ["low"] })), 400),
        (new("X", team(0), false, any_of("state", json!([uuid::Uuid::now_v7()]))), 422),
        (new("X", team(0), false, any_of("assignee", json!([uuid::Uuid::now_v7()]))), 422),
        (new("X", team(0), false, any_of("creator", json!([uuid::Uuid::now_v7()]))), 422),
        (new("X", team(0), false, any_of("label", json!([uuid::Uuid::now_v7()]))), 422),
        (new("X", team(0), false, any_of("project", json!([uuid::Uuid::now_v7()]))), 422),
        (new("X", team(0), false, any_of("milestone", json!([uuid::Uuid::now_v7()]))), 422),
        (new("X", team(0), false, any_of("cycle", json!([uuid::Uuid::now_v7()]))), 422),
        (new("X", team(0), false, any_of("priority", json!(vec!["low"; 101]))), 422),
        (new("X", uuid::Uuid::now_v7().to_string(), false, json!({})), 404),
        (new("X", "nope".into(), false, json!({})), 404),
    ] {
        assert_eq!(ann.json(Method::POST, &views, wrong.clone()).await.0, status, "{wrong}");
    }
    assert_eq!(memory.data().labels.len(), label);
    assert_eq!(memory.data().views.len(), 2);

    // A recurring task of the team, or any.
    let task = async |team: String| {
        let new = json!({ "name": "Deps", "template": { "title": "Bump" }, "schedule": { "cron": "0 9 * * 1", "time_zone": "UTC" } });
        let (_, made) = ann.json(Method::POST, &format!("{ws}/teams/{team}/recurring-tasks"), new).await;
        made["id"].as_str().unwrap().to_owned()
    };
    let (deps, elsewhere) = (task(team(0)).await, task(team(1)).await);
    for (task, status) in [(deps.as_str(), 200), (elsewhere.as_str(), 422), ("nope", 422)] {
        let body = new("Maintenance", team(0), false, any_of("recurring_task", json!([task])));
        let (got, view) = ann.json(Method::POST, &views, body).await;
        assert_eq!(got, status, "{task}: {view}");
        if status == 200 {
            ann.bytes(Method::DELETE, &path(&view), b"").await;
        }
    }
    let unknown = new("X", team(0), false, any_of("recurring_task", json!([uuid::Uuid::now_v7()])));
    assert_eq!(ann.json(Method::POST, &views, unknown).await.0, 422);

    // Bob sees the shared one only, changes neither, and shares only with a team he is in.
    let (status, seen) = bob.send(TestRequest::with_uri(&views)).await;
    assert_eq!((status, seen.as_array().unwrap().len(), &seen[0]["name"]), (200, 1, &json!("Urgent")));
    let mine_path = path(&mine);
    let ours_path = path(&ours);
    assert_eq!(bob.send(TestRequest::with_uri(&mine_path)).await.0, 404);
    assert_eq!(bob.send(TestRequest::with_uri(&ours_path)).await.0, 200);
    assert_eq!(bob.json(Method::PATCH, &mine_path, json!({ "name": "Taken" })).await.0, 404);
    assert_eq!(bob.json(Method::PATCH, &ours_path, json!({ "name": "Taken" })).await.0, 403);
    assert_eq!(bob.bytes(Method::DELETE, &ours_path, b"").await.0, 403);
    assert_eq!(bob.json(Method::POST, &views, new("Secret", team(1), false, json!({}))).await.0, 404);
    assert_eq!(bob.json(Method::POST, &views, new("Team", team(0), true, json!({}))).await.0, 403);
    let (status, his) = bob.json(Method::POST, &views, new("His", team(0), false, json!({}))).await;
    assert_eq!(status, 200);
    let his_path = path(&his);
    assert_eq!(ann.send(TestRequest::with_uri(&his_path)).await.0, 404, "personal, even for an admin");
    assert_eq!(bob.json(Method::PATCH, &his_path, json!({ "shared": true })).await.0, 403, "not in the team");
    assert_eq!(bob.bytes(Method::PUT, &format!("{ws}/teams/{}/members/{bob_id}", team(0)), b"").await.0, 200);
    let (status, his) = bob.json(Method::PATCH, &his_path, json!({ "shared": true })).await;
    assert_eq!((status, &his["shared"], &his["name"]), (200, &json!(true), &json!("His")));

    // The admin changes and deletes a shared one; the owner changes the filter of theirs.
    let (status, renamed) = ann.json(Method::PATCH, &his_path, json!({ "name": "Bob's" })).await;
    assert_eq!((status, &renamed["name"], &renamed["owner"]), (200, &json!("Bob's"), &his["owner"]));
    let (status, left) = ann.bytes(Method::DELETE, &his_path, b"").await;
    assert_eq!((status, left.as_array().unwrap().len()), (200, 2));
    let wrong = json!({ "filter": any_of("label", json!(["nope"])) });
    assert_eq!(ann.json(Method::PATCH, &mine_path, wrong).await.0, 422);
    let (status, changed) = ann.json(Method::PATCH, &mine_path, json!({ "filter": { "board": true } })).await;
    assert_eq!((status, &changed["filter"]["board"], &changed["name"]), (200, &json!(true), &json!("Mine")));
    assert_eq!(ann.bytes(Method::DELETE, &his_path, b"").await.0, 404);
}

#[test]
fn clients_and_server_agree_on_team_keys() {
    for key in ["E", "ENG", "A1", "ABCDEFG", "", "eng", "1A", "ENG-1", "ABCDEFGH", "ÉA"] {
        assert_eq!(rules::valid_team_key(key), bento_domain::TeamKey::try_from(key.to_string()).is_ok(), "{key}");
    }
}

#[actix_web::test]
async fn sub_issues_and_relations_are_set_by_the_members_and_shown_where_seen() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    let (_, teams) = ann.json(Method::POST, &format!("{ws}/teams"), hidden).await;
    let of = |n: usize| format!("{ws}/teams/{}/issues", teams[n]["id"].as_str().unwrap());
    let (_, top) = ann.json(Method::POST, &of(0), json!({ "title": "Top" })).await;
    let (status, child) = ann.json(Method::POST, &of(0), json!({ "title": "Child", "parent": "COR-1" })).await;
    assert_eq!((status, &child["parent"]), (200, &top["id"]));
    assert_eq!(ann.json(Method::POST, &of(0), json!({ "title": "X", "parent": "COR-99" })).await.0, 422);
    let (_, secret) = ann.json(Method::POST, &of(1), json!({ "title": "Secret" })).await;
    let [top_path, child_path] = ["COR-1", "COR-2"].map(|name| format!("{ws}/issues/{name}"));
    let relations = format!("{top_path}/relations");
    let blocked = json!({ "kind": "blocked_by", "issue": "COR-2" });
    let (status, links) = ann.json(Method::POST, &relations, blocked).await;
    assert_eq!(
        (status, &links["relations"][0]["kind"], &links["children"][0]["id"]),
        (200, &json!("blocked_by"), &child["id"])
    );
    let (_, links) = ann.send(TestRequest::with_uri(&format!("{child_path}/links"))).await;
    assert_eq!((&links["parent"]["id"], &links["relations"][0]["kind"]), (&top["id"], &json!("blocks")));
    assert_eq!(memory.data().relations.len(), 1, "kept once, from the side that blocks");
    for wrong in [json!({ "kind": "relates", "issue": "COR-1" }), json!({ "kind": "relates", "issue": "COR-9" })] {
        assert_eq!(ann.json(Method::POST, &relations, wrong).await.0, 422);
    }
    ann.json(Method::POST, &relations, json!({ "kind": "relates", "issue": secret["id"] })).await;

    // Bob reads what he sees, and changes nothing until he joins.
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let (status, links) = bob.send(TestRequest::with_uri(&format!("{top_path}/links"))).await;
    assert_eq!((status, links["relations"].as_array().unwrap().len()), (200, 1), "not the hidden one");
    assert_eq!(bob.json(Method::POST, &relations, json!({ "kind": "relates", "issue": "COR-2" })).await.0, 403);
    let unblock = format!("{relations}/blocked_by/{}", child["id"].as_str().unwrap());
    assert_eq!(bob.bytes(Method::DELETE, &unblock, b"").await.0, 403);
    assert_eq!(bob.json(Method::PATCH, &child_path, json!({ "parent": null })).await.0, 403);
    assert_eq!(ann.json(Method::PATCH, &child_path, json!({ "parent": secret["id"] })).await.0, 200, "ann sees it");
    assert_eq!(bob.send(TestRequest::with_uri(&format!("{child_path}/links"))).await.1["parent"], Value::Null);
    let (status, links) = ann.bytes(Method::DELETE, &unblock, b"").await;
    assert_eq!((status, links["relations"].as_array().unwrap().len()), (200, 1));
}

#[actix_web::test]
async fn attachments_are_added_by_the_team_and_downloaded_as_files() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let team = teams[0]["id"].as_str().unwrap().to_owned();
    ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "Ship" })).await;
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let of = format!("{ws}/issues/COR-1/attachments");

    let (status, added) = ann.bytes(Method::POST, &format!("{of}?name=%20plan%20%C3%A9.html%20"), b"<script>").await;
    assert_eq!((status, &added["file_name"], &added["size"]), (200, &json!("plan é.html"), &json!(8)));
    assert_eq!(added["content_type"], "application/octet-stream");
    for name in ["", "a%2Fb", ".."] {
        assert_eq!(ann.bytes(Method::POST, &format!("{of}?name={name}"), b"x").await.0, 422, "{name}");
    }
    assert_eq!(bob.bytes(Method::POST, &format!("{of}?name=x.txt"), b"x").await.0, 403, "not in the team");

    // Anyone who sees the issue reads them, and downloads them as files.
    let (status, list) = bob.send(TestRequest::with_uri(&of)).await;
    assert_eq!((status, list.as_array().map(Vec::len)), (200, Some(1)));
    let file = format!("{ws}/attachments/{}", added["id"].as_str().unwrap());
    let request = TestRequest::with_uri(&file).cookie_0_18(bob.cookie.clone()).to_request();
    let response = app.call(request).await.unwrap();
    let header = |name: &str| response.headers().get(name).map(|v| v.to_str().unwrap().to_owned());
    assert_eq!(header("content-type").as_deref(), Some("application/octet-stream"));
    assert_eq!(header("content-disposition").as_deref(), Some("attachment; filename*=UTF-8''plan%20%C3%A9.html"));
    assert_eq!(header("content-security-policy").as_deref(), Some("sandbox; default-src 'none'"));
    assert_eq!(read_body(response).await.as_ref(), b"<script>");
    let key =
        attachment_key(memory.data().workspaces[0].0.id, AttachmentId(added["id"].as_str().unwrap().parse().unwrap()));
    assert!(memory.files().await.unwrap().contains(&key));

    // The size limit is the admin's.
    let limit = json!({ "attachment_max_mb": "1" });
    assert_eq!(ann.json(Method::PUT, "/api/v1/admin/storage", limit).await.0, 200);
    let big = vec![0u8; 1024 * 1024 + 1];
    assert_eq!(ann.bytes(Method::POST, &format!("{of}?name=big.bin"), &big).await.0, 413);
    assert_eq!(ann.json(Method::PUT, "/api/v1/admin/storage", json!({ "attachment_max_mb": "0" })).await.0, 422);

    // A small image is shown, once its bytes are one; anything else only downloads.
    let header_only = [&[0x89, b'P', b'N', b'G'][..], &[0; 8]].concat();
    let (_, shot) = ann.bytes(Method::POST, &format!("{of}?name=shot.png"), &header_only).await;
    let (_, fake) = ann.bytes(Method::POST, &format!("{of}?name=fake.png"), b"<html>").await;
    let preview = |of: &Value| format!("{ws}/attachments/{}/preview", of["id"].as_str().unwrap());
    let response =
        app.call(TestRequest::with_uri(&preview(&shot)).cookie_0_18(bob.cookie.clone()).to_request()).await.unwrap();
    assert_eq!(response.headers().get("content-type").unwrap(), "image/png");
    assert_eq!(read_body(response).await.as_ref(), &header_only[..], "shown as it is when it does not decode");
    for not_shown in [&fake, &added] {
        assert_eq!(bob.send(TestRequest::with_uri(&preview(not_shown))).await.0, 404);
    }
    // A big one is shown shrunk, made on its first preview and kept until it is deleted.
    let (_, photo) = ann.bytes(Method::POST, &format!("{of}?name=photo.png"), &png(1000, 500)).await;
    let photo_key =
        attachment_key(memory.data().workspaces[0].0.id, AttachmentId(photo["id"].as_str().unwrap().parse().unwrap()));
    for _ in 0..2 {
        let response = app
            .call(TestRequest::with_uri(&preview(&photo)).cookie_0_18(bob.cookie.clone()).to_request())
            .await
            .unwrap();
        assert_eq!(response.headers().get("content-type").unwrap(), "image/jpeg");
        let shown = image::load_from_memory(&read_body(response).await).unwrap();
        assert_eq!((shown.width(), shown.height()), (320, 160));
    }
    assert!(files.get(&preview_key(&photo_key)).await.is_some());
    let photo_file = format!("{ws}/attachments/{}", photo["id"].as_str().unwrap());
    assert_eq!(ann.bytes(Method::DELETE, &photo_file, b"").await.0, 200);
    assert!(files.get(&preview_key(&photo_key)).await.is_none(), "its preview is gone with it");

    // A file added with a comment goes with it.
    let comments = format!("{ws}/issues/COR-1/comments");
    let (_, said) = ann.json(Method::POST, &comments, json!({ "body": "See" })).await;
    let said = said["id"].as_str().unwrap().to_owned();
    let with = |id: &str| format!("{of}?name=log.txt&comment={id}");
    assert_eq!(ann.bytes(Method::POST, &with(&uuid::Uuid::nil().to_string()), b"x").await.0, 404, "no such comment");
    let (status, log) = ann.bytes(Method::POST, &with(&said), b"x").await;
    assert_eq!((status, &log["comment"]), (200, &json!(said)));
    let log_key =
        attachment_key(memory.data().workspaces[0].0.id, AttachmentId(log["id"].as_str().unwrap().parse().unwrap()));
    assert!(files.get(&log_key).await.is_some());
    assert_eq!(ann.bytes(Method::DELETE, &format!("{comments}/{said}"), b"").await.0, 200);
    assert!(files.get(&log_key).await.is_none(), "its bytes are gone with the comment");
    assert_eq!(ann.bytes(Method::POST, &with(&said), b"x").await.0, 404, "a deleted comment takes none");

    // Deleted by the team; then the file is gone from the storage too.
    assert_eq!(bob.bytes(Method::DELETE, &file, b"").await.0, 403);
    let (status, gone) = ann.bytes(Method::DELETE, &file, b"").await;
    assert_eq!((status, &gone["file_name"]), (200, &json!("plan é.html")));
    assert_eq!(ann.send(TestRequest::with_uri(&file)).await.0, 404);
    assert!(files.get(&key).await.is_none());
}

#[actix_web::test]
async fn outsiders_file_in_triage_and_members_ask_ai() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await;
    let team = teams[0]["id"].as_str().unwrap().to_owned();
    let (issues, flow) = (format!("{ws}/teams/{team}/issues"), format!("{ws}/teams/{team}/flow"));
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));

    // Outside a team without triage, nothing is filed.
    assert_eq!(bob.json(Method::POST, &issues, json!({ "title": "Help" })).await.0, 403);
    assert_eq!(bob.json(Method::PUT, &flow, json!({ "triage": true })).await.0, 403);
    let bad = json!({ "slas": { "urgent": 0 } });
    assert_eq!(
        ann.json(Method::PUT, &flow, bad).await,
        (422, json!({ "message": "A deadline is 1 minute to a year." }))
    );
    let on = json!({ "triage": true, "slas": { "urgent": 60, "low": 10080 } });
    let (status, saved) = ann.json(Method::PUT, &flow, on).await;
    assert_eq!((status, &saved["slas"]["urgent"], &saved["slas"]["high"]), (200, &json!(60), &Value::Null));
    assert_eq!(bob.send(TestRequest::with_uri(&flow)).await.1["triage"], json!(true));

    // With it, an outsider files a request: no state, assignee nor cycle of theirs.
    let refused = bob.json(Method::POST, &issues, json!({ "title": "Help", "state": team })).await;
    assert_eq!(refused.0, 403);
    let (status, filed) = bob.json(Method::POST, &issues, json!({ "title": "Help" })).await;
    assert_eq!((status, &filed["triage"]), (200, &json!(true)));
    let (_, own) = ann.json(Method::POST, &issues, json!({ "title": "Own" })).await;
    assert_eq!(own["triage"], json!(false));
    let (_, queue) = ann.send(TestRequest::with_uri(&format!("{issues}?triage=true"))).await;
    assert_eq!(queue["issues"].as_array().unwrap().len(), 1);
    let path = format!("{ws}/issues/{}", filed["identifier"].as_str().unwrap());
    assert_eq!(bob.json(Method::PATCH, &path, json!({ "triage": false })).await.0, 403, "only members take it in");
    let (status, taken) = ann.json(Method::PATCH, &path, json!({ "triage": false })).await;
    assert_eq!((status, &taken["triage"]), (200, &json!(false)));

    // AI: off at first; the admins choose how it runs.
    let (ai, suggestion) = (format!("{ws}/ai"), format!("{path}/suggestion"));
    assert_eq!(ann.send(TestRequest::with_uri(&ai)).await.1["mode"], json!("off"));
    assert_eq!(ann.bytes(Method::POST, &suggestion, b"").await.0, 409);
    let llm = json!({ "mode": "llm", "llm_url": "https://llm.example/v1/chat/completions", "llm_model": "small",
        "llm_key": "sk-secret" });
    assert_eq!(bob.json(Method::PUT, &ai, llm.clone()).await.0, 403);
    let private = json!({ "mode": "llm", "llm_url": "http://10.0.0.2/v1/chat/completions", "llm_model": "small" });
    for path in [ai.clone(), format!("{ai}/test"), format!("{ai}/models")] {
        let method = if path == ai { Method::PUT } else { Method::POST };
        assert_eq!(ann.json(method.clone(), &path, private.clone()).await.0, 422, "{path}: private");
        assert_eq!(ann.json(method.clone(), &path, json!({ "mode": "llm" })).await.0, 422, "{path}: no URL");
        assert_eq!(bob.json(method, &path, llm.clone()).await.0, 403, "{path}: admins only");
    }
    let (status, saved) = ann.json(Method::PUT, &ai, llm).await;
    assert_eq!((status, &saved["llm_key_set"], saved.get("llm_key")), (200, &json!(true), None));
    let sealed = memory.data().ai.values().next().unwrap().llm_key.clone().unwrap();
    assert!(!sealed.windows(9).any(|w| w == b"sk-secret"), "sealed");
    let moved = |url: &str| json!({ "mode": "llm", "llm_url": url, "llm_model": "small" });
    let (_, saved) = ann.json(Method::PUT, &ai, moved("https://llm.example/v2/chat/completions")).await;
    assert_eq!(saved["llm_key_set"], json!(true), "kept on its host");
    let (_, saved) = ann.json(Method::PUT, &ai, moved("https://other.example/v1/chat/completions")).await;
    assert_eq!(saved["llm_key_set"], json!(false), "never sent to another");

    let (status, asked) = ann.bytes(Method::POST, &suggestion, b"").await;
    assert_eq!((status, &asked["status"], &asked["via"]), (200, &json!("pending"), &json!("llm")));
    let answer = json!({ "summary": "Help is wanted.", "priority": "high", "duplicates": [own["id"]],
        "criteria": ["Help came."] });
    let two_lines = json!({ "criteria": ["one\ntwo"] });
    assert_eq!(ann.json(Method::PUT, &suggestion, two_lines).await.0, 422);
    assert_eq!(bob.json(Method::PUT, &suggestion, answer.clone()).await.0, 403);
    let (status, ready) = ann.json(Method::PUT, &suggestion, answer.clone()).await;
    assert_eq!((status, &ready["status"], &ready["duplicates"]), (200, &json!("ready"), &json!([own["id"]])));
    assert_eq!(ready["criteria"], json!(["Help came."]));
    assert_eq!(ann.json(Method::PUT, &suggestion, answer).await.0, 404, "answered once");
    assert_eq!(bob.send(TestRequest::with_uri(&suggestion)).await.1["summary"], json!("Help is wanted."));
    assert_eq!(bob.bytes(Method::DELETE, &suggestion, b"").await.0, 403);
    assert_eq!(ann.bytes(Method::DELETE, &suggestion, b"").await.0, 204);
    assert_eq!(ann.send(TestRequest::with_uri(&suggestion)).await.0, 404);
}

#[actix_web::test]
async fn issues_are_changed_by_the_members_of_their_team() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    let (_, teams) = ann.json(Method::POST, &format!("{ws}/teams"), hidden).await;
    let team = |n: usize| teams[n]["id"].as_str().unwrap().to_owned();
    let of = |n: usize| format!("{ws}/teams/{}/issues", team(n));

    let full = json!({ "title": " Ship ", "description": "# Plan", "priority": "high", "estimate": 3,
        "due_date": "2027-01-31", "state": team(0) });
    let (status, issue) = ann.json(Method::POST, &of(0), full).await;
    assert_eq!((status, &issue["identifier"], &issue["title"]), (200, &json!("COR-1"), &json!("Ship")));
    assert_eq!((&issue["description"], &issue["due_date"]), (&json!("# Plan"), &json!("2027-01-31")));
    assert_eq!((&issue["priority"], &issue["assignee"]), (&json!("high"), &Value::Null));
    assert_eq!(ann.json(Method::POST, &of(1), json!({ "title": "Secret" })).await.0, 200);
    let [open, secret] = ["COR-1", "HID-2"].map(|name| format!("{ws}/issues/{name}"));

    // A stranger sees nothing; a plain member sees all but the private team.
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    for (role, status) in [(None, 404), (Some(Role::Member), 200)] {
        if let Some(role) = role {
            memory.data().workspaces[0].1.push((bob_id, role));
        }
        assert_eq!(bob.send(TestRequest::with_uri(&open)).await.0, status);
        assert_eq!(bob.send(TestRequest::with_uri(&of(0))).await.0, status);
        assert_eq!(bob.send(TestRequest::with_uri(&format!("{ws}/teams/{}/states", team(0)))).await.0, status);
        // Reading is not enough to write.
        let refused = if status == 200 { 403 } else { 404 };
        assert_eq!(bob.json(Method::POST, &of(0), json!({ "title": "X" })).await.0, refused);
        assert_eq!(bob.json(Method::PATCH, &open, json!({ "title": "X" })).await.0, refused);
        assert_eq!(bob.bytes(Method::DELETE, &open, b"").await.0, refused);
        assert_eq!(bob.bytes(Method::PUT, &format!("{open}/restore"), b"").await.0, refused);
        assert_eq!(bob.send(TestRequest::with_uri(&format!("{open}/activity"))).await.0, status);
        for path in [&secret, &format!("{secret}/activity"), &of(1), &format!("{ws}/teams/{}/states", team(1))] {
            assert_eq!(bob.send(TestRequest::with_uri(path)).await.0, 404, "{path}");
        }
        assert_eq!(bob.json(Method::POST, &of(1), json!({ "title": "X" })).await.0, 404);
        assert_eq!(bob.json(Method::PATCH, &secret, json!({ "title": "X" })).await.0, 404);
        assert_eq!(bob.bytes(Method::DELETE, &secret, b"").await.0, 404);
        assert_eq!(bob.bytes(Method::PUT, &format!("{secret}/restore"), b"").await.0, 404);
    }
    let titles: Vec<_> = memory.data().issues.iter().map(|(_, i, _)| i.title.clone()).collect();
    assert_eq!(titles, ["Ship", "Secret"]);

    let join = format!("{ws}/teams/{}/members/{bob_id}", team(0));
    assert_eq!(bob.bytes(Method::PUT, &join, b"").await.0, 200);
    assert_eq!(bob.json(Method::PATCH, &open, json!({ "title": "Ship it" })).await.0, 200);
    assert_eq!(bob.json(Method::PATCH, &open, json!({ "team": team(1) })).await.0, 404, "to a team unseen");

    // Moving takes both teams, and an admin must join like anyone else.
    let mine = json!({ "key": "BOB", "name": "Mine", "private": true });
    let (_, list) = bob.json(Method::POST, &format!("{ws}/teams"), mine).await;
    let mine = list.as_array().unwrap().iter().find(|t| t["key"] == "BOB").unwrap()["id"].clone();
    assert_eq!(ann.json(Method::PATCH, &open, json!({ "team": mine })).await.0, 403);
    let path = format!("{ws}/teams/{}/issues", mine.as_str().unwrap());
    assert_eq!(ann.send(TestRequest::with_uri(&path)).await.0, 200);
    assert_eq!(ann.json(Method::POST, &path, json!({ "title": "X" })).await.0, 403);

    // Left out keeps, null empties.
    let (_, issue) = bob.json(Method::PATCH, &open, json!({ "due_date": null, "assignee": bob_id.0 })).await;
    assert_eq!((&issue["title"], &issue["estimate"]), (&json!("Ship it"), &json!(3)));
    assert_eq!((&issue["due_date"], &issue["assignee"]), (&Value::Null, &json!(bob_id.0)));

    for (change, status, why) in [
        (json!({ "title": " " }), 422, rules::TITLE_INVALID),
        (json!({ "title": "a\nb" }), 422, rules::TITLE_INVALID),
        (json!({ "title": "x".repeat(256) }), 422, rules::TITLE_INVALID),
        (json!({ "due_date": "31/12/2026" }), 422, "The due date must look like 2026-12-31."),
        (json!({ "state": "done" }), 422, "This state is not one of the team's."),
        (json!({ "assignee": MemberId::new().0 }), 422, "The assignee is not a member of this team."),
        (json!({ "team": "ops" }), 404, "Not found."),
        (json!({ "description": "x" }), 422, "A description goes with the version it was written from."),
        (
            json!({ "description": "\0", "description_version": 7 }),
            422,
            "The description holds a character that is not text.",
        ),
        (
            json!({ "description": "x", "description_version": 1 }),
            409,
            "The description changed too much since this version: read the issue again.",
        ),
    ] {
        let (got, problem) = ann.json(Method::PATCH, &open, change.clone()).await;
        assert_eq!((got, &problem["message"]), (status, &json!(why)), "{change}");
    }
    let (status, issue) =
        ann.json(Method::PATCH, &open, json!({ "description": "# Plan B", "description_version": 7 })).await;
    assert_eq!(
        (status, &issue["description"], &issue["description_version"], &issue["title"]),
        (200, &json!("# Plan B"), &json!(7), &json!("Ship it"))
    );
    for change in [json!({ "description": null, "x": 1 }), json!({ "estimate": 256 }), json!({ "priority": "top" })] {
        assert_eq!(ann.json(Method::PATCH, &open, change.clone()).await.0, 400, "{change}");
    }
    let nul = json!({ "title": "X", "description": "a\0b" });
    assert_eq!(ann.json(Method::POST, &of(0), nul).await.0, 422);

    let (status, issue) = bob.bytes(Method::DELETE, &open, b"").await;
    assert_eq!((status, issue["trashed_at"].is_string()), (200, true));
    let count = async |query: &str| {
        let (_, page) = ann.send(TestRequest::with_uri(&format!("{}{query}", of(0)))).await;
        page["issues"].as_array().map(Vec::len)
    };
    assert_eq!((count("").await, count("?trashed=true").await, count("?trashed=x").await), (Some(0), Some(1), None));
    let (status, issue) = bob.bytes(Method::PUT, &format!("{open}/restore"), b"").await;
    assert_eq!((status, &issue["trashed_at"]), (200, &Value::Null));

    // Pages follow each other without a hole or a repeat.
    for _ in 0..100 {
        ann.json(Method::POST, &of(0), json!({ "title": "More" })).await;
    }
    let (_, one) = ann.send(TestRequest::with_uri(&of(0))).await;
    let (_, two) =
        ann.send(TestRequest::with_uri(&format!("{}?before={}", of(0), one["next"].as_str().unwrap()))).await;
    assert_eq!((one["issues"].as_array().unwrap().len(), &one["issues"][0]["description"]), (100, &Value::Null));
    assert_eq!((two["issues"].as_array().unwrap().len(), &two["next"]), (1, &Value::Null));
    assert_eq!(two["issues"][0]["identifier"], "COR-1");

    // Mine, in the teams I see.
    let mine = async |who: &Client<_>, role: &str| {
        let (status, page) = who.send(TestRequest::with_uri(&format!("{ws}/my-issues?role={role}"))).await;
        let names =
            page["issues"].as_array().into_iter().flatten().map(|i| i["identifier"].clone()).collect::<Vec<_>>();
        (status, names)
    };
    assert_eq!(mine(&bob, "assignee").await, (200, vec![json!("COR-1")]));
    assert_eq!(mine(&bob, "creator").await, (200, vec![]));
    assert_eq!(mine(&ann, "creator").await.1.len(), 100);
    assert_eq!(mine(&ann, "boss").await.0, 400);
    memory.data().issues[1].1.assignee = Some(MemberId(bob_id.0));
    assert_eq!(mine(&bob, "assignee").await.1, [json!("COR-1")], "not the one of a team they cannot see");

    // Search, in the teams I see.
    let search = async |who: &Client<_>, text: &str| {
        let (status, page) = who.send(TestRequest::with_uri(&format!("{ws}/search?q={text}"))).await;
        let names =
            page["issues"].as_array().into_iter().flatten().map(|i| i["identifier"].clone()).collect::<Vec<_>>();
        (status, names)
    };
    assert_eq!(search(&bob, "cor-102").await, (200, vec![json!("COR-102")]));
    assert_eq!(search(&ann, "MORE").await.1.len(), 100);
    let hidden = memory.data().issues[1].1.identifier();
    assert_eq!(search(&ann, &hidden).await.1, [json!(hidden)]);
    assert_eq!(search(&bob, &hidden).await, (200, vec![]), "not in a team they cannot see");
    assert_eq!(search(&bob, "%20%20").await.0, 422);
    assert_eq!(search(&bob, &"x".repeat(201)).await.0, 422);
    assert_eq!(search(&bob, &"x".repeat(200)).await.0, 200);

    // Someone's, in the teams I see.
    let bob_name = ann
        .send(TestRequest::with_uri(&format!("{ws}/members")))
        .await
        .1
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == json!(bob_id.0))
        .unwrap()["name"]
        .as_str()
        .unwrap()
        .to_owned();
    let theirs = async |who: &Client<_>, member: &str, role: &str| {
        let path = format!("{ws}/members/{member}/issues?role={role}");
        let (status, page) = who.send(TestRequest::with_uri(&path)).await;
        let names =
            page["issues"].as_array().into_iter().flatten().map(|i| i["identifier"].clone()).collect::<Vec<_>>();
        (status, names)
    };
    let bob_key = bob_id.0.to_string();
    assert_eq!(theirs(&ann, &bob_key, "assignee").await, (200, vec![json!(hidden), json!("COR-1")]));
    assert_eq!(theirs(&bob, &bob_key, "assignee").await.1, [json!("COR-1")], "not the one of a team they cannot see");
    assert_eq!(theirs(&ann, &bob_key, "creator").await, (200, vec![]));
    // Here only the titles are searched; the database looks in the descriptions and the comments too.
    let said = json!({ "title": format!("Ask @{bob_name} first") });
    let asked = ann.json(Method::POST, &of(0), said).await.1["identifier"].clone();
    assert_eq!(theirs(&ann, &bob_key, "mentioned").await, (200, vec![asked]));
    assert_eq!(theirs(&ann, &bob_key, "boss").await.0, 400);
    assert_eq!(theirs(&ann, &MemberId::new().0.to_string(), "assignee").await.0, 404);
}

#[actix_web::test]
async fn the_activity_of_an_issue_comes_from_its_events() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await;
    let issues = format!("{ws}/teams/{}/issues", teams[0]["id"].as_str().unwrap());
    let (_, issue) = ann.json(Method::POST, &issues, json!({ "title": "Ship" })).await;
    let subject = EventSubject { kind: "issue".into(), id: issue["id"].as_str().unwrap().parse().unwrap() };
    let event = |name: &str, payload: Value| Event {
        id: EventId::new(),
        occurred_at: Utc::now(),
        name: name.into(),
        actor: None,
        subject: subject.clone(),
        payload,
    };
    let before = json!({ "priority": 0, "estimate": null, "due_date": "2027-01-31", "later": 1 });
    let after = json!({ "priority": 1, "estimate": 3, "due_date": null, "later": 2 });
    let request = json!({ "url": "https://github.com/o/r/pull/1", "title": "Ship it", "state": "open" });
    let mut events = vec![
        event("issue.created", json!({ "title": "Ship" })),
        event("issue.unheard_of", json!({})),
        event("issue.updated", json!({ "before": before, "after": after, "pull_request": request })),
    ];
    events.extend((0..98).map(|_| event("issue.trashed", json!({}))));
    memory.data().events = events;

    let path = format!("{ws}/issues/COR-1/activity");
    let (status, page) = ann.send(TestRequest::with_uri(&path)).await;
    assert_eq!((status, page["activity"].as_array().unwrap().len()), (200, 99), "one is unheard of");
    assert_eq!((&page["activity"][0]["action"], &page["activity"][0]["changes"]), (&json!("created"), &json!([])));
    assert_eq!((&page["activity"][0]["pull_request"], &page["activity"][1]["pull_request"]), (&Value::Null, &request));
    let changes = page["activity"][1]["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 3);
    for change in [
        json!({ "field": "priority", "before": "none", "after": "urgent" }),
        json!({ "field": "estimate", "before": null, "after": "3" }),
        json!({ "field": "due_date", "before": "2027-01-31", "after": null }),
    ] {
        assert!(changes.contains(&change), "{change}");
    }
    let next = page["next"].as_str().unwrap();
    let (_, page) = ann.send(TestRequest::with_uri(&format!("{path}?after={next}"))).await;
    assert_eq!((page["activity"].as_array().unwrap().len(), &page["next"]), (1, &Value::Null));
}

/// Opens the WebSocket, sends one frame, and reads everything until the server closes.
async fn connect<S, B>(who: &Client<'_, S>, path: &str, origin: Option<&str>, frame: &[u8]) -> (u16, Vec<u8>)
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let mut request = TestRequest::with_uri(path).insert_header(("connection", "upgrade"));
    for header in [
        ("upgrade", "websocket"),
        ("sec-websocket-version", "13"),
        ("sec-websocket-key", "AAAAAAAAAAAAAAAAAAAAAA=="),
        ("host", "b.c"),
    ] {
        request = request.insert_header(header);
    }
    if let Some(origin) = origin {
        request = request.insert_header(("origin", origin));
    }
    let mut request = request.cookie_0_18(who.cookie.clone()).set_payload(frame.to_vec()).to_request();
    request.head_mut().set_connection_type(actix_http::ConnectionType::Upgrade);
    let response = who.app.call(request).await.unwrap();
    (response.status().as_u16(), read_body(response).await.to_vec())
}

#[actix_web::test]
async fn only_members_connect_and_from_our_own_pages() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let path = format!("/api/v1/workspaces/{}/live", me["current_workspace"].as_str().unwrap());
    // Text frames, with a mask of zeros.
    let text = b"\x81\x82\0\0\0\0hi";
    let too_big = b"\x81\xff\0\0\0\0\x7f\0\0\0\0\0\0\0hi";
    let closed = |code: u16| move |got: &[u8]| got.windows(4).any(|w| w[0] == 0x88 && w[2..] == code.to_be_bytes());

    for origin in [None, Some("http://b.c")] {
        let (status, sent) = connect(&ann, &path, origin, text).await;
        assert_eq!(status, 101, "{}", String::from_utf8_lossy(&sent));
        assert!(String::from_utf8_lossy(&sent).contains(r#"{"type":"reload","last":0}"#), "{sent:?}");
        assert!(closed(1003)(&sent), "not a request: {sent:?}");
    }
    let (_, sent) = connect(&ann, &path, None, too_big).await;
    assert!(closed(1002)(&sent), "{sent:?}");
    let pings = b"\x89\x80\0\0\0\0".repeat(1001);
    let (_, sent) = connect(&ann, &path, None, &pings).await;
    assert!(closed(1008)(&sent), "too many messages");

    assert_eq!(connect(&ann, &path, Some("https://evil.test"), text).await.0, 403);
    assert_eq!(connect(&ann, &path, Some("null"), text).await.0, 403);
    assert_eq!(connect(&bob, &path, None, text).await.0, 404);
    assert_eq!(ann.send(TestRequest::with_uri(&path)).await.0, 400, "not a WebSocket");
    assert_eq!(ann.send(TestRequest::delete().uri("/api/v1/session")).await.0, 204);
    assert_eq!(connect(&ann, &path, None, text).await.0, 401);
}

/// Text frames, with a mask of zeros.
fn frames(requests: &[LiveRequest]) -> Vec<u8> {
    let frame = |request| {
        let text = serde_json::to_vec(request).unwrap();
        let length = u16::try_from(text.len()).unwrap().to_be_bytes();
        [&[0x81, 0xfe][..], &length, &[0; 4], &text].concat()
    };
    requests.iter().flat_map(frame).collect()
}

/// The messages of the frames the server sent, up to the one that closes.
fn messages(mut sent: &[u8]) -> Vec<Value> {
    let mut messages = Vec::new();
    while let [0x81, length, rest @ ..] = sent {
        let (length, rest) = match length {
            126 => (usize::from(u16::from_be_bytes([rest[0], rest[1]])), &rest[2..]),
            length => (usize::from(*length), rest),
        };
        messages.push(serde_json::from_slice(&rest[..length]).unwrap());
        sent = &rest[length..];
    }
    messages
}

#[actix_web::test]
async fn whoever_sees_an_issue_follows_its_description_and_the_team_writes_it() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let bob_id = memory.data().users.iter().find(|(u, _)| u.email == "bob@b.c").unwrap().0.id;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann
        .json(Method::POST, &format!("{ws}/teams"), json!({ "key": "HID", "name": "Hidden", "private": true }))
        .await;
    let mut ids = Vec::new();
    for key in ["COR", "HID"] {
        let team = teams.as_array().unwrap().iter().find(|team| team["key"] == key).unwrap()["id"].as_str().unwrap();
        let (status, issue) =
            ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": key })).await;
        assert_eq!(status, 200, "{issue}");
        ids.push(issue["id"].as_str().unwrap().to_owned());
    }
    let (live, issue, hidden) = (format!("{ws}/live"), ids[0].clone(), ids[1].clone());
    let open = |issue: &str, has: Option<Vec<u8>>| LiveRequest::Open { issue: issue.into(), has: has.map(Bytes) };
    let edit = |issue: &str, update: &[u8]| LiveRequest::Edit { issue: issue.into(), update: Bytes(update.into()) };
    let closed = |issue: &str| json!({ "type": "document_closed", "issue": issue });
    let last_code = |sent: &[u8]| u16::from_be_bytes(*sent.last_chunk().unwrap());

    let doc = bento_collab::Document::default();
    let hello = doc.set_markdown("Hello");
    let version = doc.version();
    let (_, sent) = connect(&ann, &live, None, &frames(&[open("COR-1", None), edit(&issue, &hello)])).await;
    let got = messages(&sent);
    assert_eq!((&got[1]["type"], &got[1]["issue"]), (&json!("document"), &json!(issue)), "{got:?}");
    let more = doc.set_markdown("Hello all");
    assert_eq!(memory.data().updates.len(), 1);

    // The others hear about Ann, until her connection ends.
    let here = |issue: &str, place: Vec<u8>| LiveRequest::Here {
        issue: issue.into(),
        selection: Some(bento_api::Selection { anchor: Bytes(vec![1]), focus: Bytes(place) }),
    };
    memory.data().told.clear();
    let asked = [here(&issue, vec![2]), open(&issue, None), here(&issue, vec![2]), open(&hidden, None)];
    connect(&ann, &live, None, &frames(&asked)).await;
    let told = std::mem::take(&mut memory.data().told);
    assert!(told.iter().all(|p| p.name == "Ann" && p.connection == told[0].connection), "{told:?}");
    let (first, rest) = told.split_at(3);
    let signs = |told: &[Presence]| told.iter().map(|p| p.sign.clone()).collect::<Vec<_>>();
    assert_eq!(signs(first), [Sign::Arrived, Sign::Here(Some((vec![1], vec![2]))), Sign::Arrived]);
    assert_eq!(signs(rest), [Sign::Gone, Sign::Gone]);
    let asked = [open(&issue, None), here(&issue, vec![0; 65])];
    assert_eq!(last_code(&connect(&ann, &live, None, &frames(&asked)).await.1), 1007);

    // Bob reads, and gets only what he lacks; he is not in the team.
    memory.data().updates.push((IssueId(issue.parse().unwrap()), more));
    let asked = [open(&issue, Some(version.clone())), edit(&issue, &hello), edit(&issue, &hello), open(&hidden, None)];
    let (_, sent) = connect(&bob, &live, None, &frames(&asked)).await;
    let got = messages(&sent);
    let copy = bento_collab::Document::from_updates([hello.as_slice()]).unwrap();
    let bytes = |value: &Value| Bytes::try_from(value.as_str().unwrap().to_owned()).unwrap().0;
    assert!(copy.take(&bytes(&got[1]["update"])).unwrap());
    assert_eq!((copy.markdown().as_str(), copy.version()), ("Hello all", bytes(&got[1]["has"])));
    assert_eq!(got[2..], [closed(&issue), closed(&issue), closed(&hidden)]);
    assert_eq!(memory.data().updates.len(), 2, "nothing written");

    // Nobody writes in the trash, or in a document that is not open.
    assert_eq!(ann.send(TestRequest::delete().uri(&format!("{ws}/issues/{issue}"))).await.0, 200);
    let asked =
        [open(&issue, None), edit(&issue, &hello), LiveRequest::Close { issue: issue.clone() }, edit(&hidden, &hello)];
    let got = messages(&connect(&ann, &live, None, &frames(&asked)).await.1);
    assert_eq!((&got[1]["type"], &got[2], &got[3]), (&json!("document"), &closed(&issue), &closed(&hidden)));

    let asked = [open(&hidden, None), edit(&hidden, b"garbage"), edit(&hidden, &hello)];
    let got = messages(&connect(&ann, &live, None, &frames(&asked)).await.1);
    assert_eq!(got[2..], [closed(&hidden), closed(&hidden)], "they open it again before they go on");
    let asked = [open(&hidden, Some(b"garbage".to_vec()))];
    assert_eq!(last_code(&connect(&ann, &live, None, &frames(&asked)).await.1), 1007);
}

#[actix_web::test]
async fn each_one_is_told_what_they_may_see() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, _) = fixture(dir.path()).await;
    let [ann, bob] = ["ann@b.c", "bob@b.c"].map(|email| {
        let data = memory.data();
        data.users.iter().find(|(u, _)| u.email == email).unwrap().0.id
    });
    let details = workspace::details("Core", "core", "red", Vec::new());
    let ws =
        WorkspaceStore::create(&*memory, &details, &teams::details("", "Core", false).unwrap(), ann).await.unwrap();
    memory.data().workspaces[0].1.push((bob, Role::Member));
    let open = memory.data().teams[0].1;
    let hidden = teams::details("HID", "Hidden", true).unwrap();
    let hidden = TeamStore::create(&*memory, ws, MemberId(ann.0), &hidden).await.unwrap();
    let issue = uuid::Uuid::now_v7();
    let payload = |team: TeamId, from: Option<TeamId>| {
        json!({ "team": team, "from": from, "identifier": "COR-1", "title": "Ship", "state": issue, "priority": 2,
            "estimate": 3, "due_date": "2027-01-31", "assignee": null, "creator": ann.0,
            "created_at": "2026-12-20T10:00:00.123456Z", "updated_at": "2026-12-20T10:00:00Z", "started_at": null,
            "completed_at": null, "canceled_at": null, "trashed_at": null })
    };
    // What each of them is told of one change, after everything before it.
    let told = async |entity: &str, id: uuid::Uuid, op: ChangeOp, payload: Value| {
        let seq = i64::try_from(memory.data().changes.len()).unwrap();
        let change = Change { seq: seq.saturating_add(1), entity: entity.into(), entity_id: id, op, payload };
        memory.data().changes.push(change);
        let mut all = Vec::new();
        for user in [ann, bob] {
            let workspace = memory.of(user).await.unwrap().remove(0);
            let (_, message, _) = live::next(&stores, &workspace, Some(seq)).await.unwrap().unwrap();
            let message = serde_json::to_value(message).unwrap();
            assert_eq!(message["last"], seq.saturating_add(1));
            all.push(if message["type"] == "reload" { json!("reload") } else { message["changes"].clone() });
        }
        (all.remove(0), all.remove(0))
    };
    use ChangeOp::{Delete, Upsert};
    let gone = json!([{ "issue_gone": { "id": issue } }]);

    let (a, b) = told("issue", issue, Upsert, payload(open, None)).await;
    assert_eq!(a, b);
    let seen = &a[0]["issue"];
    assert_eq!((&seen["id"], &seen["priority"], &seen["estimate"]), (&json!(issue), &json!("high"), &json!(3)));
    assert_eq!((&seen["created_at"], &seen["description"]), (&json!("2026-12-20T10:00:00.123Z"), &Value::Null));

    // Moved out of sight, changed there, then back.
    let (a, b) = told("issue", issue, Upsert, payload(hidden, Some(open))).await;
    assert_eq!((&a[0]["issue"]["team"], b), (&json!(hidden), gone.clone()));
    let (a, b) = told("issue", issue, Upsert, payload(hidden, None)).await;
    assert_eq!((a[0]["issue"].is_object(), b), (true, json!([])));
    assert_eq!(told("issue", issue, Delete, json!({ "team": hidden })).await, (gone.clone(), json!([])));
    let comment = |team: TeamId| {
        json!({ "team": team, "issue": issue, "parent": null, "author": ann.0, "body": "Ready?",
            "created_at": "2026-12-20T10:00:00Z", "edited_at": null, "deleted_at": null })
    };
    let said = uuid::Uuid::now_v7();
    let (a, b) = told("comment", said, Upsert, comment(open)).await;
    assert_eq!(a, b);
    assert_eq!((&a[0]["comment"]["id"], &a[0]["comment"]["body"]), (&json!(said), &json!("Ready?")));
    let (a, b) = told("comment", said, Upsert, comment(hidden)).await;
    assert_eq!((a[0]["comment"].is_object(), b), (true, json!([])));
    let run = |team: TeamId, more: Value| {
        let mut payload = json!({ "team": team, "issue": issue });
        payload.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        payload
    };
    let steps = told("agent_session", said, Upsert, run(open, json!({ "steps": 2 }))).await.0;
    assert_eq!(steps, json!([{ "agent_sessions": { "issue": issue } }]), "its steps move no one's queue");
    let (a, b) = told("agent_session", said, Upsert, run(open, json!({ "answer": "Yes" }))).await;
    assert_eq!((&a[1], &a), (&json!("attention"), &b), "answered: it leaves everyone's queue");
    let (a, b) = told("links", issue, Upsert, run(hidden, json!({}))).await;
    assert_eq!((&a[1], b), (&json!("attention"), json!([])), "reviewed or merged, for who sees the issue");
    let (a, b) = told("attention", ann.0, Upsert, json!({})).await;
    assert_eq!((a, b), (json!(["attention"]), json!([])), "dismissed: their own queue");
    let label = uuid::Uuid::now_v7();
    let (a, b) = told("label", label, Upsert, json!({ "team": null })).await;
    assert_eq!((&a, &b), (&json!(["labels"]), &json!(["labels"])), "a shared label");
    let (a, b) = told("label_group", label, Delete, json!({ "team": hidden })).await;
    assert_eq!((a, b), (json!(["labels"]), json!([])), "one of a team unseen");
    let said_of = json!([{ "states": { "team": hidden } }]);
    let (a, b) = told("workflow_state", label, Upsert, json!({ "team": hidden })).await;
    assert_eq!((a, b), (said_of.clone(), json!([])), "the states of a team unseen");
    let (a, b) = told("workflow_state", label, Delete, json!({ "team": hidden, "moved": false })).await;
    assert_eq!((a, b), (said_of, json!([])));
    let (a, b) = told("workflow_state", label, Delete, json!({ "team": hidden, "moved": true })).await;
    assert_eq!((a, b), (json!("reload"), json!([])), "its issues moved: only who sees them reads them again");
    let view = |team: TeamId, shared: bool| json!({ "team": team, "owner": ann.0, "shared": shared });
    let views = json!(["views"]);
    assert_eq!(told("view", label, Upsert, view(open, false)).await, (views.clone(), json!([])), "personal");
    assert_eq!(told("view", label, Delete, view(open, true)).await, (views.clone(), views.clone()), "shared");
    assert_eq!(told("view", label, Upsert, view(hidden, true)).await, (views.clone(), json!([])), "team unseen");
    assert_eq!(told("issue", issue, Delete, json!({ "team": open })).await, (gone.clone(), gone));
    let (a, b) = told("issue", issue, Upsert, payload(open, Some(hidden))).await;
    assert_eq!((a[0]["issue"].is_object(), b[0]["issue"].is_object()), (true, true));
    assert_eq!(told("issue", issue, Upsert, json!({ "team": open })).await, (json!("reload"), json!("reload")));

    let team = |key: &str, private: bool| json!({ "key": key, "name": "Team", "private": private });
    let changed = |before: Value, mut after: Value| {
        after["before"] = before;
        after
    };
    let (a, b) =
        told("team", hidden.0, Upsert, changed(team("HID", true), json!({ "key": "HID", "private": true }))).await;
    assert_eq!((&a[0]["team"]["key"], &a[0]["team"]["joined"], b), (&json!("HID"), &json!(true), json!([])));
    let renamed = changed(team("OLD", true), team("HID", true));
    assert_eq!(told("team", hidden.0, Upsert, renamed).await, (json!("reload"), json!([])));
    let shut = changed(team("HID", false), team("HID", true));
    assert_eq!(told("team", hidden.0, Upsert, shut).await, (json!("reload"), json!("reload")));
    let (a, b) = told("team", open.0, Upsert, team("COR", false)).await;
    assert_eq!((&a[0]["team"]["joined"], &b[0]["team"]["joined"]), (&json!(true), &json!(false)));

    let (a, b) = told("team_member", bob.0, Delete, json!({ "team": hidden })).await;
    assert_eq!((&a[0]["team"]["members"], b), (&json!(1), json!("reload")));
    assert_eq!(told("team_member", ann.0, Upsert, json!({ "team": hidden })).await, (json!("reload"), json!([])));
    assert_eq!(told("api_key", issue, Upsert, json!({ "team": open })).await, (json!([]), json!([])), "unheard of");
    let theirs = told("notification", issue, Upsert, json!({ "member": bob.0 })).await;
    assert_eq!(theirs, (json!([]), json!(["inbox"])), "only who it is for, on each of their devices");

    // Up to date, from now, and from a number that is no longer there.
    let ann = memory.of(ann).await.unwrap().remove(0);
    let last = i64::try_from(memory.data().changes.len()).unwrap();
    assert_eq!(live::next(&stores, &ann, Some(last)).await.unwrap(), None);
    for after in [None, Some(-1), Some(99)] {
        assert_eq!(
            live::next(&stores, &ann, after).await.unwrap(),
            Some((last, bento_api::LiveMessage::Reload { last }, true))
        );
    }

    // A page shorter than a batch is the end; a full one may have more after it.
    let (_, _, more) = live::next(&stores, &ann, Some(last.saturating_sub(1))).await.unwrap().unwrap();
    assert!(!more);
    for seq in 1..=200 {
        let id = uuid::Uuid::now_v7();
        let change = Change {
            seq: last.saturating_add(seq),
            entity: "invitation".into(),
            entity_id: id,
            op: Upsert,
            payload: json!({}),
        };
        memory.data().changes.push(change);
    }
    let (_, _, more) = live::next(&stores, &ann, Some(last)).await.unwrap().unwrap();
    assert!(more);
}

#[actix_web::test]
async fn admins_invite_and_owners_stay() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let details = json!({ "name": "Mine", "url_key": "mine", "color": "red" });
    let me = ann.json(Method::POST, "/api/v1/workspaces", details).await.1;
    let id = me["workspaces"][0]["id"].as_str().unwrap().to_owned();
    let (members, invitations) =
        (format!("/api/v1/workspaces/{id}/members"), format!("/api/v1/workspaces/{id}/invitations"));
    let team = memory.data().teams[0].1.to_string();

    // Bob, a stranger, sees nothing.
    assert_eq!(bob.send(TestRequest::with_uri(&members)).await.0, 404);
    let invite = |email: &str, role: &str, teams: &[&str]| json!({ "email": email, "role": role, "teams": teams });
    for (body, message) in [
        (invite("nope", "member", &[]), rules::EMAIL_INVALID),
        (invite("x@b.c", "owner", &[]), "Invite them as an admin, then make them an owner."),
        (invite("x@b.c", "guest", &[]), "A guest needs a team to work in."),
    ] {
        let (status, problem) = ann.json(Method::POST, &invitations, body).await;
        assert_eq!((status, problem["message"].as_str().unwrap()), (422, message));
    }
    assert_eq!(ann.json(Method::POST, &invitations, invite(" ANN@b.c ", "member", &[])).await.0, 409);

    // Bob is asked to join, and accepts while signed in.
    let (status, made) = ann.json(Method::POST, &invitations, invite("Bob@b.c", "member", &[])).await;
    assert_eq!((status, &made["invitation"]["email"]), (200, &json!("bob@b.c")));
    let link = made["link"].as_str().unwrap();
    let token = link.rsplit('/').next().unwrap();
    assert!(link.contains("/invite/"));
    assert!(!ann.send(TestRequest::with_uri(&invitations)).await.1.to_string().contains(token), "shown only once");
    let preview = nobody.send(TestRequest::with_uri(&format!("/api/v1/invitations/{token}"))).await.1;
    assert_eq!((&preview["workspace_name"], &preview["has_account"]), (&json!("Mine"), &json!(true)));
    let acceptance = format!("/api/v1/invitations/{token}/acceptance");
    assert_eq!(nobody.json(Method::PUT, &acceptance, json!({})).await.0, 401);
    let (status, me) = bob.json(Method::PUT, &acceptance, json!({})).await;
    assert_eq!((status, &me["current_workspace"], &me["workspaces"][0]["role"]), (200, &json!(id), &json!("member")));
    assert_eq!(bob.json(Method::PUT, &acceptance, json!({})).await.0, 404, "used up");

    // A member reads the list but changes nothing.
    let list = bob.send(TestRequest::with_uri(&members)).await.1;
    let ann_id =
        list.as_array().unwrap().iter().find(|m| m["email"] == "ann@b.c").unwrap()["id"].as_str().unwrap().to_owned();
    let bob_id =
        list.as_array().unwrap().iter().find(|m| m["email"] == "bob@b.c").unwrap()["id"].as_str().unwrap().to_owned();
    assert_eq!(bob.send(TestRequest::with_uri(&invitations)).await.0, 403);
    assert_eq!(bob.json(Method::PATCH, &format!("{members}/{ann_id}"), json!({ "role": "member" })).await.0, 403);

    // An admin names no owner; the last owner stays.
    ann.json(Method::PATCH, &format!("{members}/{bob_id}"), json!({ "role": "admin" })).await;
    assert_eq!(bob.json(Method::PATCH, &format!("{members}/{bob_id}"), json!({ "role": "owner" })).await.0, 403);
    assert_eq!(bob.json(Method::DELETE, &format!("{members}/{ann_id}"), json!({})).await.0, 403);
    assert_eq!(
        bob.json(Method::DELETE, &format!("/api/v1/workspaces/{id}"), json!({ "confirm": "Mine" })).await.0,
        403
    );
    let (status, problem) = ann.json(Method::DELETE, &format!("/api/v1/workspaces/{id}/membership"), json!({})).await;
    assert_eq!(
        (status, problem["message"].as_str().unwrap()),
        (422, "A workspace needs an owner: name another one first.")
    );

    // A guest signs up, sees their team only, and not who is in the workspace.
    let made = ann.json(Method::POST, &invitations, invite("gus@b.c", "guest", &[&team])).await.1;
    let token = made["link"].as_str().unwrap().rsplit('/').next().unwrap().to_owned();
    let other = ann
        .json(
            Method::POST,
            &format!("/api/v1/workspaces/{id}/teams"),
            json!({ "key": "OTH", "name": "Other", "private": false }),
        )
        .await
        .0;
    assert_eq!(other, 200);
    let sign_up = format!("/api/v1/invitations/{token}/account");
    let (status, problem) = nobody.json(Method::POST, &sign_up, json!({ "name": "Gus", "password": "short" })).await;
    assert_eq!((status, problem["message"].as_str().unwrap()), (422, rules::PASSWORD_INVALID));
    let response = app
        .call(
            TestRequest::post()
                .uri(&sign_up)
                .set_json(json!({ "name": "Gus", "password": "long enough" }))
                .to_request(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let gus = Client { app: &app, cookie: response.response().cookies_0_18().next().unwrap().into_owned() };
    let teams = gus.send(TestRequest::with_uri(&format!("/api/v1/workspaces/{id}/teams"))).await.1;
    assert_eq!(teams.as_array().unwrap().len(), 1);
    assert_eq!(teams[0]["id"], json!(team));
    assert_eq!(gus.send(TestRequest::with_uri(&members)).await.0, 404);
    let create = json!({ "key": "GUS", "name": "Gus", "private": false });
    assert_eq!(gus.json(Method::POST, &format!("/api/v1/workspaces/{id}/teams"), create).await.0, 403);
    // Only the pages of the people of their teams.
    let page_of = |member: &str| format!("/api/v1/workspaces/{id}/members/{member}/issues?role=assignee");
    assert_eq!(gus.send(TestRequest::with_uri(&page_of(&ann_id))).await.0, 200);
    assert_eq!(gus.send(TestRequest::with_uri(&page_of(&bob_id))).await.0, 200);
    let before = memory.data().teams.clone();
    memory.data().teams.iter_mut().for_each(|t| t.3.retain(|m| m.0.to_string() != bob_id));
    assert_eq!(gus.send(TestRequest::with_uri(&page_of(&bob_id))).await.0, 404, "not in their team any more");
    assert_eq!(ann.send(TestRequest::with_uri(&page_of(&bob_id))).await.0, 200, "a member meets everyone");
    memory.data().teams = before;

    // Out, and the invitations can be revoked.
    let gus_id = ann
        .send(TestRequest::with_uri(&members))
        .await
        .1
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "Gus")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        ann.json(Method::DELETE, &format!("{members}/{gus_id}"), json!({})).await.1.as_array().unwrap().len(),
        2
    );
    let made = ann.json(Method::POST, &invitations, invite("zoe@b.c", "member", &[])).await.1;
    let path = format!("{invitations}/{}", made["invitation"]["id"].as_str().unwrap());
    assert_eq!(ann.json(Method::DELETE, &path, json!({})).await.1, json!([]));
    assert_eq!(ann.json(Method::DELETE, &path, json!({})).await.0, 404);
}

#[actix_web::test]
async fn each_person_reads_and_clears_their_own_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await;
    let team = teams[0]["id"].as_str().unwrap().to_owned();
    let (_, issue) = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "Ship" })).await;
    let issue_id = IssueId(issue["id"].as_str().unwrap().parse().unwrap());
    let [ann_id, bob_id] = ["ann@b.c", "bob@b.c"].map(|email| {
        let data = memory.data();
        MemberId(data.users.iter().find(|(u, _)| u.email == email).unwrap().0.id.0)
    });
    memory.data().workspaces[0].1.push((UserId(bob_id.0), Role::Member));
    let told = |n: u8, kind| bento_domain::Notification {
        id: bento_domain::NotificationId::new(),
        kind,
        actor: Some(bento_domain::Actor { member: ann_id, user: None, name: "Ann".into(), avatar_key: None }),
        issue: Some(bento_domain::IssueSummary {
            id: issue_id,
            identifier: "COR-1".into(),
            title: "Ship".into(),
            state: "Doing".into(),
            category: StateCategory::Started,
            color: "#f2c94c".into(),
        }),
        comment: (n == 1).then(|| "Looks good".into()),
        payload: json!({ "from": "Todo", "to": "Doing" }),
        created_at: DateTime::UNIX_EPOCH,
        read_at: None,
        snoozed_until: None,
        returned_at: None,
    };
    let first = told(0, bento_domain::Kind::Assigned);
    let second = told(1, bento_domain::Kind::Commented);
    let third = told(2, bento_domain::Kind::StateChanged);
    memory.data().inbox.extend([(bob_id, first.clone(), false), (bob_id, second, false), (bob_id, third, false)]);

    let inbox = format!("{ws}/notifications");
    assert_eq!(ann.send(TestRequest::with_uri(&inbox)).await.1, json!([]), "only their own");
    let (status, list) = bob.send(TestRequest::with_uri(&inbox)).await;
    assert_eq!(status, 200);
    assert_eq!(list.as_array().unwrap().len(), 3);
    assert_eq!(
        (&list[0]["kind"], &list[0]["from"], &list[0]["to"]),
        (&json!("state_changed"), &json!("Todo"), &json!("Doing"))
    );
    assert_eq!((&list[1]["kind"], &list[1]["comment"]), (&json!("commented"), &json!("Looks good")));
    assert_eq!((&list[2]["issue"]["identifier"], &list[2]["actor"]["name"]), (&json!("COR-1"), &json!("Ann")));

    let one = format!("{inbox}/{}", first.id);
    assert_eq!(ann.json(Method::PATCH, &one, json!({ "read": true })).await.0, 404);
    let (_, list) = bob.json(Method::PATCH, &one, json!({ "read": true })).await;
    assert!(list[2]["read_at"].is_string());
    let (_, list) = bob.json(Method::PUT, &format!("{inbox}/read"), json!({})).await;
    assert!(list.as_array().unwrap().iter().all(|n| n["read_at"].is_string()));

    // Snoozed: out of the inbox, in the list of what is, until it is moved or taken back.
    let snooze = format!("{one}/snooze");
    let snoozed = format!("{inbox}/snoozed");
    let until = json!({ "until": "2999-03-28T09:00:00+02:00" });
    assert_eq!(ann.json(Method::PUT, &snooze, until.clone()).await.0, 404, "not hers");
    for wrong in ["2001-01-01T00:00:00Z", "2999-03-28T09:00:00", "tomorrow", ""] {
        assert_eq!(bob.json(Method::PUT, &snooze, json!({ "until": wrong })).await.0, 422, "{wrong}");
    }
    assert_eq!(bob.json(Method::DELETE, &snooze, json!({})).await.0, 404, "not snoozed");
    let (status, list) = bob.json(Method::PUT, &snooze, until).await;
    assert_eq!((status, list.as_array().unwrap().len()), (200, 2));
    let (_, list) = bob.send(TestRequest::with_uri(&snoozed)).await;
    assert_eq!((&list[0]["id"], &list[0]["snoozed_until"]), (&json!(first.id), &json!("2999-03-28T07:00:00.000Z")));
    assert_eq!(ann.send(TestRequest::with_uri(&snoozed)).await.1, json!([]), "only their own");
    let (_, list) = bob.json(Method::DELETE, &snooze, json!({})).await;
    assert_eq!(list.as_array().unwrap().len(), 3);

    // A reminder, on an issue they may see.
    let reminders = format!("{ws}/issues/COR-1/reminders");
    let (status, list) = bob.json(Method::POST, &reminders, json!({ "until": "2999-01-01T09:00:00Z" })).await;
    assert_eq!((status, &list[0]["kind"], &list[0]["issue"]["title"]), (200, &json!("reminder"), &json!("Ship")));
    assert_eq!(bob.json(Method::POST, &reminders, json!({ "until": "2001-01-01T09:00:00Z" })).await.0, 422);
    let nowhere = format!("{ws}/issues/NOPE-9/reminders");
    assert_eq!(bob.json(Method::POST, &nowhere, json!({ "until": "2999-01-01T09:00:00Z" })).await.0, 404);

    let (_, list) = bob.json(Method::DELETE, &one, json!({})).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(bob.json(Method::DELETE, &one, json!({})).await.0, 404);

    // Following an issue they may see.
    let subscription = format!("{ws}/issues/COR-1/subscription");
    assert_eq!(bob.send(TestRequest::with_uri(&subscription)).await.1, json!({ "subscribed": false }));
    assert_eq!(bob.json(Method::PUT, &subscription, json!({ "subscribed": true })).await.1["subscribed"], true);
    assert_eq!(bob.send(TestRequest::with_uri(&subscription)).await.1, json!({ "subscribed": true }));
    assert_eq!(bob.send(TestRequest::with_uri(&format!("{ws}/issues/NOPE-9/subscription"))).await.0, 404);
}

#[actix_web::test]
async fn projects_are_seen_through_their_teams_and_guests_only_read_them() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    let (_, teams) = ann.json(Method::POST, &format!("{ws}/teams"), hidden).await;
    let team = |n: usize| teams[n]["id"].as_str().unwrap().to_owned();
    let projects = format!("{ws}/projects");

    for wrong in [
        json!({ "name": "Launch", "teams": [] }),
        json!({ "name": "", "teams": [team(0)] }),
        json!({ "name": "Launch", "teams": ["nope"] }),
        json!({ "name": "Launch", "teams": [team(0)], "color": "red" }),
        json!({ "name": "Launch", "teams": [team(0)], "start_date": "2027-02-01", "target_date": "31/01/2027" }),
    ] {
        assert_eq!(ann.json(Method::POST, &projects, wrong).await.0, 422);
    }
    let new = json!({ "name": " Launch ", "summary": "The big one", "teams": [team(0)], "status": "started",
                      "description": "# Plan", "target_date": "2027-03-31" });
    let (status, launch) = ann.json(Method::POST, &projects, new).await;
    assert_eq!(
        (status, &launch["name"], &launch["status"], &launch["description"], &launch["color"]),
        (200, &json!("Launch"), &json!("started"), &json!("# Plan"), &json!("#5e6ad2"))
    );
    let secret = json!({ "name": "Secret", "teams": [team(1)] });
    let (_, secret) = ann.json(Method::POST, &projects, secret).await;
    let path = format!("{projects}/{}", launch["id"].as_str().unwrap());

    // Its repositories: links only, with the forge the server reads from the address.
    let linked = ["https://gitlab.com/acme/app.git", "git@github.com:acme/api.git", "https://code.acme.dev/acme/web"];
    let (status, read) = ann.json(Method::PATCH, &path, json!({ "repositories": linked })).await;
    let told = json!([
        { "address": linked[0], "provider": "gitlab" },
        { "address": linked[1], "provider": "github" },
        { "address": linked[2], "provider": "other" },
    ]);
    assert_eq!((status, &read["repositories"]), (200, &told));
    for (wrong, why) in [
        (json!(["https://ann:secret@github.com/acme/app"]), "token"),
        (json!(["javascript:alert(1)"]), "starts with"),
        (json!(["https://github.com/acme/app", "ssh://git@github.com:22/Acme/app.git"]), "already"),
    ] {
        let (status, refused) = ann.json(Method::PATCH, &path, json!({ "repositories": wrong })).await;
        assert!(status == 422 && refused.to_string().contains(why), "{refused}");
    }
    let (_, read) = ann.json(Method::PATCH, &path, json!({ "summary": "Big" })).await;
    assert_eq!(read["repositories"], told, "left out, they stay");

    // Milestones, in order; one goes and hands its issues to the other.
    let milestones = format!("{path}/milestones");
    ann.json(Method::POST, &milestones, json!({ "name": "Beta" })).await;
    let (status, read) =
        ann.json(Method::POST, &milestones, json!({ "name": "GA", "target_date": "2027-03-01" })).await;
    let names: Vec<&Value> = read["milestones"].as_array().unwrap().iter().map(|m| &m["name"]).collect();
    assert_eq!((status, names), (200, vec![&json!("Beta"), &json!("GA")]));
    let [beta, ga] = [0, 1].map(|n| read["milestones"][n]["id"].as_str().unwrap().to_owned());
    let issues = format!("{ws}/teams/{}/issues", team(0));
    let (status, issue) =
        ann.json(Method::POST, &issues, json!({ "title": "Ship", "project": launch["id"], "milestone": beta })).await;
    assert_eq!((status, &issue["project"], &issue["milestone"]), (200, &launch["id"], &json!(beta)));
    let gone = format!("{ws}/milestones/{beta}");
    assert_eq!(ann.bytes(Method::DELETE, &format!("{gone}?move_to={beta}"), b"").await.0, 422);
    let (status, read) = ann.bytes(Method::DELETE, &format!("{gone}?move_to={ga}"), b"").await;
    assert_eq!((status, read["milestones"].as_array().unwrap().len()), (200, 1));
    let (_, page) = ann.send(TestRequest::with_uri(&format!("{path}/issues"))).await;
    assert_eq!(page["issues"][0]["milestone"], json!(ga));

    // A member sees what their teams see, and changes it; a guest only reads.
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let (status, seen) = bob.send(TestRequest::with_uri(&projects)).await;
    assert_eq!((status, seen.as_array().unwrap().len(), &seen[0]["name"]), (200, 1, &json!("Launch")));
    let secret_path = format!("{projects}/{}", secret["id"].as_str().unwrap());
    assert_eq!(bob.send(TestRequest::with_uri(&secret_path)).await.0, 404);
    assert_eq!(bob.json(Method::PATCH, &secret_path, json!({ "name": "Seen" })).await.0, 404);
    let wrong = json!({ "title": "Spy", "project": secret["id"] });
    assert_eq!(ann.json(Method::POST, &issues, wrong.clone()).await.0, 200, "the admin sees it");
    let (status, changed) = bob.json(Method::PATCH, &path, json!({ "status": "paused", "lead": null })).await;
    assert_eq!((status, &changed["status"]), (200, &json!("paused")));
    memory.data().workspaces[0].1.retain(|(user, _)| *user != bob_id);
    memory.data().workspaces[0].1.push((bob_id, Role::Guest));
    assert_eq!(bob.send(TestRequest::with_uri(&path)).await.0, 404, "a guest sees only the teams they are in");
    memory.data().teams[0].3.push(MemberId(bob_id.0));
    assert_eq!(bob.send(TestRequest::with_uri(&path)).await.0, 200);
    assert_eq!(bob.json(Method::PATCH, &path, json!({ "status": "started" })).await.0, 403);
    assert_eq!(bob.json(Method::PATCH, &path, json!({ "repositories": [] })).await.0, 403);
    assert_eq!(bob.json(Method::POST, &projects, json!({ "name": "Mine", "teams": [team(0)] })).await.0, 403);

    // Deleted: its issues stay, out of it.
    let (status, left) = ann.bytes(Method::DELETE, &path, b"").await;
    assert_eq!((status, left.as_array().unwrap().len()), (200, 1));
    assert_eq!(ann.send(TestRequest::with_uri(&path)).await.0, 404);
    let (_, issue) = ann.send(TestRequest::with_uri(&format!("{ws}/issues/COR-1"))).await;
    assert_eq!((&issue["project"], &issue["milestone"]), (&Value::Null, &Value::Null));
}

#[actix_web::test]
async fn cycles_are_scheduled_by_the_team_and_named_by_anyone_but_guests() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let team = teams[0]["id"].as_str().unwrap().to_owned();
    let path = format!("{ws}/teams/{team}/cycles");

    let (status, none) = ann.json(Method::GET, &path, Value::Null).await;
    assert_eq!((status, &none["settings"], &none["cycles"]), (200, &Value::Null, &json!([])));
    let wrong = json!({ "weeks": 9, "cooldown": 0, "start_day": 0, "upcoming": 2 });
    assert_eq!(ann.json(Method::PUT, &path, wrong).await.0, 422);
    let settings = json!({ "weeks": 2, "cooldown": 0, "start_day": 0, "upcoming": 2 });
    let (status, on) = ann.json(Method::PUT, &path, settings.clone()).await;
    assert_eq!((status, &on["settings"], on["cycles"].as_array().unwrap().len()), (200, &settings, 3));
    let cycle = on["cycles"][0]["id"].as_str().unwrap().to_owned();

    // A new issue in the current cycle, listed with it.
    let issues = format!("{ws}/teams/{team}/issues");
    let (status, issue) = ann.json(Method::POST, &issues, json!({ "title": "Ship", "cycle": cycle })).await;
    assert_eq!((status, &issue["cycle"]), (200, &json!(cycle)));
    let (_, listed) = ann.json(Method::GET, &format!("{ws}/cycles/{cycle}/issues"), Value::Null).await;
    assert_eq!(listed["issues"].as_array().unwrap().len(), 1);

    // Named, then its number again.
    let named = ann.json(Method::PATCH, &format!("{ws}/cycles/{cycle}"), json!({ "name": " Launch " })).await;
    assert_eq!((named.0, &named.1["cycles"][0]["name"]), (200, &json!("Launch")));
    let again = ann.json(Method::PATCH, &format!("{ws}/cycles/{cycle}"), json!({ "name": "" })).await;
    assert_eq!(&again.1["cycles"][0]["name"], &Value::Null);

    // Bob, a guest out of the workspace: nothing to see.
    assert_eq!(bob.json(Method::GET, &path, Value::Null).await.0, 404);
    assert_eq!(ann.json(Method::PUT, &path, Value::Null).await.0, 200);
    assert!(memory.data().cycle_settings.is_empty(), "turned off");
}

#[actix_web::test]
async fn the_charts_of_a_team_are_replayed_from_its_events_for_whoever_sees_it() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let team = teams[0]["id"].as_str().unwrap().to_owned();
    let settings = json!({ "weeks": 2, "cooldown": 0, "start_day": 0, "upcoming": 2 });
    let (_, on) = ann.json(Method::PUT, &format!("{ws}/teams/{team}/cycles"), settings).await;
    let cycle = on["cycles"][0]["id"].as_str().unwrap().to_owned();
    // The one state of the team is its id, and started.
    let fields = json!({ "team": team, "cycle": cycle, "state": team, "estimate": 2 });
    memory.data().events.push(Event {
        id: EventId::new(),
        occurred_at: Utc::now().checked_sub_signed(chrono::TimeDelta::seconds(1)).unwrap(),
        name: "issue.created".into(),
        actor: None,
        subject: EventSubject { kind: "issue".into(), id: uuid::Uuid::now_v7() },
        payload: fields,
    });

    let (status, burnup) = ann.json(Method::GET, &format!("{ws}/cycles/{cycle}/burnup"), Value::Null).await;
    assert_eq!(status, 200);
    let today = burnup["days"].as_array().unwrap().last().unwrap();
    assert_eq!(today["tally"], json!({ "issues": 1, "points": 2, "done": 0, "done_points": 0 }));
    let insights = format!("{ws}/teams/{team}/insights");
    let (status, velocity) = ann.json(Method::GET, &format!("{insights}/velocity"), Value::Null).await;
    assert_eq!(
        (status, &velocity["cycles"][0]["number"], &velocity["cycles"][0]["tally"]["issues"]),
        (200, &json!(1), &json!(1))
    );
    assert_eq!(velocity["cycles"].as_array().unwrap().len(), 1, "those to come are not counted");
    let (status, flow) = ann.json(Method::GET, &format!("{insights}/created-closed"), Value::Null).await;
    let weeks = flow["weeks"].as_array().unwrap();
    assert_eq!((status, weeks.len(), &weeks[11]["created"]), (200, 12, &json!(1)));
    let (status, times) = ann.json(Method::GET, &format!("{insights}/cycle-time"), Value::Null).await;
    assert_eq!((status, &times["weeks"][11]["cycle_days"]), (200, &Value::Null), "none closed");

    let results = format!("{insights}/agents");
    let (status, none) = ann.json(Method::GET, &results, Value::Null).await;
    assert_eq!((status, none), (200, json!({ "days": 90, "agents": [] })));
    assert_eq!(ann.json(Method::GET, &format!("{results}?days=0"), Value::Null).await.0, 422);
    let (_, issue) = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "Bump" })).await;
    let new = json!({ "name": "R", "mode": "headless", "settings": {} });
    let (_, agent) = ann.json(Method::POST, &format!("{ws}/agents"), new).await;
    let launch = json!({ "agent": agent["agent"]["id"] });
    let runs = format!("{ws}/issues/{}/agent-sessions", issue["identifier"].as_str().unwrap());
    ann.json(Method::POST, &runs, launch).await;
    let run = {
        let mut data = memory.data();
        let run = &mut data.runs.last_mut().unwrap().1;
        run.status = bento_domain::SessionStatus::Failed;
        run.runner = Some("r".into());
        run.cost_micros = 7;
        run.created_at = Utc::now();
        run.agent.to_string()
    };
    let (_, said) = ann.json(Method::GET, &format!("{results}?days=7"), Value::Null).await;
    let one = &said["agents"][0];
    assert_eq!((&said["days"], &one["agent"], &one["enough"]), (&json!(7), &json!(run), &json!(false)));
    assert_eq!((&one["failed"], &one["finished"], &one["merged"]), (&json!(1), &json!(1), &json!(0)));
    assert_eq!((&one["cost_per_merged_micros"], &one["without_request"]), (&Value::Null, &json!(1)));
    assert!(!said.to_string().contains(me["user"]["name"].as_str().unwrap_or("ann@b.c")), "of agents only");

    // Bob is not in the workspace.
    assert_eq!(bob.json(Method::GET, &results, Value::Null).await.0, 404);
    assert_eq!(bob.json(Method::GET, &format!("{insights}/velocity"), Value::Null).await.0, 404);
    assert_eq!(bob.json(Method::GET, &format!("{ws}/cycles/{cycle}/burnup"), Value::Null).await.0, 404);
    let nowhere = format!("{ws}/cycles/{}/burnup", CycleId::new());
    assert_eq!(ann.json(Method::GET, &nowhere, Value::Null).await.0, 404);
}

#[async_trait]
impl ApiKeyStore for Memory {
    async fn keys(&self, workspace: WorkspaceId, of: Option<MemberId>) -> Result<Vec<bento_domain::ApiKey>> {
        let data = self.data();
        let theirs = data.keys.iter().rev().filter(|k| k.0 == workspace && of.is_none_or(|of| of == k.1.member));
        Ok(theirs.map(|k| k.1.clone()).collect())
    }
    async fn add_key(&self, workspace: WorkspaceId, by: MemberId, new: &bento_domain::NewApiKey) -> Result<ApiKeyId> {
        let key = bento_domain::ApiKey {
            id: ApiKeyId::new(),
            name: new.name.clone(),
            member: by,
            owner: "Ann".into(),
            writes: new.writes,
            errors: None,
            created_at: DateTime::UNIX_EPOCH,
            expires_at: new.expires_at,
            last_used_at: None,
        };
        let id = key.id;
        self.data().keys.push((workspace, key, new.token_hash.clone()));
        Ok(id)
    }
    async fn revoke_key(&self, _: WorkspaceId, _: MemberId, key: ApiKeyId) -> Result<()> {
        self.data().keys.retain(|k| k.1.id != key);
        Ok(())
    }
    async fn key_bearer(&self, token_hash: &str) -> Result<Option<KeyBearer>> {
        let data = self.data();
        let Some((workspace, key, _)) = data.keys.iter().find(|k| k.2 == token_hash) else { return Ok(None) };
        let (member, workspace, scopes) = (key.member, *workspace, Scopes::key(key.writes));
        if let Some((_, agent)) = data.agents.iter().find(|(_, a)| a.id == member) {
            return Ok(Some(KeyBearer {
                members: vec![(workspace, member)],
                name: agent.name.clone(),
                user: None,
                scopes,
                client: None,
            }));
        }
        let user = data.users.iter().find(|(u, _)| u.id.0 == member.0).map(|(u, _)| u.clone());
        Ok(user.map(|user| KeyBearer {
            members: vec![(workspace, member)],
            name: user.name.clone(),
            user: Some(user),
            scopes,
            client: None,
        }))
    }
    async fn add_error_key(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        new: &bento_domain::NewApiKey,
        to: bento_domain::ErrorTarget,
    ) -> Result<ApiKeyId> {
        let id = self.add_key(workspace, by, new).await?;
        self.data().keys.last_mut().unwrap().1.errors = Some(to);
        Ok(id)
    }
    async fn error_key(&self, token_hash: &str) -> Result<Option<ApiKeyId>> {
        Ok(self.data().keys.iter().find(|k| k.2 == token_hash && k.1.errors.is_some()).map(|k| k.1.id))
    }
    async fn report_error(&self, key: ApiKeyId, title: &str, description: &str) -> Result<bento_domain::ReportedError> {
        let (workspace, key) = self.data().keys.iter().find(|k| k.1.id == key).map(|k| (k.0, k.1.clone())).unwrap();
        let to = key.errors.unwrap();
        let title = bento_domain::error_title(&key.name, title).ok_or_else(|| StoreError::Invalid("title".into()))?;
        let open = self.data().issues.iter().find(|(_, issue, _)| issue.title == title).map(|(_, issue, _)| issue.id);
        let issue = match open {
            Some(id) => id,
            None => {
                let project = Some(to.project);
                let new = NewIssue { title, description: description.into(), project, ..NewIssue::default() };
                IssueStore::create(self, workspace, key.member, to.team, &new).await?
            }
        };
        let identifier = self.data().issues.iter().find(|(_, i, _)| i.id == issue).unwrap().1.identifier();
        Ok(bento_domain::ReportedError { issue, identifier, created: open.is_none() })
    }
}

#[async_trait]
impl OAuthStore for Memory {
    async fn register(&self, client: &bento_domain::OAuthClient) -> Result<()> {
        self.data().oauth_clients.push(client.clone());
        Ok(())
    }
    async fn client(&self, id: &str) -> Result<Option<bento_domain::OAuthClient>> {
        Ok(self.data().oauth_clients.iter().find(|c| c.id == id).cloned())
    }
    async fn ask(&self, token_hash: &str, request: &bento_domain::AuthRequest, _: DateTime<Utc>) -> Result<()> {
        self.data().oauth_requests.push((token_hash.into(), request.clone(), None));
        Ok(())
    }
    async fn request(&self, token_hash: &str) -> Result<Option<bento_domain::AuthRequest>> {
        let data = self.data();
        Ok(data.oauth_requests.iter().find(|r| r.0 == token_hash && r.2.is_none()).map(|r| r.1.clone()))
    }
    async fn allow(
        &self,
        token_hash: &str,
        code_hash: &str,
        allowed: &bento_domain::Allowed,
        _: DateTime<Utc>,
    ) -> Result<()> {
        let mut data = self.data();
        let found = data.oauth_requests.iter_mut().find(|r| r.0 == token_hash && r.2.is_none());
        found.ok_or(StoreError::NotFound)?.2 = Some((code_hash.into(), allowed.clone()));
        Ok(())
    }
    async fn deny(&self, token_hash: &str) -> Result<bento_domain::AuthRequest> {
        let mut data = self.data();
        let at = data.oauth_requests.iter().position(|r| r.0 == token_hash && r.2.is_none());
        Ok(data.oauth_requests.remove(at.ok_or(StoreError::NotFound)?).1)
    }
    async fn take_code(&self, code_hash: &str) -> Result<Option<bento_domain::Allowed>> {
        let mut data = self.data();
        let at = data.oauth_requests.iter().position(|r| r.2.as_ref().is_some_and(|(code, _)| code == code_hash));
        Ok(at.and_then(|at| data.oauth_requests.remove(at).2).map(|(_, allowed)| allowed))
    }
    async fn open_grant(
        &self,
        allowed: &bento_domain::Allowed,
        tokens: &bento_domain::NewTokens,
    ) -> Result<bento_domain::OAuthGrantId> {
        let grant = bento_domain::OAuthGrant {
            id: bento_domain::OAuthGrantId::new(),
            client_name: allowed.request.client_name.clone(),
            client_site: allowed.request.client_site.clone(),
            others: Vec::new(),
            scopes: allowed.scopes,
            created_at: DateTime::UNIX_EPOCH,
            last_used_at: None,
        };
        let mut seats = Vec::new();
        for member in &allowed.members {
            seats.extend(self.of_member(*member).await?.map(|w| (w.id, *member)));
        }
        if seats.is_empty() {
            return Err(StoreError::NotFound);
        }
        let (mut data, id) = (self.data(), grant.id);
        data.grants.push((seats, grant, allowed.request.client_id.clone(), false));
        data.oauth_tokens.push((tokens.access_hash.clone(), id, false, false));
        data.oauth_tokens.push((tokens.refresh_hash.clone(), id, true, false));
        Ok(id)
    }
    async fn refresh(&self, client_id: &str, refresh_hash: &str, tokens: &bento_domain::NewTokens) -> Result<Scopes> {
        let mut data = self.data();
        let (_, id, _, used) =
            data.oauth_tokens.iter().find(|t| t.0 == refresh_hash && t.2).cloned().ok_or(StoreError::NotFound)?;
        let grant =
            data.grants.iter_mut().find(|g| g.1.id == id && g.2 == client_id && !g.3).ok_or(StoreError::NotFound)?;
        if used {
            grant.3 = true;
            return Err(StoreError::Invalid("reused".into()));
        }
        let scopes = grant.1.scopes;
        data.oauth_tokens.iter_mut().filter(|t| t.0 == refresh_hash).for_each(|t| t.3 = true);
        data.oauth_tokens.push((tokens.access_hash.clone(), id, false, false));
        data.oauth_tokens.push((tokens.refresh_hash.clone(), id, true, false));
        Ok(scopes)
    }
    async fn token_bearer(&self, access_hash: &str) -> Result<Option<KeyBearer>> {
        let mut data = self.data();
        let Some(id) = data.oauth_tokens.iter().find(|t| t.0 == access_hash && !t.2).map(|t| t.1) else {
            return Ok(None);
        };
        let Some((members, grant, _, _)) = data.grants.iter_mut().find(|g| g.1.id == id && !g.3) else {
            return Ok(None);
        };
        grant.last_used_at = Some(Utc::now());
        let (members, scopes) = (members.clone(), grant.scopes);
        let client = Some(grant.client_name.clone());
        let user = data.person(members[0].1);
        let user = data.users.iter().find(|(u, _)| u.id == user).map(|(u, _)| u.clone());
        Ok(user.map(|user| KeyBearer { members, name: user.name.clone(), user: Some(user), scopes, client }))
    }
    async fn grants(&self, workspace: WorkspaceId, member: MemberId) -> Result<Vec<bento_domain::OAuthGrant>> {
        let data = self.data();
        let theirs = data.grants.iter().rev().filter(|g| g.0.contains(&(workspace, member)) && !g.3);
        let name = |id| data.workspaces.iter().find(|(w, _, _)| w.id == id).map(|(w, _, _)| w.name.clone());
        let others = |seats: &[(WorkspaceId, MemberId)]| {
            seats.iter().filter(|(id, _)| *id != workspace).filter_map(|(id, _)| name(*id)).collect()
        };
        Ok(theirs.map(|g| bento_domain::OAuthGrant { others: others(&g.0), ..g.1.clone() }).collect())
    }
    async fn revoke_grant(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        grant: bento_domain::OAuthGrantId,
    ) -> Result<()> {
        let mut data = self.data();
        let found = data.grants.iter_mut().find(|g| g.0.contains(&(workspace, member)) && g.1.id == grant && !g.3);
        found.ok_or(StoreError::NotFound)?.3 = true;
        Ok(())
    }
}

impl Memory {
    /// Changes a session its agent still runs.
    fn running(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: bento_domain::AgentSessionId,
        claim: uuid::Uuid,
        change: impl FnOnce(&mut bento_domain::AgentSession),
    ) -> Result<()> {
        let mut data = self.data();
        if data.claims.get(&session) != Some(&claim)
            && data.runs.iter().any(|(_, s)| s.id == session && s.agent == agent)
        {
            return Err(StoreError::Invalid("claim".into()));
        }
        let (_, found) = data
            .runs
            .iter_mut()
            .find(|(w, s)| *w == workspace && s.id == session && s.agent == agent)
            .ok_or(StoreError::NotFound)?;
        if !matches!(found.status, bento_domain::SessionStatus::Running | bento_domain::SessionStatus::Waiting) {
            return Err(StoreError::Invalid("status".into()));
        }
        change(found);
        Ok(())
    }
}

#[async_trait]
impl AgentSessionStore for Memory {
    async fn sessions(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<bento_domain::AgentSession>> {
        let data = self.data();
        Ok(data
            .runs
            .iter()
            .rev()
            .filter(|(w, s)| *w == workspace && s.issue == issue)
            .map(|(_, s)| s.clone())
            .collect())
    }
    async fn agent_sessions(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        status: Option<bento_domain::SessionStatus>,
    ) -> Result<Vec<bento_domain::AgentSession>> {
        let data = self.data();
        Ok(data
            .runs
            .iter()
            .filter(|(w, s)| *w == workspace && s.agent == agent)
            .filter(|(_, s)| status.map_or(s.status.is_open(), |status| s.status == status))
            .take(usize::from(bento_domain::AGENT_SESSIONS_MAX))
            .map(|(_, s)| s.clone())
            .collect())
    }
    async fn seen_sessions(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        filter: &bento_domain::SessionFilter,
    ) -> Result<Vec<bento_domain::AgentSession>> {
        let teams: Vec<TeamId> = TeamStore::list(self, workspace, member).await?.iter().map(|t| t.id).collect();
        let data = self.data();
        let seen =
            |id| data.issues.iter().any(|(_, i, _)| i.id == id && i.trashed_at.is_none() && teams.contains(&i.team));
        let wanted = data.runs.iter().rev().filter(|(w, s)| {
            *w == workspace
                && seen(s.issue)
                && filter.id.is_none_or(|id| s.id == id)
                && filter.issue.is_none_or(|id| s.issue == id)
                && filter.agent.is_none_or(|id| s.agent == id)
                && filter.owner.is_none_or(|id| s.owner == Some(id))
                && (!filter.open || s.status.is_open())
        });
        Ok(wanted.map(|(_, s)| s.clone()).collect())
    }
    async fn budget(&self, workspace: WorkspaceId, team: Option<TeamId>) -> Result<bento_domain::BudgetUse> {
        let budget = self.data().budgets.get(&(workspace, team)).cloned().unwrap_or_default();
        Ok(bento_domain::BudgetUse { budget, ..Default::default() })
    }
    async fn set_budget(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        team: Option<TeamId>,
        budget: &bento_domain::Budget,
    ) -> Result<()> {
        self.data().budgets.insert((workspace, team), budget.clone());
        Ok(())
    }
    async fn worked(
        &self,
        workspace: WorkspaceId,
        team: TeamId,
        _: DateTime<Utc>,
    ) -> Result<Vec<bento_domain::Worked>> {
        let data = self.data();
        let issues = data.issues.iter().filter(|(_, i, _)| i.team == team);
        let worked = issues.map(|(_, issue, _)| bento_domain::Worked {
            issue: issue.id,
            labels: issue.labels.clone(),
            runs: data
                .runs
                .iter()
                .rev()
                .filter(|(w, s)| *w == workspace && s.issue == issue.id)
                .map(|(_, s)| bento_domain::Run {
                    id: s.id,
                    agent: s.agent,
                    name: "Coder".into(),
                    model: None,
                    status: s.status,
                    taken: s.runner.is_some(),
                    cost_micros: s.cost_micros,
                    follows: s.follows,
                    pull_request: s.pull_request.clone(),
                    waited_seconds: 0,
                    created_at: s.created_at,
                })
                .collect(),
            requests: vec![],
        });
        Ok(worked.filter(|worked| !worked.runs.is_empty()).collect())
    }
    async fn driven_by(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        session: bento_domain::AgentSessionId,
    ) -> Result<MemberId> {
        let filter = bento_domain::SessionFilter { id: Some(session), ..Default::default() };
        let run = self.seen_sessions(workspace, member, &filter).await?.pop().ok_or(StoreError::NotFound)?;
        let agents = AgentStore::agents(self, workspace, member).await?;
        let agent = agents.into_iter().find(|a| a.id == run.agent).ok_or(StoreError::NotFound)?;
        let may = agent.may_start && agent.mode == bento_domain::LaunchMode::Interactive;
        if may && run.started_by == Some(member) { Ok(agent.id) } else { Err(StoreError::NotFound) }
    }
    async fn launch_with(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        agent: MemberId,
        order: &bento_domain::SessionOrder,
    ) -> Result<bento_domain::AgentSessionId> {
        let mut data = self.data();
        let Some((_, found)) = data.agents.iter().find(|(w, a)| *w == workspace && a.id == agent) else {
            return Err(StoreError::Invalid("agent".into()));
        };
        if !may_start(&data, workspace, by, found) {
            return Err(StoreError::Invalid("granted".into()));
        }
        if data.runs.iter().any(|(_, s)| s.issue == issue && s.agent == agent && s.status.is_open()) {
            return Err(StoreError::Conflict("agent_sessions_open".into()));
        }
        let earlier = data.runs.iter().map(|(_, s)| s).find(|s| Some(s.id) == order.follows);
        if order.follows.is_some() && earlier.is_none_or(|s| s.issue != issue || s.status.is_open()) {
            return Err(StoreError::Invalid("follows".into()));
        }
        let from_branch = order.branch.clone().or_else(|| earlier.and_then(|s| s.branch.clone()));
        let id = bento_domain::AgentSessionId::new();
        data.runs.push((
            workspace,
            bento_domain::AgentSession {
                id,
                issue,
                agent,
                started_by: Some(by),
                owner: Some(by),
                invited: Vec::new(),
                suggest: false,
                status: bento_domain::SessionStatus::Pending,
                runs_on: order.runs_on.clone(),
                instructions: order.instructions.clone(),
                from_branch,
                follows: order.follows,
                runner: None,
                external_url: None,
                input_tokens: 0,
                output_tokens: 0,
                cost_micros: 0,
                summary: None,
                branch: None,
                pull_request: None,
                waiting_for: None,
                choices: vec![],
                answer: None,
                lease_until: None,
                created_at: DateTime::UNIX_EPOCH,
                updated_at: DateTime::UNIX_EPOCH,
                ended_at: None,
                evidence: vec![],
                decisions: vec![],
            },
        ));
        Ok(id)
    }
    async fn cancel(&self, workspace: WorkspaceId, _: MemberId, session: bento_domain::AgentSessionId) -> Result<()> {
        let mut data = self.data();
        let (_, found) =
            data.runs.iter_mut().find(|(w, s)| *w == workspace && s.id == session).ok_or(StoreError::NotFound)?;
        if !found.status.is_open() {
            return Err(StoreError::Invalid("status".into()));
        }
        (found.status, found.ended_at) = (bento_domain::SessionStatus::Canceled, Some(DateTime::UNIX_EPOCH));
        Ok(())
    }
    async fn answer(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        session: bento_domain::AgentSessionId,
        answer: &str,
    ) -> Result<()> {
        let mut data = self.data();
        let (_, found) =
            data.runs.iter_mut().find(|(w, s)| *w == workspace && s.id == session).ok_or(StoreError::NotFound)?;
        if found.status != bento_domain::SessionStatus::Waiting {
            return Err(StoreError::Invalid("status".into()));
        }
        if found.answer.is_some() {
            return Err(StoreError::Invalid("answered".into()));
        }
        if !found.choices.is_empty() && !found.choices.iter().any(|c| c == answer) {
            return Err(StoreError::Invalid("choice".into()));
        }
        found.answer = Some(answer.to_owned());
        found.decisions.push(bento_domain::Decision {
            what: answer.to_owned(),
            why: None,
            instead_of: None,
            question: found.waiting_for.clone(),
            answered_by: Some(by),
            created_at: DateTime::UNIX_EPOCH,
        });
        Ok(())
    }
    async fn invite(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        session: bento_domain::AgentSessionId,
        member: MemberId,
        on: bool,
    ) -> Result<()> {
        let mut data = self.data();
        let (_, found) =
            data.runs.iter_mut().find(|(w, s)| *w == workspace && s.id == session).ok_or(StoreError::NotFound)?;
        found.invited.retain(|m| *m != member);
        if on {
            found.invited.push(member);
        }
        Ok(())
    }
    async fn seen(&self, workspace: WorkspaceId, agent: MemberId, runner: &bento_domain::RunnerSign) -> Result<()> {
        let mut data = self.data();
        data.runners.retain(|(_, r)| !(r.agent == agent && r.name == runner.name));
        let seen = bento_domain::Runner {
            agent,
            name: runner.name.clone(),
            labels: runner.labels.clone(),
            last_seen_at: DateTime::UNIX_EPOCH,
            running: 0,
            online: true,
        };
        data.runners.push((workspace, seen));
        Ok(())
    }
    async fn runners(&self, workspace: WorkspaceId) -> Result<Vec<bento_domain::Runner>> {
        Ok(self.data().runners.iter().filter(|(w, _)| *w == workspace).map(|(_, r)| r.clone()).collect())
    }
    async fn claim(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        runner: &bento_domain::RunnerSign,
        only: Option<bento_domain::AgentSessionId>,
        _: u16,
    ) -> Result<Option<(bento_domain::AgentSession, uuid::Uuid)>> {
        let mut data = self.data();
        if data.registered.iter().any(|(r, _)| r.details.agents.contains(&agent)) {
            return Err(StoreError::Invalid("registered".into()));
        }
        data.runners.retain(|(_, r)| !(r.agent == agent && r.name == runner.name));
        let seen = bento_domain::Runner {
            agent,
            name: runner.name.clone(),
            labels: runner.labels.clone(),
            last_seen_at: DateTime::UNIX_EPOCH,
            running: 0,
            online: runner.name != "laptop",
        };
        data.runners.push((workspace, seen));
        let fits = |l: &String| runner.labels.contains(l) || *l == runner.name;
        let Some((_, found)) = data.runs.iter_mut().find(|(w, s)| {
            *w == workspace
                && s.agent == agent
                && s.status == bento_domain::SessionStatus::Pending
                && s.runs_on.iter().all(fits)
                && only.is_none_or(|id| id == s.id)
        }) else {
            return Ok(None);
        };
        (found.status, found.runner, found.lease_until) =
            (bento_domain::SessionStatus::Running, Some(runner.name.clone()), Some(DateTime::UNIX_EPOCH));
        let (found, token) = (found.clone(), uuid::Uuid::new_v4());
        data.claims.insert(found.id, token);
        data.by_person.push(runner.person);
        Ok(Some((found, token)))
    }
    async fn heartbeat(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: bento_domain::AgentSessionId,
        claim: uuid::Uuid,
        _: u16,
    ) -> Result<bento_domain::Held> {
        let data = self.data();
        if data.claims.get(&session) != Some(&claim)
            && data.runs.iter().any(|(_, s)| s.id == session && s.agent == agent)
        {
            return Err(StoreError::Invalid("claim".into()));
        }
        let (_, found) = data
            .runs
            .iter()
            .find(|(w, s)| *w == workspace && s.id == session && s.agent == agent)
            .ok_or(StoreError::NotFound)?;
        Ok(bento_domain::Held { status: found.status, answer: found.answer.clone() })
    }
    async fn report(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: bento_domain::AgentSessionId,
        claim: uuid::Uuid,
        report: &bento_domain::SessionReport,
    ) -> Result<()> {
        self.running(workspace, agent, session, claim, |s| {
            if report.status.is_some() {
                s.answer = None;
                s.choices = report.choices.clone().unwrap_or_default();
            }
            s.status = report.status.unwrap_or(s.status);
            s.waiting_for = report.waiting_for.clone();
            s.external_url = report.external_url.clone().or(s.external_url.take());
        })
    }
    async fn add_steps(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: bento_domain::AgentSessionId,
        claim: uuid::Uuid,
        steps: &[bento_domain::Step],
        usage: bento_domain::Usage,
    ) -> Result<()> {
        self.data().events.extend(steps.iter().map(|step| Event {
            id: EventId::new(),
            occurred_at: Utc::now(),
            name: "agent_session.step".into(),
            actor: Some(agent),
            subject: EventSubject { kind: "agent_session".into(), id: session.0 },
            payload: json!({ "kind": step.kind, "text": step.text, "tool": step.tool }),
        }));
        self.running(workspace, agent, session, claim, |s| {
            s.input_tokens = s.input_tokens.saturating_add(usage.input_tokens);
            s.output_tokens = s.output_tokens.saturating_add(usage.output_tokens);
            s.cost_micros = s.cost_micros.saturating_add(usage.cost_micros);
        })
    }
    async fn prove(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: bento_domain::AgentSessionId,
        claim: uuid::Uuid,
        proofs: &[bento_domain::Proof],
    ) -> Result<()> {
        let issue = self.data().runs.iter().find(|(_, s)| s.id == session).map(|(_, s)| s.issue);
        let known = issue.and_then(|issue| self.data().criteria.get(&issue).cloned()).unwrap_or_default();
        let own = |id| self.data().attachments.iter().any(|(_, a)| a.id == id && Some(a.issue) == issue);
        let mut kept = Vec::with_capacity(proofs.len());
        for proof in proofs {
            if proof.attachment.is_some_and(|id| !own(id)) {
                return Err(StoreError::Invalid("attachment".into()));
            }
            let Some(criterion) = known.iter().find(|c| c.id == proof.criterion) else {
                return Err(StoreError::Invalid("criterion".into()));
            };
            kept.push(bento_domain::Evidence {
                proof: proof.clone(),
                wording: criterion.text.clone(),
                reworded: false,
                outdated: false,
                updated_at: DateTime::UNIX_EPOCH,
            });
        }
        self.running(workspace, agent, session, claim, |s| {
            s.evidence.retain(|e| !kept.iter().any(|new| new.proof.criterion == e.proof.criterion));
            s.evidence.extend(kept);
        })
    }
    async fn finish(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: bento_domain::AgentSessionId,
        claim: uuid::Uuid,
        end: &bento_domain::SessionEnd,
    ) -> Result<()> {
        self.running(workspace, agent, session, claim, |s| {
            (s.status, s.summary, s.branch, s.pull_request) =
                (end.status, end.summary.clone(), end.branch.clone(), end.pull_request.clone());
            s.input_tokens = s.input_tokens.saturating_add(end.usage.input_tokens);
            s.output_tokens = s.output_tokens.saturating_add(end.usage.output_tokens);
            s.ended_at = Some(DateTime::UNIX_EPOCH);
            s.decisions.extend(end.decisions.iter().map(|d| bento_domain::Decision {
                what: d.what.clone(),
                why: Some(d.why.clone()),
                instead_of: d.instead_of.clone(),
                question: None,
                answered_by: None,
                created_at: DateTime::UNIX_EPOCH,
            }));
        })
    }
    async fn release_expired(&self, _: i32) -> Result<u64> {
        Ok(0)
    }
}

fn fits(runner: &bento_domain::RunnerDetails, session: &bento_domain::AgentSession) -> bool {
    runner.agents.contains(&session.agent)
        && session.runs_on.iter().all(|l| runner.labels.contains(l) || *l == runner.name)
}

#[async_trait]
impl RunnerStore for Memory {
    async fn registered(&self, workspace: WorkspaceId) -> Result<Vec<bento_domain::RegisteredRunner>> {
        Ok(self.data().registered.iter().filter(|(r, _)| r.workspace == workspace).map(|(r, _)| r.clone()).collect())
    }
    async fn register(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        details: &bento_domain::RunnerDetails,
        token_hash: &str,
    ) -> Result<bento_domain::RunnerId> {
        let mut data = self.data();
        if data.registered.iter().any(|(r, _)| r.details.name == details.name) {
            return Err(StoreError::Conflict("runners_name".into()));
        }
        let id = bento_domain::RunnerId::new();
        let runner = bento_domain::RegisteredRunner {
            id,
            workspace,
            details: details.clone(),
            created_at: DateTime::UNIX_EPOCH,
            last_seen_at: None,
            online: false,
        };
        data.registered.push((runner, token_hash.into()));
        Ok(id)
    }
    async fn change_runner(
        &self,
        _: WorkspaceId,
        _: MemberId,
        id: bento_domain::RunnerId,
        details: &bento_domain::RunnerDetails,
    ) -> Result<()> {
        let mut data = self.data();
        let (found, _) = data.registered.iter_mut().find(|(r, _)| r.id == id).ok_or(StoreError::NotFound)?;
        found.details = details.clone();
        Ok(())
    }
    async fn remove_runner(&self, _: WorkspaceId, _: MemberId, id: bento_domain::RunnerId) -> Result<()> {
        let mut data = self.data();
        let before = data.registered.len();
        data.registered.retain(|(r, _)| r.id != id);
        if data.registered.len() == before { Err(StoreError::NotFound) } else { Ok(()) }
    }
    async fn runner_bearer(&self, token_hash: &str) -> Result<Option<bento_domain::RegisteredRunner>> {
        Ok(self.data().registered.iter().find(|(_, hash)| hash == token_hash).map(|(r, _)| r.clone()))
    }
    async fn runner_sessions(&self, id: bento_domain::RunnerId) -> Result<Vec<bento_domain::AgentSession>> {
        let data = self.data();
        let (runner, _) = data.registered.iter().find(|(r, _)| r.id == id).ok_or(StoreError::NotFound)?;
        let mine = |s: &bento_domain::AgentSession| match s.status {
            bento_domain::SessionStatus::Pending => fits(&runner.details, s),
            status => status.is_open() && data.taken.get(&s.id) == Some(&id),
        };
        Ok(data.runs.iter().filter(|(w, s)| *w == runner.workspace && mine(s)).map(|(_, s)| s.clone()).collect())
    }
    async fn claim_as(
        &self,
        id: bento_domain::RunnerId,
        only: Option<bento_domain::AgentSessionId>,
        _: u16,
    ) -> Result<Option<(bento_domain::AgentSession, uuid::Uuid)>> {
        let mut data = self.data();
        let (runner, _) = data.registered.iter().find(|(r, _)| r.id == id).ok_or(StoreError::NotFound)?.clone();
        let Some((_, found)) = data.runs.iter_mut().find(|(w, s)| {
            *w == runner.workspace
                && s.status == bento_domain::SessionStatus::Pending
                && fits(&runner.details, s)
                && only.is_none_or(|id| id == s.id)
        }) else {
            return Ok(None);
        };
        (found.status, found.runner) = (bento_domain::SessionStatus::Running, Some(runner.details.name));
        let (found, token) = (found.clone(), uuid::Uuid::new_v4());
        data.claims.insert(found.id, token);
        data.taken.insert(found.id, id);
        Ok(Some((found, token)))
    }
    async fn held_by(
        &self,
        id: bento_domain::RunnerId,
        session: bento_domain::AgentSessionId,
    ) -> Result<(MemberId, IssueId)> {
        let data = self.data();
        let (_, found) = data.runs.iter().find(|(_, s)| s.id == session).ok_or(StoreError::NotFound)?;
        if data.taken.get(&session) != Some(&id) {
            return Err(StoreError::NotFound);
        }
        Ok((found.agent, found.issue))
    }
}

/// Its owner, an admin, or a grant to the workspace or to them: grants to teams are left to the Postgres tests.
fn may_start(data: &Rows, workspace: WorkspaceId, viewer: MemberId, agent: &bento_domain::Agent) -> bool {
    let admin = data.workspaces.iter().any(|(w, members, _)| {
        w.id == workspace && members.iter().any(|(u, r)| u.0 == viewer.0 && matches!(r, Role::Admin | Role::Owner))
    });
    let granted = agent
        .grants
        .iter()
        .any(|g| matches!(g, bento_domain::Grantee::Workspace) || *g == bento_domain::Grantee::Member(viewer));
    admin || agent.owner == Some(viewer) || granted
}

#[async_trait]
impl AgentStore for Memory {
    async fn agents(&self, workspace: WorkspaceId, viewer: MemberId) -> Result<Vec<bento_domain::Agent>> {
        let data = self.data();
        let of = data.agents.iter().filter(|(w, _)| *w == workspace);
        Ok(of
            .map(|(_, a)| bento_domain::Agent { may_start: may_start(&data, workspace, viewer, a), ..a.clone() })
            .collect())
    }
    async fn grant_agent(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        agent: MemberId,
        to: bento_domain::Grantee,
        on: bool,
    ) -> Result<()> {
        let mut data = self.data();
        let found =
            data.agents.iter_mut().find(|(w, a)| *w == workspace && a.id == agent).ok_or(StoreError::NotFound)?;
        found.1.grants.retain(|g| *g != to);
        if on {
            found.1.grants.push(to);
        }
        Ok(())
    }
    async fn add_agent(&self, workspace: WorkspaceId, by: MemberId, new: &bento_domain::NewAgent) -> Result<MemberId> {
        let id = MemberId::new();
        {
            let mut data = self.data();
            let taken = |a: &bento_domain::Agent| a.name.to_lowercase() == new.details.name.to_lowercase();
            if data.agents.iter().any(|(w, a)| *w == workspace && taken(a)) {
                return Err(StoreError::Conflict("name".into()));
            }
            let d = new.details.clone();
            let agent = bento_domain::Agent {
                id,
                name: d.name,
                mode: d.mode,
                settings: d.settings,
                owner: Some(by),
                on_owner_leave: d.on_owner_leave,
                grants: Vec::new(),
                may_start: false,
                created_at: DateTime::UNIX_EPOCH,
            };
            data.agents.push((workspace, agent));
        }
        ApiKeyStore::add_key(self, workspace, by, &new.key).await?;
        // Made by `by`, but it acts as the agent.
        self.data().keys.last_mut().iter_mut().for_each(|k| k.1.member = id);
        Ok(id)
    }
    async fn change_agent(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        agent: MemberId,
        details: &bento_domain::AgentDetails,
    ) -> Result<()> {
        let mut data = self.data();
        let found =
            data.agents.iter_mut().find(|(w, a)| *w == workspace && a.id == agent).ok_or(StoreError::NotFound)?;
        let d = details.clone();
        (found.1.name, found.1.mode, found.1.settings, found.1.on_owner_leave) =
            (d.name, d.mode, d.settings, d.on_owner_leave);
        Ok(())
    }
    async fn deactivate_agent(&self, workspace: WorkspaceId, _: MemberId, agent: MemberId) -> Result<()> {
        let mut data = self.data();
        let before = data.agents.len();
        data.agents.retain(|(w, a)| !(*w == workspace && a.id == agent));
        if data.agents.len() == before {
            return Err(StoreError::NotFound);
        }
        data.keys.retain(|k| k.1.member != agent);
        Ok(())
    }
    async fn replace_agent_key(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        agent: MemberId,
        key: &bento_domain::NewApiKey,
    ) -> Result<()> {
        if !self.data().agents.iter().any(|(w, a)| *w == workspace && a.id == agent) {
            return Err(StoreError::NotFound);
        }
        self.data().keys.retain(|k| k.1.member != agent);
        ApiKeyStore::add_key(self, workspace, by, key).await?;
        self.data().keys.last_mut().iter_mut().for_each(|k| k.1.member = agent);
        Ok(())
    }
}

#[async_trait]
impl WebhookStore for Memory {
    async fn webhooks(&self, workspace: WorkspaceId) -> Result<Vec<bento_domain::Webhook>> {
        Ok(self.data().webhooks.iter().rev().filter(|w| w.0 == workspace).map(|w| w.1.clone()).collect())
    }
    async fn add_webhook(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        new: &bento_domain::NewWebhook,
    ) -> Result<WebhookId> {
        let id = WebhookId::new();
        let hook = bento_domain::Webhook {
            id,
            url: new.url.clone(),
            event_names: new.event_names.clone(),
            created_at: DateTime::UNIX_EPOCH,
        };
        self.data().webhooks.push((workspace, hook, new.sealed_secret.clone()));
        Ok(id)
    }
    async fn delete_webhook(&self, workspace: WorkspaceId, _: MemberId, hook: WebhookId) -> Result<()> {
        let mut data = self.data();
        let before = data.webhooks.len();
        data.webhooks.retain(|w| !(w.0 == workspace && w.1.id == hook));
        if data.webhooks.len() == before { Err(StoreError::NotFound) } else { Ok(()) }
    }
    async fn deliveries(&self, _: WorkspaceId, _: WebhookId, _: u16) -> Result<Vec<bento_domain::Delivery>> {
        Ok(Vec::new())
    }
    async fn take_due(&self, _: u16, _: u16) -> Result<Vec<bento_domain::DueDelivery>> {
        Ok(Vec::new())
    }
    async fn record(&self, _: bento_domain::WebhookDeliveryId, _: &bento_domain::Outcome) -> Result<()> {
        Ok(())
    }
    async fn next_due(&self) -> Result<Option<DateTime<Utc>>> {
        Ok(None)
    }

    async fn purge_deliveries_before(&self, _: DateTime<Utc>) -> Result<u64> {
        Ok(0)
    }
}

#[async_trait]
impl bento_domain::ports::GitHubStore for Memory {
    async fn github_app(&self, workspace: WorkspaceId) -> Result<Option<bento_domain::GitHubApp>> {
        Ok(self.data().github.get(&workspace).cloned())
    }
    async fn connect_github(&self, workspace: WorkspaceId, _: MemberId, app: &bento_domain::GitHubApp) -> Result<()> {
        let mut data = self.data();
        if data.github.contains_key(&workspace) {
            return Err(StoreError::Conflict("github_apps_pkey".into()));
        }
        data.github.insert(workspace, app.clone());
        Ok(())
    }
    async fn disconnect_github(&self, workspace: WorkspaceId, _: MemberId) -> Result<()> {
        self.data().github.remove(&workspace).map(|_| ()).ok_or(StoreError::NotFound)
    }
    async fn github_syncs(&self, _: WorkspaceId, project: ProjectId) -> Result<Vec<bento_domain::GitHubSync>> {
        Ok(self.data().github_syncs.iter().filter(|sync| sync.project == project).cloned().collect())
    }
    async fn start_github_sync(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        new: &bento_domain::NewGitHubSync,
    ) -> Result<()> {
        let mut data = self.data();
        if data.github_syncs.iter().any(|s| s.repository == new.repository && s.project != new.project) {
            return Err(StoreError::Conflict("github_syncs_repository".into()));
        }
        data.github_syncs.retain(|sync| sync.repository != new.repository);
        data.github_syncs.push(bento_domain::GitHubSync {
            id: bento_domain::GitHubSyncId::new(),
            workspace,
            project: new.project,
            team: new.team,
            repository: new.repository.clone(),
            by,
            follow: new.follow,
            status: bento_domain::GitHubSyncStatus::Waiting,
            problem: None,
            total: None,
            issues: 0,
            skipped: 0,
            read_since: None,
            read_at: None,
        });
        Ok(())
    }
    async fn stop_github_sync(&self, _: WorkspaceId, _: MemberId, project: ProjectId, repository: &str) -> Result<()> {
        let mut data = self.data();
        let before = data.github_syncs.len();
        data.github_syncs.retain(|s| s.project != project || !s.repository.eq_ignore_ascii_case(repository));
        if data.github_syncs.len() == before { Err(StoreError::NotFound) } else { Ok(()) }
    }
    async fn hurry_github_sync(&self, _: WorkspaceId, repository: &str) -> Result<bool> {
        let mut data = self.data();
        let Some(sync) = data.github_syncs.iter_mut().find(|s| s.follow && s.repository == repository) else {
            return Ok(false);
        };
        sync.status = bento_domain::GitHubSyncStatus::Waiting;
        Ok(true)
    }
    async fn take_github_sync(&self, _: u32) -> Result<Option<bento_domain::GitHubSync>> {
        let mut data = self.data();
        let waiting = |sync: &&mut bento_domain::GitHubSync| sync.status == bento_domain::GitHubSyncStatus::Waiting;
        Ok(data.github_syncs.iter_mut().find(waiting).map(|sync| {
            sync.status = bento_domain::GitHubSyncStatus::Running;
            sync.clone()
        }))
    }
    async fn keep_github_sync(&self, sync: &bento_domain::GitHubSync, total: Option<i32>) -> Result<()> {
        let mut data = self.data();
        let kept = data.github_syncs.iter_mut().find(|s| s.id == sync.id).ok_or(StoreError::NotFound)?;
        kept.total = total.or(kept.total);
        Ok(())
    }
    async fn finish_github_sync(
        &self,
        sync: &bento_domain::GitHubSync,
        outcome: std::result::Result<DateTime<Utc>, bento_domain::GitHubSyncProblem>,
        skipped: i32,
        _: u32,
    ) -> Result<()> {
        let mut data = self.data();
        let kept = data.github_syncs.iter_mut().find(|s| s.id == sync.id).ok_or(StoreError::NotFound)?;
        use bento_domain::GitHubSyncStatus::{Done, Failed};
        kept.status = if outcome.is_ok() { Done } else { Failed };
        kept.read_since = outcome.ok().or(kept.read_since);
        kept.problem = outcome.err();
        kept.skipped = skipped;
        Ok(())
    }
    async fn take_github_issue(&self, _: &bento_domain::GitHubSync, issue: &bento_domain::GitHubIssue) -> Result<()> {
        if issue.title == "cannot be kept" {
            return Err(StoreError::Invalid("size".into()));
        }
        self.data().from_github.push(issue.clone());
        Ok(())
    }
    async fn take_github_comment(
        &self,
        _: &bento_domain::GitHubSync,
        comment: &bento_domain::GitHubComment,
    ) -> Result<()> {
        self.data().said_on_github.push(comment.clone());
        Ok(())
    }
}

#[async_trait]
impl IdentityStore for Memory {
    async fn providers(&self) -> Result<Vec<IdentityProvider>> {
        Ok(self.data().providers.clone())
    }
    async fn add_provider(&self, _: UserId, details: &IdentityProviderDetails) -> Result<IdentityProviderId> {
        let id = IdentityProviderId::new();
        self.data().providers.push(IdentityProvider { id, workspace_name: None, details: details.clone() });
        Ok(id)
    }
    async fn change_provider(
        &self,
        _: UserId,
        id: IdentityProviderId,
        details: &IdentityProviderDetails,
    ) -> Result<()> {
        let mut data = self.data();
        data.providers.iter_mut().find(|p| p.id == id).ok_or(StoreError::NotFound)?.details = details.clone();
        Ok(())
    }
    async fn remove_provider(&self, _: UserId, id: IdentityProviderId) -> Result<()> {
        self.data().providers.retain(|p| p.id != id);
        Ok(())
    }
    /// Links by email, or refuses: the other rules are tested with the database.
    async fn sign_in_with(
        &self,
        provider: IdentityProviderId,
        who: &ExternalIdentity,
        given: Option<LinkAsks>,
        granted: &Granted,
    ) -> Result<SignedIn> {
        let mut data = self.data();
        data.granted = granted.clone();
        let details = data.providers.iter().find(|p| p.id == provider).ok_or(StoreError::NotFound)?.details.clone();
        if let Some(link) = data.links.iter().find(|l| l.0 == details.issuer && l.1 == who.subject) {
            return Ok(SignedIn::As(link.2));
        }
        let email = who.email.clone().ok_or_else(|| StoreError::Invalid("email".into()))?;
        let found = data.users.iter().find(|(u, _)| u.email == email).map(|(u, _)| (u.id, u.is_admin));
        let (user, admin) = found.ok_or(StoreError::NotFound)?;
        if !details.link_by_email {
            return Err(StoreError::Conflict("email".into()));
        }
        let asks = match admin {
            true => Some(LinkAsks::Password),
            false => data.unproven.contains(&user).then_some(LinkAsks::Agreement),
        };
        if let Some(asks) = asks.filter(|asks| given != Some(*asks)) {
            return Ok(SignedIn::Asks(asks));
        }
        data.links.push((details.issuer, who.subject.clone(), user));
        Ok(SignedIn::As(user))
    }
    async fn keep_link(&self, token_hash: &str, link: &bento_domain::PendingLink) -> Result<()> {
        self.data().pending_links.insert(token_hash.into(), link.clone());
        Ok(())
    }
    async fn pending_link(&self, token_hash: &str) -> Result<Option<bento_domain::PendingLink>> {
        Ok(self.data().pending_links.get(token_hash).cloned())
    }
    async fn drop_link(&self, token_hash: &str) -> Result<()> {
        self.data().pending_links.remove(token_hash);
        Ok(())
    }
    async fn keep_code(&self, code_hash: &str, user: UserId, challenge: &str) -> Result<()> {
        self.data().codes.push((code_hash.into(), user, challenge.into()));
        Ok(())
    }
    async fn take_code(&self, code_hash: &str, challenge: &str) -> Result<UserId> {
        let mut data = self.data();
        let at = data.codes.iter().position(|c| c.0 == code_hash).ok_or(StoreError::NotFound)?;
        let (_, user, wanted) = data.codes.remove(at);
        if wanted == challenge { Ok(user) } else { Err(StoreError::NotFound) }
    }
}

#[async_trait]
impl OpenIdClient for Memory {
    async fn check(&self, issuer: &str) -> Result<()> {
        if issuer.contains("nobody") { Err(StoreError::Invalid("No answer.".into())) } else { Ok(()) }
    }
    async fn begin(&self, provider: &IdentityProviderDetails, _: &str) -> Result<SignInAttempt> {
        Ok(SignInAttempt {
            url: format!("{}/authorize", provider.issuer),
            state: "s".into(),
            nonce: "n".into(),
            verifier: "v".into(),
        })
    }
    async fn finish(
        &self,
        _: &IdentityProviderDetails,
        _: &str,
        code: &str,
        attempt: &SignInAttempt,
        _: Option<&str>,
    ) -> Result<ExternalIdentity> {
        assert_eq!((attempt.nonce.as_str(), attempt.verifier.as_str()), ("n", "v"));
        self.data().coming.clone().filter(|_| code == "good").ok_or_else(|| StoreError::backend("a bad code"))
    }
}

#[actix_web::test]
async fn instance_admins_manage_the_providers_and_never_read_their_secret() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let path = "/api/v1/admin/identity-providers";
    let typed = json!({
        "name": " Keycloak ", "issuer": "https://id.b.c", "client_id": "bento", "client_secret": "hush", "role": "member",
    });
    let with = |key: &str, value: Value| {
        let mut typed = typed.clone();
        typed[key] = value;
        typed
    };
    assert_eq!(bob.send(TestRequest::with_uri(path)).await.0, 404);
    assert_eq!(bob.json(Method::POST, path, typed.clone()).await.0, 404);
    let workspace =
        bob.json(Method::POST, "/api/v1/workspaces", json!({ "name": "Bobs", "url_key": "bobs", "color": "red" }));
    let theirs = workspace.await.1["workspaces"][0]["id"].clone();
    for (key, value) in [
        ("name", json!(" ")),
        ("issuer", json!("http://id.b.c")),
        ("issuer", json!("https://nobody.b.c")),
        ("client_id", json!("")),
        ("client_secret", json!(" ")),
        ("role", json!("owner")),
        ("workspace", json!("nope")),
        ("workspace", theirs),
    ] {
        assert_eq!(ann.json(Method::POST, path, with(key, value.clone())).await.0, 422, "{key}: {value}");
    }
    let (status, made) = ann.json(Method::POST, path, typed.clone()).await;
    assert_eq!((status, &made["providers"][0]["name"]), (200, &json!("Keycloak")));
    assert!(made["redirect_uri"].as_str().unwrap().ends_with("/auth/callback"));
    assert!(!made.to_string().contains("hush"));
    let id = made["providers"][0]["id"].as_str().unwrap().to_owned();
    let about = bob.send(TestRequest::with_uri("/api/v1/instance")).await.1;
    assert_eq!(about["providers"], json!([{ "id": id, "name": "Keycloak" }]), "everyone sees the name only");

    // An empty secret keeps the saved one, but never follows to another issuer.
    let one = format!("{path}/{id}");
    assert_eq!(bob.json(Method::PUT, &one, typed.clone()).await.0, 404);
    assert_eq!(ann.json(Method::PUT, &one, with("client_secret", json!(""))).await.0, 200);
    assert_eq!(memory.data().providers[0].details.client_secret, "hush");
    let mut moved = with("client_secret", json!(""));
    moved["issuer"] = json!("https://evil.b.c");
    assert_eq!(ann.json(Method::PUT, &one, moved).await.0, 422);
    assert_eq!(bob.json(Method::DELETE, &one, Value::Null).await.0, 404);
    let (status, left) = ann.json(Method::DELETE, &one, Value::Null).await;
    assert_eq!((status, &left["providers"]), (200, &json!([])));
}

#[actix_web::test]
async fn a_provider_signs_in_who_started_in_this_browser() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let typed =
        json!({ "name": "K", "issuer": "https://id.b.c", "client_id": "b", "client_secret": "h", "role": "member" });
    let path = "/api/v1/admin/identity-providers";
    let made = ann.json(Method::POST, path, typed.clone()).await.1;
    let id = made["providers"][0]["id"].as_str().unwrap().to_owned();

    // Where it leads, and the cookies it sets.
    let open = async |uri: &str, cookie: Option<&Cookie<'static>>| {
        let mut request = TestRequest::with_uri(uri);
        if let Some(cookie) = cookie {
            request = request.cookie_0_18(cookie.clone());
        }
        let response = app.call(request.to_request()).await.unwrap();
        assert_eq!(response.status().as_u16(), 303, "{uri}");
        let to = response.headers().get("location").unwrap().to_str().unwrap().to_owned();
        let cookies: Vec<Cookie<'static>> = response.response().cookies_0_18().map(|c| c.into_owned()).collect();
        (to, cookies)
    };
    let (to, cookies) = open(&format!("/auth/start/{id}"), None).await;
    assert_eq!(to, "https://id.b.c/authorize");
    let attempt = cookies[0].clone();
    assert!(attempt.http_only().unwrap() && attempt.path() == Some("/auth"));
    assert_eq!(open(&format!("/auth/start/{}", IdentityProviderId::new()), None).await.0, "/login?problem=failed");

    let who = |email: Option<&str>| {
        Some(ExternalIdentity {
            subject: "1".into(),
            email: email.map(Into::into),
            name: String::new(),
            groups: vec!["dev".into()],
        })
    };
    memory.data().coming = who(Some("BOB@b.c "));
    let good = "/auth/callback?code=good&state=s";
    for (uri, cookie, problem) in [
        (good, None, "expired"),
        ("/auth/callback?code=good&state=other", Some(&attempt), "expired"),
        ("/auth/callback?code=good", Some(&attempt), "expired"),
        ("/auth/callback?state=s&error=access_denied", Some(&attempt), "cancelled"),
        ("/auth/callback?state=s&error=server_error", Some(&attempt), "failed"),
        ("/auth/callback?state=s", Some(&attempt), "failed"),
        ("/auth/callback?code=bad&state=s", Some(&attempt), "failed"),
        ("/auth/callback?code=good&state=s&iss=https://evil.b.c", Some(&attempt), "failed"),
        (good, Some(&attempt), "taken"),
    ] {
        let (to, cookies) = open(uri, cookie).await;
        assert_eq!(to, format!("/login?problem={problem}"), "{uri}");
        assert!(rules::SIGN_IN_PROBLEMS.iter().any(|(code, _)| *code == problem));
        assert!(cookies.iter().all(|c| c.name() == "bento_sign_in" && c.value().is_empty()), "no session");
    }
    let mut linking = typed;
    linking["link_by_email"] = json!(true);
    ann.json(Method::PUT, &format!("{path}/{id}"), linking).await;
    for (email, problem) in [(None, "unverified"), (Some("new@b.c"), "no_account")] {
        memory.data().coming = who(email);
        assert_eq!(open(good, Some(&attempt)).await.0, format!("/login?problem={problem}"));
    }

    memory.data().coming = who(Some("BOB@b.c "));
    let (to, cookies) = open(good, Some(&attempt)).await;
    assert_eq!(to, "/");
    let session = cookies.iter().find(|c| c.name() == "bento_session").unwrap().clone();
    assert!(session.http_only().unwrap());
    assert!(cookies.iter().any(|c| c.name() == "bento_sign_in" && c.value().is_empty()), "used up");
    let bob = Client { app: &app, cookie: session };
    assert_eq!(bob.send(TestRequest::with_uri("/api/v1/me")).await.1["email"], "bob@b.c");
    let sessions = bob.send(TestRequest::with_uri("/api/v1/me/sessions")).await.1;
    assert_eq!((sessions.as_array().unwrap().len(), &sessions[0]["current"]), (1, &json!(true)), "listed as any other");
}

#[actix_web::test]
async fn a_provider_signs_in_back_to_the_page_of_this_site_it_started_from() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let typed = json!({
        "name": "K", "issuer": "https://id.b.c", "client_id": "b", "client_secret": "h", "role": "member",
        "link_by_email": true,
    });
    let made = ann.json(Method::POST, "/api/v1/admin/identity-providers", typed).await.1;
    let start = format!("/auth/start/{}", made["providers"][0]["id"].as_str().unwrap());
    let open = async |uri: &str, cookie: Option<&Cookie<'static>>| {
        let mut request = TestRequest::with_uri(uri);
        if let Some(cookie) = cookie {
            request = request.cookie_0_18(cookie.clone());
        }
        let response = app.call(request.to_request()).await.unwrap();
        let to = response.headers().get("location").unwrap().to_str().unwrap().to_owned();
        let cookies: Vec<Cookie<'static>> = response.response().cookies_0_18().map(|c| c.into_owned()).collect();
        (to, cookies)
    };
    let back = async |next: &str| {
        let (_, cookies) = open(&format!("{start}?next={next}"), None).await;
        let attempt = cookies[0].clone();
        let refused = open("/auth/callback?state=s&error=access_denied", Some(&attempt)).await.0;
        memory.data().coming = Some(ExternalIdentity {
            subject: "1".into(),
            email: Some("bob@b.c".into()),
            name: String::new(),
            groups: vec!["dev".into()],
        });
        let (to, cookies) = open("/auth/callback?code=good&state=s", Some(&attempt)).await;
        assert!(cookies.iter().any(|c| c.name() == "bento_session"), "{next}");
        (refused, to)
    };

    let (refused, to) = back("%2Foauth%2Fconsent%3Frequest%3Dab12").await;
    assert_eq!(to, "/oauth/consent?request=ab12");
    assert_eq!(
        refused, "/login?problem=cancelled&next=%2Foauth%2Fconsent%3Frequest%3Dab12",
        "tried again, still there"
    );
    // Another site, however it is written, is never where the browser goes.
    for other in ["https%3A%2F%2Fevil.b.c%2F", "%2F%2Fevil.b.c", "%2F%5Cevil.b.c", "evil"] {
        assert_eq!(back(other).await, ("/login?problem=cancelled".to_owned(), "/".to_owned()), "{other}");
    }
}

#[actix_web::test]
async fn a_provider_signs_in_the_desktop_app_through_the_browser() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let typed = json!({
        "name": "K", "issuer": "https://id.b.c", "client_id": "b", "client_secret": "h", "role": "member",
        "link_by_email": true,
    });
    let made = ann.json(Method::POST, "/api/v1/admin/identity-providers", typed).await.1;
    let start = format!("/auth/start/{}", made["providers"][0]["id"].as_str().unwrap());
    let open = async |uri: &str, cookie: Option<&Cookie<'static>>| {
        let mut request = TestRequest::with_uri(uri);
        if let Some(cookie) = cookie {
            request = request.cookie_0_18(cookie.clone());
        }
        let response = app.call(request.to_request()).await.unwrap();
        let to = response.headers().get("location").unwrap().to_str().unwrap().to_owned();
        let cookies: Vec<Cookie<'static>> = response.response().cookies_0_18().map(|c| c.into_owned()).collect();
        (to, cookies)
    };
    let challenge = crate::auth::sha256("mine");

    // Half of it, or anything but a port and a hash, starts nothing.
    let long = format!("{challenge}@evil.b.c");
    for bad in ["port=4000".to_owned(), format!("challenge={challenge}"), format!("port=0&challenge={challenge}")]
        .into_iter()
        .chain([format!("port=4000&challenge={long}"), "port=4000&challenge=short".to_owned()])
    {
        assert_eq!(open(&format!("{start}?{bad}"), None).await.0, "/login?problem=failed", "{bad}");
    }

    let (to, cookies) = open(&format!("{start}?port=4000&challenge={challenge}"), None).await;
    assert_eq!(to, "https://id.b.c/authorize", "the provider sees nothing of it");
    let attempt = cookies[0].clone();
    let refused = open("/auth/callback?state=s&error=access_denied", Some(&attempt)).await.0;
    assert_eq!(refused, format!("http://127.0.0.1:4000/?problem=cancelled&state={challenge}"));

    let come_back = async || {
        memory.data().coming = Some(ExternalIdentity {
            subject: "1".into(),
            email: Some("bob@b.c".into()),
            name: String::new(),
            groups: vec!["dev".into()],
        });
        let (to, cookies) = open("/auth/callback?code=good&state=s", Some(&attempt)).await;
        assert!(cookies.iter().all(|c| c.name() != "bento_session"), "the browser is not signed in");
        let code = to.strip_prefix("http://127.0.0.1:4000/?code=").unwrap().split_once('&').unwrap();
        assert_eq!(code.1, format!("state={challenge}"));
        code.0.to_owned()
    };
    let trade = async |code: &str, secret: &str| {
        let request = TestRequest::post().uri("/api/v1/session/code");
        app.call(request.set_json(json!({ "code": code, "secret": secret })).to_request()).await.unwrap()
    };
    let code = come_back().await;
    assert_eq!(trade(&code, "stolen").await.status(), 401);
    assert_eq!(trade(&code, "mine").await.status(), 401, "one try");
    let code = come_back().await;
    let opened = trade(&code, "mine").await;
    assert_eq!(opened.status(), 200);
    let session = opened.response().cookies_0_18().find(|c| c.name() == "bento_session").unwrap().into_owned();
    let bob = Client { app: &app, cookie: session };
    assert_eq!(bob.send(TestRequest::with_uri("/api/v1/me")).await.1["email"], "bob@b.c");
    assert_eq!(trade(&code, "mine").await.status(), 401, "used");
}

#[actix_web::test]
async fn a_provider_asks_before_it_takes_an_account() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let typed = json!({
        "name": "K", "issuer": "https://id.b.c", "client_id": "b", "client_secret": "h", "role": "member",
        "link_by_email": true,
    });
    let made = ann.json(Method::POST, "/api/v1/admin/identity-providers", typed).await.1;
    let start = format!("/auth/start/{}", made["providers"][0]["id"].as_str().unwrap());
    let bob = memory.data().users.iter().find(|(u, _)| u.email == "bob@b.c").unwrap().0.id;
    memory.data().unproven.push(bob);

    let send = async |request: TestRequest, cookie: Option<&Cookie<'static>>| {
        let request = cookie.into_iter().fold(request, |request, cookie| request.cookie_0_18(cookie.clone()));
        let response = app.call(request.to_request()).await.unwrap();
        let status = response.status().as_u16();
        let to = response.headers().get("location").map(|to| to.to_str().unwrap().to_owned()).unwrap_or_default();
        let cookies: Vec<Cookie<'static>> = response.response().cookies_0_18().map(|c| c.into_owned()).collect();
        let body: Value = serde_json::from_slice(&read_body(response).await).unwrap_or(Value::Null);
        (status, to, cookies, body)
    };
    // Comes back from the provider, and gives the cookie of what waits.
    let come_back = async |query: &str, email: &str| {
        let attempt = send(TestRequest::with_uri(&format!("{start}?{query}")), None).await.2[0].clone();
        let subject = email.to_owned();
        memory.data().coming = Some(ExternalIdentity {
            subject,
            email: Some(email.into()),
            name: String::new(),
            groups: vec!["dev".into()],
        });
        let (_, to, cookies, _) = send(TestRequest::with_uri("/auth/callback?code=good&state=s"), Some(&attempt)).await;
        assert_eq!(to, "/link-account");
        assert!(cookies.iter().all(|c| c.name() != "bento_session"), "not signed in yet");
        let link = cookies.into_iter().find(|c| c.name() == "bento_link").unwrap();
        assert!(link.http_only().unwrap() && link.same_site() == Some(actix_web::cookie_0_18::SameSite::Strict));
        link
    };
    let path = "/api/v1/session/link";
    let answer = |body: Value| TestRequest::post().uri(path).set_json(body);
    let signed_in = |cookies: &[Cookie<'static>]| cookies.iter().any(|c| c.name() == "bento_session");

    // Without the cookie of the browser that came back, there is nothing to agree to.
    let link = come_back("next=%2Finbox", "bob@b.c").await;
    assert_eq!(send(TestRequest::with_uri(path), None).await.0, 404);
    assert_eq!(send(answer(json!({})), None).await.0, 404);
    let asked = send(TestRequest::with_uri(path), Some(&link)).await.3;
    assert_eq!(asked, json!({ "provider": "K", "email": "bob@b.c", "asks_password": false }));
    let (status, _, cookies, left) = send(TestRequest::delete().uri(path), Some(&link)).await;
    assert_eq!((status, &left["url"]), (200, &json!("/login?problem=cancelled&next=%2Finbox")));
    assert!(!signed_in(&cookies) && memory.data().links.is_empty(), "nothing changed");
    assert_eq!(send(answer(json!({})), Some(&link)).await.0, 404, "it is over");

    let link = come_back("next=%2Finbox", "bob@b.c").await;
    let (status, _, cookies, done) = send(answer(json!({})), Some(&link)).await;
    assert_eq!((status, &done["url"], signed_in(&cookies)), (200, &json!("/inbox"), true));
    let member = Granted { admin: false, roles: [("umami".to_owned(), bento_domain::Role::Member)].into() };
    assert_eq!(memory.data().granted, member, "the groups wait with the sign-in");
    assert_eq!(memory.data().links.len(), 1);

    // An instance admin gives their password, in the desktop app too.
    let challenge = crate::auth::sha256("mine");
    let link = come_back(&format!("port=4000&challenge={challenge}"), "ann@b.c").await;
    assert_eq!(send(TestRequest::with_uri(path), Some(&link)).await.3["asks_password"], true);
    // With their second factor too: a provider does not go round it.
    let (_, codes) = security::turn_on(&ann).await;
    let wrong = [
        (json!({}), 401),
        (json!({ "password": "wrong", "code": codes[0] }), 401),
        (json!({ "password": "right" }), 428),
        (json!({ "password": "right", "code": "nope" }), 401),
    ];
    for (wrong, status) in wrong {
        assert_eq!(send(answer(wrong.clone()), Some(&link)).await.0, status, "{wrong}");
    }
    assert_eq!(memory.data().links.len(), 1);
    let (status, _, cookies, done) = send(answer(json!({ "password": "right", "code": codes[0] })), Some(&link)).await;
    assert_eq!((status, signed_in(&cookies)), (200, false), "the session is the app's");
    assert!(done["url"].as_str().unwrap().starts_with("http://127.0.0.1:4000/?code="));
    assert_eq!(memory.data().links.len(), 2);
}

/// The status and what is said, for a request with this key.
async fn with_key<S, B>(app: &S, token: &str, request: TestRequest) -> (u16, Value)
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let request = request.insert_header(("Authorization", format!("Bearer {token}")));
    let response = app.call(request.to_request()).await.unwrap();
    let status = response.status().as_u16();
    (status, serde_json::from_slice(&read_body(response).await).unwrap_or(Value::Null))
}

#[actix_web::test]
async fn a_key_acts_as_its_member_in_its_workspace_only() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let make = async |url: &str| {
        let body = json!({ "name": "W", "url_key": url, "color": bento_api::rules::COLORS[0] });
        let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
        made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == url).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (one, two) = (make("one").await, make("two").await);
    let keys = format!("/api/v1/workspaces/{one}/api-keys");
    let create = async |scope: &str| {
        let (status, made) = ann.json(Method::POST, &keys, json!({ "name": " CI ", "scope": scope, "days": 30 })).await;
        assert_eq!((status, &made["key"]["name"], &made["key"]["expired"]), (200, &json!("CI"), &json!(false)));
        made["token"].as_str().unwrap().to_owned()
    };
    for days in [0, 366] {
        assert_eq!(ann.json(Method::POST, &keys, json!({ "name": "CI", "scope": "read", "days": days })).await.0, 422);
    }
    assert_eq!(ann.json(Method::POST, &keys, json!({ "name": " ", "scope": "read" })).await.0, 422);
    let (read, write) = (create("read").await, create("write").await);
    assert!(read.starts_with("bento_") && read.len() == 70);
    assert!(memory.data().keys.iter().all(|k| k.2 != read && !k.2.contains("bento_")), "only the hash is kept");
    let listed = ann.send(TestRequest::with_uri(&keys)).await.1;
    assert!(!listed.to_string().contains(&read) && listed.as_array().unwrap().len() == 2);

    // It reads who it is: nothing of the other workspace, nor of the instance.
    let me = with_key(&app, &read, TestRequest::with_uri("/api/v1/me")).await.1;
    assert_eq!((me["workspaces"].as_array().unwrap().len(), &me["current_workspace"]), (1, &json!(one)));
    assert_eq!((&me["is_admin"], &me["email"]), (&json!(false), &json!("ann@b.c")));

    let labels = |workspace: &str| format!("/api/v1/workspaces/{workspace}/labels");
    let bug = || TestRequest::post().set_json(json!({ "name": "Bug", "color": "#eb5757" }));
    assert_eq!(with_key(&app, &read, TestRequest::with_uri(&labels(&one))).await.0, 200);
    assert_eq!(with_key(&app, &read, bug().uri(&labels(&one))).await.0, 403);
    assert_eq!(with_key(&app, &write, bug().uri(&labels(&one))).await.0, 200);
    for token in [&read, &write] {
        assert_eq!(with_key(&app, token, TestRequest::with_uri(&labels(&two))).await.0, 404);
    }
    // No key makes another one, which could outlive it, nor invites.
    let more = TestRequest::post().uri(&keys).set_json(json!({ "name": "CI", "scope": "write" }));
    assert_eq!(with_key(&app, &write, more).await.0, 403);
    let invite = TestRequest::post().uri(&format!("/api/v1/workspaces/{one}/invitations"));
    let invite = invite.set_json(json!({ "email": "eve@b.c", "role": "admin" }));
    assert_eq!(with_key(&app, &write, invite).await.0, 403);

    // A wrong key is refused, even next to a good cookie. The header of a proxy is not a key.
    let next_to_cookie = |header: &str| {
        TestRequest::with_uri("/api/v1/me")
            .cookie_0_18(ann.cookie.clone())
            .insert_header(("Authorization", header.to_owned()))
    };
    for (header, status) in [("Bearer bento_wrong", 401), ("Basic YTpi", 200), ("Bearer of-a-proxy", 200)] {
        assert_eq!(app.call(next_to_cookie(header).to_request()).await.unwrap().status(), status, "{header}");
    }

    let id = listed[1]["id"].as_str().unwrap();
    let (status, left) = ann.send(TestRequest::delete().uri(&format!("{keys}/{id}"))).await;
    assert_eq!((status, left.as_array().unwrap().len()), (200, 1));
    assert_eq!(with_key(&app, &read, TestRequest::with_uri("/api/v1/me")).await.0, 401, "revoked");
}

#[actix_web::test]
async fn a_key_for_errors_only_reports_them() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let ws = format!("/api/v1/workspaces/{}", made["workspaces"][0]["id"].as_str().unwrap());
    let team = json!({ "name": "Ops", "key": "OPS", "private": false });
    let made = ann.json(Method::POST, &format!("{ws}/teams"), team).await.1;
    let team = made.as_array().unwrap().iter().find(|team| team["key"] == "OPS").unwrap()["id"].clone();
    let project = json!({ "name": "Workers", "color": "#5e6ad2", "teams": [team] });
    let (status, project) = ann.json(Method::POST, &format!("{ws}/projects"), project).await;
    assert_eq!(status, 200, "{project}");
    let to = json!({ "team": team, "project": project["id"] });
    let key = async |body: Value| ann.json(Method::POST, &format!("{ws}/api-keys"), body).await;
    for wrong in [json!({ "name": "sync", "scope": "errors" }), json!({ "name": "s", "scope": "read", "errors": to })] {
        assert_eq!(key(wrong).await.0, 422);
    }
    let nowhere = json!({ "team": team, "project": ProjectId::new() });
    assert_eq!(key(json!({ "name": "sync", "scope": "errors", "errors": nowhere })).await.0, 422);
    let (status, made) = key(json!({ "name": "sync", "scope": "errors", "errors": to })).await;
    assert_eq!((status, &made["key"]["scope"], &made["key"]["errors"]), (200, &json!("errors"), &to));
    let token = made["token"].as_str().unwrap();
    assert!(token.starts_with("bento_err_"));

    let report = async |token: &str, title: &str| {
        let body = json!({ "title": title, "description": "At `run`.\0" });
        with_key(&app, token, TestRequest::post().uri("/api/v1/errors").set_json(body)).await
    };
    let (status, first) = report(token, "Timeout\n").await;
    assert_eq!((status, &first["created"]), (200, &json!(true)));
    for _ in 0..limits::ERRORS.max {
        assert_eq!(report(token, "Timeout").await, (200, json!({ "issue": first["issue"], "created": false })));
    }
    let issue = ann.send(TestRequest::with_uri(&format!("{ws}/issues/{}", first["issue"].as_str().unwrap()))).await.1;
    assert_eq!((&issue["title"], &issue["description"]), (&json!("[sync] Timeout"), &json!("At `run`.")));
    assert_eq!(report(token, " ").await.0, 422);

    // Nothing else, and no other key reports.
    for uri in ["/api/v1/me", &format!("{ws}/labels"), &format!("{ws}/projects")] {
        assert_eq!(with_key(&app, token, TestRequest::with_uri(uri)).await.0, 401, "{uri}");
    }
    let write = key(json!({ "name": "CI", "scope": "write" })).await.1;
    assert_eq!(report(write["token"].as_str().unwrap(), "Timeout").await.0, 401);
    assert_eq!(report("bento_err_wrong", "Timeout").await.0, 401);

    for n in 1..limits::ERRORS.max {
        assert_eq!(report(token, &format!("Error {n}")).await.0, 200);
    }
    assert_eq!(report(token, "One more").await.0, 429);
}

#[actix_web::test]
async fn a_member_sees_and_revokes_their_keys_and_an_admin_everyones() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let (ann, bob) = (sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await);
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let keys = format!("/api/v1/workspaces/{}/api-keys", made["workspaces"][0]["id"].as_str().unwrap());
    assert_eq!(bob.send(TestRequest::with_uri(&keys)).await.0, 404);
    {
        let mut data = memory.data();
        let bob = data.users[1].0.id;
        data.workspaces[0].1.push((bob, Role::Member));
    }
    let create = async |who: &Client<'_, _>| {
        let made = who.json(Method::POST, &keys, json!({ "name": "CI", "scope": "read" })).await.1;
        made["key"]["id"].as_str().unwrap().to_owned()
    };
    let (anns, bobs) = (create(&ann).await, create(&bob).await);
    let count = async |who: &Client<'_, _>| who.send(TestRequest::with_uri(&keys)).await.1.as_array().unwrap().len();
    assert_eq!((count(&ann).await, count(&bob).await), (2, 1));
    let revoke = |id: &str| TestRequest::delete().uri(&format!("{keys}/{id}"));
    assert_eq!(bob.send(revoke(&anns)).await.0, 404);
    assert_eq!(ann.send(revoke(&bobs)).await.0, 200);
    assert_eq!((count(&ann).await, count(&bob).await), (1, 0));
}

/// Asks every route that needs no body, with a key that only reads.
#[actix_web::test]
async fn keys_go_where_the_document_says_and_nowhere_else() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let workspace = made["workspaces"][0]["id"].as_str().unwrap().to_owned();
    let made = json!({ "name": "CI", "scope": "read" });
    let made = ann.json(Method::POST, &format!("/api/v1/workspaces/{workspace}/api-keys"), made).await.1;
    let token = made["token"].as_str().unwrap();

    let doc = serde_json::to_value(crate::openapi::document()).unwrap();
    let mut asked = [vec![], vec![], vec![]];
    for (path, item) in doc["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            let ways = op["security"].as_array().unwrap();
            let by = |name: &str| ways.iter().any(|way| way.get(name).is_some());
            // Signing out asks nothing of who does it.
            if !by("session") || op.get("requestBody").is_some() || op["operationId"] == "sign_out" {
                continue;
            }
            let uri = path.replacen("/workspaces/{id}", &format!("/workspaces/{workspace}"), 1);
            let uri = uri.replace("{kind}", "blocks");
            let uri: Vec<_> = uri
                .split('/')
                .map(|part| if part.starts_with('{') { "0199a298-e62e-7b76-8fa3-bec16c03325a" } else { part })
                .collect();
            let request = TestRequest::with_uri(&uri.join("/")).method(method.to_uppercase().parse().unwrap());
            let (status, said) = with_key(&app, token, request).await;
            let said = said["message"].as_str().unwrap_or_default();
            if !by("api_key") {
                assert_eq!((status, said), (403, "An API key cannot do this."), "{method} {path}");
                asked[0].push(path);
            // The live connection writes in documents: a key that only reads cannot open it.
            } else if method == "get" && op["operationId"] != "follow" {
                assert!(status != 401 && status != 403, "{method} {path}: {status} {said}");
                asked[1].push(path);
            } else {
                assert_eq!((status, said), (403, "This API key only reads."), "{method} {path}");
                asked[2].push(path);
            }
        }
    }
    assert!(asked[0].len() >= 10 && asked[1].len() >= 15 && asked[2].len() >= 8, "{asked:?}");

    let made = json!({ "name": "Docs", "scope": "write" });
    let made = ann.json(Method::POST, &format!("/api/v1/workspaces/{workspace}/api-keys"), made).await.1;
    let live = TestRequest::with_uri(&format!("/api/v1/workspaces/{workspace}/live"));
    let (status, said) = with_key(&app, made["token"].as_str().unwrap(), live).await;
    assert_eq!(status, 400, "let in, then refused for not asking for a WebSocket: {said}");
}

#[actix_web::test]
async fn an_admin_makes_webhooks_whose_secret_is_sealed() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let (ann, bob) = (sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await);
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let one = made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == "one").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let hooks = format!("/api/v1/workspaces/{one}/webhooks");
    let create =
        async |url: &str, events: Value| ann.json(Method::POST, &hooks, json!({ "url": url, "events": events })).await;

    for url in ["http://169.254.169.254/latest", "http://localhost:3000/", "ftp://example.com/", "example.com"] {
        assert_eq!(create(url, json!([])).await.0, 422, "{url}");
    }
    assert_eq!(create("https://example.com/", json!(["issue"])).await.0, 422);
    let (status, made) = create(" https://example.com/hook ", json!(["issue.created", "issue.created"])).await;
    assert_eq!(status, 200);
    assert_eq!(
        (&made["webhook"]["url"], &made["webhook"]["events"]),
        (&json!("https://example.com/hook"), &json!(["issue.created"]))
    );
    let secret = made["secret"].as_str().unwrap();
    assert!(secret.starts_with("whsec_"));
    let sealed = memory.data().webhooks[0].2.clone();
    let seal = crate::webhooks::Seal::new(TEST_KEY).unwrap();
    assert_eq!(seal.open(&sealed).unwrap(), secret.as_bytes(), "kept sealed, not in clear");
    assert!(!sealed.windows(secret.len()).any(|w| w == secret.as_bytes()));

    let (status, list) = ann.send(TestRequest::with_uri(&hooks)).await;
    assert_eq!((status, list.as_array().unwrap().len()), (200, 1));
    assert!(list[0].get("secret").is_none(), "given once");
    let id = list[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(ann.send(TestRequest::with_uri(&format!("{hooks}/{id}/deliveries"))).await.0, 200);
    let other = WebhookId::new();
    assert_eq!(ann.send(TestRequest::with_uri(&format!("{hooks}/{other}/deliveries"))).await.0, 404);

    // A stranger, then a plain member, then a key: none of them.
    assert_eq!(bob.send(TestRequest::with_uri(&hooks)).await.0, 404);
    let bob_id = memory.data().users.iter().find(|(u, _)| u.email == "bob@b.c").unwrap().0.id;
    let workspace = WorkspaceId(one.parse().unwrap());
    memory.data().workspaces.iter_mut().find(|(w, _, _)| w.id == workspace).unwrap().1.push((bob_id, Role::Member));
    assert_eq!(bob.send(TestRequest::with_uri(&hooks)).await.0, 403);
    assert_eq!(bob.bytes(Method::DELETE, &format!("{hooks}/{id}"), b"").await.0, 403);
    let keys = format!("/api/v1/workspaces/{one}/api-keys");
    let token = ann.json(Method::POST, &keys, json!({ "name": "CI", "scope": "write" })).await.1["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(with_key(&app, &token, TestRequest::with_uri(&hooks)).await.0, 403);

    let (status, left) = ann.bytes(Method::DELETE, &format!("{hooks}/{id}"), b"").await;
    assert_eq!((status, left), (200, json!([])));
    assert_eq!(ann.bytes(Method::DELETE, &format!("{hooks}/{id}"), b"").await.0, 404);
}

#[actix_web::test]
async fn an_admin_makes_agents_that_act_with_their_own_key() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let (ann, bob) = (sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await);
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let one = made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == "one").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let agents = format!("/api/v1/workspaces/{one}/agents");
    let create = async |body: Value| ann.json(Method::POST, &agents, body).await;

    assert_eq!(create(json!({ "name": " ", "mode": "headless" })).await.0, 422);
    assert_eq!(create(json!({ "name": "R", "mode": "headless", "settings": { "runs_on": "linux" } })).await.0, 422);
    assert_eq!(create(json!({ "name": "R", "mode": "sometimes" })).await.0, 400);
    let settings = json!({ "runs_on": ["linux"], "pipeline": "review" });
    let (status, made) = create(json!({ "name": " Reviewer ", "mode": "headless", "settings": settings })).await;
    assert_eq!(status, 200);
    assert_eq!((&made["agent"]["name"], &made["agent"]["settings"]), (&json!("Reviewer"), &settings));
    let token = made["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("bento_"));
    let id = made["agent"]["id"].as_str().unwrap().to_owned();
    assert_eq!(create(json!({ "name": "reviewer", "mode": "interactive" })).await.0, 409);

    // Its key acts as it: no account, its workspace only, its content only.
    let me = with_key(&app, &token, TestRequest::with_uri("/api/v1/me")).await;
    assert_eq!((me.0, &me.1["id"], &me.1["name"], &me.1["email"]), (200, &json!(id), &json!("Reviewer"), &json!("")));
    assert_eq!((&me.1["current_workspace"], me.1["workspaces"].as_array().unwrap().len()), (&json!(one), 1));
    assert_eq!(&me.1["workspaces"][0]["member"], &json!(id));
    let teams = format!("/api/v1/workspaces/{one}/teams");
    assert_eq!(with_key(&app, &token, TestRequest::with_uri(&teams)).await.0, 200);
    let seen = with_key(&app, &token, TestRequest::with_uri(&agents)).await;
    assert_eq!((seen.0, &seen.1[0]["settings"], &seen.1[0]["may_start"]), (200, &json!({}), &json!(false)));

    let changed = json!({ "name": "Triage", "mode": "interactive" });
    let (status, agent) = ann.json(Method::PATCH, &format!("{agents}/{id}"), changed).await;
    assert_eq!(
        (status, &agent["name"], &agent["mode"], &agent["settings"]),
        (200, &json!("Triage"), &json!("interactive"), &json!({}))
    );
    let missing = MemberId::new();
    assert_eq!(
        ann.json(Method::PATCH, &format!("{agents}/{missing}"), json!({ "name": "X", "mode": "headless" })).await.0,
        404
    );

    // A new key: the old one stops.
    let (status, again) = ann.json(Method::POST, &format!("{agents}/{id}/key"), Value::Null).await;
    assert_eq!(status, 200);
    let fresh = again["token"].as_str().unwrap().to_owned();
    assert_eq!(with_key(&app, &token, TestRequest::with_uri("/api/v1/me")).await.0, 401);
    assert_eq!(with_key(&app, &fresh, TestRequest::with_uri("/api/v1/me")).await.0, 200);

    // A plain member does not manage them.
    let bob_id = memory.data().users.iter().find(|(u, _)| u.email == "bob@b.c").unwrap().0.id;
    let workspace = WorkspaceId(one.parse().unwrap());
    memory.data().workspaces.iter_mut().find(|(w, _, _)| w.id == workspace).unwrap().1.push((bob_id, Role::Member));
    assert_eq!(bob.send(TestRequest::with_uri(&agents)).await.0, 200, "they see them");
    assert_eq!(bob.bytes(Method::DELETE, &format!("{agents}/{id}"), b"").await.0, 403);

    let (status, left) = ann.bytes(Method::DELETE, &format!("{agents}/{id}"), b"").await;
    assert_eq!((status, left), (200, json!([])));
    assert_eq!(with_key(&app, &fresh, TestRequest::with_uri("/api/v1/me")).await.0, 401);
    assert_eq!(ann.bytes(Method::DELETE, &format!("{agents}/{id}"), b"").await.0, 404);
}

#[actix_web::test]
async fn people_launch_agents_on_an_issue_and_cancel_them() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let (ann, bob) = (sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await);
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let one = made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == "one").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ws = format!("/api/v1/workspaces/{one}");
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let issue = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "T" })).await.1;
    let issue = issue["identifier"].as_str().unwrap().to_owned();
    let agent =
        ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "Reviewer", "mode": "headless" })).await;
    let (agent, token) =
        (agent.1["agent"]["id"].as_str().unwrap().to_owned(), agent.1["token"].as_str().unwrap().to_owned());
    let sessions = format!("{ws}/issues/{issue}/agent-sessions");
    let launch = async |body: Value| ann.json(Method::POST, &sessions, body).await;

    assert_eq!(launch(json!({ "agent": "nope" })).await.0, 422);
    assert_eq!(launch(json!({ "agent": MemberId::new().to_string() })).await.0, 422);
    assert_eq!(launch(json!({ "agent": agent, "runs_on": ["two words"] })).await.0, 422);
    let (status, list) = launch(json!({ "agent": agent, "runs_on": [" gpu "] })).await;
    assert_eq!((status, &list[0]["status"], &list[0]["runs_on"]), (200, &json!("pending"), &json!(["gpu"])));
    assert_eq!(launch(json!({ "agent": agent })).await.0, 409, "one open per agent");
    let session = list[0]["id"].as_str().unwrap().to_owned();

    // The agent's key reads them; someone outside the workspace does not.
    let read = with_key(&app, &token, TestRequest::with_uri(&sessions)).await;
    assert_eq!((read.0, read.1.as_array().unwrap().len()), (200, 1));
    assert_eq!(bob.send(TestRequest::with_uri(&sessions)).await.0, 404);

    let cancel = format!("{sessions}/{session}/cancel");
    let (status, list) = ann.json(Method::POST, &cancel, Value::Null).await;
    assert_eq!((status, &list[0]["status"]), (200, &json!("canceled")));
    assert!(list[0]["ended_at"].is_string());
    assert_eq!(ann.json(Method::POST, &cancel, Value::Null).await.0, 409);
    let other = bento_domain::AgentSessionId::new();
    assert_eq!(ann.json(Method::POST, &format!("{sessions}/{other}/cancel"), Value::Null).await.0, 404);
    assert_eq!(memory.data().runs.len(), 1);
}

#[actix_web::test]
async fn members_let_make_agents_manage_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let one = made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == "one").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ws = format!("/api/v1/workspaces/{one}");
    memory.add_user("cy@b.c", false);
    let mut ids = Vec::new();
    for email in ["bob@b.c", "cy@b.c"] {
        let user = memory.credentials(email).await.unwrap().unwrap().user;
        let mut data = memory.data();
        data.workspaces.iter_mut().find(|(w, _, _)| w.id.to_string() == one).unwrap().1.push((user, Role::Member));
        ids.push(user.to_string());
    }
    let (bob, cy) = (sign_in_as(&app, "bob@b.c").await, sign_in_as(&app, "cy@b.c").await);
    let agents = format!("{ws}/agents");
    let make = json!({ "name": "Bob's", "mode": "headless", "settings": { "pipeline": "mine" } });

    assert_eq!(bob.json(Method::POST, &agents, make.clone()).await.0, 403, "not let yet");
    let permissions = format!("{ws}/members/{}/permissions", ids[0]);
    assert_eq!(bob.json(Method::PUT, &permissions, json!({ "create_agents": true })).await.0, 403, "admins only");
    let (status, people) = ann.json(Method::PUT, &permissions, json!({ "create_agents": true })).await;
    let bob_row = people.as_array().unwrap().iter().find(|m| m["id"] == json!(ids[0])).unwrap();
    assert_eq!((status, &bob_row["create_agents"]), (200, &json!(true)));

    let (status, made) = bob.json(Method::POST, &agents, make).await;
    assert_eq!(status, 200, "{made}");
    let agent = &made["agent"];
    let id = agent["id"].as_str().unwrap().to_owned();
    assert_eq!((&agent["owner"], &agent["grants"], &agent["may_start"]), (&json!(ids[0]), &json!([]), &json!(true)));
    let seen = cy.send(TestRequest::with_uri(&agents)).await.1;
    assert_eq!((&seen[0]["may_start"], &seen[0]["settings"]), (&json!(false), &json!({})), "not cy's");

    // Its owner manages it as an admin does; cy, neither, does not.
    let one_agent = format!("{agents}/{id}");
    let changed = json!({ "name": "Bob's", "mode": "headless", "on_owner_leave": "deactivate" });
    assert_eq!(cy.json(Method::PATCH, &one_agent, changed.clone()).await.0, 403);
    let (status, agent) = bob.json(Method::PATCH, &one_agent, changed).await;
    assert_eq!((status, &agent["on_owner_leave"]), (200, &json!("deactivate")));
    let grants = format!("{one_agent}/grants");
    assert_eq!(cy.json(Method::POST, &grants, json!({})).await.0, 403);
    let both = json!({ "member": ids[1], "team": ids[1] });
    assert_eq!(bob.json(Method::POST, &grants, both).await.0, 422);
    let (status, agent) = bob.json(Method::POST, &grants, json!({ "member": ids[1] })).await;
    assert_eq!((status, &agent["grants"]), (200, &json!([{ "member": ids[1] }])));
    assert_eq!(cy.send(TestRequest::with_uri(&agents)).await.1[0]["may_start"], json!(true));
    let taken = bob.bytes(Method::DELETE, &format!("{grants}?member={}", ids[1]), b"").await;
    assert_eq!(taken.0, 200);
    assert_eq!(cy.send(TestRequest::with_uri(&agents)).await.1[0]["may_start"], json!(false));
    let (status, agent) = bob.json(Method::POST, &grants, json!({})).await;
    assert_eq!((status, &agent["grants"]), (200, &json!([{}])), "the whole workspace");
    assert_eq!(cy.json(Method::POST, &format!("{one_agent}/key"), Value::Null).await.0, 403);
    assert_eq!(bob.json(Method::POST, &format!("{one_agent}/key"), Value::Null).await.0, 200);
    // Once the rules that merge believe it, its key is no longer his to take (ADR-0040).
    memory.data().merge_ruling.forge = one_agent.rsplit('/').next().and_then(|id| id.parse().ok()).map(MemberId);
    assert_eq!(bob.json(Method::POST, &format!("{one_agent}/key"), Value::Null).await.0, 403);
    memory.data().merge_ruling.forge = None;

    // Taken back, the permission leaves bob's agent his; he makes no other.
    ann.json(Method::PUT, &permissions, json!({ "create_agents": false })).await;
    let again = json!({ "name": "Another", "mode": "headless" });
    assert_eq!(bob.json(Method::POST, &agents, again).await.0, 403);
    assert_eq!(ann.bytes(Method::DELETE, &one_agent, b"").await.0, 200, "an admin manages it too");
}

#[actix_web::test]
async fn only_its_owner_and_the_admins_cancel_a_session() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let one = made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == "one").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ws = format!("/api/v1/workspaces/{one}");
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let issue = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "T" })).await.1;
    let sessions = format!("{ws}/issues/{}/agent-sessions", issue["identifier"].as_str().unwrap());
    let agent = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "headless" })).await;
    let agent = agent.1["agent"]["id"].as_str().unwrap().to_owned();
    // Bob, Cy and Dan are plain members of the team. Ann's agent is no one else's to start until she grants it.
    let workspace = WorkspaceId(uuid::Uuid::parse_str(&one).unwrap());
    let agent_id = MemberId(uuid::Uuid::parse_str(&agent).unwrap());
    let grant =
        async |on| memory.grant_agent(workspace, agent_id, agent_id, bento_domain::Grantee::Workspace, on).await;
    memory.add_user("cy@b.c", false);
    memory.add_user("dan@b.c", false);
    let mut ids = Vec::new();
    for email in ["bob@b.c", "cy@b.c", "dan@b.c"] {
        let user = memory.credentials(email).await.unwrap().unwrap().user;
        let member = MemberId(uuid::Uuid::parse_str(&user.to_string()).unwrap());
        let mut data = memory.data();
        data.workspaces.iter_mut().find(|(w, _, _)| w.id.to_string() == one).unwrap().1.push((user, Role::Member));
        data.teams.iter_mut().find(|t| t.1.to_string() == team).unwrap().3.push(member);
        ids.push(member.to_string());
    }
    let [bob, cy, dan] =
        [sign_in_as(&app, "bob@b.c").await, sign_in_as(&app, "cy@b.c").await, sign_in_as(&app, "dan@b.c").await];
    let cy_id = ids[1].clone();
    let may_start = async || bob.send(TestRequest::with_uri(&format!("{ws}/agents"))).await.1[0]["may_start"].clone();
    assert_eq!(may_start().await, json!(false));
    let refused = bob.json(Method::POST, &sessions, json!({ "agent": agent })).await;
    assert_eq!(refused.0, 403, "{}", refused.1);
    grant(true).await.unwrap();
    assert_eq!(may_start().await, json!(true));
    let key = ann.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "CI", "scope": "read" })).await.1;
    let key = key["token"].as_str().unwrap().to_owned();
    let launch = async || {
        let list = bob.json(Method::POST, &sessions, json!({ "agent": agent })).await.1;
        let cancel = format!("{sessions}/{}/cancel", list[0]["id"].as_str().unwrap());
        bob.json(
            Method::POST,
            &format!("{sessions}/{}/invited", list[0]["id"].as_str().unwrap()),
            json!({ "member": cy_id }),
        )
        .await;
        cancel
    };

    // Bob started it: Cy, invited to answer, does not cancel it, nor Dan, nor an admin's key that only reads.
    let cancel = launch().await;
    let (status, said) = cy.json(Method::POST, &cancel, Value::Null).await;
    assert_eq!((status, &said["message"]), (403, &json!("Only the owner of this session, or an admin, cancels it.")));
    assert_eq!(dan.json(Method::POST, &cancel, Value::Null).await.0, 403);
    assert_eq!(with_key(&app, &key, TestRequest::post().uri(&cancel)).await.0, 403);
    // An admin does.
    let (status, list) = ann.json(Method::POST, &cancel, Value::Null).await;
    assert_eq!((status, &list[0]["status"]), (200, &json!("canceled")));
    // Its owner does.
    let cancel = launch().await;
    let (status, list) = bob.json(Method::POST, &cancel, Value::Null).await;
    assert_eq!((status, &list[0]["status"]), (200, &json!("canceled")));
}

#[actix_web::test]
async fn a_registered_runner_runs_its_sessions_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let one = made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == "one").unwrap()["id"].clone();
    let one = one.as_str().unwrap().to_owned();
    let ws = format!("/api/v1/workspaces/{one}");
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let issue = async |title: &str| {
        let made = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": title })).await.1;
        made["identifier"].as_str().unwrap().to_owned()
    };
    let (first, secret) = (issue("Fix it").await, issue("Secret").await);
    let made = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "interactive" })).await.1;
    let (agent, agent_key) =
        (made["agent"]["id"].as_str().unwrap().to_owned(), made["token"].as_str().unwrap().to_owned());
    // The agent is in the team, or it could not write there.
    let member = MemberId(uuid::Uuid::parse_str(&agent).unwrap());
    memory.data().teams.iter_mut().find(|t| t.1.to_string() == team).unwrap().3.push(member);

    let registered = format!("{ws}/registered-runners");
    let details = json!({ "name": "gpu-box", "labels": ["gpu", "gpu"], "agents": [agent] });
    let by_key = TestRequest::post().uri(&registered).set_json(&details);
    assert_eq!(with_key(&app, &agent_key, by_key).await.0, 403, "a person only");
    assert_eq!(ann.json(Method::POST, &registered, json!({ "name": "two words" })).await.0, 422);
    let (status, made) = ann.json(Method::POST, &registered, details.clone()).await;
    assert_eq!((status, &made["runner"]["labels"]), (200, &json!(["gpu"])), "{made}");
    let (id, token) = (made["runner"]["id"].as_str().unwrap().to_owned(), made["token"].as_str().unwrap().to_owned());
    assert!(token.starts_with("bento_run_"));
    assert_eq!(ann.json(Method::POST, &registered, details).await.0, 409, "a name once");
    let call = async |method: Method, path: &str, body: Value| {
        with_key(&app, &token, TestRequest::default().method(method).uri(path).set_json(body)).await
    };

    // Its key opens nothing but its sessions.
    let (status, me) = call(Method::GET, "/api/v1/runner", Value::Null).await;
    assert_eq!((status, &me["name"], &me["agents"][0]["name"]), (200, &json!("gpu-box"), &json!("R")));
    assert_eq!((&me["workspace"], &me["workspace_name"]), (&json!(one), &json!("W")));
    for path in ["/api/v1/me", &format!("{ws}/issues/{secret}"), &format!("{ws}/agents"), &registered] {
        assert_eq!(call(Method::GET, path, Value::Null).await.0, 403, "{path}");
    }
    let nowhere = format!("/api/v1/workspaces/{}/agent-sessions", uuid::Uuid::new_v4());
    assert_eq!(call(Method::GET, &nowhere, Value::Null).await.0, 404);

    // It takes what its registered labels cover, whatever it says of itself; the agent's key takes no more.
    let launch = async |issue: &str, on: &str| {
        let sent = json!({ "agent": agent, "runs_on": [on] });
        ann.json(Method::POST, &format!("{ws}/issues/{issue}/agent-sessions"), sent).await
    };
    launch(&secret, "vault").await;
    let (sessions, claim) = (format!("{ws}/agent-sessions"), format!("{ws}/agent-sessions/claim"));
    assert_eq!(call(Method::GET, &sessions, Value::Null).await.1, json!([]));
    let liar = json!({ "name": "vault", "labels": ["vault"], "wait": 0 });
    assert_eq!(call(Method::POST, &claim, liar.clone()).await.0, 204);
    let with_agent = with_key(&app, &agent_key, TestRequest::post().uri(&claim).set_json(liar)).await;
    assert_eq!(with_agent.0, 403, "{}", with_agent.1);
    launch(&first, "gpu").await;
    let listed = call(Method::GET, &sessions, Value::Null).await.1;
    assert_eq!((listed.as_array().unwrap().len(), &listed[0]["issue"]["title"]), (1, &json!("Fix it")));
    let (status, taken) = call(Method::POST, &claim, json!({ "wait": 0 })).await;
    assert_eq!((status, &taken["session"]["runner"]), (200, &json!("gpu-box")), "{taken}");
    let names = &taken["names"];
    assert_eq!((&names["agent"], &names["url_key"], &names["project"]), (&json!("R"), &json!("one"), &Value::Null));
    assert!(names["started_by"].is_string() && taken["suggest_from"].is_null(), "{taken}");

    // It reports on it, reads its issue and comments on it, as the agent.
    let session = format!("{sessions}/{}", taken["session"]["id"].as_str().unwrap());
    let held = format!("?claim={}", taken["claim"].as_str().unwrap());
    assert_eq!(call(Method::POST, &format!("{session}/heartbeat{held}"), Value::Null).await.0, 200);
    let (status, read) = call(Method::GET, &format!("{session}/issue{held}"), Value::Null).await;
    assert_eq!((status, &read["title"]), (200, &json!("Fix it")), "{read}");
    let comments = format!("{session}/comments");
    let (status, said) = call(Method::POST, &format!("{comments}{held}"), json!({ "body": "On it" })).await;
    assert_eq!((status, &said["author"]), (200, &json!(agent)), "{said}");
    let old = format!("{comments}?claim={}", uuid::Uuid::new_v4());
    assert_eq!(call(Method::POST, &old, json!({ "body": "Late" })).await.0, 409, "another claim's");
    let with_agent = TestRequest::with_uri(&format!("{session}/issue{held}"));
    assert_eq!(with_key(&app, &agent_key, with_agent).await.0, 403, "it reads issues itself");
    let end = json!({ "status": "succeeded" });
    assert_eq!(call(Method::POST, &format!("{session}/finish{held}"), end).await.0, 200);
    let late = call(Method::POST, &format!("{comments}{held}"), json!({ "body": "More" })).await;
    assert_eq!(late.0, 409, "ended: {}", late.1);

    // A session that suggests: the names it may give come with the claim, and it answers with its own key.
    let ai = json!({ "mode": "agent", "agent": agent });
    assert_eq!(ann.json(Method::PUT, &format!("{ws}/ai"), ai).await.0, 200);
    let suggestion = format!("{ws}/issues/{first}/suggestion");
    let answer = json!({ "summary": "Fix it.", "priority": "low" });
    assert_eq!(call(Method::PUT, &suggestion, answer.clone()).await.0, 404, "none asked");
    assert_eq!(ann.bytes(Method::POST, &suggestion, b"").await.0, 200);
    assert_eq!(call(Method::PUT, &suggestion, answer.clone()).await.0, 404, "not taken yet");
    let (status, taken) = call(Method::POST, &claim, json!({ "wait": 0 })).await;
    assert_eq!((status, &taken["session"]["suggest"]), (200, &json!(true)), "{taken}");
    assert_eq!(taken["suggest_from"]["open_issues"][0]["title"], "Secret", "{taken}");
    assert!(taken["suggest_from"]["people"].is_array() && taken["suggest_from"].get("issue").is_none());
    let other = format!("{ws}/issues/{secret}/suggestion");
    assert_eq!(call(Method::PUT, &other, answer.clone()).await.0, 404, "only the issue of its session");
    let (status, ready) = call(Method::PUT, &suggestion, answer).await;
    assert_eq!((status, &ready["status"], &ready["priority"]), (200, &json!("ready"), &json!("low")), "{ready}");

    // Removed, its key stops at once.
    assert_eq!(ann.bytes(Method::DELETE, &format!("{registered}/{id}"), b"").await.0, 200);
    assert_eq!(call(Method::GET, &sessions, Value::Null).await.0, 401);
}

#[actix_web::test]
async fn a_runner_takes_a_session_with_the_agents_key_and_reports_on_it() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let one = made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == "one").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ws = format!("/api/v1/workspaces/{one}");
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let issue = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "Fix it" })).await.1;
    let issue = issue["identifier"].as_str().unwrap().to_owned();
    let settings = json!({ "runs_on": ["gpu"], "model": "x" });
    let made = json!({ "name": "R", "mode": "headless", "settings": settings });
    let agent = ann.json(Method::POST, &format!("{ws}/agents"), made).await.1;
    let (agent, token) =
        (agent["agent"]["id"].as_str().unwrap().to_owned(), agent["token"].as_str().unwrap().to_owned());
    let call = async |method: Method, path: &str, body: Value| {
        with_key(&app, &token, TestRequest::default().method(method).uri(&format!("{ws}{path}")).set_json(body)).await
    };
    let claim = "/agent-sessions/claim";

    // A person does not run sessions; a runner without the label gets nothing.
    assert_eq!(ann.json(Method::POST, &format!("{ws}{claim}"), json!({ "name": "me" })).await.0, 403);
    assert_eq!(call(Method::POST, claim, json!({ "name": "two words" })).await.0, 422);
    ann.json(
        Method::POST,
        &format!("{ws}/issues/{issue}/agent-sessions"),
        json!({ "agent": agent, "runs_on": ["gpu"] }),
    )
    .await;
    assert_eq!(call(Method::POST, claim, json!({ "name": "laptop", "wait": 0 })).await.0, 204);

    // What an interactive runner shows a person: the agent's pending sessions, with their issues.
    let pending = format!("{ws}/agent-sessions?status=pending");
    assert_eq!(ann.send(TestRequest::with_uri(&pending)).await.0, 403, "an agent's key only");
    let (status, listed) = with_key(&app, &token, TestRequest::with_uri(&pending)).await;
    assert_eq!((status, &listed[0]["issue"]["identifier"]), (200, &json!(issue)));
    assert_eq!((&listed[0]["session"]["runs_on"], &listed[0]["issue"]["title"]), (&json!(["gpu"]), &json!("Fix it")));
    let picked = listed[0]["session"]["id"].as_str().unwrap().to_owned();
    // An interactive runner says it is there without claiming, to be listed online while a person picks.
    let here = json!({ "name": "big", "labels": ["gpu"] });
    assert_eq!(ann.json(Method::POST, &format!("{ws}/runners/presence"), here.clone()).await.0, 403);
    assert_eq!(call(Method::POST, "/runners/presence", json!({ "name": "two words" })).await.0, 422);
    assert_eq!(call(Method::POST, "/runners/presence", here).await.0, 204);
    assert_eq!(with_key(&app, &token, TestRequest::with_uri(&format!("{ws}/agent-sessions?status=nope"))).await.0, 400);
    let pick = json!({ "name": "big", "labels": ["gpu"], "session": picked, "wait": 0 });
    let (status, taken) = call(Method::POST, claim, pick).await;
    assert_eq!((status, &taken["issue"]["title"], &taken["settings"]["model"]), (200, &json!("Fix it"), &json!("x")));
    let got = &taken["session"];
    assert_eq!(
        (&got["status"], &got["runner"], &taken["lease_seconds"]),
        (&json!("running"), &json!("big"), &json!(60))
    );
    let session = got["id"].as_str().unwrap().to_owned();
    let at = format!("/agent-sessions/{session}");
    let q = format!("?claim={}", taken["claim"].as_str().unwrap());
    assert!(with_key(&app, &token, TestRequest::with_uri(&pending)).await.1.as_array().unwrap().is_empty());
    let running = with_key(&app, &token, TestRequest::with_uri(&format!("{ws}/agent-sessions"))).await.1;
    assert_eq!(running[0]["session"]["status"], "running");

    // Only the claim that took it reports on it.
    assert_eq!(call(Method::POST, &format!("{at}/heartbeat"), Value::Null).await.0, 400, "no claim");
    let stale = format!("?claim={}", uuid::Uuid::new_v4());
    assert_eq!(call(Method::POST, &format!("{at}/heartbeat{stale}"), Value::Null).await.0, 409);
    let one = json!({ "steps": [{ "kind": "message" }] });
    assert_eq!(call(Method::POST, &format!("{at}/steps{stale}"), one).await.0, 409);

    assert_eq!(call(Method::POST, &format!("{at}/heartbeat{q}"), Value::Null).await.1["status"], "running");
    let steps = json!({
        "steps": [{ "kind": "message", "text": "Reading" }, { "kind": "tool", "tool": "grep" }],
        "usage": { "input_tokens": 10, "cost_micros": 5 },
    });
    assert_eq!(call(Method::POST, &format!("{at}/steps{q}"), steps).await.0, 200);
    assert_eq!(
        call(Method::POST, &format!("{at}/steps{q}"), json!({ "steps": [{ "kind": "Bad Kind" }] })).await.0,
        422
    );
    assert_eq!(call(Method::POST, &format!("{at}/steps{q}"), json!({ "steps": [] })).await.0, 422);
    let waiting =
        json!({ "status": "waiting", "waiting_for": "Approve the plan", "external_url": "https://h.example/s/1" });
    assert_eq!(call(Method::PATCH, &format!("{at}{q}"), waiting).await.1["status"], "waiting");

    // Who started it answers from Bento, among its choices; the runner gets it with its next call, and takes it up.
    let choices = json!({ "status": "waiting", "choices": ["Approve", "Reject"] });
    assert_eq!(call(Method::PATCH, &format!("{at}{q}"), choices).await.0, 200);
    let answer = format!("/issues/{issue}/agent-sessions/{session}/answer");
    assert_eq!(call(Method::POST, &answer, json!({ "answer": "Approve" })).await.0, 403, "not who started it");
    let say = async |text: &str| ann.json(Method::POST, &format!("{ws}{answer}"), json!({ "answer": text })).await;
    assert_eq!(say("Maybe").await.0, 422, "not one of its choices");
    assert_eq!(say(" ").await.0, 422);
    // Its owner or an admin lets others answer it: a member of the team, a guest only once in it (ADR-0015).
    memory.add_user("gus@b.c", false);
    let [bob, gus] = [sign_in_as(&app, "bob@b.c").await, sign_in_as(&app, "gus@b.c").await];
    let mut ids = Vec::new();
    for (email, role) in [("bob@b.c", Role::Member), ("gus@b.c", Role::Guest)] {
        let user = memory.credentials(email).await.unwrap().unwrap().user;
        memory
            .data()
            .workspaces
            .iter_mut()
            .find(|(w, _, _)| ws.ends_with(&w.id.to_string()))
            .unwrap()
            .1
            .push((user, role));
        ids.push(user.to_string());
    }
    let join = |who: &str| {
        let mut data = memory.data();
        data.teams
            .iter_mut()
            .find(|t| t.1.to_string() == team)
            .unwrap()
            .3
            .push(MemberId(uuid::Uuid::parse_str(who).unwrap()));
    };
    join(&ids[0]);
    let invited = format!("{ws}/issues/{issue}/agent-sessions/{session}/invited");
    let bob_says = async || bob.json(Method::POST, &format!("{ws}{answer}"), json!({ "answer": "Approve" })).await.0;
    assert_eq!(bob_says().await, 403, "not invited");
    assert_eq!(bob.json(Method::POST, &invited, json!({ "member": ids[0] })).await.0, 403, "not its owner");
    assert_eq!(ann.json(Method::POST, &invited, json!({ "member": "nope" })).await.0, 422);
    assert_eq!(ann.json(Method::POST, &invited, json!({ "member": ids[1] })).await.0, 422, "a guest out of the team");
    join(&ids[1]);
    let (status, listed) = ann.json(Method::POST, &invited, json!({ "member": ids[1] })).await;
    assert_eq!((status, &listed[0]["invited"]), (200, &json!([ids[1]])));
    ann.json(Method::POST, &invited, json!({ "member": ids[0] })).await;
    let gone = ann.bytes(Method::DELETE, &format!("{invited}/{}", ids[0]), b"").await;
    assert_eq!((gone.0, &gone.1[0]["invited"]), (200, &json!([ids[1]])));
    assert_eq!(bob_says().await, 403, "no longer invited");
    // With no owner (its creator left the team), only the admins invite.
    memory.data().runs.iter_mut().for_each(|(_, s)| s.owner = None);
    assert_eq!(gus.json(Method::POST, &invited, json!({ "member": ids[0] })).await.0, 403);
    let (status, listed) = gus.json(Method::POST, &format!("{ws}{answer}"), json!({ "answer": "Approve" })).await;
    assert_eq!(
        (status, &listed[0]["answer"], &listed[0]["choices"]),
        (200, &json!("Approve"), &json!(["Approve", "Reject"]))
    );
    assert_eq!(say("Reject").await.0, 409, "answered already");
    assert_eq!(call(Method::POST, &format!("{at}/heartbeat{q}"), Value::Null).await.1["answer"], "Approve");
    let taken_up = call(Method::PATCH, &format!("{at}{q}"), json!({ "status": "running" })).await.1;
    assert_eq!((&taken_up["status"], &taken_up["answer"]), (&json!("running"), &Value::Null));
    assert_eq!(say("Approve").await.0, 409, "not waiting");
    assert_eq!(
        call(Method::PATCH, &format!("{at}{q}"), json!({ "status": "succeeded" })).await.0,
        422,
        "finish ends it"
    );
    assert_eq!(call(Method::PATCH, &format!("{at}{q}"), json!({ "external_url": "ftp://x" })).await.0, 422);

    let end = json!({
        "status": "succeeded", "summary": "Fixed", "branch": "fix/it", "pull_request": "https://g.example/pr/1",
        "usage": { "output_tokens": 3 },
    });
    assert_eq!(call(Method::POST, &format!("{at}/finish{q}"), end.clone()).await.1["status"], "succeeded");
    assert_eq!(call(Method::POST, &format!("{at}/finish{q}"), end).await.0, 409);
    let open = with_key(&app, &token, TestRequest::with_uri(&format!("{ws}/agent-sessions"))).await.1;
    assert_eq!(open, json!([]), "the open ones only");
    let ended = format!("{ws}/agent-sessions?status=succeeded");
    assert_eq!(with_key(&app, &token, TestRequest::with_uri(&ended)).await.1[0]["session"]["id"], json!(session));
    assert_eq!(call(Method::POST, &format!("{at}/steps{q}"), json!({ "steps": [{ "kind": "message" }] })).await.0, 409);
    let other = bento_domain::AgentSessionId::new();
    assert_eq!(call(Method::POST, &format!("/agent-sessions/{other}/heartbeat{q}"), Value::Null).await.0, 404);

    let list = ann.send(TestRequest::with_uri(&format!("{ws}/issues/{issue}/agent-sessions"))).await.1;
    let done = &list[0];
    assert_eq!(
        (&done["summary"], &done["input_tokens"], &done["output_tokens"]),
        (&json!("Fixed"), &json!(10), &json!(3))
    );
    assert_eq!((&done["cost_micros"], &done["external_url"]), (&json!(5), &json!("https://h.example/s/1")));
    let log = format!("{ws}/issues/{issue}/agent-sessions/{session}/log");
    let invited = Event {
        id: EventId::new(),
        occurred_at: Utc::now(),
        name: "agent_session.invited".into(),
        actor: None,
        subject: EventSubject { kind: "agent_session".into(), id: session.parse().unwrap() },
        payload: json!({}),
    };
    memory.data().events.push(invited.clone());
    let (status, read) = ann.send(TestRequest::with_uri(&log)).await;
    assert_eq!(status, 200);
    assert!(
        !read["entries"].as_array().unwrap().iter().any(|e| e["id"] == json!(invited.id.to_string())),
        "not a step"
    );
    let unknown = format!("{ws}/issues/{issue}/agent-sessions/{other}/log");
    assert_eq!(ann.send(TestRequest::with_uri(&unknown)).await.0, 404);
    let runners = ann.send(TestRequest::with_uri(&format!("{ws}/runners"))).await.1;
    let mut names: Vec<&str> = runners.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(names, ["big", "laptop"]);
    let online = ann.send(TestRequest::with_uri(&format!("{ws}/runners?online=true"))).await.1;
    assert_eq!((online.as_array().unwrap().len(), &online[0]["name"]), (1, &json!("big")));
    let offline = ann.send(TestRequest::with_uri(&format!("{ws}/runners?online=false"))).await.1;
    assert_eq!(offline[0]["name"], "laptop");
    assert_eq!(ann.send(TestRequest::with_uri(&format!("{log}?after={other}&before={other}"))).await.0, 422);
    assert_eq!(memory.data().runners.len(), 2);
}

mod attention;
mod budgets;
mod criteria;
mod drafts;
mod evidence;
mod exports;
mod extensions;
mod first_steps;
mod github;
mod issue_templates;
mod links;
mod mcp;
mod mcp_documents;
mod mcp_links;
mod mcp_session;
mod mcp_steer;
mod mcp_work;
mod merge_rules;
mod oauth;
mod open_sessions;
mod project_updates;
mod pull_requests;
mod reviews;
mod rounds;
mod search;
mod states;
mod why;

/// Checks the schedule only: what it holds, and firing, are tested with the database.
/// Enough for the routes: who may ask, answer and dismiss. The rules of the store are tested with the database.
#[async_trait]
impl SuggestionStore for Memory {
    async fn ai(&self, workspace: WorkspaceId) -> Result<bento_domain::WorkspaceAi> {
        Ok(self.data().ai.get(&workspace).cloned().unwrap_or_default())
    }
    async fn set_ai(&self, workspace: WorkspaceId, _: MemberId, ai: &bento_domain::WorkspaceAi) -> Result<()> {
        let mut data = self.data();
        let kept = data.ai.get(&workspace).and_then(|old| old.llm_key.clone());
        data.ai.insert(workspace, bento_domain::WorkspaceAi { llm_key: ai.llm_key.clone().or(kept), ..ai.clone() });
        Ok(())
    }
    async fn suggestion(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Option<bento_domain::Suggestion>> {
        let data = self.data();
        Ok(data.suggestions.iter().find(|(w, s)| *w == workspace && s.issue == issue).map(|(_, s)| s.clone()))
    }
    async fn ask_suggestion(
        &self,
        workspace: WorkspaceId,
        by: Option<MemberId>,
        issue: IssueId,
    ) -> Result<bento_domain::Suggestion> {
        let mut data = self.data();
        let ai = data.ai.get(&workspace).cloned().unwrap_or_default();
        if ai.mode == bento_domain::AiMode::Off {
            return Err(StoreError::Invalid("off".into()));
        }
        let session = (ai.mode == bento_domain::AiMode::Agent).then(bento_domain::AgentSessionId::new);
        if let (Some(id), Some(agent)) = (session, ai.agent) {
            data.runs.push((
                workspace,
                bento_domain::AgentSession {
                    id,
                    issue,
                    agent,
                    started_by: by,
                    owner: by,
                    invited: Vec::new(),
                    suggest: true,
                    status: bento_domain::SessionStatus::Pending,
                    runs_on: Vec::new(),
                    instructions: None,
                    from_branch: None,
                    follows: None,
                    runner: None,
                    external_url: None,
                    input_tokens: 0,
                    output_tokens: 0,
                    cost_micros: 0,
                    summary: None,
                    branch: None,
                    pull_request: None,
                    waiting_for: None,
                    choices: vec![],
                    answer: None,
                    lease_until: None,
                    created_at: DateTime::UNIX_EPOCH,
                    updated_at: DateTime::UNIX_EPOCH,
                    ended_at: None,
                    evidence: vec![],
                    decisions: vec![],
                },
            ));
        }
        let asked = bento_domain::Suggestion {
            issue,
            status: bento_domain::SuggestionStatus::Pending,
            via: ai.mode,
            session,
            asked_by: by,
            asked_at: DateTime::UNIX_EPOCH,
            answer: bento_domain::SuggestionAnswer::default(),
            error: None,
        };
        data.suggestions.retain(|(_, s)| s.issue != issue);
        data.suggestions.push((workspace, asked.clone()));
        Ok(asked)
    }
    async fn answer_suggestion(
        &self,
        workspace: WorkspaceId,
        _: Option<MemberId>,
        issue: IssueId,
        answer: std::result::Result<&bento_domain::SuggestionAnswer, &str>,
    ) -> Result<()> {
        let mut data = self.data();
        let (_, found) = data
            .suggestions
            .iter_mut()
            .find(|(w, s)| *w == workspace && s.issue == issue && s.status == bento_domain::SuggestionStatus::Pending)
            .ok_or(StoreError::NotFound)?;
        match answer {
            Ok(answer) => (found.status, found.answer) = (bento_domain::SuggestionStatus::Ready, answer.clone()),
            Err(why) => (found.status, found.error) = (bento_domain::SuggestionStatus::Failed, Some(why.into())),
        }
        Ok(())
    }
    async fn dismiss_suggestion(&self, workspace: WorkspaceId, _: MemberId, issue: IssueId) -> Result<()> {
        self.data().suggestions.retain(|(w, s)| !(*w == workspace && s.issue == issue));
        Ok(())
    }
    async fn take_due_suggestions(&self, _: u16, _: u16) -> Result<Vec<bento_domain::DueSuggestion>> {
        Ok(Vec::new())
    }
    async fn retry_suggestion(&self, _: WorkspaceId, _: IssueId, _: &str, _: i16) -> Result<()> {
        Ok(())
    }
}

#[async_trait]
impl RecurringTaskStore for Memory {
    async fn recurring_tasks(&self, workspace: WorkspaceId, team: TeamId) -> Result<Vec<bento_domain::RecurringTask>> {
        let data = self.data();
        Ok(data.recurring.iter().filter(|t| t.workspace == workspace && t.team == team).cloned().collect())
    }
    async fn task_subscription(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        id: bento_domain::RecurringTaskId,
    ) -> Result<Option<bool>> {
        let task = self.recurring_task(workspace, id).await?;
        let every = self.data().every_occurrence.contains(&(id, member));
        Ok(task.details.subscribers.contains(&member).then_some(every))
    }
    async fn subscribe_task(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        id: bento_domain::RecurringTaskId,
        occurrences: Option<bool>,
    ) -> Result<()> {
        let mut data = self.data();
        let task =
            data.recurring.iter_mut().find(|t| t.workspace == workspace && t.id == id).ok_or(StoreError::NotFound)?;
        task.details.subscribers.retain(|m| *m != member);
        task.details.subscribers.extend(occurrences.map(|_| member));
        data.every_occurrence.retain(|follow| *follow != (id, member));
        if occurrences == Some(true) {
            data.every_occurrence.push((id, member));
        }
        Ok(())
    }
    async fn recurring_task(
        &self,
        workspace: WorkspaceId,
        id: bento_domain::RecurringTaskId,
    ) -> Result<bento_domain::RecurringTask> {
        let data = self.data();
        data.recurring.iter().find(|t| t.workspace == workspace && t.id == id).cloned().ok_or(StoreError::NotFound)
    }
    async fn create_recurring_task(
        &self,
        workspace: WorkspaceId,
        (by, _): (MemberId, bool),
        team: TeamId,
        details: &bento_domain::RecurringTaskDetails,
        now: DateTime<Utc>,
    ) -> Result<bento_domain::RecurringTaskId> {
        let next_run_at = if details.paused { None } else { Some(details.schedule.next_after(now).unwrap()) };
        let id = bento_domain::RecurringTaskId::new();
        let task = bento_domain::RecurringTask {
            id,
            workspace,
            team,
            details: details.clone(),
            next_run_at,
            created_by: by,
            created_at: now,
        };
        self.data().recurring.push(task);
        Ok(id)
    }
    async fn change_recurring_task(
        &self,
        workspace: WorkspaceId,
        _: (Option<MemberId>, bool),
        id: bento_domain::RecurringTaskId,
        details: &bento_domain::RecurringTaskDetails,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let mut data = self.data();
        let task =
            data.recurring.iter_mut().find(|t| t.workspace == workspace && t.id == id).ok_or(StoreError::NotFound)?;
        task.next_run_at = if details.paused { None } else { Some(details.schedule.next_after(now).unwrap()) };
        task.details = details.clone();
        Ok(())
    }
    async fn delete_recurring_task(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        id: bento_domain::RecurringTaskId,
    ) -> Result<()> {
        let mut data = self.data();
        let before = data.recurring.len();
        data.recurring.retain(|t| !(t.workspace == workspace && t.id == id));
        if data.recurring.len() == before { Err(StoreError::NotFound) } else { Ok(()) }
    }
    async fn take_due(&self, _: u16, _: u16) -> Result<Vec<bento_domain::RecurringTask>> {
        Ok(Vec::new())
    }
    /// "Creates" the issues already tagged with the task, and logs it.
    async fn fire(
        &self,
        workspace: WorkspaceId,
        by: Option<MemberId>,
        id: bento_domain::RecurringTaskId,
        trigger: bento_domain::Trigger,
    ) -> Result<bento_domain::Fired> {
        let mut data = self.data();
        let tagged: Vec<_> = data
            .issues
            .iter()
            .filter(|(ws, issue, _)| *ws == workspace && issue.recurring_task == Some(id))
            .map(|(_, issue, _)| (issue.project.map_or(uuid::Uuid::nil(), |p| p.0), issue.id))
            .collect();
        let created: Vec<_> =
            tagged.iter().map(|(project, issue)| json!({ "project": project, "issue": issue })).collect();
        data.events.push(Event {
            id: EventId::new(),
            occurred_at: Utc::now(),
            name: "recurring_task.fired".into(),
            actor: by,
            subject: EventSubject { kind: "recurring_task".into(), id: id.0 },
            payload: json!({ "trigger": trigger.as_str(), "created": created, "skipped": [] }),
        });
        Ok(bento_domain::Fired { created: tagged.iter().map(|(_, issue)| *issue).collect(), skipped: Vec::new() })
    }
}

#[actix_web::test]
async fn recurring_tasks_are_read_by_the_team_and_changed_by_its_members() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let workspace = me["current_workspace"].as_str().unwrap().to_owned();
    let ws = format!("/api/v1/workspaces/{workspace}");
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let team = teams[0]["id"].as_str().unwrap().to_owned();
    let path = format!("{ws}/teams/{team}/recurring-tasks");
    let new = |cron: &str, time_zone: &str| {
        json!({
            "name": " Deps ",
            "template": { "title": "Bump the dependencies", "priority": "low" },
            "schedule": { "cron": cron, "time_zone": time_zone },
        })
    };

    // A cron or a zone that is not one says which.
    for (cron, zone, word) in
        [("0 9 * *", "UTC", "cron"), ("0 0 9 * * 1", "UTC", "cron"), ("0 9 * * 1", "Paris", "time zone")]
    {
        let (status, said) = ann.json(Method::POST, &path, new(cron, zone)).await;
        assert_eq!(status, 422, "{cron} {zone}");
        assert!(said["message"].as_str().unwrap().contains(word), "{said}");
    }
    assert_eq!(ann.json(Method::POST, &path, json!({ "name": "x" })).await.0, 400, "fields are missing");
    let mut client_set = new("0 9 * * 1", "UTC");
    client_set["template"]["recurring_task"] = json!("0199a298-e62e-7b76-8fa3-bec16c03325a");
    assert_eq!(ann.json(Method::POST, &path, client_set).await.0, 400);

    let (status, made) = ann.json(Method::POST, &path, new("0 9 * * 1", "Europe/Paris")).await;
    assert_eq!((status, &made["name"], &made["paused"]), (200, &json!("Deps"), &json!(false)));
    let runs = made["next_runs"].as_array().unwrap();
    assert_eq!((runs.len(), &runs[0]), (5, &made["next_run_at"]));
    assert!(runs.iter().all(|run| run.as_str().unwrap().ends_with(":00:00.000Z")), "{runs:?}");
    assert_eq!(made["subscribers"], json!([memory.data().recurring[0].created_by.to_string()]), "who made it");
    let task = format!("{path}/{}", made["id"].as_str().unwrap());
    assert_eq!(ann.json(Method::GET, &path, Value::Null).await.1.as_array().unwrap().len(), 1);

    // Paused: no runs. Resumed: from now.
    let (status, paused) = ann.json(Method::PATCH, &task, json!({ "paused": true })).await;
    assert_eq!((status, &paused["next_run_at"], &paused["next_runs"]), (200, &Value::Null, &json!([])));
    let (_, resumed) = ann.json(Method::PATCH, &task, json!({ "paused": false, "name": "Weekly deps" })).await;
    assert_eq!((&resumed["next_run_at"], &resumed["name"]), (&made["next_run_at"], &json!("Weekly deps")));
    let bad = json!({ "schedule": { "cron": "every monday", "time_zone": "UTC" } });
    assert_eq!(ann.json(Method::PATCH, &task, bad).await.0, 422);

    // Each follower picks for themselves: its auto-closes only, or its every issue too; a save of the task keeps it.
    let follow = format!("{task}/subscription");
    let read = async || ann.send(TestRequest::with_uri(&follow)).await.1;
    assert_eq!(read().await, json!({ "subscribed": true, "occurrences": false }));
    let (status, every) = ann.json(Method::PUT, &follow, json!({ "occurrences": true })).await;
    assert_eq!((status, every), (200, json!({ "subscribed": true, "occurrences": true })));
    ann.json(Method::PATCH, &task, json!({ "name": "Weekly deps" })).await;
    assert_eq!(read().await["occurrences"], true);
    assert_eq!(ann.bytes(Method::DELETE, &follow, b"").await.1, json!({ "subscribed": false, "occurrences": false }));
    assert_eq!(ann.json(Method::GET, &task, Value::Null).await.1["subscribers"], json!([]));
    let elsewhere =
        format!("{ws}/teams/{}/recurring-tasks/{}/subscription", uuid::Uuid::now_v7(), made["id"].as_str().unwrap());
    assert_eq!(ann.send(TestRequest::with_uri(&elsewhere)).await.0, 404);

    // A key that reads reads; one that writes writes.
    let keys = format!("{ws}/api-keys");
    let token = async |scope: &str| {
        let made = ann.json(Method::POST, &keys, json!({ "name": "CI", "scope": scope })).await.1;
        made["token"].as_str().unwrap().to_owned()
    };
    let (read, write) = (token("read").await, token("write").await);
    assert_eq!(with_key(&app, &read, TestRequest::with_uri(&task)).await.0, 200);
    let pause = || TestRequest::patch().uri(&task).set_json(json!({ "paused": true }));
    assert_eq!(with_key(&app, &read, pause()).await.0, 403);
    assert_eq!(with_key(&app, &write, pause()).await.0, 200);

    // Run now: by who may change it, not with a key that reads.
    let (status, issue) =
        ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "Bump" })).await;
    assert_eq!(status, 200);
    let task_id = bento_domain::RecurringTaskId(made["id"].as_str().unwrap().parse().unwrap());
    memory.data().issues.iter_mut().for_each(|(_, i, _)| i.recurring_task = Some(task_id));
    let run = format!("{task}/run");
    assert_eq!(with_key(&app, &read, TestRequest::post().uri(&run)).await.0, 403);
    let (status, ran) = ann.send(TestRequest::post().uri(&run)).await;
    assert_eq!((status, &ran["trigger"], &ran["skipped"]), (200, &json!("run_now"), &json!([])));
    assert_eq!(ran["created"][0]["identifier"], issue["identifier"]);
    assert_eq!(ran["created"][0]["title"], json!("Bump"));
    // The history: runs only, newest first, the issues named.
    let subject = EventSubject { kind: "recurring_task".into(), id: task_id.0 };
    let gone = IssueId::new();
    for (name, payload) in [
        ("recurring_task.changed", json!({})),
        (
            "recurring_task.fired",
            json!({ "trigger": "schedule", "created": [],
            "skipped": [{ "project": uuid::Uuid::nil(), "reason": "open", "issue": gone }] }),
        ),
    ] {
        let event = Event {
            id: EventId::new(),
            occurred_at: Utc::now(),
            name: name.into(),
            actor: None,
            subject: subject.clone(),
            payload,
        };
        memory.data().events.push(event);
    }
    let (status, runs) = with_key(&app, &read, TestRequest::with_uri(&format!("{task}/runs"))).await;
    assert_eq!(status, 200);
    let runs = runs.as_array().unwrap();
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!((&runs[0]["trigger"], &runs[0]["by"]), (&json!("schedule"), &Value::Null));
    assert_eq!(
        runs[0]["skipped"][0],
        json!({ "project": uuid::Uuid::nil(), "issue": gone, "identifier": null, "title": null })
    );
    assert_eq!((&runs[1]["trigger"], &runs[1]["created"][0]["identifier"]), (&json!("run_now"), &issue["identifier"]));

    // The runs to come of a schedule, before it is saved.
    let next = format!("{path}/next-runs?cron=0%209%20*%20*%201&time_zone=Europe%2FParis");
    let (status, runs) = ann.json(Method::GET, &next, Value::Null).await;
    assert_eq!((status, runs.as_array().map(Vec::len)), (200, Some(5)));
    let (status, said) =
        ann.json(Method::GET, &format!("{path}/next-runs?cron=0%209&time_zone=UTC"), Value::Null).await;
    assert_eq!(status, 422);
    assert!(said["message"].as_str().unwrap().contains("cron"), "{said}");

    // Out of the team: read, not changed.
    memory.data().teams.iter_mut().for_each(|t| t.3.clear());
    let ws_id = WorkspaceId(workspace.parse().unwrap());
    memory
        .data()
        .workspaces
        .iter_mut()
        .filter(|w| w.0.id == ws_id)
        .for_each(|w| w.1.iter_mut().for_each(|m| m.1 = Role::Member));
    assert_eq!(ann.json(Method::GET, &task, Value::Null).await.0, 200);
    assert_eq!(ann.json(Method::PATCH, &task, json!({ "paused": false })).await.0, 403);
    assert_eq!(ann.send(TestRequest::delete().uri(&task)).await.0, 403);
    assert_eq!(ann.send(TestRequest::post().uri(&format!("{task}/run"))).await.0, 403);
    memory
        .data()
        .workspaces
        .iter_mut()
        .filter(|w| w.0.id == ws_id)
        .for_each(|w| w.1.iter_mut().for_each(|m| m.1 = Role::Owner));
    let (status, left) = ann.send(TestRequest::delete().uri(&task)).await;
    assert_eq!((status, left), (200, json!([])));
    assert_eq!(ann.json(Method::GET, &task, Value::Null).await.0, 404);
}

#[actix_web::test]
async fn issue_lists_keep_those_of_one_recurring_task_or_of_any() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let issues = format!("{ws}/teams/{}/issues", teams[0]["id"].as_str().unwrap());
    for title in ["Deps", "Audit", "By hand"] {
        ann.json(Method::POST, &issues, json!({ "title": title })).await;
    }
    let (deps, audit) = (bento_domain::RecurringTaskId::new(), bento_domain::RecurringTaskId::new());
    for (row, task) in memory.data().issues.iter_mut().zip([deps, audit]) {
        row.1.recurring_task = Some(task);
    }
    let titles = async |query: &str| {
        let (status, page) = ann.json(Method::GET, &format!("{issues}{query}"), Value::Null).await;
        assert_eq!(status, 200, "{query}: {page}");
        let mut titles: Vec<String> =
            page["issues"].as_array().unwrap().iter().map(|i| i["title"].as_str().unwrap().to_owned()).collect();
        titles.sort();
        titles
    };
    assert_eq!(titles("").await.len(), 3);
    assert_eq!(titles(&format!("?recurring_task={deps}")).await, ["Deps"]);
    assert_eq!(titles("?recurring_task=any").await, ["Audit", "Deps"]);
    let (status, _) = ann.json(Method::GET, &format!("{issues}?recurring_task=some"), Value::Null).await;
    assert_eq!(status, 400);
}

#[actix_web::test]
async fn initiatives_group_projects_and_docs_of_a_project_stay_with_whoever_sees_it() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    let (_, teams) = ann.json(Method::POST, &format!("{ws}/teams"), hidden).await;
    let team = |n: usize| teams[n]["id"].as_str().unwrap().to_owned();

    let initiatives = format!("{ws}/initiatives");
    assert_eq!(ann.json(Method::POST, &initiatives, json!({ "name": "" })).await.0, 422);
    assert_eq!(ann.json(Method::POST, &initiatives, json!({ "name": "V1", "owner": "nope" })).await.0, 422);
    let new = json!({ "name": "Launch v1", "status": "active", "description": "Ship it", "target_date": "2027-06-30" });
    let (status, goal) = ann.json(Method::POST, &initiatives, new).await;
    assert_eq!((status, &goal["status"], &goal["description"]), (200, &json!("active"), &json!("Ship it")));
    let goal_id = goal["id"].as_str().unwrap().to_owned();

    let projects = format!("{ws}/projects");
    let (status, open) = ann
        .json(Method::POST, &projects, json!({ "name": "Billing", "teams": [team(0)], "initiative": goal_id }))
        .await;
    assert_eq!((status, &open["initiative"]), (200, &json!(goal_id)));
    let (_, secret) =
        ann.json(Method::POST, &projects, json!({ "name": "Secret", "teams": [team(1)], "initiative": goal_id })).await;
    let lost = json!({ "name": "Lost", "teams": [team(0)], "initiative": "nope" });
    assert_eq!(ann.json(Method::POST, &projects, lost).await.0, 422, "not an id");
    let (_, read) = ann.send(TestRequest::with_uri(&format!("{initiatives}/{goal_id}"))).await;
    assert_eq!(read["projects"].as_array().unwrap().len(), 2);

    let docs = format!("{ws}/docs");
    let both = json!({ "title": "Both", "project": open["id"], "initiative": goal_id });
    assert_eq!(ann.json(Method::POST, &docs, both).await.0, 422, "one parent at most");
    let (status, spec) =
        ann.json(Method::POST, &docs, json!({ "title": "Spec", "project": secret["id"], "content": "# Spec" })).await;
    assert_eq!((status, &spec["content"], &spec["project"]), (200, &json!("# Spec"), &secret["id"]));
    let (_, plan) = ann.json(Method::POST, &docs, json!({ "title": "Plan", "initiative": goal_id })).await;
    let (_, handbook) = ann.json(Method::POST, &docs, json!({ "title": "Handbook" })).await;
    let plan_path = format!("{docs}/{}", plan["id"].as_str().unwrap());
    let (status, moved) = ann.json(Method::PATCH, &plan_path, json!({ "project": open["id"] })).await;
    assert_eq!((status, &moved["project"], &moved["initiative"]), (200, &open["id"], &Value::Null), "moved over");

    // Bob, a member out of the hidden team, sees the initiative, but only the projects and docs he sees.
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let (_, read) = bob.send(TestRequest::with_uri(&format!("{initiatives}/{goal_id}"))).await;
    assert_eq!(read["projects"], json!([open["id"]]));
    let (_, seen) = bob.send(TestRequest::with_uri(&docs)).await;
    let titles: Vec<&Value> = seen.as_array().unwrap().iter().map(|d| &d["title"]).collect();
    assert_eq!(titles, [&json!("Handbook"), &json!("Plan")]);
    let spec_path = format!("{docs}/{}", spec["id"].as_str().unwrap());
    assert_eq!(bob.send(TestRequest::with_uri(&spec_path)).await.0, 404);
    let take = json!({ "project": secret["id"] });
    let handbook_path = format!("{docs}/{}", handbook["id"].as_str().unwrap());
    assert_eq!(bob.json(Method::PATCH, &handbook_path, take).await.0, 422, "not into a project he does not see");
    let (status, renamed) = bob.json(Method::PATCH, &handbook_path, json!({ "title": "Guide" })).await;
    assert_eq!((status, &renamed["title"]), (200, &json!("Guide")));

    memory.data().workspaces[0].1.retain(|(user, _)| *user != bob_id);
    memory.data().workspaces[0].1.push((bob_id, Role::Guest));
    assert_eq!(bob.json(Method::PATCH, &handbook_path, json!({ "title": "Mine" })).await.0, 403);
    assert_eq!(bob.json(Method::POST, &initiatives, json!({ "name": "Mine" })).await.0, 403);

    let (status, _) = ann.send(TestRequest::delete().uri(&format!("{initiatives}/{goal_id}"))).await;
    assert_eq!(status, 204);
    let (_, read) = ann.send(TestRequest::with_uri(&format!("{projects}/{}", open["id"].as_str().unwrap()))).await;
    assert_eq!(read["initiative"], Value::Null, "the project stays, in no initiative");
    assert_eq!(ann.send(TestRequest::delete().uri(&handbook_path)).await.0, 204);
}
