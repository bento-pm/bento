use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::{EventId, WebhookDeliveryId, WebhookId};

/// Where the events of a workspace are sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Webhook {
    pub id: WebhookId,
    pub url: String,
    /// Empty: all of them.
    pub event_names: Vec<String>,
    pub created_at: DateTime<Utc>,
}

/// What is sent to create a webhook. The server seals its secret with the instance key.
pub struct NewWebhook {
    pub url: String,
    pub event_names: Vec<String>,
    pub sealed_secret: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryStatus {
    /// Not sent yet, or to be tried again.
    Pending,
    Delivered,
    /// Every try failed.
    Failed,
}

/// One event sent to one webhook, and how its last try went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub id: WebhookDeliveryId,
    pub event: EventId,
    pub event_name: String,
    pub status: DeliveryStatus,
    pub attempts: u16,
    pub created_at: DateTime<Utc>,
    pub last_attempt_at: Option<DateTime<Utc>>,
    /// Pending only.
    pub next_attempt_at: Option<DateTime<Utc>>,
    /// The HTTP status of the last answer.
    pub response_status: Option<u16>,
    /// Why the last try failed.
    pub error: Option<String>,
}

/// A delivery taken to be sent now. Nobody else takes it before `Outcome` is recorded or its lease ends.
#[derive(Clone, Debug, PartialEq)]
pub struct DueDelivery {
    pub id: WebhookDeliveryId,
    pub url: String,
    pub sealed_secret: Vec<u8>,
    pub event_name: String,
    /// Tries before this one.
    pub attempts: u16,
    pub body: Value,
}

/// How a try went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub response_status: Option<u16>,
    /// `None`: delivered.
    pub error: Option<String>,
    /// `None` after a failure: the last try.
    pub retry_at: Option<DateTime<Utc>>,
}
