//! `fetch` on the page's own origin. The browser holds the session cookie, which scripts cannot read.

use std::rc::Rc;

use js_sys::futures::{JsFuture, spawn_local};
use js_sys::{JsString, Promise, Uint8Array};
use rune::FileHandle;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Event, Headers, MessageEvent, RequestInit, Response, WebSocket};

use super::{Body, Client, Failure, Heard, Reply, Request};

pub fn send(_: &Client, request: Request, then: impl FnOnce(Reply) + 'static) {
    spawn_local(async move { then(fetch(request).await) });
}

pub fn read(file: FileHandle, then: impl FnOnce(std::io::Result<Vec<u8>>) + 'static) {
    spawn_local(async move { then(file.read().await) });
}

/// An open WebSocket. Dropping it closes it, without a word.
pub struct Line {
    socket: WebSocket,
    _opened: Closure<dyn FnMut(Event)>,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _closed: Closure<dyn FnMut(Event)>,
}

impl Line {
    pub fn say(&self, text: String) {
        if let Err(e) = self.socket.send_with_str(&text) {
            eprintln!("live: {}", self::text(&e));
        }
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        self.socket.set_onopen(None);
        self.socket.set_onmessage(None);
        self.socket.set_onclose(None);
        // Already closed is fine too.
        drop(self.socket.close());
    }
}

pub fn listen(_: &Client, path: &str, heard: impl Fn(Heard) + 'static) -> Option<Line> {
    let heard = Rc::new(heard);
    let origin = web_sys::window()?.location().origin().ok()?;
    let Ok(socket) = WebSocket::new(&format!("{}{path}", origin.replacen("http", "ws", 1))) else {
        heard(Heard::Closed);
        return None;
    };
    let tell = heard.clone();
    let opened = Closure::<dyn FnMut(Event)>::new(move |_| tell(Heard::Opened));
    let tell = heard.clone();
    let message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
        if let Ok(text) = event.data().dyn_into::<JsString>() {
            tell(Heard::Message(text.into()));
        }
    });
    let closed = Closure::<dyn FnMut(Event)>::new(move |_| heard(Heard::Closed));
    socket.set_onopen(Some(opened.as_ref().unchecked_ref()));
    socket.set_onmessage(Some(message.as_ref().unchecked_ref()));
    socket.set_onclose(Some(closed.as_ref().unchecked_ref()));
    Some(Line { socket, _opened: opened, _message: message, _closed: closed })
}

async fn fetch(request: Request) -> Reply {
    let response = start(&request).await.map_err(|e| Failure::unreachable(text(&e)))?;
    let body = match response.array_buffer() {
        Ok(promise) => JsFuture::from(promise).await,
        Err(e) => Err(e),
    };
    let body = Uint8Array::new(&body.map_err(|e| Failure::unreachable(text(&e)))?).to_vec();
    if response.ok() { Ok(body) } else { Err(Failure::refused(response.status(), &body)) }
}

async fn start(request: &Request) -> Result<Response, JsValue> {
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    let init = RequestInit::new();
    init.set_method(request.method);
    if let Some(kind) = request.body.content_type() {
        let headers = Headers::new()?;
        headers.set("Content-Type", kind)?;
        init.set_headers_headers(&headers);
    }
    match &request.body {
        Body::None => {}
        Body::Json(json) => init.set_body(&JsValue::from_str(json)),
        Body::Bytes(bytes) => init.set_body(&Uint8Array::from(bytes.as_slice()).into()),
    }
    let promise: Promise = window.fetch_with_str_and_init(&request.path, &init).unchecked_into();
    JsFuture::from(promise).await?.dyn_into().map_err(JsValue::from)
}

fn text(error: &JsValue) -> String {
    error.dyn_ref::<js_sys::Error>().map_or_else(|| format!("{error:?}"), |e| String::from(e.message()))
}
