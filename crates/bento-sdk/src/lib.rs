//! Calls the API of a Bento server with an API key (ADR-0009). Each route a key may use is a method of [`Client`],
//! written from `openapi.json` by `task sdk` (ADR-0006), with the types the server itself uses.
//!
//! ```no_run
//! # async fn run() -> Result<(), bento_sdk::Error> {
//! let bento = bento_sdk::Client::new("https://bento.example.com", "bento_…")?;
//! let me = bento.read_account().await?;
//! let workspace = me.current_workspace.unwrap_or_default();
//! for team in bento.read_teams(&workspace).await? {
//!     println!("{} {}", team.key, team.name);
//! }
//! # Ok(())
//! # }
//! ```

#[rustfmt::skip]
mod generated;

pub use bento_api as types;
use bytes::Bytes;
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The server answered no, with what it says to show.
    #[error("{message} (HTTP {status})")]
    Api { status: StatusCode, message: String },
    /// The request did not get an answer, or the answer was not what the API says.
    #[error(transparent)]
    Http(#[from] reqwest::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// A Bento server, and the key to call it with.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Client {
    /// `base_url` is where the server is, such as `https://bento.example.com`. `token` is an API key, `bento_…`.
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Result<Self> {
        // An idle timeout, not a total one: a claim may wait 30 s for a session with nothing sent, and an attachment
        // may take longer than any fixed total to come down.
        let http = reqwest::Client::builder()
            .user_agent(concat!("bento-sdk/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(60))
            .build()?;
        Ok(Self::with_http(http, base_url, token))
    }

    /// With an HTTP client of your own: a proxy, other timeouts.
    pub fn with_http(http: reqwest::Client, base_url: impl Into<String>, token: impl Into<String>) -> Self {
        Self { http, base: base_url.into().trim_end_matches('/').to_owned(), token: token.into() }
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http.request(method, format!("{}{path}", self.base)).bearer_auth(&self.token)
    }

    async fn answer(request: RequestBuilder) -> Result<Response> {
        let answer = request.send().await?;
        let status = answer.status();
        if status.is_success() {
            return Ok(answer);
        }
        let message = match answer.json::<bento_api::Problem>().await {
            Ok(problem) => problem.message,
            Err(_) => status.canonical_reason().unwrap_or("The request failed.").to_owned(),
        };
        Err(Error::Api { status, message })
    }

    async fn json<T: DeserializeOwned>(request: RequestBuilder) -> Result<T> {
        Ok(Self::answer(request).await?.json().await?)
    }

    async fn bytes(request: RequestBuilder) -> Result<Bytes> {
        Ok(Self::answer(request).await?.bytes().await?)
    }
}

/// What serde calls a value of an enum of `bento_api`, such as `blocked_by`.
fn name<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
}

/// One segment of a path: an id, or an identifier such as `ENG-123`.
fn segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_segment_cannot_leave_its_place() {
        assert_eq!(super::segment("ENG-123"), "ENG-123");
        assert_eq!(super::segment("../me?x=1 y"), "..%2Fme%3Fx%3D1%20y");
        assert_eq!(super::segment("é"), "%C3%A9");
    }
}
