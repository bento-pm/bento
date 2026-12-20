use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use crate::{DocumentId, EventId, MemberId, WorkspaceId};

/// Something that happened: activity, audit, agent steps. Append-only (ADR-0004).
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub id: EventId,
    pub occurred_at: DateTime<Utc>,
    /// `<subject>.<past participle>`, such as `issue.created`.
    pub name: String,
    pub actor: Option<MemberId>,
    pub subject: EventSubject,
    pub payload: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EventSubject {
    pub kind: String,
    pub id: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeOp {
    Upsert,
    Delete,
}

/// One step a client replays to bring its copy of a workspace up to date.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub seq: i64,
    pub entity: String,
    pub entity_id: Uuid,
    pub op: ChangeOp,
    pub payload: Value,
}

/// What a server hears about, whichever server did it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Workspace(WorkspaceId),
    /// Someone wrote in it.
    Document(DocumentId),
    /// Some may have been missed, about anything.
    Missed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Changes {
    /// In order, without a gap. Empty: the client is up to date.
    Next(Vec<Change>),
    /// The log no longer goes back that far: the client must load the workspace again.
    Expired,
}
