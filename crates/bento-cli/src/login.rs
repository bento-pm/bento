//! Signing in with the browser: OAuth with PKCE, sent back to a port of this machine (ADR-0013, RFC 8252).

use std::process::{Command, Stdio};
use std::time::Duration;

use aws_lc_rs::{digest, rand};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use url::Url;

use crate::config::{Refresh, Secret, now};
use crate::{Stop, out};

/// How long the server waits for the person's answer.
const PATIENCE: Duration = Duration::from_secs(600);
const DONE: &str = "Signed in. You can close this page and go back to the terminal.";
const NOT_DONE: &str = "Not signed in. You can close this page and go back to the terminal.";

/// The origin of the server a person typed: HTTPS, unless they ask for something else or it is this machine.
pub fn server(typed: &str) -> Result<String, Stop> {
    let typed = typed.trim();
    let wrong = || Stop::Usage(format!("Not the address of a server: {typed}. Such as https://bento.example.com."));
    let full = if typed.contains("://") {
        typed.to_owned()
    } else {
        let host = typed.split(['/', ':']).next().unwrap_or_default();
        let scheme = if matches!(host, "localhost" | "127.0.0.1") { "http" } else { "https" };
        format!("{scheme}://{typed}")
    };
    let url = Url::parse(&full).map_err(|_| wrong())?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
        return Err(wrong());
    }
    Ok(url.origin().ascii_serialization())
}

fn http() -> Result<Client, Stop> {
    let made = Client::builder()
        .user_agent(concat!("bt/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        // A redirect would take a code or a token somewhere else.
        .redirect(reqwest::redirect::Policy::none())
        .build();
    made.map_err(|e| Stop::unreachable(&e))
}

fn random() -> Result<String, Stop> {
    let mut bytes = [0; 32];
    rand::fill(&mut bytes).map_err(|_| Stop::Refused("The system gives no random numbers.".into()))?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(bytes))
}

#[derive(Deserialize)]
struct Metadata {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: String,
}

#[derive(Deserialize)]
struct Registered {
    client_id: String,
}

#[derive(Deserialize)]
struct Issued {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
    #[serde(default)]
    scope: String,
}

#[derive(Default, Deserialize)]
struct Problem {
    #[serde(default)]
    error_description: String,
}

async fn metadata(http: &Client, server: &str) -> Result<Metadata, Stop> {
    let sent = http.get(format!("{server}/.well-known/oauth-authorization-server")).send().await;
    let answer = sent.map_err(|e| Stop::unreachable(&e))?;
    let not_bento = || Stop::Refused(format!("{server} does not answer as a Bento server."));
    let found: Metadata = answer.json().await.map_err(|_| not_bento())?;
    let own = |url: &str| Url::parse(url).is_ok_and(|url| url.origin().ascii_serialization() == server);
    if !own(&found.issuer) {
        return Err(Stop::Refused(format!("This server says its address is {}: sign in there.", found.issuer)));
    }
    let all = [&found.authorization_endpoint, &found.token_endpoint, &found.registration_endpoint];
    if all.into_iter().all(|url| own(url)) { Ok(found) } else { Err(not_bento()) }
}

async fn trade(http: &Client, url: &str, form: &[(&str, &str)], client_id: &str) -> Result<(Secret, String), Stop> {
    let answer = http.post(url).form(form).send().await.map_err(|e| Stop::unreachable(&e))?;
    let status = answer.status();
    if status == StatusCode::BAD_REQUEST {
        let why = answer.json::<Problem>().await.unwrap_or_default().error_description;
        return Err(Stop::SignedOut(why));
    }
    if !status.is_success() {
        return Err(Stop::Refused(format!("The server could not give a token (HTTP {}).", status.as_u16())));
    }
    let issued: Issued = answer.json().await.map_err(|e| Stop::unreachable(&e))?;
    let ends = now().saturating_add(issued.expires_in);
    let refresh = Refresh { token: issued.refresh_token, client_id: client_id.to_owned(), ends };
    Ok((Secret { token: issued.access_token, refresh: Some(refresh) }, issued.scope))
}

pub async fn refresh(server: &str, old: &Refresh) -> Result<Secret, Stop> {
    let form =
        [("grant_type", "refresh_token"), ("refresh_token", old.token.as_str()), ("client_id", old.client_id.as_str())];
    trade(&http()?, &format!("{server}/oauth/token"), &form, &old.client_id).await.map(|(secret, _)| secret)
}

/// `review`: to approve and merge too, which the person ticks on the page.
pub async fn browser(server: &str, review: bool) -> Result<Secret, Stop> {
    let http = http()?;
    let at = metadata(&http, server).await?;
    let failed = |e: std::io::Error| Stop::Refused(format!("Cannot listen for the browser's answer: {e}"));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(failed)?;
    let redirect = format!("http://127.0.0.1:{}/callback", listener.local_addr().map_err(failed)?.port());

    let client = json!({
        "client_name": "bt",
        "redirect_uris": ["http://127.0.0.1/callback"],
        "token_endpoint_auth_method": "none",
    });
    let sent = http.post(&at.registration_endpoint).json(&client).send().await.map_err(|e| Stop::unreachable(&e))?;
    if !sent.status().is_success() {
        let why = sent.json::<Problem>().await.unwrap_or_default().error_description;
        return Err(Stop::Refused(format!("The server refused to start: {why}")));
    }
    let client = sent.json::<Registered>().await.map_err(|e| Stop::unreachable(&e))?.client_id;

    let (verifier, state) = (random()?, random()?);
    let challenge = BASE64_URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()));
    let mut page = Url::parse(&at.authorization_endpoint)
        .map_err(|_| Stop::Refused(format!("{server} does not answer as a Bento server.")))?;
    page.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", client.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", state.as_str()),
        ("scope", if review { "read write review" } else { "read write" }),
    ]);
    out::tell(&format!("Answer in your browser. If it did not open, go to:\n\n  {page}\n"));
    open(page.as_str());

    let code = tokio::time::timeout(PATIENCE, answer(listener, &state, &at.issuer))
        .await
        .map_err(|_| Stop::Refused("No answer came from the browser.".into()))??;
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("client_id", client.as_str()),
        ("code_verifier", verifier.as_str()),
    ];
    let (secret, scope) = trade(&http, &at.token_endpoint, &form, &client).await?;
    if review && !scope.split(' ').any(|scope| scope == "review") {
        out::tell("You did not tick \u{201c}Approve and merge code in your name\u{201d}: bt will not do it.");
    }
    Ok(secret)
}

/// Opens a page in the person's browser, when there is one.
pub fn open(url: &str) -> bool {
    let (program, first) = if cfg!(windows) {
        ("rundll32", Some("url.dll,FileProtocolHandler"))
    } else if cfg!(target_os = "macos") {
        ("open", None)
    } else {
        ("xdg-open", None)
    };
    let mut command = Command::new(program);
    command.args(first).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command.spawn().is_ok()
}

/// The code the browser brings back. Each connection is read apart: a browser may open one ahead and say nothing.
async fn answer(listener: TcpListener, state: &str, issuer: &str) -> Result<String, Stop> {
    let (send, mut heard) = mpsc::channel(4);
    loop {
        tokio::select! {
            came = listener.accept() => {
                // One that failed is its browser's to try again.
                if let Ok((stream, _)) = came {
                    let (send, state, issuer) = (send.clone(), state.to_owned(), issuer.to_owned());
                    tokio::spawn(async move {
                        if let Some(said) = serve(stream, &state, &issuer).await {
                            drop(send.send(said).await);
                        }
                    });
                }
            }
            Some(said) = heard.recv() => return said,
        }
    }
}

async fn serve(mut stream: TcpStream, state: &str, issuer: &str) -> Option<Result<String, Stop>> {
    let mut read = Vec::new();
    let head = async {
        while !read.windows(4).any(|end| end == b"\r\n\r\n") && read.len() < 16 * 1024 {
            if stream.read_buf(&mut read).await.ok()? == 0 {
                return None;
            }
        }
        Some(())
    };
    tokio::time::timeout(Duration::from_secs(30), head).await.ok()??;
    let said = said(&String::from_utf8_lossy(&read), state, issuer);
    let (status, text) = match &said {
        Some(Ok(_)) => ("200 OK", DONE),
        Some(Err(_)) => ("200 OK", NOT_DONE),
        None => ("404 Not Found", "Not here."),
    };
    let page = format!(
        "<!DOCTYPE html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light dark\">\
         <title>bt</title><p>{text}</p></html>"
    );
    let reply = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\ncache-control: no-store\r\n\
         connection: close\r\n\r\n{page}",
        page.len()
    );
    // The page is a courtesy: the answer counts without it.
    if stream.write_all(reply.as_bytes()).await.is_ok() {
        drop(stream.shutdown().await);
    }
    said
}

/// What a request brings. `None`: it is not the answer to this sign-in, so the wait goes on.
fn said(request: &str, state: &str, issuer: &str) -> Option<Result<String, Stop>> {
    let target = request.lines().next()?.strip_prefix("GET ")?.split(' ').next()?;
    let url = Url::parse("http://127.0.0.1").ok()?.join(target).ok()?;
    let of = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
    if url.path() != "/callback" || of("state").as_deref() != Some(state) || of("iss").as_deref() != Some(issuer) {
        return None;
    }
    Some(of("code").ok_or_else(|| Stop::Refused("You did not allow it.".into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_is_https_unless_it_is_this_machine() {
        assert_eq!(server("bento.example.com/acme").unwrap(), "https://bento.example.com");
        assert_eq!(server("localhost:8080").unwrap(), "http://localhost:8080");
        assert_eq!(server("https://b.example:8443/").unwrap(), "https://b.example:8443");
        for wrong in ["", "ftp://b.example", "https://me:secret@b.example"] {
            assert!(server(wrong).is_err(), "{wrong}");
        }
    }

    #[tokio::test]
    async fn only_the_answer_to_this_sign_in_ends_the_wait() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let at = listener.local_addr().unwrap();
        let wait = tokio::spawn(async move { answer(listener, "mine", "https://b.example").await });
        // Opened ahead, and silent.
        let _ahead = TcpStream::connect(at).await.unwrap();
        let get = async |target: &str| {
            let mut stream = TcpStream::connect(at).await.unwrap();
            stream.write_all(format!("GET {target} HTTP/1.1\r\nhost: x\r\n\r\n").as_bytes()).await.unwrap();
            let mut said = String::new();
            stream.read_to_string(&mut said).await.unwrap();
            said
        };
        for other in [
            "/favicon.ico",
            "/callback?code=evil&state=other&iss=https://b.example",
            "/callback?code=evil&state=mine&iss=https://evil.example",
        ] {
            assert!(get(other).await.starts_with("HTTP/1.1 404"), "{other}");
        }
        assert!(get("/callback?code=good&state=mine&iss=https%3A%2F%2Fb.example").await.contains(DONE));
        assert_eq!(wait.await.unwrap().ok().unwrap(), "good");
        let denied = said("GET /callback?error=access_denied&state=s&iss=i HTTP/1.1", "s", "i");
        assert!(matches!(denied, Some(Err(Stop::Refused(_)))));
    }
}
