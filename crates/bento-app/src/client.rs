//! Calls to the server. They run off the UI thread; `poll` hands the answers to the state.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use bento_api::{LiveRequest, Problem};
use rune::{FileHandle, Tx, Waker};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::state::State;

#[cfg(not(target_arch = "wasm32"))]
#[path = "client/native.rs"]
mod transport;
#[cfg(target_arch = "wasm32")]
#[path = "client/web.rs"]
mod transport;

#[cfg(not(target_arch = "wasm32"))]
mod door;
#[cfg(not(target_arch = "wasm32"))]
mod saved;
#[cfg(not(target_arch = "wasm32"))]
pub use door::{Back, Door};
#[cfg(not(target_arch = "wasm32"))]
pub use transport::{Session, server_url};

pub struct Request {
    pub method: &'static str,
    pub path: String,
    pub body: Body,
}

pub enum Body {
    None,
    Json(String),
    Bytes(Vec<u8>),
}

impl Body {
    pub fn json(value: &impl Serialize) -> Self {
        // Our own types always serialize; an empty body would come back as a 400 with a message.
        Self::Json(serde_json::to_string(value).unwrap_or_default())
    }

    fn content_type(&self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Json(_) => Some("application/json"),
            Self::Bytes(_) => Some("application/octet-stream"),
        }
    }
}

/// Why a call failed. `status` is 0 when the server could not be reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub status: u16,
    pub message: String,
}

impl Failure {
    pub fn unreachable(cause: impl std::fmt::Display) -> Self {
        Self { status: 0, message: t!("client.unreachable", cause = cause) }
    }

    fn refused(status: u16, body: &[u8]) -> Self {
        let message = serde_json::from_slice::<Problem>(body)
            .map_or_else(|_| t!("client.refused").to_owned(), |problem| problem.message);
        Self { status, message }
    }
}

pub type Reply = Result<Vec<u8>, Failure>;

/// What a connection tells.
pub enum Heard {
    Opened,
    Message(String),
    Closed,
}

pub type Answer = Box<dyn FnOnce(&mut State, &mut Tx) + Send>;

/// What to do with the reply to a request that a test answers itself.
#[cfg(test)]
pub type Then = Box<dyn FnOnce(&mut State, Reply, &mut Tx) + Send>;

#[cfg(test)]
pub type Listener = Box<dyn Fn(&mut State, Heard, &mut Tx) + Send>;

pub struct Client {
    answers: (Sender<Answer>, Receiver<Answer>),
    wake: Option<Waker>,
    #[cfg(not(test))]
    line: Option<transport::Line>,
    /// What is listened to, for a test that speaks itself.
    #[cfg(test)]
    pub line: Option<(String, Listener)>,
    /// What was said on it.
    #[cfg(test)]
    pub said: Vec<LiveRequest>,
    /// Requests a test answers itself, instead of a server.
    #[cfg(test)]
    pub sent: Vec<(Request, Then)>,
    #[cfg(not(target_arch = "wasm32"))]
    pub session: Session,
    /// Whether the last read came from this device, the server out of reach. Never on the web.
    pub offline: Arc<AtomicBool>,
}

impl Default for Client {
    fn default() -> Self {
        Self {
            answers: channel(),
            wake: None,
            line: None,
            #[cfg(test)]
            said: Vec::new(),
            #[cfg(test)]
            sent: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            session: Session::default(),
            offline: Arc::default(),
        }
    }
}

impl Client {
    pub fn offline(&self) -> bool {
        self.offline.load(Ordering::Relaxed)
    }

    pub fn set_waker(&mut self, wake: Waker) {
        self.wake = Some(wake);
    }

    pub fn next(&self) -> Option<Answer> {
        self.answers.1.try_recv().ok()
    }

    /// Hands a result to the state from anywhere.
    pub fn answer(&self) -> impl Fn(Answer) + Send + 'static {
        let (answers, wake) = (self.answers.0.clone(), self.wake.clone());
        move |answer| {
            // The receiver only goes away with the window.
            if answers.send(answer).is_ok()
                && let Some(wake) = &wake
            {
                wake();
            }
        }
    }

    /// Sends a request and gives the body of a 2xx answer to `then`.
    pub fn send(&mut self, request: Request, then: impl FnOnce(&mut State, Reply, &mut Tx) + Send + 'static) {
        #[cfg(test)]
        self.sent.push((request, Box::new(then)));
        #[cfg(not(test))]
        {
            let answer = self.answer();
            transport::send(self, request, move |reply| answer(Box::new(move |s, tx| then(s, reply, tx))));
        }
    }

    /// Opens a WebSocket, in place of the one that is open.
    pub fn listen(&mut self, path: String, then: impl Fn(&mut State, Heard, &mut Tx) + Send + Sync + 'static) {
        #[cfg(test)]
        {
            self.line = Some((path, Box::new(then)));
        }
        #[cfg(not(test))]
        {
            self.hang_up();
            let (answer, then) = (self.answer(), std::sync::Arc::new(then));
            self.line = transport::listen(self, &path, move |heard| {
                let then = then.clone();
                answer(Box::new(move |s, tx| then(s, heard, tx)));
            });
        }
    }

    /// Says something on the connection that is open. It is lost if there is none.
    pub fn say(&mut self, request: LiveRequest) {
        #[cfg(test)]
        self.said.push(request);
        #[cfg(not(test))]
        match (&self.line, serde_json::to_string(&request)) {
            (Some(line), Ok(text)) => line.say(text),
            (None, _) => {}
            (_, Err(e)) => eprintln!("live: {e}"),
        }
    }

    pub fn hang_up(&mut self) {
        self.line = None;
    }

    /// Opens a session. The browser keeps the cookie itself; the desktop keeps the token (`Session`).
    pub fn sign_in(&mut self, request: Request, then: impl FnOnce(&mut State, Reply, &mut Tx) + Send + 'static) {
        #[cfg(any(test, target_arch = "wasm32"))]
        self.send(request, then);
        #[cfg(not(any(test, target_arch = "wasm32")))]
        {
            let server = self.session.server.clone();
            self.run(
                move || {
                    let opened = transport::sign_in(server, request);
                    if let Ok((session, _)) = &opened {
                        session.store();
                    }
                    opened
                },
                move |s, opened, tx| {
                    let reply = opened.map(|(session, body)| {
                        s.client.session = session;
                        body
                    });
                    then(s, reply, tx);
                },
            );
        }
    }

    /// Forgets the session on this device, and keeps the server for the next login.
    pub fn forget(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.session.token.take().is_some() {
                let session = self.session.clone();
                transport::spawn(move || session.store());
            }
            // What was read stays with who read it.
            #[cfg(not(test))]
            if let Some(folder) = saved::folder() {
                transport::spawn(move || saved::clear(&folder));
            }
            self.offline.store(false, Ordering::Relaxed);
        }
    }

    /// `send`, for a JSON answer.
    pub fn call<T: DeserializeOwned>(
        &mut self,
        request: Request,
        then: impl FnOnce(&mut State, Result<T, Failure>, &mut Tx) + Send + 'static,
    ) {
        self.send(request, move |s, reply, tx| {
            let value = reply.and_then(|body| {
                // A 204 has no body: `()` reads it.
                serde_json::from_slice(if body.is_empty() { b"null" } else { &body })
                    .map_err(|e| Failure { status: 0, message: t!("client.unexpected", error = e) })
            });
            then(s, value, tx);
        });
    }

    /// Reads a picked file.
    pub fn read(
        &self,
        file: FileHandle,
        then: impl FnOnce(&mut State, std::io::Result<Vec<u8>>, &mut Tx) + Send + 'static,
    ) {
        let answer = self.answer();
        transport::read(file, move |data| answer(Box::new(move |s, tx| then(s, data, tx))));
    }

    /// Saves what `path` answers into `to`, a piece at a time.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn download(
        &self,
        path: String,
        to: FileHandle,
        then: impl FnOnce(&mut State, Result<(), Failure>, &mut Tx) + Send + 'static,
    ) {
        let session = self.session.clone();
        self.run(move || transport::download(&session, &path, &to), then);
    }

    /// Runs blocking work and hands its result to the state.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut State, T, &mut Tx) + Send + 'static,
    ) {
        let answer = self.answer();
        transport::spawn(move || {
            let value = work();
            answer(Box::new(move |s, tx| then(s, value, tx)));
        });
    }
}
