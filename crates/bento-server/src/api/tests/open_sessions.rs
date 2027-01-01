//! Where a person is signed in, and signing out of it from elsewhere (#411).

use actix_web::http::header::USER_AGENT;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bento_domain::{Notice, Role};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Duration, timeout};

use super::*;

const SESSIONS: &str = "/api/v1/me/sessions";
const FIREFOX: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Gecko/20100101 Firefox/146.0";

fn me() -> TestRequest {
    TestRequest::with_uri("/api/v1/me")
}

fn close(id: &Value) -> TestRequest {
    TestRequest::delete().uri(&format!("{SESSIONS}/{}", id.as_str().unwrap()))
}

#[actix_web::test]
async fn someone_sees_their_sessions_and_closes_one_or_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let laptop = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "email": "ann@b.c", "password": "right" });
    let request = TestRequest::post().uri("/api/v1/session").insert_header((USER_AGENT, FIREFOX)).set_json(body);
    let response = app.call(request.to_request()).await.unwrap();
    let phone = Client { app: &app, cookie: response.response().cookies_0_18().next().unwrap().into_owned() };
    let tablet = sign_in_as(&app, "ann@b.c").await;

    let (status, list) = phone.send(TestRequest::with_uri(SESSIONS)).await;
    let rows = list.as_array().unwrap();
    assert_eq!((status, rows.len()), (200, 3));
    assert_eq!(rows.iter().filter(|s| s["current"] == true).count(), 1);
    assert_eq!(
        (&rows[0]["app"], &rows[0]["system"], &rows[0]["current"]),
        (&json!("Firefox"), &json!("Linux"), &json!(true))
    );
    for client in [&laptop, &phone, &tablet] {
        let token = client.cookie.value();
        assert!(!list.to_string().contains(token) && !list.to_string().contains(&auth::sha256(token)));
    }

    let mine = laptop.send(TestRequest::with_uri(SESSIONS)).await.1;
    let (status, left) = phone.send(close(&mine[0]["id"])).await;
    assert_eq!((status, left.as_array().unwrap().len()), (200, 2));
    assert_eq!(laptop.send(me()).await.0, 401, "its next request fails");
    assert_eq!((phone.send(me()).await.0, tablet.send(me()).await.0), (200, 200));
    assert_eq!(phone.send(close(&mine[0]["id"])).await.0, 404, "closed already");

    let (status, left) = phone.send(TestRequest::delete().uri(SESSIONS)).await;
    assert_eq!((status, left.as_array().unwrap().len(), &left[0]["current"]), (200, 1, &json!(true)));
    assert_eq!((phone.send(me()).await.0, tablet.send(me()).await.0), (200, 401));
}

#[actix_web::test]
async fn no_one_reaches_the_sessions_of_someone_else() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    // Ann runs the instance and the workspace: it gives her nothing here.
    let (ann, bob) = (sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await);
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let workspace = made["workspaces"][0]["id"].as_str().unwrap().to_owned();
    let of = async |who: &Client<'_, _>| who.send(TestRequest::with_uri(SESSIONS)).await.1;
    let (anns, bobs) = (of(&ann).await, of(&bob).await);
    assert_eq!((anns.as_array().unwrap().len(), bobs.as_array().unwrap().len()), (1, 1));

    // In no workspace, then a guest of hers.
    for guest in [false, true] {
        if guest {
            let bob = memory.data().users[1].0.id;
            memory.data().workspaces[0].1.push((bob, Role::Guest));
        }
        assert_eq!(ann.send(close(&bobs[0]["id"])).await.0, 404);
        assert_eq!(bob.send(close(&anns[0]["id"])).await.0, 404);
        assert_eq!(ann.send(TestRequest::delete().uri(SESSIONS)).await.0, 200);
        assert_eq!(bob.send(TestRequest::delete().uri(SESSIONS)).await.0, 200);
        assert_eq!((ann.send(me()).await.0, bob.send(me()).await.0), (200, 200), "both stay");
    }

    let made = json!({ "name": "CI", "scope": "write" });
    let made = ann.json(Method::POST, &format!("/api/v1/workspaces/{workspace}/api-keys"), made).await.1;
    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };
    for request in [|| TestRequest::with_uri(SESSIONS), || TestRequest::delete().uri(SESSIONS)] {
        assert_eq!(nobody.send(request()).await.0, 401);
        assert_eq!(with_key(&app, made["token"].as_str().unwrap(), request()).await.0, 403, "nor a key of hers");
    }
    assert_eq!(nobody.send(close(&anns[0]["id"])).await.0, 401);
    assert_eq!(ann.send(TestRequest::delete().uri(&format!("{SESSIONS}/nope"))).await.0, 404);
}

/// Opens a live connection, and returns it once its first message came.
async fn connect(address: std::net::SocketAddr, path: &str, cookie: &Cookie<'static>) -> TcpStream {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let nonce = STANDARD.encode(uuid::Uuid::new_v4());
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
         Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {nonce}\r\nCookie: {}={}\r\n\r\n",
        cookie.name(),
        cookie.value()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    assert!(head.starts_with(b"HTTP/1.1 101"), "{}", String::from_utf8_lossy(&head));
    assert_eq!(frame(&mut stream).await.0, 1, "a text: where to start from");
    stream
}

/// What a small message of the server is, and holds.
async fn frame(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let kind = stream.read_u8().await.unwrap() & 0x0f;
    let length = stream.read_u8().await.unwrap();
    assert!(length < 126);
    let mut body = vec![0; length.into()];
    stream.read_exact(&mut body).await.unwrap();
    (kind, body)
}

#[actix_web::test]
async fn a_session_closed_loses_its_live_connection_at_once_and_the_others_keep_theirs() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let (laptop, phone) = (sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "ann@b.c").await);
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = laptop.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let path = format!("/api/v1/workspaces/{}/live", made["workspaces"][0]["id"].as_str().unwrap());

    let live = Data::new(live::Live::new());
    let (served, said) = (stores.clone(), live.clone());
    let server = actix_web::HttpServer::new(move || {
        App::new().app_data(served.clone()).app_data(said.clone()).service(live::follow)
    })
    .workers(1)
    .bind("127.0.0.1:0")
    .unwrap();
    let address = server.addrs()[0];
    let server = server.run();
    let stop = server.handle();
    actix_web::rt::spawn(server);
    let mut lost = connect(address, &path, &laptop.cookie).await;
    let mut kept = connect(address, &path, &phone.cookie).await;

    let mine = laptop.send(TestRequest::with_uri(SESSIONS)).await.1;
    assert_eq!(phone.send(close(&mine[0]["id"])).await.0, 200);
    // What Postgres tells every server.
    let ann = memory.data().users[0].0.id;
    live.0.send(Notice::SignedOut(ann)).unwrap();
    // Well before the beat, which looks at it every 30 seconds.
    let (kind, body) = timeout(Duration::from_secs(5), frame(&mut lost)).await.unwrap();
    assert_eq!((kind, &body[..2]), (8, &1008u16.to_be_bytes()[..]), "closed: sign in first");
    assert!(timeout(Duration::from_millis(500), frame(&mut kept)).await.is_err(), "nothing said to the other");
    stop.stop(false).await;
}
