//! What it writes in Discord, through the REST API with its bot token.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum DiscordError {
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    /// Such as a missing permission, or a rate limit longer than is worth waiting for.
    #[error("HTTP {0}: {1}")]
    Refused(u16, String),
}

/// Where messages go.
#[async_trait]
pub trait Discord: Send + Sync {
    /// Posts a message in a channel; its id, to edit it later.
    async fn post(&self, channel: &str, message: &Value) -> Result<String, DiscordError>;
    async fn edit(&self, channel: &str, id: &str, message: &Value) -> Result<(), DiscordError>;
    /// Replaces the first answer to an interaction, once told it comes later.
    async fn answer_later(&self, application: &str, token: &str, message: &Value) -> Result<(), DiscordError>;
    /// A new message in answer to an interaction, after its first answer.
    async fn follow_up(&self, application: &str, token: &str, message: &Value) -> Result<(), DiscordError>;
}

pub struct Rest {
    pub http: reqwest::Client,
    /// `https://discord.com/api/v10`, but in tests.
    pub api: String,
    pub bot_token: String,
}

/// A rate limit is waited for when it is this short; past it, Bento's webhook sends again later.
const WAIT_AT_MOST: f64 = 10.0;

impl Rest {
    async fn send(&self, request: impl Fn() -> reqwest::RequestBuilder) -> Result<Value, DiscordError> {
        for _ in 0..2 {
            let response = request().header("Authorization", format!("Bot {}", self.bot_token)).send().await?;
            let status = response.status();
            let body: Value = response.json().await.unwrap_or_default();
            if status.is_success() {
                return Ok(body);
            }
            let wait = body.get("retry_after").and_then(Value::as_f64).unwrap_or(f64::MAX);
            if status != reqwest::StatusCode::TOO_MANY_REQUESTS || wait > WAIT_AT_MOST {
                return Err(DiscordError::Refused(status.as_u16(), body.to_string()));
            }
            actix_web::rt::time::sleep(Duration::from_secs_f64(wait.max(0.0))).await;
        }
        Err(DiscordError::Refused(429, "still rate limited".into()))
    }
}

#[async_trait]
impl Discord for Rest {
    async fn post(&self, channel: &str, message: &Value) -> Result<String, DiscordError> {
        let url = format!("{}/channels/{channel}/messages", self.api);
        let sent = self.send(|| self.http.post(&url).json(message)).await?;
        Ok(sent.get("id").and_then(Value::as_str).unwrap_or_default().to_owned())
    }

    async fn edit(&self, channel: &str, id: &str, message: &Value) -> Result<(), DiscordError> {
        let url = format!("{}/channels/{channel}/messages/{id}", self.api);
        self.send(|| self.http.patch(&url).json(message)).await.map(drop)
    }

    async fn answer_later(&self, application: &str, token: &str, message: &Value) -> Result<(), DiscordError> {
        let url = format!("{}/webhooks/{application}/{token}/messages/@original", self.api);
        self.send(|| self.http.patch(&url).json(message)).await.map(drop)
    }

    async fn follow_up(&self, application: &str, token: &str, message: &Value) -> Result<(), DiscordError> {
        let url = format!("{}/webhooks/{application}/{token}", self.api);
        self.send(|| self.http.post(&url).json(message)).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use actix_web::{App, HttpResponse, HttpServer, web};
    use serde_json::json;

    use super::*;

    /// A Discord that rate-limits the first `limited` requests for `retry_after` seconds.
    async fn stub(limited: usize, retry_after: f64) -> (Rest, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let server = HttpServer::new(move || {
            let seen = seen.clone();
            App::new().default_service(web::to(move || {
                let n = seen.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n < limited {
                        HttpResponse::TooManyRequests().json(json!({ "retry_after": retry_after, "global": false }))
                    } else {
                        HttpResponse::Ok().json(json!({ "id": "1322156786291707999" }))
                    }
                }
            }))
        })
        .workers(1)
        .bind("127.0.0.1:0")
        .unwrap();
        let api = format!("http://{}", server.addrs()[0]);
        actix_web::rt::spawn(server.run());
        (Rest { http: reqwest::Client::new(), api, bot_token: "token".into() }, calls)
    }

    #[actix_web::test]
    async fn a_short_rate_limit_is_waited_for() {
        let (rest, calls) = stub(1, 0.05).await;
        assert_eq!(rest.post("1", &json!({})).await.unwrap(), "1322156786291707999");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[actix_web::test]
    async fn a_long_one_is_left_to_bento() {
        let (rest, calls) = stub(1, 60.0).await;
        assert!(matches!(rest.edit("1", "2", &json!({})).await, Err(DiscordError::Refused(429, _))));
        assert_eq!(calls.load(Ordering::SeqCst), 1, "not waited for");
    }
}
