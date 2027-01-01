use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! ids {
    ($($name:ident),+ $(,)?) => {$(
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            /// A new id, sorted by creation time (UUIDv7).
            #[expect(clippy::new_without_default, reason = "a random id is not a default value")]
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    )+};
}

ids!(
    AgentSessionId,
    ApiKeyId,
    AttachmentId,
    CommentId,
    CriterionId,
    CycleId,
    DocId,
    DocumentId,
    EventId,
    ExportId,
    ExtensionId,
    GitHubSyncId,
    IdentityProviderId,
    InitiativeId,
    InvitationId,
    IssueId,
    IssueTemplateId,
    LabelGroupId,
    LabelId,
    MemberId,
    MilestoneId,
    NotificationId,
    OAuthGrantId,
    ProjectId,
    ProjectUpdateId,
    RecurringTaskId,
    ReviewId,
    MergeRuleId,
    RunnerId,
    SavedViewId,
    SessionId,
    TeamId,
    UserId,
    WebhookDeliveryId,
    WebhookId,
    WorkflowStateId,
    WorkspaceId
);
