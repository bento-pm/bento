//! Entities, rules and ports. Nothing here knows about SQL, HTTP or a file system (ADR-0002).

mod accounts;
mod agent_sessions;
mod agents;
mod api_keys;
mod attachments;
mod attention;
mod budgets;
mod comments;
mod conditions;
mod cycles;
mod exports;
mod extensions;
mod flow;
mod github;
mod identity;
mod ids;
mod inbox;
mod initiatives;
mod insights;
mod issue_templates;
mod issues;
mod labels;
mod links;
mod log;
mod members;
mod merge_rules;
mod names;
mod oauth;
pub mod ports;
mod projects;
mod recurring;
mod results;
mod reviews;
mod runners;
mod search;
mod teams;
mod views;
mod webhooks;
mod workflow;

pub use accounts::{
    Credentials, Device, EmailNotifications, FirstAgent, FirstSteps, OpenSession, Role, StoredImage, TwoFactor, User,
    Workspace, WorkspaceDetails,
};
pub use agent_sessions::{
    AGENT_SESSIONS_MAX, AgentSession, Decision, Evidence, EvidenceKind, EvidenceResult, Held, NewDecision, Proof,
    Runner, RunnerSign, SessionEnd, SessionFilter, SessionOrder, SessionReport, SessionStatus, Step, Usage,
};
pub use agents::{Agent, AgentDetails, Grantee, LaunchMode, NewAgent, OnOwnerLeave};
pub use api_keys::{ApiKey, ERROR_LABEL, ErrorTarget, KeyBearer, NewApiKey, ReportedError, error_title};
pub use attachments::{Attachment, attachment_key, preview_key};
pub use attention::{AttentionItem, AttentionKind, ToReview};
pub use budgets::{Budget, BudgetUse};
pub use comments::Comment;
pub use conditions::{Condition, ConditionGroup, Conditions, IssueDate, Reference, Test};
pub use cycles::{Cycle, CycleSettings};
pub use exports::{EXPORT_DAYS, EXPORT_FILES, Export, ExportStatus, export_key};
pub use extensions::{Extension, Manifest, extension_version};
pub use flow::{
    AiMode, DueSuggestion, SLA_MINUTES_MAX, Suggestion, SuggestionAnswer, SuggestionStatus, TeamFlow, WorkspaceAi,
};
pub use github::{
    GitHubApp, GitHubComment, GitHubIssue, GitHubSync, GitHubSyncProblem, GitHubSyncStatus, NewGitHubSync,
};
pub use identity::{
    ExternalIdentity, Granted, GroupRole, GroupRules, IdentityProvider, IdentityProviderDetails, LinkAsks, PendingLink,
    SignInAttempt, SignedIn,
};
pub use ids::{
    AgentSessionId, ApiKeyId, AttachmentId, CommentId, CriterionId, CycleId, DocId, DocumentId, EventId, ExportId,
    ExtensionId, GitHubSyncId, IdentityProviderId, InitiativeId, InvitationId, IssueId, IssueTemplateId, LabelGroupId,
    LabelId, MemberId, MergeRuleId, MilestoneId, NotificationId, OAuthGrantId, ProjectId, ProjectUpdateId,
    RecurringTaskId, ReviewId, RunnerId, SavedViewId, SessionId, TeamId, UserId, WebhookDeliveryId, WebhookId,
    WorkflowStateId, WorkspaceId,
};
pub use inbox::{Actor, IssueSummary, Kind, Mailing, NewNotification, Notification};
pub use initiatives::{Doc, DocChange, DocParent, Initiative, InitiativeChange, InitiativeDetails, InitiativeStatus};
pub use insights::{History, Tally, Week, Within, cycle_days, last_weeks};
pub use issue_templates::NamedTemplate;
pub use issues::{
    Criterion, Description, Issue, IssueChange, IssueFilter, IssueRef, NewIssue, Priority, PurgedIssues, Relation,
    RelationKind,
};
pub use labels::{Label, LabelDetails, LabelGroup};
pub use links::{
    CiStatus, ExternalLink, ExternalRef, Forge, LinkCommits, LinkKind, LinkMerge, LinkProvider, LinkState, MergeState,
    MovedBy, PullRequestStates, host,
};
pub use log::{Change, ChangeOp, Changes, Event, EventSubject, Notice, Presence, Sign};
pub use members::{Invitation, InvitationPreview, Member, NewInvitation};
pub use merge_rules::{
    Doubt, Doubted, MERGE_RULE_TRIALS, MergeCandidate, MergeFacts, MergeRule, MergeRuleDetails, MergeRuleSaid,
    MergeRuling, PERSON_PATHS, RuleSignature, Touched, touched, valid_merge_path,
};
pub use names::{InvalidTeamKey, TeamKey};
pub use oauth::{Allowed, AuthRequest, NewTokens, OAuthClient, OAuthGrant, Scopes};
pub use projects::{
    Health, Milestone, MilestoneChange, Progress, Project, ProjectChange, ProjectDetails, ProjectStatus, ProjectUpdate,
};
pub use recurring::{
    Fired, InvalidSchedule, IssueTemplate, RecurringTask, RecurringTaskDetails, Schedule, Skipped, Trigger,
};
pub use results::{AgentResult, RESULTS_ENOUGH, Request, Run, Worked, agent_results};
pub use reviews::{NewReview, Review, ReviewNote, SentBack, Side, Verdict};
pub use runners::{RegisteredRunner, RunnerDetails};
pub use search::{Found, FoundWhat, Search};
pub use teams::{Team, TeamDetails, TeamPerson};
pub use views::{SavedView, SavedViewDetails};
pub use webhooks::{Delivery, DeliveryStatus, DueDelivery, NewWebhook, Outcome, Webhook};
pub use workflow::{DEFAULT_STATES, DefaultState, NewState, StateCategory, StateChange, StateRole, WorkflowState};
