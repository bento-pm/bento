//! What the application needs from the outside. One method is one business operation and one
//! transaction: an adapter never shows its transactions (ADR-0004).

use std::collections::HashMap;
use std::error::Error;
use std::pin::Pin;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, NaiveDate, Utc};
use futures_core::Stream;

use crate::{
    Agent, AgentDetails, AgentSession, AgentSessionId, Allowed, ApiKey, ApiKeyId, Attachment, AttachmentId,
    AttentionItem, AuthRequest, Budget, BudgetUse, Changes, Comment, CommentId, Credentials, Criterion, CriterionId,
    Cycle, CycleId, CycleSettings, Delivery, Description, Device, Doc, DocChange, DocId, DocParent, DocumentId,
    DueDelivery, DueSuggestion, EmailNotifications, ErrorTarget, Event, EventId, Export, ExportId, Extension,
    ExtensionId, ExternalIdentity, ExternalLink, ExternalRef, Fired, FirstSteps, Forge, Found, GitHubApp,
    GitHubComment, GitHubIssue, GitHubSync, GitHubSyncProblem, Granted, Grantee, Health, Held, IdentityProvider,
    IdentityProviderDetails, IdentityProviderId, Initiative, InitiativeChange, InitiativeDetails, InitiativeId,
    Invitation, InvitationId, InvitationPreview, Issue, IssueChange, IssueFilter, IssueId, IssueRef, IssueTemplate,
    IssueTemplateId, KeyBearer, Label, LabelDetails, LabelGroup, LabelGroupId, LabelId, LinkAsks, LinkCommits, Mailing,
    Manifest, Member, MemberId, MergeCandidate, MergeRule, MergeRuleDetails, MergeRuleId, MergeRuleSaid, MergeRuling,
    Milestone, MilestoneChange, MilestoneId, NamedTemplate, NewAgent, NewApiKey, NewGitHubSync, NewInvitation,
    NewIssue, NewReview, NewState, NewTokens, NewWebhook, Notice, Notification, NotificationId, OAuthClient,
    OAuthGrant, OAuthGrantId, OpenSession, Outcome, PendingLink, Presence, Project, ProjectChange, ProjectDetails,
    ProjectId, ProjectUpdate, ProjectUpdateId, Proof, PullRequestStates, PurgedIssues, RecurringTask,
    RecurringTaskDetails, RecurringTaskId, RegisteredRunner, Relation, ReportedError, Review, Role, Runner,
    RunnerDetails, RunnerId, RunnerSign, SavedView, SavedViewDetails, SavedViewId, Scopes, Search, SentBack,
    SessionEnd, SessionFilter, SessionId, SessionOrder, SessionReport, SessionStatus, SignInAttempt, SignedIn,
    StateChange, Step, StoredImage, Suggestion, SuggestionAnswer, Team, TeamDetails, TeamFlow, TeamId, TeamPerson,
    Trigger, TwoFactor, Usage, User, UserId, Webhook, WebhookDeliveryId, WebhookId, Within, Worked, WorkflowState,
    WorkflowStateId, Workspace, WorkspaceAi, WorkspaceDetails, WorkspaceId,
};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("not found")]
    NotFound,
    #[error("already taken: {0}")]
    Conflict(String),
    #[error("rejected: {0}")]
    Invalid(String),
    #[error("storage failed")]
    Backend(#[source] Box<dyn Error + Send + Sync>),
}

impl StoreError {
    pub fn backend(e: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        Self::Backend(e.into())
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[async_trait]
pub trait AccountStore: Send + Sync {
    async fn has_users(&self) -> Result<bool>;
    /// The instance admin and a first workspace, so a fresh install lands on a usable app.
    async fn create_first_admin(&self, email: &str, password_hash: &str) -> Result<()>;
    /// The instance admin made first, by hand before by a group.
    async fn first_admin(&self) -> Result<Option<UserId>>;
    /// `None` too for an account that may not sign in with a password.
    async fn credentials(&self, email: &str) -> Result<Option<Credentials>>;
    async fn open_session(
        &self,
        token_hash: &str,
        user: UserId,
        device: &Device,
        expires_at: DateTime<Utc>,
    ) -> Result<()>;
    /// Whose session this is, which counts as a use of it.
    async fn session_user(&self, token_hash: &str) -> Result<Option<User>>;
    /// Every server hears of each session closed, here and below: its live connections end.
    async fn close_session(&self, token_hash: &str) -> Result<()>;
    /// The sessions of `user` that are not over, the one of `current` first, then the last used.
    async fn open_sessions(&self, user: UserId, current: &str) -> Result<Vec<OpenSession>>;
    /// `NotFound` too when it is someone else's.
    async fn close_open_session(&self, user: UserId, id: SessionId) -> Result<()>;
    /// Keeps only the one of `current`.
    async fn close_other_sessions(&self, user: UserId, current: &str) -> Result<()>;
    /// Keeps, for 30 minutes, a link to choose a new password, in place of the ones asked before. Returns the name of
    /// the account. `None`, and nothing kept, when no account that may sign in with a password has this email.
    async fn ask_reset(&self, email: &str, token_hash: &str) -> Result<Option<(String, Option<String>)>>;
    /// The email of the account a link is for. `None` too when it was used or is too old.
    async fn reset_email(&self, token_hash: &str) -> Result<Option<String>>;
    /// Sets the password and closes every session of the account: the link works once. `NotFound`: unknown, used or
    /// too old.
    async fn reset_password(&self, token_hash: &str, password_hash: &str) -> Result<UserId>;
    /// Sets the password and closes the other sessions of the account than `current`. Links that wait, to choose a
    /// password or confirm an email, work no more.
    async fn change_password(&self, user: UserId, password_hash: &str, current: &str) -> Result<()>;
    async fn two_factor(&self, user: UserId) -> Result<Option<TwoFactor>>;
    /// Keeps a secret, sealed, until a first code turns it on. `Conflict`: it is on already.
    async fn start_two_factor(&self, user: UserId, secret: &[u8]) -> Result<()>;
    /// Turns it on, with the code of `step`. `NotFound`: nothing was started, or it is on already.
    async fn enable_two_factor(&self, user: UserId, step: i64, recovery_hashes: &[String]) -> Result<()>;
    /// Takes the code of `step`. `false`: it, or a later one, was used already.
    async fn use_step(&self, user: UserId, step: i64) -> Result<bool>;
    /// Takes a recovery code. `false`: not one of theirs, or used already.
    async fn use_recovery(&self, user: UserId, hash: &str) -> Result<bool>;
    async fn remove_two_factor(&self, user: UserId) -> Result<()>;
    /// Keeps, for an hour, a link to take a new email, in place of an earlier one. `false`: an account has this email, so
    /// the link is not to be sent.
    async fn ask_email_change(&self, user: UserId, email: &str, token_hash: &str) -> Result<bool>;
    /// The email that waits for its link to be opened.
    async fn pending_email(&self, user: UserId) -> Result<Option<String>>;
    /// Gives `user` the email of a link of theirs. `NotFound`: unknown, used, too old, someone else's, or an account
    /// has the email by now.
    async fn confirm_email_change(&self, user: UserId, token_hash: &str) -> Result<()>;
    async fn rename(&self, user: UserId, name: &str) -> Result<()>;
    /// Keeps a sign-up until `expires_at`, in place of an earlier one of the same email (#246). `false`, and nothing
    /// kept, when an account has this email.
    async fn ask_sign_up(
        &self,
        email: &str,
        name: &str,
        token_hash: &str,
        expires_at: DateTime<Utc>,
        language: Option<&str>,
    ) -> Result<bool>;
    /// Makes the account of a sign-up with this password, which then works no more, and puts it in the workspaces that let in the domain
    /// of its email. `NotFound`: unknown, used, too old, or an account has the email by now.
    async fn confirm_sign_up(&self, token_hash: &str, password_hash: &str) -> Result<UserId>;
    /// Those that expired before `before`. Returns how many were deleted.
    async fn purge_sign_ups(&self, before: DateTime<Utc>) -> Result<u64>;
    async fn set_email_notifications(&self, user: UserId, choice: EmailNotifications) -> Result<()>;
    /// None follows the system again.
    async fn set_language(&self, user: UserId, language: Option<&str>) -> Result<()>;
    /// Turns the emails of notifications off for the account whose links end with `token`. `NotFound`: no account.
    async fn unsubscribe(&self, token: &str) -> Result<()>;
    /// Returns the key of the photo it replaces.
    async fn set_avatar(&self, user: UserId, image: Option<&StoredImage>) -> Result<Option<String>>;
    /// `None` too when `viewer` shares no workspace with them.
    async fn avatar(&self, user: UserId, viewer: UserId) -> Result<Option<StoredImage>>;
    /// Those that expired before `before`. Returns how many were deleted.
    async fn purge_sessions(&self, before: DateTime<Utc>) -> Result<u64>;
}

#[async_trait]
pub trait WorkspaceStore: Send + Sync {
    /// The workspaces someone belongs to, by name.
    async fn of(&self, user: UserId) -> Result<Vec<Workspace>>;
    /// The workspace of a membership, a person's or an agent's. `None`: it was deactivated.
    async fn of_member(&self, member: MemberId) -> Result<Option<Workspace>>;
    /// Makes `admin` its first member, and it their current workspace. `Conflict`: the URL is taken.
    async fn create(&self, details: &WorkspaceDetails, team: &TeamDetails, admin: UserId) -> Result<WorkspaceId>;
    /// `Conflict`: the URL is taken.
    async fn update(&self, id: WorkspaceId, details: &WorkspaceDetails) -> Result<()>;
    /// Returns the keys of its files, the logo and the attachments, to delete them after.
    async fn delete(&self, id: WorkspaceId) -> Result<Vec<String>>;
    /// Changes nothing when `user` is not a member of `to`.
    async fn switch(&self, user: UserId, to: WorkspaceId) -> Result<()>;
    /// Returns the key of the logo it replaces.
    async fn set_icon(&self, id: WorkspaceId, image: Option<&StoredImage>) -> Result<Option<String>>;
    /// `None` too when `viewer` is not a member.
    async fn icon(&self, id: WorkspaceId, viewer: UserId) -> Result<Option<StoredImage>>;
    /// Once all are done, the workspace no longer shows them.
    async fn first_steps(&self, id: WorkspaceId) -> Result<FirstSteps>;
    /// The workspace no longer shows them.
    async fn end_first_steps(&self, id: WorkspaceId) -> Result<()>;
}

/// Who is in a workspace, and who is asked to join. Each change writes `events` and `change_log` (ADR-0004).
/// The caller checks first that `by` may do it; the store keeps the rules that hold whoever asks.
#[async_trait]
pub trait MemberStore: Send + Sync {
    /// The people of the workspace still in it, by name.
    async fn members(&self, workspace: WorkspaceId) -> Result<Vec<Member>>;
    /// `Invalid`: the workspace would be left without an owner.
    async fn set_role(&self, workspace: WorkspaceId, by: MemberId, member: MemberId, role: Role) -> Result<()>;
    /// Gives or takes their permission to make agents of their own.
    async fn set_create_agents(&self, workspace: WorkspaceId, by: MemberId, member: MemberId, on: bool) -> Result<()>;
    /// Takes them out of the workspace and its teams; what they wrote stays theirs. `Invalid`: the last owner.
    async fn remove(&self, workspace: WorkspaceId, by: MemberId, member: MemberId) -> Result<()>;
    /// Those not accepted yet and not expired, the last first.
    async fn invitations(&self, workspace: WorkspaceId) -> Result<Vec<Invitation>>;
    /// Replaces an earlier invitation of the same email. `Conflict`: they are already in it. `Invalid`: a team is
    /// not one of the workspace.
    async fn invite(&self, workspace: WorkspaceId, by: MemberId, invitation: &NewInvitation) -> Result<InvitationId>;
    async fn revoke(&self, workspace: WorkspaceId, by: MemberId, invitation: InvitationId) -> Result<()>;
    /// `None` when there is no such invitation, or it expired.
    async fn invitation(&self, token_hash: &str) -> Result<Option<InvitationPreview>>;
    /// Adds the account to the workspace and its teams, and makes it their current one. `NotFound`: no such
    /// invitation, or it expired. `Invalid`: it is for another email.
    async fn accept(&self, token_hash: &str, user: UserId) -> Result<WorkspaceId>;
    /// Creates the account with the email of the invitation, then accepts it, all or nothing. `Conflict`: an account
    /// has this email.
    async fn sign_up(&self, token_hash: &str, name: &str, password_hash: &str) -> Result<UserId>;
    /// Those that expired before `before`. Returns how many were deleted.
    async fn purge_invitations(&self, before: DateTime<Utc>) -> Result<u64>;
}

/// The keys programs act as a member with. Each change writes `events` (ADR-0004). The caller checks first that `by` may
/// do it.
#[async_trait]
pub trait ApiKeyStore: Send + Sync {
    /// Those not revoked, of one member or of everyone, the last first. Expired ones are there too.
    async fn keys(&self, workspace: WorkspaceId, of: Option<MemberId>) -> Result<Vec<ApiKey>>;
    async fn add_key(&self, workspace: WorkspaceId, by: MemberId, key: &NewApiKey) -> Result<ApiKeyId>;
    async fn revoke_key(&self, workspace: WorkspaceId, by: MemberId, key: ApiKeyId) -> Result<()>;
    /// Who a request comes from, and that the key was used. `None`: no such key, revoked, expired, or its member left.
    /// Nor a key that only reports errors.
    async fn key_bearer(&self, token_hash: &str) -> Result<Option<KeyBearer>>;
    /// A key that only reports errors, there. Its `writes` says nothing.
    async fn add_error_key(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        key: &NewApiKey,
        to: ErrorTarget,
    ) -> Result<ApiKeyId>;
    /// The key that reports errors with this token. `None`: as for `key_bearer`, or its member left the team.
    async fn error_key(&self, token_hash: &str) -> Result<Option<ApiKeyId>>;
    /// Makes the issue of an error, as the member of the key, unless one with this title is open in its project. The
    /// name of the key goes before the title. `Invalid("title")`: it says nothing; `Invalid("project")`: it is deleted.
    async fn report_error(&self, key: ApiKeyId, title: &str, description: &str) -> Result<ReportedError>;
}

/// The applications members let act as them over OAuth (ADR-0013). Granting and revoking write `events` (ADR-0004).
#[async_trait]
pub trait OAuthStore: Send + Sync {
    /// A client that registered itself (RFC 7591).
    async fn register(&self, client: &OAuthClient) -> Result<()>;
    async fn client(&self, id: &str) -> Result<Option<OAuthClient>>;
    /// Keeps a request by the hash of its token, and forgets those that are too old.
    async fn ask(&self, token_hash: &str, request: &AuthRequest, expires_at: DateTime<Utc>) -> Result<()>;
    /// `None`: no such request, too old, or answered.
    async fn request(&self, token_hash: &str) -> Result<Option<AuthRequest>>;
    /// Ties a code to the request, until `expires_at`. `NotFound`: no such request, too old, or answered.
    async fn allow(
        &self,
        token_hash: &str,
        code_hash: &str,
        allowed: &Allowed,
        expires_at: DateTime<Utc>,
    ) -> Result<()>;
    /// Forgets the request. `NotFound`: no such request, too old, or answered.
    async fn deny(&self, token_hash: &str) -> Result<AuthRequest>;
    /// What a code opens, once. `None`: unknown, used, or too old.
    async fn take_code(&self, code_hash: &str) -> Result<Option<Allowed>>;
    /// The grant and its first tokens, without the workspaces they left since. `NotFound`: they left them all.
    async fn open_grant(&self, allowed: &Allowed, tokens: &NewTokens) -> Result<OAuthGrantId>;
    /// Trades a refresh token of `client_id` for new tokens, and returns what they may do. `NotFound`: unknown,
    /// expired, of another client, its grant revoked or its members gone. `Invalid`: it was traded already, which
    /// revokes its grant.
    async fn refresh(&self, client_id: &str, refresh_hash: &str, tokens: &NewTokens) -> Result<Scopes>;
    /// Who an access token acts as in each workspace, and that its grant was used. `None`: unknown, expired, revoked, or
    /// its members left.
    async fn token_bearer(&self, access_hash: &str) -> Result<Option<KeyBearer>>;
    /// Those of a member not revoked, the last first.
    async fn grants(&self, workspace: WorkspaceId, member: MemberId) -> Result<Vec<OAuthGrant>>;
    /// Its tokens stop working at once, in all its workspaces. `NotFound`: not one of the member's.
    async fn revoke_grant(&self, workspace: WorkspaceId, member: MemberId, grant: OAuthGrantId) -> Result<()>;
}

/// The agents of a workspace (#134). Each change writes `events` (ADR-0004); the caller checks first that `by` may do it.
#[async_trait]
pub trait AgentStore: Send + Sync {
    /// Those not deactivated, by name, with whether `viewer` may start each.
    async fn agents(&self, workspace: WorkspaceId, viewer: MemberId) -> Result<Vec<Agent>>;
    /// With its first key, which writes. `Conflict`: an agent has that name.
    async fn add_agent(&self, workspace: WorkspaceId, by: MemberId, agent: &NewAgent) -> Result<MemberId>;
    /// `Conflict`: another agent has that name.
    async fn change_agent(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        agent: MemberId,
        details: &AgentDetails,
    ) -> Result<()>;
    /// Its keys stop at once. What it wrote stays, under its name.
    async fn deactivate_agent(&self, workspace: WorkspaceId, by: MemberId, agent: MemberId) -> Result<()>;
    /// Grants it to `to`, or takes the grant back. `Invalid("grantee")`: a member or team of another workspace.
    async fn grant_agent(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        agent: MemberId,
        to: Grantee,
        on: bool,
    ) -> Result<()>;
    /// Revokes its other keys.
    async fn replace_agent_key(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        agent: MemberId,
        key: &NewApiKey,
    ) -> Result<()>;
}

/// The machines that run agents, registered by an admin (ADR-0034). Each change writes `events` (ADR-0004); the caller
/// checks first that `by` may do it.
#[async_trait]
pub trait RunnerStore: Send + Sync {
    /// By name.
    async fn registered(&self, workspace: WorkspaceId) -> Result<Vec<RegisteredRunner>>;
    /// `Conflict`: another runner has that name. `Invalid("agents")`: one is no agent of this workspace.
    async fn register(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        details: &RunnerDetails,
        token_hash: &str,
    ) -> Result<RunnerId>;
    /// Its key stays. Refused as `register` is.
    async fn change_runner(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: RunnerId,
        details: &RunnerDetails,
    ) -> Result<()>;
    /// Its key stops at once: what it runs goes back to pending when its lease runs out.
    async fn remove_runner(&self, workspace: WorkspaceId, by: MemberId, id: RunnerId) -> Result<()>;
    /// Whose key this is; notes that it called.
    async fn runner_bearer(&self, token_hash: &str) -> Result<Option<RegisteredRunner>>;
    /// The pending sessions it may take, and those it runs, the oldest first: the first `AGENT_SESSIONS_MAX`.
    async fn runner_sessions(&self, id: RunnerId) -> Result<Vec<AgentSession>>;
    /// As `AgentSessionStore::claim`, among the sessions of its agents. `NotFound`: it was removed.
    async fn claim_as(
        &self,
        id: RunnerId,
        only: Option<AgentSessionId>,
        lease: u16,
    ) -> Result<Option<(AgentSession, uuid::Uuid)>>;
    /// The agent and the issue of a session it took. `NotFound`: not its own, or it no longer runs this agent.
    async fn held_by(&self, id: RunnerId, session: AgentSessionId) -> Result<(MemberId, IssueId)>;
}

/// The extensions of a workspace (#284). What an admin does writes `events` (ADR-0004), and so does a manifest that
/// changed; the caller checks first that `by` may do it.
#[async_trait]
pub trait ExtensionStore: Send + Sync {
    /// By name.
    async fn extensions(&self, workspace: WorkspaceId) -> Result<Vec<Extension>>;
    /// `approved`: of what the manifest asks for, what the admin saw. `Conflict`: it is there already.
    async fn add_extension(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        manifest: &Manifest,
        approved: Scopes,
    ) -> Result<ExtensionId>;
    /// Takes its manifest as it is now, or keeps the last one with why this one was not taken. New scopes are not
    /// approved, those it no longer asks for are gone. `by`: `None` for the daily reading.
    async fn reread_extension(
        &self,
        workspace: WorkspaceId,
        by: Option<MemberId>,
        id: ExtensionId,
        read: std::result::Result<&Manifest, &str>,
    ) -> Result<()>;
    /// Approves these too, of what it asks for.
    async fn approve_scopes(&self, workspace: WorkspaceId, by: MemberId, id: ExtensionId, scopes: Scopes)
    -> Result<()>;
    /// Revokes every grant made to it in this workspace, and forgets those on their way.
    async fn remove_extension(&self, workspace: WorkspaceId, by: MemberId, id: ExtensionId) -> Result<()>;
    /// Those to read again, put off for a day: no other server takes them.
    async fn extensions_to_read(&self, limit: i64) -> Result<Vec<Extension>>;
}

/// The runs of agents on issues (#50). Each change writes `events` and `change_log` (ADR-0004). Assigning an issue
/// to an agent opens a session too, in the transaction of the issue.
#[async_trait]
pub trait AgentSessionStore: Send + Sync {
    /// Of one issue, the last first.
    async fn sessions(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<AgentSession>>;
    /// Of one agent, in `status`, or open (pending, running, waiting) when none is given, the oldest first: the first
    /// `AGENT_SESSIONS_MAX`.
    async fn agent_sessions(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        status: Option<SessionStatus>,
    ) -> Result<Vec<AgentSession>>;
    /// Those on the issues `member` sees, the last first: the first `AGENT_SESSIONS_MAX`.
    async fn seen_sessions(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        filter: &SessionFilter,
    ) -> Result<Vec<AgentSession>>;
    /// What agents may spend in a team, or in the whole workspace, and what counts against it.
    async fn budget(&self, workspace: WorkspaceId, team: Option<TeamId>) -> Result<BudgetUse>;
    async fn set_budget(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: Option<TeamId>,
        budget: &Budget,
    ) -> Result<()>;
    /// The issues of a team, not in the trash, that agents worked on since `since`, with every session but the
    /// suggestions, every merge request and its reviews.
    async fn worked(&self, workspace: WorkspaceId, team: TeamId, since: DateTime<Utc>) -> Result<Vec<Worked>>;
    /// The agent of a session `member` may run themselves: interactive, started by them, on an issue they see, of an
    /// agent they may still start (ADR-0016). `NotFound`: another one.
    async fn driven_by(&self, workspace: WorkspaceId, member: MemberId, session: AgentSessionId) -> Result<MemberId>;
    /// A pending session. `runs_on` empty: the agent's own. `Conflict`: one of this agent is open on the issue;
    /// `Invalid("agent")`: no such agent in use, or it does not see the issue.
    async fn launch(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        agent: MemberId,
        runs_on: &[String],
    ) -> Result<AgentSessionId> {
        let order = SessionOrder { runs_on: runs_on.to_vec(), ..SessionOrder::default() };
        self.launch_with(workspace, by, issue, agent, &order).await
    }
    /// `launch`, with an order. Its instructions show in the activity of the issue. `Invalid("follows")`: not an ended
    /// work session of this issue.
    async fn launch_with(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        agent: MemberId,
        order: &SessionOrder,
    ) -> Result<AgentSessionId>;
    /// `Invalid("status")`: it already ended.
    /// Answers what a waiting session waits for, `by` a person; its runner gets it at its next heartbeat.
    /// `Invalid("status")`: not waiting. `Invalid("answered")`: answered already. `Invalid("choice")`: not one of its
    /// choices.
    async fn answer(&self, workspace: WorkspaceId, by: MemberId, session: AgentSessionId, answer: &str) -> Result<()>;
    /// Lets `member` answer it too, or (`on` false) no longer.
    async fn invite(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        session: AgentSessionId,
        member: MemberId,
        on: bool,
    ) -> Result<()>;
    /// A runner says it is there, without taking a session.
    async fn seen(&self, workspace: WorkspaceId, agent: MemberId, runner: &RunnerSign) -> Result<()>;
    async fn cancel(&self, workspace: WorkspaceId, by: MemberId, session: AgentSessionId) -> Result<()>;
    /// The runners heard from, the last seen first.
    async fn runners(&self, workspace: WorkspaceId) -> Result<Vec<Runner>>;

    // What runners do, with the agent's key (#135), and the token of their claim (#145). `NotFound`: not a session of
    // this agent. `Invalid("claim")`: another claim holds it now, or none: the lease of this one ran out.
    // `Invalid("status")`: it is not running any more (canceled, ended).

    /// Takes the oldest pending session of `agent` whose `runs_on` the runner matches (its labels and its name), or
    /// `only` that one, for `lease` seconds, with the token of this claim. `None`: none to take. `Invalid("registered")`:
    /// the agent has registered runners, and only they take its sessions; `seen` too.
    async fn claim(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        runner: &RunnerSign,
        only: Option<AgentSessionId>,
        lease: u16,
    ) -> Result<Option<(AgentSession, uuid::Uuid)>>;
    /// Holds it `lease` seconds more. Returns its status: `Canceled` tells the runner to stop.
    async fn heartbeat(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: AgentSessionId,
        claim: uuid::Uuid,
        lease: u16,
    ) -> Result<Held>;
    async fn report(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: AgentSessionId,
        claim: uuid::Uuid,
        report: &SessionReport,
    ) -> Result<()>;
    /// Each step is an `agent_session.step` event; `usage` adds up.
    async fn add_steps(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: AgentSessionId,
        claim: uuid::Uuid,
        steps: &[Step],
        usage: Usage,
    ) -> Result<()>;
    /// Keeps what it says of criteria of its issue, in place of what it said of the same ones before.
    /// `Invalid("criterion")`: not one of its issue now; `Invalid("attachment")`: not one of its issue.
    async fn prove(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: AgentSessionId,
        claim: uuid::Uuid,
        proofs: &[Proof],
    ) -> Result<()>;
    async fn finish(
        &self,
        workspace: WorkspaceId,
        agent: MemberId,
        session: AgentSessionId,
        claim: uuid::Uuid,
        end: &SessionEnd,
    ) -> Result<()>;
    /// Sessions whose lease ran out go back to pending, or fail after `tries` claims, those of a person's
    /// application not counted. Returns how many.
    async fn release_expired(&self, tries: i32) -> Result<u64>;
}

/// Archives of whole workspaces (#245): asked for by an admin, made by a background job, kept a few days.
#[async_trait]
pub trait ExportStore: Send + Sync {
    /// Queues one, and writes `export.requested` in `events`. `Conflict`: another is queued or being made.
    async fn request_export(&self, workspace: WorkspaceId, by: MemberId) -> Result<Export>;
    /// Those not expired, the last first.
    async fn exports(&self, workspace: WorkspaceId) -> Result<Vec<Export>>;
    async fn export(&self, workspace: WorkspaceId, id: ExportId) -> Result<Export>;
    /// The oldest queued, or one still running `lease` seconds after it was taken (its server stopped): it is
    /// marked running.
    async fn take_export(&self, lease: u32) -> Result<Option<Export>>;
    /// Done with an archive of `size` bytes, or failed with `error`; kept until `expires_at`.
    async fn finish_export(
        &self,
        id: ExportId,
        outcome: std::result::Result<i64, String>,
        expires_at: DateTime<Utc>,
    ) -> Result<()>;
    /// Deletes those expired before `now`: the keys of their archives.
    async fn purge_exports(&self, now: DateTime<Utc>) -> Result<Vec<String>>;
    /// One of [`crate::EXPORT_FILES`] of the workspace, as JSON: a list, or an object for `workspace`.
    async fn dump(&self, workspace: WorkspaceId, file: &str) -> Result<serde_json::Value>;
}

/// Where the events of a workspace go out (ADR-0020). Each change writes `events` (ADR-0004); the caller checks first that
/// `by` may do it. Deliveries are queued by the transaction that writes the event.
#[async_trait]
pub trait WebhookStore: Send + Sync {
    /// The last first.
    async fn webhooks(&self, workspace: WorkspaceId) -> Result<Vec<Webhook>>;
    async fn add_webhook(&self, workspace: WorkspaceId, by: MemberId, hook: &NewWebhook) -> Result<WebhookId>;
    /// Its deliveries go with it.
    async fn delete_webhook(&self, workspace: WorkspaceId, by: MemberId, hook: WebhookId) -> Result<()>;
    /// The last first.
    async fn deliveries(&self, workspace: WorkspaceId, hook: WebhookId, limit: u16) -> Result<Vec<Delivery>>;
    /// Takes up to `limit` deliveries due now, for `lease` seconds: another server does not take them meanwhile.
    async fn take_due(&self, limit: u16, lease: u16) -> Result<Vec<DueDelivery>>;
    async fn record(&self, delivery: WebhookDeliveryId, outcome: &Outcome) -> Result<()>;
    /// When the next pending delivery is due, or its lease ends.
    async fn next_due(&self) -> Result<Option<DateTime<Utc>>>;
    /// Those no longer pending. Returns how many were deleted.
    async fn purge_deliveries_before(&self, before: DateTime<Utc>) -> Result<u64>;
}

/// The GitHub App of a workspace (ADR-0049). Each change writes `events` (ADR-0004); the caller checks first that `by` may
/// do it.
#[async_trait]
pub trait GitHubStore: Send + Sync {
    async fn github_app(&self, workspace: WorkspaceId) -> Result<Option<GitHubApp>>;
    /// `Conflict`: the workspace has one already.
    async fn connect_github(&self, workspace: WorkspaceId, by: MemberId, app: &GitHubApp) -> Result<()>;
    /// `NotFound`: it has none. The app stays on GitHub.
    async fn disconnect_github(&self, workspace: WorkspaceId, by: MemberId) -> Result<()>;

    /// Those of a project, by repository.
    async fn github_syncs(&self, workspace: WorkspaceId, project: ProjectId) -> Result<Vec<GitHubSync>>;
    /// Reads the repository, or reads it all again. `Conflict`: another project has it. `Invalid`: no app.
    async fn start_github_sync(&self, workspace: WorkspaceId, by: MemberId, new: &NewGitHubSync) -> Result<()>;
    /// Its issues stay. `NotFound`: the project has no such one.
    async fn stop_github_sync(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        project: ProjectId,
        repository: &str,
    ) -> Result<()>;
    /// Something changed there: reads it as soon as possible, if it is followed. Whether it is.
    async fn hurry_github_sync(&self, workspace: WorkspaceId, repository: &str) -> Result<bool>;
    /// The next one to read, of any workspace, kept for `lease` seconds from the last call about it.
    async fn take_github_sync(&self, lease: u32) -> Result<Option<GitHubSync>>;
    /// It is still being read. `NotFound`: it was stopped.
    async fn keep_github_sync(&self, sync: &GitHubSync, total: Option<i32>) -> Result<()>;
    /// It was read up to this date, or could not be. A followed one is read again `again` seconds later.
    async fn finish_github_sync(
        &self,
        sync: &GitHubSync,
        outcome: std::result::Result<DateTime<Utc>, GitHubSyncProblem>,
        skipped: i32,
        again: u32,
    ) -> Result<()>;
    /// Creates the issue, or changes what changed on GitHub since the last time. In the trash, it stays as it is. Tells
    /// no one of the ones it creates. `NotFound`: the sync was stopped.
    async fn take_github_issue(&self, sync: &GitHubSync, issue: &GitHubIssue) -> Result<()>;
    /// The same for a comment. Those who follow the issue are told of a new one, but for those of the first reading.
    /// One of something that is not in Bento is left.
    async fn take_github_comment(&self, sync: &GitHubSync, comment: &GitHubComment) -> Result<()>;
}

/// The providers people sign in with, and who their accounts are there. Each change writes `events` (ADR-0004).
#[async_trait]
pub trait IdentityStore: Send + Sync {
    /// The oldest first.
    async fn providers(&self) -> Result<Vec<IdentityProvider>>;
    async fn add_provider(&self, by: UserId, details: &IdentityProviderDetails) -> Result<IdentityProviderId>;
    async fn change_provider(
        &self,
        by: UserId,
        id: IdentityProviderId,
        details: &IdentityProviderDetails,
    ) -> Result<()>;
    /// The identities linked at its issuer stay, for the day it comes back.
    async fn remove_provider(&self, by: UserId, id: IdentityProviderId) -> Result<()>;
    /// The account of someone the provider vouches for, linked or created if the provider's settings allow it.
    /// `Invalid`: they are new, and their email is not verified. `Conflict`: an account has their email, and may not
    /// be linked. `NotFound`: they have no account.
    /// `given`: what they gave of what it asked before. `granted`: what their groups give, and take back since the last
    /// time.
    async fn sign_in_with(
        &self,
        provider: IdentityProviderId,
        who: &ExternalIdentity,
        given: Option<LinkAsks>,
        granted: &Granted,
    ) -> Result<SignedIn>;
    /// Keeps, for ten minutes, a sign-in that asks something.
    async fn keep_link(&self, token_hash: &str, link: &PendingLink) -> Result<()>;
    async fn pending_link(&self, token_hash: &str) -> Result<Option<PendingLink>>;
    async fn drop_link(&self, token_hash: &str) -> Result<()>;
    /// Keeps, for a minute, the code that takes a sign-in from the browser to the desktop app.
    async fn keep_code(&self, code_hash: &str, user: UserId, challenge: &str) -> Result<()>;
    /// Whose code it is. It works once, right `challenge` or not. `NotFound`: unknown, used, too old, or not theirs.
    async fn take_code(&self, code_hash: &str, challenge: &str) -> Result<UserId>;
}

/// Talks to the providers. `redirect_uri` is where they send the browser back.
#[async_trait]
pub trait OpenIdClient: Send + Sync {
    /// Whether there is a provider at this address. `Invalid` says why not.
    async fn check(&self, issuer: &str) -> Result<()>;
    async fn begin(&self, provider: &IdentityProviderDetails, redirect_uri: &str) -> Result<SignInAttempt>;
    /// Trades the code for who they are, after checking the answer is signed by the provider, for this attempt.
    /// `groups`: the claim that lists their groups.
    async fn finish(
        &self,
        provider: &IdentityProviderDetails,
        redirect_uri: &str,
        code: &str,
        attempt: &SignInAttempt,
        groups: Option<&str>,
    ) -> Result<ExternalIdentity>;
}

#[async_trait]
pub trait InstanceStore: Send + Sync {
    async fn settings(&self) -> Result<HashMap<String, String>>;
    /// Adds or replaces the settings given, all or none.
    async fn save_settings(&self, settings: &HashMap<String, String>) -> Result<()>;
    /// The key of every file the database knows of. A table that stores one must be added here, or
    /// its files stay behind when the storage changes.
    async fn files(&self) -> Result<Vec<String>>;
    /// The database answers, and its schema is the one this version expects.
    async fn ready(&self) -> Result<()>;
    /// What `/metrics` tells of the database, for every workspace at once.
    async fn gauges(&self) -> Result<DatabaseGauges>;
}

/// Counts of rows by their status, and the connections to the database.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DatabaseGauges {
    /// `pending`, `delivered` or `failed`, and how many.
    pub webhook_deliveries: Vec<(String, i64)>,
    /// `pending`, `running`, `waiting`, `succeeded`, `failed` or `canceled`, and how many.
    pub agent_sessions: Vec<(String, i64)>,
    /// Open connections of the pool, and how many of them are idle.
    pub connections: u32,
    pub idle_connections: u32,
}

/// Sends email. Plain text: what Bento says needs no more.
#[async_trait]
pub trait Mailer: Send + Sync {
    /// Whether the server answers and takes the credentials. `Invalid` says why not.
    async fn check(&self) -> Result<()>;
    /// `unsubscribe`: the link that stops emails such as this one in a click (RFC 8058).
    async fn send(&self, to: &str, subject: &str, text: &str, unsubscribe: Option<&str>) -> Result<()>;
}

/// The bytes of a file, a piece at a time.
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes>> + Send>>;

/// File contents. Who may read one is checked before coming here.
#[async_trait]
pub trait BlobStore: Send + Sync {
    async fn put(&self, key: &str, data: Bytes) -> Result<()>;
    async fn get(&self, key: &str) -> Result<Bytes>;
    /// Stores the bytes as they come, never whole in memory. An error in `data` stores nothing.
    async fn put_stream(&self, key: &str, data: ByteStream) -> Result<()>;
    async fn get_stream(&self, key: &str) -> Result<ByteStream>;
    /// Deleting a missing file succeeds.
    async fn delete(&self, key: &str) -> Result<()>;
    /// A link that gives the file for a few minutes, straight from where it is kept, sent with this
    /// `Content-Disposition`. `None` when this storage gives none: the server sends the bytes itself.
    async fn download_url(&self, key: &str, disposition: &str) -> Result<Option<String>> {
        let _ = (key, disposition);
        Ok(None)
    }
}

#[async_trait]
pub trait TeamStore: Send + Sync {
    /// The teams `viewer` may see, by name: a private one only for its members and the admins.
    async fn list(&self, workspace: WorkspaceId, viewer: MemberId) -> Result<Vec<Team>>;
    /// Creates a team with its default states. Every active person of the workspace joins it, or only
    /// `by` when it is private. `Conflict`: the key is taken.
    async fn create(&self, workspace: WorkspaceId, by: MemberId, details: &TeamDetails) -> Result<TeamId>;
    /// Issues keep the identifiers they had under another key. `Conflict`: the key is taken.
    async fn change(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, details: &TeamDetails) -> Result<()>;
    /// Every active member of the workspace, by name.
    async fn people(&self, workspace: WorkspaceId, team: TeamId) -> Result<Vec<TeamPerson>>;
    /// The states of its issues, in order.
    async fn states(&self, workspace: WorkspaceId, team: TeamId) -> Result<Vec<WorkflowState>>;
    /// `Conflict`: the team has a state of this name.
    async fn add_state(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, new: &NewState) -> Result<()>;
    /// The saved views of the team that name the state follow its new name. `Conflict`: as for `add_state`.
    /// `Invalid("role")`: not one for its category. `NotFound`: not a state of this team.
    async fn change_state(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        state: WorkflowStateId,
        change: &StateChange,
    ) -> Result<()>;
    /// Its issues go to the state `to`, those of the trash too, and so do the saved views that name it. What it did
    /// for Bento goes to `to`, or else to another state of its category. `Invalid("to")`: not another state of the
    /// team. `Invalid("last")`: the only one of its category.
    async fn delete_state(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        state: WorkflowStateId,
        to: WorkflowStateId,
    ) -> Result<()>;
    async fn join(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, member: MemberId) -> Result<()>;
    async fn leave(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, member: MemberId) -> Result<()>;
    /// Its triage, deadlines and AI choice.
    async fn flow(&self, workspace: WorkspaceId, team: TeamId) -> Result<TeamFlow>;
    /// All of it. New deadlines apply to the issues they change from now: those set before stay. Turning triage off
    /// leaves the issues in it there, to be taken in. `Invalid("ai_agent")`: not an agent of the workspace.
    async fn set_flow(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, flow: &TeamFlow) -> Result<()>;
}

/// Issues. The caller checks first that the person may see the team, and is in it to write.
#[async_trait]
pub trait IssueStore: Send + Sync {
    /// Takes the next number of the team. `Invalid`: `state` is not one of the team, or `assignee` is not in it.
    async fn create(&self, workspace: WorkspaceId, by: MemberId, team: TeamId, issue: &NewIssue) -> Result<IssueId>;
    /// The issue and its description, in the trash or not.
    async fn read(&self, workspace: WorkspaceId, issue: &IssueRef) -> Result<(Issue, Description)>;
    /// The last created first, from the one after `before`.
    async fn list(
        &self,
        workspace: WorkspaceId,
        filter: &IssueFilter,
        before: Option<IssueId>,
        limit: u16,
    ) -> Result<Vec<Issue>>;
    /// Moving to another team gives a new number, and keeps the old identifier as an alias. Without a `state`,
    /// the issue takes the one closest to its own there. `NotFound` too when it is in the trash; `Invalid` as
    /// for `create`, or the description is from a `version` too old to merge.
    async fn change(&self, workspace: WorkspaceId, by: MemberId, issue: IssueId, change: &IssueChange) -> Result<()>;
    /// What must be true for it to be done, in order.
    async fn criteria(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<Criterion>>;
    /// Replaces them all, in this order: one with an id stays, maybe reworded, one without is new, one left out is
    /// removed. `Invalid("agent")`: `by` is one, and never edits what it is judged by. `Invalid("criterion")`: an id
    /// is not one of the issue's, or comes twice. `NotFound`: the issue is in the trash.
    async fn set_criteria(
        &self,
        workspace: WorkspaceId,
        (by, by_hand): (MemberId, bool),
        issue: IssueId,
        criteria: &[(Option<CriterionId>, String)],
    ) -> Result<()>;
    /// Where its description is.
    async fn document(&self, workspace: WorkspaceId, issue: IssueId) -> Result<DocumentId>;
    /// Merges an update in the description. Called at each few letters: the logs are not told of each one.
    /// `NotFound` too when the issue is in the trash; `Invalid`: not an update, or the document gets too big.
    async fn edit(&self, workspace: WorkspaceId, by: MemberId, issue: IssueId, update: &[u8]) -> Result<()>;
    /// Tells the log of changes about the edits it was not told of, and those they mention. Call it when someone stops
    /// writing.
    async fn settle(&self, workspace: WorkspaceId, issue: IssueId) -> Result<()>;
    async fn trash(&self, workspace: WorkspaceId, by: MemberId, issue: IssueId) -> Result<()>;
    async fn restore(&self, workspace: WorkspaceId, by: MemberId, issue: IssueId) -> Result<()>;
    /// Deletes for good some of the issues trashed before `before`. Call it again until it finds none.
    async fn purge_trash(&self, before: DateTime<Utc>) -> Result<PurgedIssues>;
    /// Those it is in, either way, with issues in the trash or not.
    async fn relations(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<Relation>>;
    /// Nothing when it is there already. `NotFound`: one of the two is in the trash.
    async fn relate(&self, workspace: WorkspaceId, by: MemberId, relation: Relation) -> Result<()>;
    /// Nothing when it is not there.
    async fn unrelate(&self, workspace: WorkspaceId, by: MemberId, relation: Relation) -> Result<()>;
    /// Tells of the open issues whose deadline is near, then missed, once each: their assignee, or the members of
    /// their team when they have none. Returns how many were told of.
    async fn alert_slas(&self, now: DateTime<Utc>) -> Result<u64>;
}

/// Files added to issues. The caller checks who may see or change the issue, and stores the bytes.
#[async_trait]
pub trait AttachmentStore: Send + Sync {
    /// The oldest first.
    async fn list(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<Attachment>>;
    async fn read(&self, workspace: WorkspaceId, id: AttachmentId) -> Result<Attachment>;
    /// Its bytes are stored first. `NotFound`: the issue is in the trash.
    async fn create(&self, workspace: WorkspaceId, by: MemberId, attachment: &Attachment) -> Result<()>;
    /// Gives what it was, to delete its bytes after. `NotFound` too when the issue is in the trash.
    async fn delete(&self, workspace: WorkspaceId, by: MemberId, id: AttachmentId) -> Result<Attachment>;
}

/// What is outside Bento, attached to issues and their sessions. The caller checks who may see or change the issue,
/// and deletes the bytes of the attachments it returns.
#[async_trait]
pub trait LinkStore: Send + Sync {
    /// The oldest first.
    async fn list(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<ExternalLink>>;
    /// Adds it, or changes the one of the issue at its URL. Without an attachment it keeps the one it had; with a new
    /// one it deletes the old, unless a review was made on it. Merged or closed, it deletes those kept for its reviews.
    /// Returns the ids of those deleted. `NotFound`: the issue is in the trash. `Invalid("attachment")` or
    /// `Invalid("session")`: one of another issue. `commits` replace the ones it had; none: it keeps them. `closes`: a
    /// merge request moves the issue as its team chose, and it says, or not, that it closes it; none: the issue stays.
    async fn upsert(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        link: &ExternalLink,
        (commits, closes): (Option<&LinkCommits>, Option<bool>),
    ) -> Result<(ExternalLink, Vec<AttachmentId>)>;
    /// Asks for the merge of this commit. `NotFound`: the issue is in the trash. `Invalid`: `link` (no such merge
    /// request), `closed` (not open), `head` (at another commit), `mergeable`, `review` (its last one does not approve
    /// it), or `ci` (it did not succeed, or has not run where others of the repository have a CI).
    async fn ask_merge(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        (issue, url, head): (IssueId, &str, &str),
        (message, via): (&str, Option<&str>),
    ) -> Result<ExternalLink>;
    /// Says why the merge asked for at this commit was not done, and tells who asked. One called off or asked again
    /// since keeps what it says. `NotFound`: no such link, or the issue is in the trash.
    async fn refuse_merge(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        (issue, url, head): (IssueId, &str, &str),
        why: &str,
    ) -> Result<()>;
    /// The links that brought this commit, the oldest first, and whether only a part of their commits is known.
    async fn links_of_commit(&self, workspace: WorkspaceId, sha: &str) -> Result<Vec<(ExternalLink, bool)>>;
    /// Deletes it with its attachment and those kept for its reviews, whose ids it returns. `NotFound` when it is not there.
    async fn delete(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        url: &str,
    ) -> Result<Vec<AttachmentId>>;
    async fn external_ref(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Option<ExternalRef>>;
    /// None takes it away. `NotFound`: the issue is in the trash. `Conflict`: another issue has it.
    async fn set_external_ref(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        external_ref: Option<&ExternalRef>,
    ) -> Result<()>;
    /// The issue that has it, in the trash or not. `NotFound`: none.
    async fn find_external_ref(&self, workspace: WorkspaceId, external_ref: &ExternalRef) -> Result<IssueId>;
    /// Sorted by host.
    async fn forges(&self, workspace: WorkspaceId) -> Result<Vec<Forge>>;
    /// Where the issues of a team go along with their merge requests.
    async fn pull_request_states(&self, workspace: WorkspaceId, team: TeamId) -> Result<PullRequestStates>;
    /// `Invalid`: a state of another team.
    async fn set_pull_request_states(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        states: &PullRequestStates,
    ) -> Result<()>;
    /// Replaces them all.
    async fn set_forges(&self, workspace: WorkspaceId, by: MemberId, forges: &[Forge]) -> Result<()>;
}

/// What people decided on the merge requests of an issue (ADR-0035). The caller checks that `by` is a person who may
/// change the issue.
#[async_trait]
pub trait ReviewStore: Send + Sync {
    /// The last first.
    async fn reviews(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<Review>>;
    /// Keeps it for good. One that asks for changes moves the issue to its team's first `started` state and sends the
    /// agent behind the merge request back to work, if it can. `NotFound`: the issue is in the trash.
    /// `Invalid("link")`: no such merge request on the issue; `Invalid("closed")`: it is merged or closed;
    /// `Invalid("head")`: it is not at this commit.
    async fn review(&self, workspace: WorkspaceId, by: MemberId, review: &NewReview) -> Result<SentBack>;
}

/// What may merge without a person (ADR-0040). Each change is an event with its before and after.
#[async_trait]
pub trait MergeRuleStore: Send + Sync {
    async fn merge_ruling(&self, workspace: WorkspaceId) -> Result<MergeRuling>;
    /// Takes effect at once: the merges rules asked for are called off, and asked again if they still should be.
    /// `Invalid("forge")`: not an agent of the workspace, or one that a rule names.
    async fn set_merge_ruling(&self, workspace: WorkspaceId, by: MemberId, new: &MergeRuling) -> Result<()>;
    /// The oldest first.
    async fn merge_rules(&self, workspace: WorkspaceId) -> Result<Vec<MergeRule>>;
    /// Adds a rule, or rewrites this one, which then starts again: off, and compared to nobody yet. `NotFound`.
    /// `Invalid`: `agents` (not all agents of the workspace, or the one that writes the links), or `labels`.
    async fn write_merge_rule(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: Option<MergeRuleId>,
        details: &MergeRuleDetails,
    ) -> Result<MergeRuleId>;
    /// `NotFound`. `Invalid("tried")`: turned on before it was compared to `MERGE_RULE_TRIALS` decisions.
    async fn turn_merge_rule(&self, workspace: WorkspaceId, by: MemberId, id: MergeRuleId, on: bool) -> Result<()>;
    /// What it approved stays, signed. `NotFound`.
    async fn delete_merge_rule(&self, workspace: WorkspaceId, by: MemberId, id: MergeRuleId) -> Result<()>;
    /// What the rules of now said of the merge requests of an issue.
    async fn merge_rules_say(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<MergeRuleSaid>>;
    /// Keeps what each rule says of it. If one that is on approves, and no person decided, signs the approval with the
    /// rule and asks for the merge. If none does, calls off the merge a rule asked for. Without effect when it was not
    /// written by the account the rules believe.
    async fn judge(&self, workspace: WorkspaceId, candidate: &MergeCandidate) -> Result<()>;
}

/// Read side of the events. Operations write theirs in their own transaction.
#[async_trait]
pub trait EventStore: Send + Sync {
    /// Events about `subject`, oldest first, after `after`.
    async fn about(
        &self,
        workspace: WorkspaceId,
        subject: uuid::Uuid,
        after: Option<EventId>,
        limit: u16,
    ) -> Result<Vec<Event>>;
    /// The `limit` events about `subject` just before `before`, or the last ones; oldest first.
    async fn before(
        &self,
        workspace: WorkspaceId,
        subject: uuid::Uuid,
        before: Option<EventId>,
        limit: u16,
    ) -> Result<Vec<Event>>;
    /// Every event of the issues ever `within`, that have one at or after `since`; oldest first.
    async fn issue_history(
        &self,
        workspace: WorkspaceId,
        within: Within,
        since: Option<DateTime<Utc>>,
    ) -> Result<Vec<Event>>;
    /// Returns how many events were deleted.
    async fn purge_before(&self, before: DateTime<Utc>) -> Result<u64>;
}

#[async_trait]
pub trait ChangeLog: Send + Sync {
    async fn since(&self, workspace: WorkspaceId, seq: i64, limit: u16) -> Result<Changes>;
    /// The number of the last change.
    async fn last(&self, workspace: WorkspaceId) -> Result<i64>;
    /// Tells every server where someone is, this one included. It may get lost.
    async fn tell(&self, presence: &Presence) -> Result<()>;
    /// Calls `heard` with each workspace and document that changes, and what is told. Only returns when it cannot
    /// go on.
    async fn watch(&self, heard: &(dyn Fn(Notice) + Send + Sync)) -> Result<()>;
    /// Returns how many changes were deleted.
    async fn purge_before(&self, before: DateTime<Utc>) -> Result<u64>;
}

/// Labels and their groups. Changes to those of a team are the business of its members; the shared ones, of the
/// admins: callers check it.
#[async_trait]
pub trait LabelStore: Send + Sync {
    /// The shared ones and those of `teams`, by name.
    async fn labels(&self, workspace: WorkspaceId, teams: &[TeamId]) -> Result<(Vec<LabelGroup>, Vec<Label>)>;
    async fn label(&self, workspace: WorkspaceId, id: LabelId) -> Result<Label>;
    async fn group(&self, workspace: WorkspaceId, id: LabelGroupId) -> Result<LabelGroup>;
    /// `Conflict`: the name is taken there. `Invalid("group")`: the group is not of the same team.
    async fn create_label(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: Option<TeamId>,
        details: &LabelDetails,
    ) -> Result<LabelId>;
    /// As `create_label`; `Invalid("group_taken")`: an issue would hold two labels of the group.
    async fn change_label(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: LabelId,
        details: &LabelDetails,
    ) -> Result<()>;
    /// Takes it off its issues too.
    async fn delete_label(&self, workspace: WorkspaceId, by: MemberId, id: LabelId) -> Result<()>;
    /// `Conflict`: the name is taken there.
    async fn create_group(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: Option<TeamId>,
        name: &str,
    ) -> Result<LabelGroupId>;
    async fn rename_group(&self, workspace: WorkspaceId, by: MemberId, id: LabelGroupId, name: &str) -> Result<()>;
    /// Its labels stay, out of any group.
    async fn delete_group(&self, workspace: WorkspaceId, by: MemberId, id: LabelGroupId) -> Result<()>;
}

/// What one person is told, and the issues they follow. Notifications themselves are written by the operation that
/// causes them, in its transaction (ADR-0007): the stores call `inbox::notify`, so nothing here creates one, but for
/// the reminders people set themselves.
#[async_trait]
pub trait InboxStore: Send + Sync {
    /// Neither archived nor snoozed, the last first, at most `limit`. Only about issues they may still see.
    async fn notifications(&self, workspace: WorkspaceId, member: MemberId, limit: u16) -> Result<Vec<Notification>>;
    /// `NotFound`: not theirs.
    async fn set_read(&self, workspace: WorkspaceId, member: MemberId, id: NotificationId, read: bool) -> Result<()>;
    /// Out of the inbox. `NotFound`: not theirs.
    async fn archive(&self, workspace: WorkspaceId, member: MemberId, id: NotificationId) -> Result<()>;
    async fn read_all(&self, workspace: WorkspaceId, member: MemberId) -> Result<()>;
    /// What is snoozed, the first to come back first, at most `limit`. Only about issues they may still see.
    async fn snoozed(&self, workspace: WorkspaceId, member: MemberId, limit: u16) -> Result<Vec<Notification>>;
    /// Out of the inbox until then, or until another time for one already snoozed. `None`: back in it now, unread.
    /// `NotFound`: not theirs, archived, or not snoozed when there is no time.
    async fn snooze(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        id: NotificationId,
        until: Option<DateTime<Utc>>,
    ) -> Result<()>;
    /// Tells them of the issue then. `NotFound`: they may not see it.
    async fn remind(&self, workspace: WorkspaceId, member: MemberId, issue: IssueId, at: DateTime<Utc>) -> Result<()>;
    /// Puts back in the inboxes, unread, what was snoozed until `now` or before, in every workspace. Only about issues
    /// they may still see. Returns how many; two servers never wake the same one.
    async fn wake(&self, now: DateTime<Utc>) -> Result<u64>;
    async fn subscribed(&self, workspace: WorkspaceId, member: MemberId, issue: IssueId) -> Result<bool>;
    async fn subscribe(&self, workspace: WorkspaceId, member: MemberId, issue: IssueId, on: bool) -> Result<()>;
    /// What waits for them now, by `AttentionItem::rank`. Only about issues they see.
    async fn attention(&self, workspace: WorkspaceId, member: MemberId) -> Result<Vec<AttentionItem>>;
    /// Takes a failed session of theirs out of it. `NotFound`: no such one.
    async fn dismiss(&self, workspace: WorkspaceId, member: MemberId, session: AgentSessionId) -> Result<()>;
    /// Those archived before `before`, in every workspace. Returns how many were deleted.
    async fn purge_archived(&self, before: DateTime<Utc>) -> Result<u64>;
    /// What is due by email at `now`, for `limit` people at most, marked as sent (#244): notifications neither read
    /// nor sent yet, of the last two days, older than two minutes (not yet seen in the app), to people whose choice
    /// makes an email due. Only about issues they may still see.
    async fn take_mailings(&self, now: DateTime<Utc>, limit: u16) -> Result<Vec<Mailing>>;
    /// Marks them as not sent, to try again.
    async fn untake_mailing(&self, ids: &[NotificationId]) -> Result<()>;
}

/// What people say about an issue.
#[async_trait]
pub trait CommentStore: Send + Sync {
    /// The oldest first. A deleted comment is left out, unless someone answered it.
    async fn list(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<Comment>>;
    async fn read(&self, workspace: WorkspaceId, id: CommentId) -> Result<Comment>;
    /// `Invalid("parent")`: there is no such comment on this issue, or it is a reply, or it was deleted.
    async fn create(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        parent: Option<CommentId>,
        body: &str,
    ) -> Result<CommentId>;
    /// `NotFound` too once deleted.
    async fn edit(&self, workspace: WorkspaceId, by: MemberId, id: CommentId, body: &str) -> Result<()>;
    /// Forgets its text and deletes its attachments, whose ids it returns. `NotFound` too once deleted.
    async fn delete(&self, workspace: WorkspaceId, by: MemberId, id: CommentId) -> Result<Vec<AttachmentId>>;
}

/// Collaborative texts (ADR-0005). Updates are yrs updates, encoded as v1.
#[async_trait]
pub trait DocumentStore: Send + Sync {
    async fn create(&self, workspace: WorkspaceId, markdown: &str) -> Result<DocumentId>;
    /// What was written after the update number `after`, -1 for the whole document, and the number of the last
    /// one. May hold older updates too.
    async fn updates(&self, workspace: WorkspaceId, id: DocumentId, after: i64) -> Result<(Vec<Vec<u8>>, i64)>;
    async fn markdown(&self, workspace: WorkspaceId, id: DocumentId) -> Result<String>;
}

/// Projects and their milestones. Who sees a project, and who may change it, is the caller's business: a project
/// is seen by whoever sees one of its teams.
#[async_trait]
pub trait ProjectStore: Send + Sync {
    /// Not deleted, with a team among `teams`, by name.
    async fn projects(&self, workspace: WorkspaceId, teams: &[TeamId]) -> Result<Vec<Project>>;
    /// With its description and its milestones in order. `NotFound` too once deleted.
    async fn project(&self, workspace: WorkspaceId, id: ProjectId) -> Result<(Project, Description, Vec<Milestone>)>;
    /// `Invalid`: no team, a team or a lead not of the workspace.
    async fn create_project(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        details: &ProjectDetails,
        description: &str,
    ) -> Result<ProjectId>;
    /// `Invalid` as for `create_project`, or a team still holds issues of the project.
    async fn change_project(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: ProjectId,
        change: &ProjectChange,
    ) -> Result<()>;
    /// Its issues stay, out of any project; its milestones, its updates and its docs go.
    async fn delete_project(&self, workspace: WorkspaceId, by: MemberId, id: ProjectId) -> Result<()>;
    /// Last in the project.
    async fn create_milestone(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        project: ProjectId,
        name: &str,
        target_date: Option<NaiveDate>,
    ) -> Result<MilestoneId>;
    async fn change_milestone(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: MilestoneId,
        change: &MilestoneChange,
    ) -> Result<()>;
    /// Its issues go to `move_to`, another milestone of the project, or out of any. `Invalid("move_to")`.
    async fn delete_milestone(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: MilestoneId,
        move_to: Option<MilestoneId>,
    ) -> Result<()>;
    /// The project of a milestone, deleted or not.
    async fn project_of(&self, workspace: WorkspaceId, milestone: MilestoneId) -> Result<ProjectId>;
    /// Where its description is.
    async fn document(&self, workspace: WorkspaceId, id: ProjectId) -> Result<DocumentId>;
    /// As `IssueStore::edit`, for the description of a project.
    async fn edit(&self, workspace: WorkspaceId, by: MemberId, id: ProjectId, update: &[u8]) -> Result<()>;
    /// As `IssueStore::settle`.
    async fn settle(&self, workspace: WorkspaceId, id: ProjectId) -> Result<()>;
}

/// What people said of how a project goes. Who sees the project, and who may write, is the caller's business.
#[async_trait]
pub trait ProjectUpdateStore: Send + Sync {
    /// The latest first.
    async fn project_updates(&self, workspace: WorkspaceId, project: ProjectId) -> Result<Vec<ProjectUpdate>>;
    async fn project_update(&self, workspace: WorkspaceId, id: ProjectUpdateId) -> Result<ProjectUpdate>;
    /// `NotFound`: no such project, or deleted.
    async fn post_project_update(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        project: ProjectId,
        health: Health,
        body: &str,
    ) -> Result<ProjectUpdateId>;
    /// Edited, when it says something else.
    async fn edit_project_update(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: ProjectUpdateId,
        health: Health,
        body: &str,
    ) -> Result<()>;
    /// For good.
    async fn delete_project_update(&self, workspace: WorkspaceId, by: MemberId, id: ProjectUpdateId) -> Result<()>;
}

/// The initiatives of a workspace: every member sees them all. Who may change one is the caller's business.
#[async_trait]
pub trait InitiativeStore: Send + Sync {
    /// Not deleted, by name.
    async fn initiatives(&self, workspace: WorkspaceId) -> Result<Vec<Initiative>>;
    /// With its description. `NotFound` too once deleted.
    async fn initiative(&self, workspace: WorkspaceId, id: InitiativeId) -> Result<(Initiative, Description)>;
    /// `Invalid("owner")`: not an active member of the workspace.
    async fn create_initiative(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        details: &InitiativeDetails,
        description: &str,
    ) -> Result<InitiativeId>;
    async fn change_initiative(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: InitiativeId,
        change: &InitiativeChange,
    ) -> Result<()>;
    /// Its projects and docs stay, in no initiative.
    async fn delete_initiative(&self, workspace: WorkspaceId, by: MemberId, id: InitiativeId) -> Result<()>;
    async fn document(&self, workspace: WorkspaceId, id: InitiativeId) -> Result<DocumentId>;
    /// As `IssueStore::edit`, for the description of an initiative.
    async fn edit(&self, workspace: WorkspaceId, by: MemberId, id: InitiativeId, update: &[u8]) -> Result<()>;
    /// As `IssueStore::settle`.
    async fn settle(&self, workspace: WorkspaceId, id: InitiativeId) -> Result<()>;
}

/// The docs of a workspace. Who sees one, by what it belongs to, is the caller's business.
#[async_trait]
pub trait DocStore: Send + Sync {
    /// Not deleted, the last changed first.
    async fn docs(&self, workspace: WorkspaceId) -> Result<Vec<Doc>>;
    /// With its text. `NotFound` too once deleted.
    async fn doc(&self, workspace: WorkspaceId, id: DocId) -> Result<(Doc, Description)>;
    /// `Invalid("parent")`: a project or initiative not of the workspace, or deleted.
    async fn create_doc(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        title: &str,
        parent: DocParent,
        content: &str,
    ) -> Result<DocId>;
    async fn change_doc(&self, workspace: WorkspaceId, by: MemberId, id: DocId, change: &DocChange) -> Result<()>;
    async fn delete_doc(&self, workspace: WorkspaceId, by: MemberId, id: DocId) -> Result<()>;
    async fn document(&self, workspace: WorkspaceId, id: DocId) -> Result<DocumentId>;
    /// As `IssueStore::edit`, for the text of a doc.
    async fn edit(&self, workspace: WorkspaceId, by: MemberId, id: DocId, update: &[u8]) -> Result<()>;
    /// As `IssueStore::settle`.
    async fn settle(&self, workspace: WorkspaceId, id: DocId) -> Result<()>;
}

/// What the words of a person find, in issues, projects, docs and initiatives.
#[async_trait]
pub trait SearchStore: Send + Sync {
    /// The best first, of what people of `search.teams` may open. Not what is deleted or in the trash.
    async fn search(&self, workspace: WorkspaceId, search: &Search) -> Result<Vec<Found>>;
}

/// The cycles of teams. Who sees a team, and who may change it, is the caller's business.
#[async_trait]
pub trait CycleStore: Send + Sync {
    /// How the team schedules them, if it has cycles, and all its cycles, first first.
    async fn cycles(&self, workspace: WorkspaceId, team: TeamId) -> Result<(Option<CycleSettings>, Vec<Cycle>)>;
    /// Turns cycles on, changes how they are scheduled, or turns them off (`None`). The cycles to come move; the
    /// one that runs stays as it is. Cycles past and their issues stay when they are turned off.
    async fn set_cycles(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        settings: Option<&CycleSettings>,
        now: DateTime<Utc>,
    ) -> Result<()>;
    /// `None`: the name is its number again.
    async fn rename_cycle(&self, workspace: WorkspaceId, by: MemberId, id: CycleId, name: Option<&str>) -> Result<()>;
    /// The team of a cycle.
    async fn team_of(&self, workspace: WorkspaceId, id: CycleId) -> Result<TeamId>;
    /// For every team with cycles: plans those ahead, and ends those that are over, their unfinished issues going
    /// to the next one. Each team in a transaction of its own: ended once, even if the server stops. Returns how
    /// many cycles ended.
    async fn roll(&self, now: DateTime<Utc>) -> Result<u64>;
}

/// Saved views. Who sees a team, and who may change a view, is the caller's business.
#[async_trait]
pub trait SavedViewStore: Send + Sync {
    /// The personal ones of `owner`, and those shared in `teams`, by name.
    async fn views(&self, workspace: WorkspaceId, owner: MemberId, teams: &[TeamId]) -> Result<Vec<SavedView>>;
    async fn view(&self, workspace: WorkspaceId, id: SavedViewId) -> Result<SavedView>;
    /// `by` owns it. `Invalid`: no such team.
    async fn create_view(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        details: &SavedViewDetails,
    ) -> Result<SavedViewId>;
    async fn change_view(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: SavedViewId,
        details: &SavedViewDetails,
    ) -> Result<()>;
    async fn delete_view(&self, workspace: WorkspaceId, by: MemberId, id: SavedViewId) -> Result<()>;
}

/// AI suggestions about issues (#67). Each change writes `events` and `change_log` (ADR-0004). Who may ask, answer
/// or dismiss is the caller's business.
#[async_trait]
pub trait SuggestionStore: Send + Sync {
    async fn ai(&self, workspace: WorkspaceId) -> Result<WorkspaceAi>;
    /// `llm_key` `None` keeps the one it has. `Invalid("agent")`: not an agent of the workspace.
    async fn set_ai(&self, workspace: WorkspaceId, by: MemberId, ai: &WorkspaceAi) -> Result<()>;
    /// `None`: none was asked, or it was dismissed.
    async fn suggestion(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Option<Suggestion>>;
    /// Asks again, in place of the last one: an agent's session, or a call to the model by a server. `by` None: the
    /// server, for an issue that came in triage. `Invalid("off")`: AI is off for the team, or its agent or model is
    /// not set. `Conflict`: the agent has a session open on the issue.
    async fn ask_suggestion(&self, workspace: WorkspaceId, by: Option<MemberId>, issue: IssueId) -> Result<Suggestion>;
    /// Answers the one pending. `NotFound`: none is. `Invalid("duplicates")`, `Invalid("labels")` or
    /// `Invalid("assignee")`: not of the workspace, of the team, or in it.
    async fn answer_suggestion(
        &self,
        workspace: WorkspaceId,
        by: Option<MemberId>,
        issue: IssueId,
        answer: std::result::Result<&SuggestionAnswer, &str>,
    ) -> Result<()>;
    /// Nothing when there is none.
    async fn dismiss_suggestion(&self, workspace: WorkspaceId, by: MemberId, issue: IssueId) -> Result<()>;
    /// Takes up to `limit` suggestions to make with a model, of every workspace, for `lease` seconds.
    async fn take_due_suggestions(&self, limit: u16, lease: u16) -> Result<Vec<DueSuggestion>>;
    /// Gives it back for later, or fails it after `tries`.
    async fn retry_suggestion(&self, workspace: WorkspaceId, issue: IssueId, error: &str, tries: i16) -> Result<()>;
}

/// Templates people pick when they write an issue (ADR-0053). Each change writes `events` (ADR-0004). Who sees a team,
/// and who may change what, is the caller's business.
#[async_trait]
pub trait IssueTemplateStore: Send + Sync {
    /// Those of the workspace and of these teams, by name. Only these teams are in `default_for`.
    async fn issue_templates(&self, workspace: WorkspaceId, teams: &[TeamId]) -> Result<Vec<NamedTemplate>>;
    /// `Invalid`: `labels` not shared nor of the team, `assignee` not in the team, or not in the workspace without one.
    async fn create_issue_template(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: Option<TeamId>,
        name: &str,
        template: &IssueTemplate,
    ) -> Result<IssueTemplateId>;
    /// All of it, but its team. `Invalid` as for `create_issue_template`.
    async fn change_issue_template(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: IssueTemplateId,
        name: &str,
        template: &IssueTemplate,
    ) -> Result<()>;
    /// Its issues stay. A team that started from it starts from nothing.
    async fn delete_issue_template(&self, workspace: WorkspaceId, by: MemberId, id: IssueTemplateId) -> Result<()>;
    /// `Invalid("template")`: not one of this team nor of the workspace.
    async fn set_default_template(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        template: Option<IssueTemplateId>,
    ) -> Result<()>;
}

/// Issues that come back on a schedule (#151). Each change writes `events` (ADR-0004). Who sees a team, and who may
/// change it, is the caller's business.
#[async_trait]
pub trait RecurringTaskStore: Send + Sync {
    /// Of a team, by name.
    async fn recurring_tasks(&self, workspace: WorkspaceId, team: TeamId) -> Result<Vec<RecurringTask>>;
    async fn recurring_task(&self, workspace: WorkspaceId, id: RecurringTaskId) -> Result<RecurringTask>;
    /// Whether `member` follows it: `Some(true)` every issue it creates too, `Some(false)` its auto-closes only.
    async fn task_subscription(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        id: RecurringTaskId,
    ) -> Result<Option<bool>>;
    /// `member` follows it, as `task_subscription` says, or (`None`) stops.
    async fn subscribe_task(
        &self,
        workspace: WorkspaceId,
        member: MemberId,
        id: RecurringTaskId,
        occurrences: Option<bool>,
    ) -> Result<()>;
    /// Its next run is the first after `now`, none when paused. `Invalid`: `schedule`, `projects` not all of the
    /// team, `assignee` not in the team, `labels` not shared nor of the team, `subscribers` not of the workspace.
    async fn create_recurring_task(
        &self,
        workspace: WorkspaceId,
        (by, by_hand): (MemberId, bool),
        team: TeamId,
        details: &RecurringTaskDetails,
        now: DateTime<Utc>,
    ) -> Result<RecurringTaskId>;
    /// All of it. A new schedule, or a resume, moves its next run to the first after `now`; a pause takes it off.
    /// `Invalid` as for `create_recurring_task`.
    /// `by` None: the scheduler did it.
    async fn change_recurring_task(
        &self,
        workspace: WorkspaceId,
        (by, by_hand): (Option<MemberId>, bool),
        id: RecurringTaskId,
        details: &RecurringTaskDetails,
        now: DateTime<Utc>,
    ) -> Result<()>;
    /// Its issues stay, without it.
    async fn delete_recurring_task(&self, workspace: WorkspaceId, by: MemberId, id: RecurringTaskId) -> Result<()>;
    /// Takes up to `limit` tasks due now, of every workspace, for `lease` seconds: another server does not take them
    /// meanwhile.
    async fn take_due(&self, limit: u16, lease: u16) -> Result<Vec<RecurringTask>>;
    /// Creates an issue per project it covers from its template, as `by` or as no one, but where its last issue is
    /// still open; writes its next run and a `recurring_task.fired` event, all at once. `Conflict("not_due")`: on
    /// `Schedule`, it is paused or not due any more (another server fired it).
    async fn fire(
        &self,
        workspace: WorkspaceId,
        by: Option<MemberId>,
        id: RecurringTaskId,
        trigger: Trigger,
    ) -> Result<Fired>;
}
