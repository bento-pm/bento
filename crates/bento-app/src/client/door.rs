//! The way back from the system's browser after a sign-in with a provider (ADR-0008, RFC 8252): for the time it takes,
//! the app listens on this computer. What the browser brings opens nothing without the secret kept here.

use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Weak;
use std::thread::sleep;
use std::time::{Duration, Instant};

use aws_lc_rs::{digest, rand};
use bento_api::SignInCode;

/// As long as the server keeps the attempt.
const PATIENCE: Duration = Duration::from_secs(600);
const LOOK_EVERY: Duration = Duration::from_millis(200);
/// A browser may open a connection and say nothing on it.
const SILENCE_MAX: Duration = Duration::from_secs(2);
const REQUEST_MAX: u64 = 16 * 1024;

fn page() -> String {
    format!(
        "<!doctype html><html lang=\"{}\"><meta charset=\"utf-8\"><title>{}</title>\
    <meta name=\"viewport\" content=\"width=device-width\">\
    <style>:root{{color-scheme:light dark}}body{{font:16px/1.5 system-ui,sans-serif;margin:20vh auto;padding:0 24px;\
    max-width:360px;text-align:center}}h1{{font-size:20px;font-weight:600}}</style>\
    <h1>{}</h1><p>{}</p>",
        crate::i18n::current(),
        t!("client-door.title"),
        t!("client-door.heading"),
        t!("client-door.text"),
    )
}

/// What the browser came back with.
#[derive(Debug, PartialEq, Eq)]
pub enum Back {
    Code(String),
    /// One of `rules::SIGN_IN_PROBLEMS`.
    Problem(String),
}

pub struct Door {
    listener: TcpListener,
    port: u16,
    secret: String,
    challenge: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Door {
    pub fn open() -> io::Result<Self> {
        let mut secret = [0; 32];
        rand::fill(&mut secret).map_err(|_| io::Error::other("the system gives no random numbers"))?;
        let secret = hex(&secret);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        // It must also notice that nobody waits any more.
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let challenge = hex(digest::digest(&digest::SHA256, secret.as_bytes()).as_ref());
        Ok(Self { listener, port, secret, challenge })
    }

    /// What the browser opens on the server.
    pub fn path(&self, provider: &str) -> String {
        format!("/auth/start/{provider}?port={}&challenge={}", self.port, self.challenge)
    }

    /// What the server trades for a session.
    pub fn key(&self, code: String) -> SignInCode {
        SignInCode { code, secret: self.secret.clone() }
    }

    /// Waits for the browser for as long as `wanted` is held somewhere, ten minutes at most. Blocks.
    pub fn wait(&self, wanted: &Weak<()>) -> Option<Back> {
        let since = Instant::now();
        while wanted.strong_count() > 0 && since.elapsed() < PATIENCE {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    // Otherwise not from our server, or cut short: the browser may still come.
                    if let Ok(Some(back)) = self.greet(stream) {
                        return Some(back);
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => sleep(LOOK_EVERY),
                Err(e) => {
                    eprintln!("sign-in: {e}");
                    sleep(LOOK_EVERY);
                }
            }
        }
        None
    }

    fn greet(&self, mut stream: TcpStream) -> io::Result<Option<Back>> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(SILENCE_MAX))?;
        stream.set_write_timeout(Some(SILENCE_MAX))?;
        // To the end of the headers: closing on what is not read would cut the answer.
        let mut lines = BufReader::new(stream.try_clone()?.take(REQUEST_MAX)).lines();
        let first = lines.next().transpose()?.unwrap_or_default();
        for line in lines {
            if line?.is_empty() {
                break;
            }
        }
        let back = self.understand(&first);
        let (status, page) = if back.is_some() { ("200 OK", page()) } else { ("404 Not Found", String::new()) };
        let head = "Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close";
        // The code is here already: that the page does not show is no reason to lose it.
        let shown = write!(stream, "HTTP/1.1 {status}\r\n{head}\r\nContent-Length: {}\r\n\r\n{page}", page.len());
        if let Err(e) = shown {
            eprintln!("sign-in: {e}");
        }
        Ok(back)
    }

    /// Any page open in the browser can call here: only our server knows the challenge.
    fn understand(&self, request: &str) -> Option<Back> {
        let query = request.strip_prefix("GET /?")?.split(' ').next()?;
        let of = |key: &str| {
            query.split('&').filter_map(|part| part.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v.to_owned())
        };
        of("state").filter(|state| *state == self.challenge)?;
        of("code").map(Back::Code).or_else(|| of("problem").map(Back::Problem))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn call(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(stream, "{request}\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    #[test]
    fn only_the_server_that_knows_the_challenge_is_heard() {
        let door = Door::open().unwrap();
        let (port, state) = (door.port, door.challenge.clone());
        assert_eq!((door.secret.len(), state.len()), (64, 64));
        assert!(!door.path("p1").contains(&door.secret) && door.path("p1").contains(&state));
        let wanted = Arc::new(());
        let weak = Arc::downgrade(&wanted);
        let waits = std::thread::spawn(move || door.wait(&weak));
        for bad in ["GET /favicon.ico HTTP/1.1", "GET /?code=evil&state=x HTTP/1.1", "GET /?problem=cancelled HTTP/1.1"]
        {
            assert!(call(port, bad).starts_with("HTTP/1.1 404"), "{bad}");
        }
        let answer = call(port, &format!("GET /?code=abc&state={state} HTTP/1.1"));
        assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with(&page()), "{answer}");
        assert_eq!(waits.join().unwrap(), Some(Back::Code("abc".into())));
    }

    #[test]
    fn it_closes_when_nobody_waits() {
        let door = Door::open().unwrap();
        let wanted = Arc::new(());
        let weak = Arc::downgrade(&wanted);
        let waits = std::thread::spawn(move || door.wait(&weak));
        drop(wanted);
        assert_eq!(waits.join().unwrap(), None);
    }

    #[test]
    fn the_challenge_is_the_hash_the_server_computes() {
        assert_eq!(
            hex(digest::digest(&digest::SHA256, b"abc").as_ref()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
