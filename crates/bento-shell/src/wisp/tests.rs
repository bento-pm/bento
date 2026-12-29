//! Over real sockets: a stub of Bento, targets on this computer, and a WebSocket client in place of unkernel.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream as Tcp};
use std::sync::atomic::AtomicBool;
use std::thread;

use actix_web::{App, HttpServer, web};
use tungstenite::client::IntoClientRequest;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message as Sent, WebSocket};

use super::*;

const TOKEN: &str = "bento_at_good";

struct Service {
    at: String,
    relay: Data<Relay>,
    running: Arc<AtomicBool>,
}

/// `networks`: what the guests reach on this computer.
async fn service(networks: &[&str]) -> Service {
    let running = Arc::new(AtomicBool::new(true));
    let told = running.clone();
    let session = move |req: HttpRequest| {
        let running = told.load(Ordering::Relaxed);
        async move {
            if header(&req, AUTHORIZATION) != Some("Bearer bento_at_good") {
                return HttpResponse::Unauthorized().finish();
            }
            let status = if running { "running" } else { "succeeded" };
            HttpResponse::Ok().json(serde_json::json!({ "session": { "status": status, "runs_on": ["browser"] } }))
        }
    };
    let bento = HttpServer::new(move || {
        App::new().route("/api/v1/workspaces/{id}/agent-sessions/{session}", web::get().to(session.clone()))
    });
    let bento = bento.workers(1).disable_signals().bind("127.0.0.1:0").unwrap();
    let url: Url = format!("http://{}", bento.addrs()[0]).parse().unwrap();
    actix_web::rt::spawn(bento.run());
    let mut relay = Relay::new(url, networks.iter().map(|n| n.parse().unwrap()).collect()).unwrap();
    relay.check = Duration::from_millis(300);
    let relay = Data::new(relay);
    let served = relay.clone();
    let shell = HttpServer::new(move || App::new().app_data(served.clone()).service(give_token).service(enter));
    let shell = shell.workers(1).disable_signals().bind("127.0.0.1:0").unwrap();
    let at = format!("{}/wisp/{}/{}", shell.addrs()[0], Uuid::now_v7(), Uuid::now_v7());
    actix_web::rt::spawn(shell.run());
    Service { at, relay, running }
}

type Socket = WebSocket<MaybeTlsStream<Tcp>>;

impl Service {
    async fn give(&self, token: &str) -> reqwest::Response {
        self.relay.http.post(format!("http://{}", self.at)).bearer_auth(token).send().await.unwrap()
    }

    /// The status of the refusal, or the connection. The servers have threads of their own: this one may block.
    fn dial(&self, cookie: &str, origin: &str) -> Result<Socket, u16> {
        let mut request = format!("ws://{}", self.at).into_client_request().unwrap();
        request.headers_mut().insert("Cookie", cookie.parse().unwrap());
        request.headers_mut().insert("Origin", origin.parse().unwrap());
        tungstenite::connect(request).map(|(socket, _)| socket).map_err(|e| match e {
            tungstenite::Error::Http(answer) => answer.status().as_u16(),
            e => panic!("{e}"),
        })
    }

    fn socket(&self) -> Socket {
        let origin = self.relay.bento.origin().ascii_serialization();
        let mut socket = self.dial(&format!("a=b; {COOKIE_NAME}={TOKEN}"), &origin).unwrap();
        if let MaybeTlsStream::Plain(tcp) = socket.get_mut() {
            tcp.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        }
        let first = next(&mut socket);
        assert_eq!(first, frame::go_on(0, PACKETS), "how much a stream may send, before anything else");
        socket
    }
}

fn next(socket: &mut Socket) -> Bytes {
    loop {
        match socket.read().unwrap() {
            Sent::Binary(bytes) => return bytes,
            Sent::Ping(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

fn connect(stream: u32, host: &str, port: u16) -> Sent {
    let mut frame = [&[1][..], &stream.to_le_bytes(), &[1], &port.to_le_bytes()].concat();
    frame.extend_from_slice(host.as_bytes());
    Sent::Binary(frame.into())
}

fn data(stream: u32, bytes: &[u8]) -> Sent {
    Sent::Binary([&frame::data(stream)[..], bytes].concat().into())
}

/// Answers what it reads, until the other side is done.
fn echo() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for client in listener.incoming() {
            let mut client = client.unwrap();
            thread::spawn(move || {
                let mut buffer = [0; 65536];
                while let Ok(read @ 1..) = client.read(&mut buffer) {
                    client.write_all(&buffer[..read]).unwrap();
                }
            });
        }
    });
    port
}

const HERE: &[&str] = &["127.0.0.0/8", "::1/128"];

#[actix_web::test]
async fn only_a_token_that_may_run_the_session_opens_the_network() {
    let service = service(&[]).await;
    assert_eq!(service.give("bento_at_other").await.status(), 403);
    assert_eq!(service.give("a;b").await.status(), 401, "it would write in the cookie");
    let given = service.give(TOKEN).await;
    let (path, at) = (service.at.split_once('/').unwrap().1, &service.at);
    assert_eq!(given.status(), 204, "{at}");
    assert_eq!(
        given.headers()["set-cookie"],
        format!("{COOKIE_NAME}={TOKEN}; Path=/{path}; Max-Age=3600; HttpOnly; SameSite=Strict").as_str()
    );

    let (origin, cookie) = (service.relay.bento.origin().ascii_serialization(), format!("{COOKIE_NAME}={TOKEN}"));
    assert_eq!(service.dial(&cookie, "https://evil.example").err(), Some(403));
    assert_eq!(service.dial("other=1", &origin).err(), Some(401));
    assert_eq!(service.dial(&format!("{COOKIE_NAME}=bento_at_other"), &origin).err(), Some(403));

    let mut socket = service.socket();
    service.running.store(false, Ordering::Relaxed);
    let closed = loop {
        match socket.read().unwrap() {
            Sent::Close(why) => break why.unwrap(),
            other => assert!(matches!(other, Sent::Ping(_)), "{other:?}"),
        }
    };
    assert_eq!(u16::from(closed.code), 1008, "a session that is over");
    assert_eq!(service.dial(&cookie, &origin).err(), Some(403));
}

#[actix_web::test]
async fn a_guest_reaches_no_private_address_nor_bento() {
    let service = service(&["10.9.0.0/16"]).await;
    service.give(TOKEN).await;
    let mut socket = service.socket();
    let hosts = ["localhost", "127.0.0.1", "169.254.169.254", "10.0.0.1", "0x7f.1", "::1", "::ffff:127.0.0.1"];
    for (stream, host) in (1..).zip(hosts) {
        socket.send(connect(stream, host, 80)).unwrap();
        assert_eq!(next(&mut socket), frame::close(stream, Reason::Blocked), "{host}");
    }
    socket.send(connect(50, "no-such-name.invalid", 80)).unwrap();
    assert_eq!(next(&mut socket), frame::close(50, Reason::Unreachable));

    let (relay, own) = (&service.relay, ["1.1.1.1".parse().unwrap()]);
    let reaches = |ip: &str| relay.reaches(ip.parse().unwrap(), &own);
    assert!(reaches("1.0.0.1") && reaches("10.9.1.1") && reaches("::ffff:10.9.1.1"));
    assert!(!reaches("1.1.1.1") && !reaches("::ffff:1.1.1.1") && !reaches("10.8.0.1"), "Bento's own is refused");
}

#[actix_web::test]
async fn what_a_guest_sends_comes_and_goes() {
    let service = service(HERE).await;
    service.give(TOKEN).await;
    let mut socket = service.socket();
    // More than one window, the first of it sent before the connection is open.
    let sent: Vec<u8> = (0..=250).cycle().take(120_000).collect();
    socket.send(connect(1, "localhost", echo())).unwrap();
    let (mut packets, mut back, mut credit) = (sent.chunks(5000), Vec::new(), 0..PACKETS);
    while back.len() < sent.len() {
        while !credit.is_empty()
            && let Some(packet) = packets.next()
        {
            socket.send(data(1, packet)).unwrap();
            credit.next();
        }
        let frame = next(&mut socket);
        if frame == frame::go_on(1, PACKETS) {
            credit = 0..PACKETS;
        } else {
            back.extend_from_slice(frame.strip_prefix(&frame::data(1)).unwrap());
        }
    }
    assert!(back == sent, "the same bytes, in order");
    let metrics = service.relay.metrics();
    assert!(
        metrics.contains("direction=\"sent\"} 120000\n") && metrics.contains("bento_shell_streams 1\n"),
        "{metrics}"
    );

    // A target that ends, one that refuses, and UDP.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    socket.send(connect(2, "localhost", port)).unwrap();
    listener.accept().unwrap().0.write_all(b"bye").unwrap();
    assert_eq!(next(&mut socket), [&frame::data(2)[..], b"bye"].concat());
    assert_eq!(next(&mut socket), frame::close(2, Reason::Ended));
    drop(listener);
    socket.send(connect(3, "127.0.0.2", port)).unwrap();
    assert_eq!(next(&mut socket), frame::close(3, Reason::Refused));
    socket.send(Sent::Binary(b"\x01\x04\0\0\0\x02\x35\0localhost".to_vec().into())).unwrap();
    assert_eq!(next(&mut socket), frame::close(4, Reason::Invalid));
}

#[actix_web::test]
async fn a_session_has_limits() {
    let service = service(HERE).await;
    service.give(TOKEN).await;
    let port = echo();
    let (mut one, mut two) = (service.socket(), service.socket());
    let most = u32::try_from(STREAMS).unwrap();
    for stream in 1..=most {
        one.send(connect(stream, "localhost", port)).unwrap();
    }
    one.send(data(most, b"up")).unwrap();
    assert_eq!(next(&mut one), [&frame::data(most)[..], b"up"].concat());
    two.send(connect(1, "localhost", port)).unwrap();
    assert_eq!(next(&mut two), frame::close(1, Reason::TooMany), "counted over all its connections");

    // Those of a connection that is gone do not count any more.
    drop(one);
    let answered = (2..100).any(|stream| {
        thread::sleep(Duration::from_millis(50));
        two.send(connect(stream, "localhost", port)).unwrap();
        two.send(data(stream, b"again")).unwrap();
        next(&mut two).starts_with(&frame::data(stream))
    });
    assert!(answered);
}

#[actix_web::test]
async fn a_guest_that_sends_more_than_it_may_is_cut_off() {
    let service = service(HERE).await;
    service.give(TOKEN).await;
    let mut socket = service.socket();
    // Nobody reads there.
    let deaf = TcpListener::bind("127.0.0.1:0").unwrap();
    socket.send(connect(1, "localhost", deaf.local_addr().unwrap().port())).unwrap();
    let packet = vec![0; 64 * 1024];
    for _ in 0..2000 {
        socket.send(data(1, &packet)).unwrap();
    }
    let why = loop {
        match socket.read().unwrap() {
            Sent::Close(why) => break why.unwrap(),
            // What the system took before the target's window was full.
            other => assert_eq!(other, Sent::Binary(frame::go_on(1, PACKETS))),
        }
    };
    assert_eq!(u16::from(why.code), 1008);
    assert!(service.relay.metrics().contains("bento_shell_streams 0\n"), "nothing is held for it");
}
