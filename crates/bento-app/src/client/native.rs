//! HTTP for the desktop. The session token is only ever in the `Set-Cookie` header: it is read
//! there, sent back as a cookie, and kept in the system's keychain between launches.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use rune::FileHandle;
use rune::credentials::Credentials;
use rustls_platform_verifier::ConfigVerifierExt;
use tungstenite::client::IntoClientRequest;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Connector, Message, WebSocket, client_tls_with_config};
use ureq::Agent;
use ureq::http::{self, HeaderMap};
use ureq::tls::{RootCerts, TlsConfig};

use super::{Body, Client, Failure, Heard, Reply, Request, saved};

const SERVICE: &str = "dev.bento.client";
const COOKIE: &str = "bento_session";
/// Every answer but a downloaded file, which goes straight to its file, is small.
const BODY_MAX: u64 = 8 * 1024 * 1024;
/// The server sends something every 30 seconds: past this, it is gone.
const SILENCE_MAX: Duration = Duration::from_secs(75);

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
        // What the list of open sessions calls this app.
        .user_agent(concat!("Bento/", env!("CARGO_PKG_VERSION"), " (").to_owned() + std::env::consts::OS + ")")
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
    let (session, offline) = (client.session.clone(), client.offline.clone());
    spawn(move || {
        // A read is kept for when the server is out of reach; a change is not.
        let file = (request.method == "GET" && session.token.is_some())
            .then(saved::folder)
            .flatten()
            .map(|folder| saved::file(&folder, &session.server, &request.path));
        let reply = exchange(&session, request).map(|(_, body)| body);
        then(match (reply, file) {
            (Ok(body), Some(file)) => {
                saved::keep(&file, &body);
                offline.store(false, Ordering::Relaxed);
                Ok(body)
            }
            (Err(failure), Some(file)) if failure.status == 0 => match saved::read(&file) {
                Some(body) => {
                    offline.store(true, Ordering::Relaxed);
                    Ok(body)
                }
                None => Err(failure),
            },
            (reply, _) => reply,
        });
    });
}

/// An open WebSocket. Dropping it closes it once everything is said, which ends its threads.
pub struct Line(Sender<String>);

impl Line {
    pub fn say(&self, text: String) {
        // Nobody listens any more: `Closed` is on its way.
        drop(self.0.send(text));
    }
}

pub fn listen(client: &Client, path: &str, heard: impl Fn(Heard) + Send + 'static) -> Option<Line> {
    let (line, said) = channel();
    let (session, path) = (client.session.clone(), path.to_owned());
    spawn(move || {
        if let Err(e) = follow(&session, &path, said, &heard) {
            eprintln!("live: {e}");
        }
        heard(Heard::Closed);
    });
    Some(Line(line))
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// Reads until it is closed. Another thread says what there is to say.
fn follow(
    session: &Session,
    path: &str,
    said: Receiver<String>,
    heard: &impl Fn(Heard),
) -> Result<(), Box<dyn std::error::Error>> {
    let url: http::Uri = format!("{}{path}", session.server.replacen("http", "ws", 1)).parse()?;
    let port = url.port_u16().unwrap_or(if url.scheme_str() == Some("wss") { 443 } else { 80 });
    let host = url.host().unwrap_or_default().trim_matches(['[', ']']).to_owned();
    let stream = TcpStream::connect((host, port))?;
    stream.set_read_timeout(Some(SILENCE_MAX))?;
    stream.set_write_timeout(Some(SILENCE_MAX))?;
    stream.set_nodelay(true)?;

    let socket = Arc::new(Mutex::new(None::<Socket>));
    let (speaker, wire) = (socket.clone(), stream.try_clone()?);
    spawn(move || {
        for text in said {
            let mut socket = speaker.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(Err(e)) = socket.as_mut().map(|socket| socket.send(Message::text(text))) {
                eprintln!("live: {e}");
                break;
            }
        }
        // Already closed is fine too.
        drop(wire.shutdown(Shutdown::Both));
    });

    let mut request = url.into_client_request()?;
    if let Some(token) = &session.token {
        request.headers_mut().insert(http::header::COOKIE, format!("{COOKIE}={token}").parse()?);
    }
    let tls = Connector::Rustls(Arc::new(rustls::ClientConfig::with_platform_verifier()?));
    let wire = stream.try_clone()?;
    let (opened, _) =
        client_tls_with_config(request, wire, None, Some(tls)).map_err(|e| format!("not connected: {e}"))?;
    *socket.lock().unwrap_or_else(PoisonError::into_inner) = Some(opened);
    heard(Heard::Opened);
    loop {
        // What is there, without keeping the one who speaks waiting for the rest.
        stream.set_read_timeout(Some(Duration::from_millis(1)))?;
        loop {
            let next = socket.lock().unwrap_or_else(PoisonError::into_inner).as_mut().map(WebSocket::read);
            match next {
                Some(Ok(Message::Text(text))) => heard(Heard::Message(text.to_string())),
                None | Some(Ok(Message::Close(_))) => return Ok(()),
                Some(Ok(_)) => {}
                Some(Err(tungstenite::Error::Io(e)))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    break;
                }
                Some(Err(e)) => return Err(e.into()),
            }
        }
        // Then until there is more.
        stream.set_read_timeout(Some(SILENCE_MAX))?;
        if stream.peek(&mut [0])? == 0 {
            return Ok(());
        }
    }
}

pub fn read(file: FileHandle, then: impl FnOnce(io::Result<Vec<u8>>) + Send + 'static) {
    spawn(move || then(file.read_bytes()));
}

#[cfg_attr(test, expect(dead_code, reason = "tests answer the requests themselves"))]
/// Signs in, and returns the session with the body of the answer.
pub fn sign_in(server: String, request: Request) -> Result<(Session, Vec<u8>), Failure> {
    let (headers, body) = exchange(&Session { server: server.clone(), token: None }, request)?;
    let token = session_token(&headers)
        .ok_or_else(|| Failure { status: 0, message: t!("client-native.no-session").to_owned() })?;
    Ok((Session { server, token: Some(token) }, body))
}

fn session_token(headers: &HeaderMap) -> Option<String> {
    headers.get_all(http::header::SET_COOKIE).iter().find_map(|cookie| {
        let (name, value) = cookie.to_str().ok()?.split(';').next()?.split_once('=')?;
        (name.trim() == COOKIE && !value.is_empty()).then(|| value.to_owned())
    })
}

/// A file goes up or down for as long as it takes: only the other requests have a time limit.
fn run(
    session: &Session,
    method: &str,
    path: &str,
    kind: Option<&str>,
    body: Vec<u8>,
    file: bool,
) -> Result<http::Response<ureq::Body>, Failure> {
    let mut builder = http::Request::builder().method(method).uri(format!("{}{path}", session.server));
    if let Some(kind) = kind {
        builder = builder.header(http::header::CONTENT_TYPE, kind);
    }
    if let Some(token) = &session.token {
        builder = builder.header(http::header::COOKIE, format!("{COOKIE}={token}"));
    }
    let request = builder.body(body).map_err(|e| Failure::unreachable(ureq::Error::from(e)))?;
    let request = if file { AGENT.configure_request(request).timeout_global(None).build() } else { request };
    AGENT.run(request).map_err(Failure::unreachable)
}

/// The answer's body, up to `BODY_MAX`, or what was refused.
fn answer(response: http::Response<ureq::Body>) -> Result<(HeaderMap, Vec<u8>), Failure> {
    let (parts, body) = response.into_parts();
    let mut data = Vec::new();
    body.into_reader().take(BODY_MAX).read_to_end(&mut data).map_err(Failure::unreachable)?;
    if parts.status.is_success() {
        Ok((parts.headers, data))
    } else {
        Err(Failure::refused(parts.status.as_u16(), &data))
    }
}

fn exchange(session: &Session, request: Request) -> Result<(HeaderMap, Vec<u8>), Failure> {
    let kind = request.body.content_type();
    let (body, file) = match request.body {
        Body::None => (Vec::new(), false),
        Body::Json(json) => (json.into_bytes(), false),
        Body::Bytes(bytes) => (bytes, true),
    };
    answer(run(session, request.method, &request.path, kind, body, file)?)
}

/// Writes what `path` answers into `to`, as it comes. Blocks.
pub fn download(session: &Session, path: &str, to: &FileHandle) -> Result<(), Failure> {
    let mut response = run(session, "GET", path, None, Vec::new(), true)?;
    // Straight from the bucket: its signed link is enough, and the session stays with Bento.
    if response.status() == http::StatusCode::SEE_OTHER {
        let link = response.headers().get(http::header::LOCATION).and_then(|link| link.to_str().ok());
        let request = http::Request::get(link.unwrap_or_default()).body(Vec::new());
        let request = request.map_err(|e| Failure::unreachable(ureq::Error::from(e)))?;
        response =
            AGENT.run(AGENT.configure_request(request).timeout_global(None).build()).map_err(Failure::unreachable)?;
    }
    if !response.status().is_success() {
        return answer(response).map(drop);
    }
    let mut writer = to.writer().map_err(Failure::unreachable)?;
    io::copy(&mut response.into_body().into_reader(), &mut writer).map_err(Failure::unreachable)?;
    writer.flush().map_err(Failure::unreachable)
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
    fn a_download_from_the_bucket_goes_without_the_session() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", server.local_addr().unwrap());
        let bucket = format!("{address}/bucket/plan.csv?X-Amz-Signature=x");
        let serve = std::thread::spawn(move || {
            let mut heard = Vec::new();
            // One request per connection, as it says: a client that kept the first one for the redirect hit its close.
            for answer in [
                format!(
                    "HTTP/1.1 303 See Other\r\nLocation: {bucket}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                ),
                "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nbytes".to_owned(),
            ] {
                let (mut stream, _) = server.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
                    request.push(byte[0]);
                }
                heard.push(String::from_utf8(request).unwrap().to_lowercase());
                stream.write_all(answer.as_bytes()).unwrap();
            }
            heard
        });
        let session = Session { server: address, token: Some("abc".into()) };
        let to = std::env::temp_dir().join(format!("bento-download-{}", std::process::id()));
        download(&session, "/api/v1/workspaces/a/attachments/b", &FileHandle::from_path(&to)).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"bytes");
        std::fs::remove_file(&to).unwrap();
        let [to_bento, to_bucket] = <[String; 2]>::try_from(serve.join().unwrap()).unwrap();
        assert!(to_bento.contains("cookie: bento_session=abc"));
        assert!(to_bucket.starts_with("get /bucket/plan.csv?x-amz-signature=x "), "{to_bucket}");
        assert!(!to_bucket.contains("cookie"), "the session stays with Bento");
    }

    #[test]
    fn a_line_tells_what_it_hears_and_ends_when_dropped() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let session = Session { server: format!("http://{}", server.local_addr().unwrap()), token: Some("abc".into()) };
        let client = Client { session, ..Client::default() };
        let (tell, told) = std::sync::mpsc::channel();
        let line = listen(&client, "/live?after=7", move |heard| tell.send(heard).unwrap()).unwrap();
        let check = |request: &tungstenite::handshake::server::Request, response| {
            assert_eq!(request.uri(), "/live?after=7");
            assert_eq!(request.headers()["cookie"], "bento_session=abc");
            Ok(response)
        };
        let mut socket = tungstenite::accept_hdr(server.accept().unwrap().0, check).unwrap();
        socket.send(Message::text("hello")).unwrap();
        let next = || told.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(next(), Heard::Opened));
        assert!(matches!(next(), Heard::Message(text) if text == "hello"));
        // Said while nothing comes, and before it closes.
        line.say("one".into());
        assert_eq!(socket.read().unwrap(), Message::text("one"));
        line.say("two".repeat(100_000));
        drop(line);
        assert_eq!(socket.read().unwrap(), Message::text("two".repeat(100_000)));
        assert!(matches!(next(), Heard::Closed));
        assert!(socket.read().is_err());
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
