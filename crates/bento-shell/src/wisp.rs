//! The network of the guest (ADR-0043): a Wisp v1 server, one WebSocket for all the connections of a tab. A browser opens no TCP
//! connection, so this one opens them for whoever may run a session, to public addresses only.
//!
//! unkernel opens the WebSocket itself and can set neither its headers nor its protocols: the page first trades its access
//! token for a cookie, sent to the path of that session alone.

mod frame;

use std::cell::Cell;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use actix_web::http::header::{AUTHORIZATION, COOKIE, HeaderName, ORIGIN, SET_COOKIE};
use actix_web::web::{Bytes, Data, Path, Payload};
use actix_web::{HttpRequest, HttpResponse, get, post};
use actix_ws::{CloseCode, CloseReason, Message, MessageStream, Session};
use bento_api::SessionStatus;
use bento_api::net::is_public;
use bytes::BytesMut;
use ipnet::IpNet;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::{interval, sleep, timeout};
use url::Url;
use uuid::Uuid;

use crate::wisp::frame::{Frame, Reason};

const COOKIE_NAME: &str = "bento-shell";
/// An access token lasts no longer.
const COOKIE_SECONDS: u32 = 3600;
/// Connections a session may have at once.
const STREAMS: usize = 64;
/// Packets a stream may send before it is told to go on: what is held for one that goes nowhere.
const PACKETS: u32 = 8;
const PACKET_MAX: usize = 64 * 1024 + frame::HEADER;
const READ: usize = 16 * 1024;
const CONNECT: Duration = Duration::from_secs(10);
const IDLE: Duration = Duration::from_secs(600);
const BEAT: Duration = Duration::from_secs(30);
const CHECK: Duration = Duration::from_secs(60);
/// Checks Bento may leave unanswered, such as while it restarts.
const MISSED: u32 = 5;

type Key = (Uuid, Uuid);

/// A session whose guest is connected.
struct Open {
    /// The last one the page gave: it renews it within the life of a connection.
    token: Mutex<String>,
    streams: Arc<Semaphore>,
    sent: AtomicU64,
    received: AtomicU64,
}

pub struct Relay {
    bento: Url,
    /// Ranges open to the guests although they are private, or Bento's own.
    networks: Vec<IpNet>,
    http: reqwest::Client,
    /// How long an answer of Bento's holds.
    check: Duration,
    open: Mutex<HashMap<Key, Weak<Open>>>,
    sent: AtomicU64,
    received: AtomicU64,
}

#[derive(Deserialize)]
struct Seen {
    session: Run,
}

#[derive(Deserialize)]
struct Run {
    status: SessionStatus,
    runs_on: Vec<String>,
}

impl Relay {
    pub fn new(bento: Url, networks: Vec<IpNet>) -> reqwest::Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("bento-shell/", env!("CARGO_PKG_VERSION")))
            .timeout(CONNECT)
            .build()?;
        let (sent, received) = (AtomicU64::new(0), AtomicU64::new(0));
        Ok(Self { bento, networks, http, check: CHECK, open: Mutex::default(), sent, received })
    }

    /// Whether Bento lets this token see the session, one for a browser that is not over.
    async fn may_run(&self, (workspace, session): Key, token: &str) -> reqwest::Result<bool> {
        let at = format!("{}api/v1/workspaces/{workspace}/agent-sessions/{session}", self.bento);
        let answer = self.http.get(at).bearer_auth(token).send().await?;
        if matches!(answer.status().as_u16(), 401 | 403 | 404) {
            return Ok(false);
        }
        let Run { status, runs_on } = answer.error_for_status()?.json::<Seen>().await?.session;
        let over = matches!(status, SessionStatus::Succeeded | SessionStatus::Failed | SessionStatus::Canceled);
        Ok(!over && runs_on.iter().any(|label| label == "browser"))
    }

    /// The state all the connections of a session share, with the token just given.
    fn enter(&self, key: Key, token: &str) -> Arc<Open> {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|_, one| one.strong_count() > 0);
        if let Some(there) = open.get(&key).and_then(Weak::upgrade) {
            token.clone_into(&mut there.token.lock().unwrap_or_else(PoisonError::into_inner));
            return there;
        }
        let new = Arc::new(Open {
            token: Mutex::new(token.to_owned()),
            streams: Arc::new(Semaphore::new(STREAMS)),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
        });
        open.insert(key, Arc::downgrade(&new));
        new
    }

    /// Returns once the session may not go on.
    async fn until_refused(&self, key: Key, open: &Open) {
        let mut missed = 0u32;
        loop {
            sleep(self.check).await;
            let token = open.token.lock().unwrap_or_else(PoisonError::into_inner).clone();
            match self.may_run(key, &token).await {
                Ok(true) => missed = 0,
                Ok(false) => return,
                Err(e) => {
                    missed = missed.saturating_add(1);
                    tracing::warn!(error = %e, missed, "Bento does not say whether a session goes on");
                    if missed >= MISSED {
                        return;
                    }
                }
            }
        }
    }

    /// The guest reaches Bento through its page only. `own`: the addresses of Bento.
    fn reaches(&self, ip: IpAddr, own: &[IpAddr]) -> bool {
        let ip = ip.to_canonical();
        self.networks.iter().any(|network| network.contains(&ip)) || (is_public(ip) && !own.contains(&ip))
    }

    async fn connect(&self, host: &str, port: u16) -> Result<TcpStream, Reason> {
        let own = self.bento.host_str().unwrap_or_default().trim_matches(['[', ']']);
        if host.trim_end_matches('.').eq_ignore_ascii_case(own) {
            return Err(Reason::Blocked);
        }
        let (found, own) = tokio::join!(tokio::net::lookup_host((host, port)), tokio::net::lookup_host((own, 0)));
        let own: Vec<IpAddr> = own.map(|all| all.map(|at| at.ip().to_canonical()).collect()).unwrap_or_default();
        // The address checked is the one connected to: the name is not asked for again.
        let reached: Vec<SocketAddr> =
            found.map_err(|_| Reason::Unreachable)?.filter(|at| self.reaches(at.ip(), &own)).collect();
        if reached.is_empty() {
            return Err(Reason::Blocked);
        }
        let target = TcpStream::connect(&reached[..]).await.map_err(|e| match e.kind() {
            ErrorKind::ConnectionRefused => Reason::Refused,
            ErrorKind::TimedOut => Reason::TimedOut,
            _ => Reason::Unreachable,
        })?;
        // Keys typed over SSH do not wait for more.
        target.set_nodelay(true).map_err(|_| Reason::Network)?;
        Ok(target)
    }

    pub fn metrics(&self) -> String {
        let (sent, received) = (self.sent.load(Ordering::Relaxed), self.received.load(Ordering::Relaxed));
        let mut out = format!(
            "# HELP bento_shell_bytes_total Bytes the guests sent and received.\n\
             # TYPE bento_shell_bytes_total counter\n\
             bento_shell_bytes_total{{direction=\"sent\"}} {sent}\n\
             bento_shell_bytes_total{{direction=\"received\"}} {received}\n\
             # HELP bento_shell_session_bytes Bytes of each session connected now.\n\
             # TYPE bento_shell_session_bytes gauge\n"
        );
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let mut streams = 0usize;
        for ((_, session), one) in open.iter().filter_map(|(key, one)| Some((key, one.upgrade()?))) {
            streams = streams.saturating_add(STREAMS.saturating_sub(one.streams.available_permits()));
            for (direction, bytes) in [("sent", &one.sent), ("received", &one.received)] {
                let bytes = bytes.load(Ordering::Relaxed);
                out.push_str(&format!(
                    "bento_shell_session_bytes{{session=\"{session}\",direction=\"{direction}\"}} {bytes}\n"
                ));
            }
        }
        out.push_str(&format!(
            "# HELP bento_shell_streams Connections open for the guests.\n\
             # TYPE bento_shell_streams gauge\nbento_shell_streams {streams}\n"
        ));
        out
    }
}

/// What a cookie holds as it is: a token of Bento's.
fn plain(token: &str) -> bool {
    !token.is_empty() && token.len() <= 512 && token.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn header(req: &HttpRequest, name: HeaderName) -> Option<&str> {
    req.headers().get(name)?.to_str().ok()
}

fn no_answer(e: &reqwest::Error) -> HttpResponse {
    tracing::error!(error = %e, "Bento does not say whether a session may run");
    HttpResponse::BadGateway().finish()
}

/// The page gives its access token, and again each time it renews it. No script reads the cookie back.
#[post("/wisp/{workspace}/{session}")]
pub async fn give_token(req: HttpRequest, relay: Data<Relay>, key: Path<Key>) -> HttpResponse {
    let sent = header(&req, AUTHORIZATION).and_then(|value| value.strip_prefix("Bearer "));
    let Some(token) = sent.filter(|token| plain(token)) else { return HttpResponse::Unauthorized().finish() };
    match relay.may_run(*key, token).await {
        Ok(true) => {}
        Ok(false) => return HttpResponse::Forbidden().finish(),
        Err(e) => return no_answer(&e),
    }
    relay.enter(*key, token);
    let secure = if relay.bento.scheme() == "https" { "; Secure" } else { "" };
    let cookie = format!(
        "{COOKIE_NAME}={token}; Path={}; Max-Age={COOKIE_SECONDS}; HttpOnly; SameSite=Strict{secure}",
        req.path()
    );
    HttpResponse::NoContent().insert_header((SET_COOKIE, cookie)).finish()
}

#[get("/wisp/{workspace}/{session}")]
pub async fn enter(
    req: HttpRequest,
    body: Payload,
    relay: Data<Relay>,
    key: Path<Key>,
) -> actix_web::Result<HttpResponse> {
    // A cookie alone does not say that Bento's own page asks.
    if header(&req, ORIGIN) != Some(relay.bento.origin().ascii_serialization().as_str()) {
        return Ok(HttpResponse::Forbidden().finish());
    }
    let sent = header(&req, COOKIE).and_then(|all| {
        all.split(';').find_map(|one| one.trim().strip_prefix(COOKIE_NAME)?.strip_prefix('=')).filter(|t| plain(t))
    });
    let Some(token) = sent else { return Ok(HttpResponse::Unauthorized().finish()) };
    match relay.may_run(*key, token).await {
        Ok(true) => {}
        Ok(false) => return Ok(HttpResponse::Forbidden().finish()),
        Err(e) => return Ok(no_answer(&e)),
    }
    let open = relay.enter(*key, token);
    let (response, session, messages) = actix_ws::handle(&req, body)?;
    actix_web::rt::spawn(run(relay.into_inner(), *key, open, session, messages.max_frame_size(PACKET_MAX)));
    Ok(response)
}

async fn run(relay: Arc<Relay>, key: Key, open: Arc<Open>, session: Session, messages: MessageStream) {
    let code = tokio::select! {
        code = serve(&relay, &open, session.clone(), messages) => code,
        () = relay.until_refused(key, &open) => Some(CloseCode::Policy),
    };
    let (sent, received) = (open.sent.load(Ordering::Relaxed), open.received.load(Ordering::Relaxed));
    tracing::info!(session = %key.1, sent, received, "a guest left the network");
    if let Some(code) = code {
        // It may be gone already.
        drop(timeout(CONNECT, session.close(Some(CloseReason::from(code)))).await);
    }
}

/// Until it ends. `None`: the other side left.
async fn serve(
    relay: &Arc<Relay>,
    open: &Arc<Open>,
    mut session: Session,
    mut messages: MessageStream,
) -> Option<CloseCode> {
    // Their sender gone, streams write what is left then end. All stop with this function.
    let mut streams: HashMap<u32, mpsc::Sender<Bytes>> = HashMap::new();
    let mut tasks = JoinSet::new();
    let mut beat = interval(BEAT);
    beat.reset();
    let mut silent = false;
    session.binary(frame::go_on(0, PACKETS)).await.ok()?;
    loop {
        tokio::select! {
            message = messages.recv() => {
                silent = false;
                let message = match message? {
                    Ok(Message::Binary(message)) => message,
                    Ok(Message::Ping(bytes)) => {
                        session.pong(&bytes).await.ok()?;
                        continue;
                    }
                    Ok(Message::Pong(_)) => continue,
                    Ok(Message::Close(_)) => return Some(CloseCode::Normal),
                    Ok(_) => return Some(CloseCode::Unsupported),
                    Err(_) => return Some(CloseCode::Protocol),
                };
                match frame::read(&message) {
                    Some(Frame::Connect { stream, .. }) if streams.contains_key(&stream) => {
                        return Some(CloseCode::Protocol);
                    }
                    Some(Frame::Connect { stream, tcp: false, .. }) => {
                        session.binary(frame::close(stream, Reason::Invalid)).await.ok()?;
                    }
                    Some(Frame::Connect { stream, port, host, .. }) => {
                        let Ok(permit) = open.streams.clone().try_acquire_owned() else {
                            session.binary(frame::close(stream, Reason::TooMany)).await.ok()?;
                            continue;
                        };
                        // The guest does not wait for the connection: what it sends meanwhile is in the queue.
                        let (queue, queued) = mpsc::channel(PACKETS as usize);
                        streams.insert(stream, queue);
                        let one = Stream { id: stream, relay: relay.clone(), open: open.clone(), session: session.clone() };
                        tasks.spawn_local(one.run(host, port, queued, permit));
                    }
                    Some(Frame::Data { stream, data }) => {
                        // One that ended here, before the guest knew, is not there any more.
                        if let Some(queue) = streams.get(&stream)
                            && let Err(mpsc::error::TrySendError::Full(_)) = queue.try_send(data)
                        {
                            // More than it was told it may.
                            return Some(CloseCode::Policy);
                        }
                    }
                    Some(Frame::Close { stream }) => drop(streams.remove(&stream)),
                    None => return Some(CloseCode::Protocol),
                }
            }
            Some(_) = tasks.join_next() => streams.retain(|_, queue| !queue.is_closed()),
            _ = beat.tick() => {
                if silent {
                    return None;
                }
                silent = true;
                timeout(BEAT, session.ping(b"")).await.ok()?.ok()?;
            }
        }
    }
}

struct Stream {
    id: u32,
    relay: Arc<Relay>,
    open: Arc<Open>,
    session: Session,
}

impl Stream {
    async fn run(mut self, host: String, port: u16, queued: mpsc::Receiver<Bytes>, _held: OwnedSemaphorePermit) {
        let target = timeout(CONNECT, self.relay.connect(&host, port)).await.unwrap_or(Err(Reason::TimedOut));
        tracing::debug!(host, port, refused = ?target.as_ref().err(), "a stream");
        let ended = match target {
            Ok(target) => self.carry(target, queued).await,
            Err(reason) => Some(reason),
        };
        if let Some(reason) = ended {
            // The connection may be gone too.
            drop(self.session.binary(frame::close(self.id, reason)).await);
        }
    }

    /// `None`: the guest ended it.
    async fn carry(&self, target: TcpStream, mut queued: mpsc::Receiver<Bytes>) -> Option<Reason> {
        let (mut from, mut to) = target.into_split();
        let last = Cell::new(Instant::now());
        let count = |of: [&AtomicU64; 2], bytes: usize| {
            last.set(Instant::now());
            for total in of {
                total.fetch_add(bytes as u64, Ordering::Relaxed);
            }
        };
        let up = async {
            let mut session = self.session.clone();
            let mut taken = 0u32;
            while let Some(data) = queued.recv().await {
                if to.write_all(&data).await.is_err() {
                    return Some(Reason::Network);
                }
                count([&self.relay.sent, &self.open.sent], data.len());
                taken = taken.saturating_add(1);
                // All that it may send came and went: none is on its way.
                if taken == PACKETS {
                    taken = 0;
                    session.binary(frame::go_on(self.id, PACKETS)).await.ok()?;
                }
            }
            None
        };
        let down = async {
            let mut session = self.session.clone();
            loop {
                let mut data = BytesMut::with_capacity(READ);
                data.extend_from_slice(&frame::data(self.id));
                match from.read_buf(&mut data).await {
                    Ok(0) => return Some(Reason::Ended),
                    Ok(read) => count([&self.relay.received, &self.open.received], read),
                    Err(_) => return Some(Reason::Network),
                }
                // Waits for a slow guest, and the target with it.
                session.binary(data.freeze()).await.ok()?;
            }
        };
        let idle = async {
            while let Some(left) = IDLE.checked_sub(last.get().elapsed()) {
                sleep(left.max(Duration::from_millis(1))).await;
            }
            Some(Reason::Idle)
        };
        tokio::select! {
            ended = up => ended,
            ended = down => ended,
            ended = idle => ended,
        }
    }
}

#[cfg(test)]
mod tests;
