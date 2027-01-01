use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{DocumentId, EventId, MemberId, UserId, WorkspaceId};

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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Workspace(WorkspaceId),
    /// Someone wrote in it.
    Document(DocumentId),
    Presence(Box<Presence>),
    /// A session of this agent waits for a runner.
    Pending(MemberId),
    /// A session of this person was closed.
    SignedOut(UserId),
    /// A webhook delivery was queued.
    Deliveries,
    /// Some may have been missed, about anything.
    Missed,
}

/// Where someone is in a document. Only told, never stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presence {
    pub document: DocumentId,
    pub connection: Uuid,
    pub member: MemberId,
    pub name: String,
    pub sign: Sign,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sign {
    /// They do not know who else is here: the others tell them.
    Arrived,
    /// Both ends of what they selected, the caret last. None: they only read.
    Here(Option<(Vec<u8>, Vec<u8>)>),
    Gone,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Changes {
    /// In order, without a gap. Empty: the client is up to date.
    Next(Vec<Change>),
    /// The log no longer goes back that far: the client must load the workspace again.
    Expired,
}
