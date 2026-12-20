//! HTTP for the desktop. The session token is only ever in the `Set-Cookie` header: it is read
//! there, sent back as a cookie, and kept in the system's keychain between launches.

use std::io::{self, Read};
use std::sync::LazyLock;
use std::time::Duration;

use rune::FileHandle;
use rune::credentials::Credentials;
use ureq::Agent;
use ureq::http::{self, HeaderMap};
use ureq::tls::{RootCerts, TlsConfig};

use super::{Body, Client, Failure, Reply, Request};

const SERVICE: &str = "dev.bento.client";
const COOKIE: &str = "bento_session";
/// The server takes images of 512 KB at most, so every answer is small.
const BODY_MAX: u64 = 8 * 1024 * 1024;

/// The server the client talks to, and who it is there.
#[derive(Clone, Default)]
pub struct Session {
    pub server: String,
    pub token: Option<String>,
}

impl Session {
    /// What the keychain holds from the last launch. Blocks.
    pub fn stored() -> Option<Self> {
        let found = Credentials::system().read(SERVICE).inspect_err(|e| eprintln!("keychain: {e}")).ok()??;
        let token = String::from_utf8(found.secret().to_vec()).ok().filter(|token| !token.is_empty());
        Some(Self { server: found.account().to_owned(), token })
    }

    /// Keeps the server, and the token while signed in. Blocks.
    pub fn store(&self) {
        let token = self.token.as_deref().unwrap_or_default();
        if let Err(e) = Credentials::system().write(SERVICE, &self.server, token.as_bytes()) {
            eprintln!("keychain: {e}. The session ends with the window.");
        }
    }
}

/// The origin of the server a person typed. HTTPS unless they ask for something else, or it is this machine.
pub fn server_url(typed: &str) -> Option<String> {
    let typed = typed.trim().trim_end_matches('/');
    let full = if typed.contains("://") {
        typed.to_owned()
    } else {
        let host = typed.split(['/', ':']).next().unwrap_or_default();
        let scheme = if matches!(host, "localhost" | "127.0.0.1") { "http" } else { "https" };
        format!("{scheme}://{typed}")
    };
    let uri: http::Uri = full.parse().ok()?;
    let scheme = uri.scheme_str().filter(|scheme| matches!(*scheme, "http" | "https"))?;
    let authority = uri.authority().filter(|authority| !authority.as_str().contains('@'))?;
    Some(format!("{scheme}://{authority}"))
}

static AGENT: LazyLock<Agent> = LazyLock::new(|| {
    // The platform's certificates, so a company or home authority works as it does in a browser.
    let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build();
    Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        // A redirect would take the session cookie somewhere else.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .new_agent()
});

pub fn spawn(work: impl FnOnce() + Send + 'static) {
    if let Err(e) = rune::task::spawn("bento", work) {
        eprintln!("cannot start a worker: {e}");
    }
}

#[cfg_attr(test, expect(dead_code, reason = "tests answer the requests themselves"))]
pub fn send(client: &Client, request: Request, then: impl FnOnce(Reply) + Send + 'static) {
    let session = client.session.clone();
    spawn(move || then(exchange(&session, request).map(|(_, body)| body)));
}

pub fn read(file: FileHandle, then: impl FnOnce(io::Result<Vec<u8>>) + Send + 'static) {
    spawn(move || then(file.read_bytes()));
}

#[cfg_attr(test, expect(dead_code, reason = "tests answer the requests themselves"))]
/// Signs in, and returns the session with the body of the answer.
pub fn sign_in(server: String, request: Request) -> Result<(Session, Vec<u8>), Failure> {
    let (headers, body) = exchange(&Session { server: server.clone(), token: None }, request)?;
    let token = session_token(&headers)
        .ok_or_else(|| Failure { status: 0, message: "The server did not open a session.".to_owned() })?;
    Ok((Session { server, token: Some(token) }, body))
}

fn session_token(headers: &HeaderMap) -> Option<String> {
    headers.get_all(http::header::SET_COOKIE).iter().find_map(|cookie| {
        let (name, value) = cookie.to_str().ok()?.split(';').next()?.split_once('=')?;
        (name.trim() == COOKIE && !value.is_empty()).then(|| value.to_owned())
    })
}

fn exchange(session: &Session, request: Request) -> Result<(HeaderMap, Vec<u8>), Failure> {
    let mut builder =
        http::Request::builder().method(request.method).uri(format!("{}{}", session.server, request.path));
    if let Some(kind) = request.body.content_type() {
        builder = builder.header(http::header::CONTENT_TYPE, kind);
    }
    if let Some(token) = &session.token {
        builder = builder.header(http::header::COOKIE, format!("{COOKIE}={token}"));
    }
    let body = match request.body {
        Body::None => Vec::new(),
        Body::Json(json) => json.into_bytes(),
        Body::Bytes(bytes) => bytes,
    };
    let response =
        builder.body(body).map_err(ureq::Error::from).and_then(|r| AGENT.run(r)).map_err(Failure::unreachable)?;
    let (parts, body) = response.into_parts();
    let mut data = Vec::new();
    body.into_reader().take(BODY_MAX).read_to_end(&mut data).map_err(Failure::unreachable)?;
    if parts.status.is_success() {
        Ok((parts.headers, data))
    } else {
        Err(Failure::refused(parts.status.as_u16(), &data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_https_unless_local() {
        assert_eq!(server_url(" bento.example.com/ ").as_deref(), Some("https://bento.example.com"));
        assert_eq!(server_url("https://bento.example.com/login").as_deref(), Some("https://bento.example.com"));
        assert_eq!(server_url("localhost:8080").as_deref(), Some("http://localhost:8080"));
        assert_eq!(server_url("http://10.0.0.4:8080").as_deref(), Some("http://10.0.0.4:8080"));
        for bad in ["", "ftp://bento.example.com", "https://me@bento.example.com", "two words"] {
            assert_eq!(server_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_token_comes_from_the_session_cookie_only() {
        let mut headers = HeaderMap::new();
        headers.append("set-cookie", "other=1; Path=/".parse().unwrap());
        assert_eq!(session_token(&headers), None);
        headers.append("set-cookie", "bento_session=abc123; HttpOnly; Path=/".parse().unwrap());
        assert_eq!(session_token(&headers).as_deref(), Some("abc123"));
    }
}
