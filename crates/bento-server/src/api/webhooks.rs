//! Where the events of a workspace are sent (ADR-0020). Only its admins, signed in, see and change them.

use actix_web::HttpRequest;
use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{delete, get, post};
use bento_api::{DeliveryStatus, NewWebhook, Problem, Webhook, WebhookCreated, WebhookDelivery, rules};
use bento_domain::ports::StoreError;
use bento_domain::{WebhookId, WorkspaceId};

use super::issues::date;
use super::members::admin;
use super::teams::not_found;
use super::{Answer, Refusal};
use crate::webhooks::{Allowed, SECRET_PREFIX, Seal, webhook_url_problem};
use crate::{Stores, auth};

/// The last deliveries shown.
const HISTORY: u16 = 50;

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => not_found(),
        e => Refusal::failed(e),
    }
}

fn body(hook: bento_domain::Webhook) -> Webhook {
    Webhook { id: hook.id.to_string(), url: hook.url, events: hook.event_names, created_at: date(hook.created_at) }
}

async fn list(stores: &Stores, id: WorkspaceId) -> Answer<Vec<Webhook>> {
    let hooks = stores.webhooks.webhooks(id).await.map_err(|e| refusal(&e))?;
    Ok(Json(hooks.into_iter().map(body).collect()))
}

/// List the webhooks
#[utoipa::path(tag = "webhooks", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "The last first", body = Vec<Webhook>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/webhooks")]
pub async fn read_webhooks(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<Vec<Webhook>> {
    admin(&req, &stores, *id).await?;
    list(&stores, *id).await
}

/// Create a webhook
///
/// Bento sends each event of the workspace there, as JSON in a POST: its `id`, `name`, `occurred_at`, `workspace`,
/// `actor`, `subject` and `payload`. Changes of someone's inbox are not sent. The first delivery is the
/// `webhook.created` of the webhook itself.
///
/// Headers: `Bento-Event`, `Bento-Delivery`, and `Bento-Signature: t=<unix seconds>,v1=<hex>`, where `v1` is the
/// HMAC-SHA256 of `<t>.<body>` with the secret. An answer other than 2xx within 10 seconds is tried again 30 seconds
/// later, then twice as long each time, 8 tries in all. Redirects are not followed.
#[utoipa::path(tag = "webhooks", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Created, with its secret", body = WebhookCreated),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 409, description = "The instance has no `server.instance_key` to seal secrets with", body = Problem),
    (status = 422, description = "A field is not valid, or the URL is in a private network", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/webhooks")]
pub async fn create_webhook(
    req: HttpRequest,
    stores: Data<Stores>,
    seal: Data<Option<Seal>>,
    allowed: Data<Allowed>,
    id: Path<WorkspaceId>,
    sent: Json<NewWebhook>,
) -> Answer<WebhookCreated> {
    let workspace = admin(&req, &stores, *id).await?;
    let url = sent.url.trim().to_owned();
    if !rules::valid_webhook_url(&url) {
        return Err(Refusal::invalid(rules::WEBHOOK_URL_INVALID));
    }
    if let Some(problem) = webhook_url_problem(&url, &allowed) {
        return Err(Refusal::invalid(problem));
    }
    let mut events: Vec<String> = sent.events.iter().map(|name| name.trim().to_owned()).collect();
    events.sort();
    events.dedup();
    if events.len() > rules::WEBHOOK_EVENTS_MAX || !events.iter().all(|name| rules::valid_event_name(name)) {
        return Err(Refusal::invalid(rules::WEBHOOK_EVENTS_INVALID));
    }
    let Some(seal) = seal.as_ref() else {
        let why = "Webhooks need an instance key: ask the admin of this server to set server.instance_key.";
        return Err(Refusal::new(StatusCode::CONFLICT, why));
    };
    let secret = format!("{SECRET_PREFIX}{}", auth::random_token());
    let sealed_secret = seal.seal(secret.as_bytes()).ok_or_else(|| Refusal::failed(&StoreError::backend("seal")))?;
    let new = bento_domain::NewWebhook { url, event_names: events, sealed_secret };
    let made = stores.webhooks.add_webhook(*id, workspace.member, &new).await.map_err(|e| refusal(&e))?;
    let Json(hooks) = list(&stores, *id).await?;
    let webhook = hooks.into_iter().find(|hook| hook.id == made.to_string()).ok_or_else(not_found)?;
    Ok(Json(WebhookCreated { webhook, secret }))
}

/// Delete a webhook
///
/// Nothing more is sent there, not even what was still to be tried again. Its deliveries go with it.
#[utoipa::path(tag = "webhooks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("webhook" = String, Path, description = "Id of the webhook"),
), responses(
    (status = 200, description = "Deleted: the webhooks left", body = Vec<Webhook>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such webhook", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/webhooks/{webhook}")]
pub async fn delete_webhook(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, WebhookId)>,
) -> Answer<Vec<Webhook>> {
    let (id, hook) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    stores.webhooks.delete_webhook(id, workspace.member, hook).await.map_err(|e| refusal(&e))?;
    list(&stores, id).await
}

/// List the deliveries of a webhook
///
/// The last 50, and how their last try went. They are kept 30 days.
#[utoipa::path(tag = "webhooks", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("webhook" = String, Path, description = "Id of the webhook"),
), responses(
    (status = 200, description = "The last first", body = Vec<WebhookDelivery>),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such webhook", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/webhooks/{webhook}/deliveries")]
pub async fn read_deliveries(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, WebhookId)>,
) -> Answer<Vec<WebhookDelivery>> {
    let (id, hook) = path.into_inner();
    admin(&req, &stores, id).await?;
    let hooks = stores.webhooks.webhooks(id).await.map_err(|e| refusal(&e))?;
    if !hooks.iter().any(|h| h.id == hook) {
        return Err(not_found());
    }
    let list = stores.webhooks.deliveries(id, hook, HISTORY).await.map_err(|e| refusal(&e))?;
    Ok(Json(list.into_iter().map(delivery).collect()))
}

fn delivery(d: bento_domain::Delivery) -> WebhookDelivery {
    WebhookDelivery {
        id: d.id.to_string(),
        event: d.event.to_string(),
        event_name: d.event_name,
        status: match d.status {
            bento_domain::DeliveryStatus::Pending => DeliveryStatus::Pending,
            bento_domain::DeliveryStatus::Delivered => DeliveryStatus::Delivered,
            bento_domain::DeliveryStatus::Failed => DeliveryStatus::Failed,
        },
        attempts: d.attempts,
        created_at: date(d.created_at),
        last_attempt_at: d.last_attempt_at.map(date),
        next_attempt_at: d.next_attempt_at.map(date),
        response_status: d.response_status,
        error: d.error,
    }
}
