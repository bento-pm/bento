//! Hears that something changed, over the WebSocket the app uses. What changed is asked for again: missing one is only
//! being late until the next look.

use std::net::TcpStream;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use bento_sdk::types::{Change, LiveMessage};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Connector, Message, client_tls_with_config};

pub use std::sync::mpsc::Receiver;

/// The server sends something every 30 seconds: past this, it is gone.
const SILENCE: Duration = Duration::from_secs(75);

/// A message for each change that `bt watch` shows. The channel ends with the connection.
pub fn listen(server: &str, workspace: &str, token: &str) -> Receiver<()> {
    let (tell, heard) = channel();
    let url = format!("{}/api/v1/workspaces/{workspace}/live", server.replacen("http", "ws", 1));
    let token = token.to_owned();
    std::thread::spawn(move || {
        // Whatever ended it, the one who listens looks by itself from then on.
        drop(follow(&url, &token, &tell));
    });
    heard
}

fn follow(url: &str, token: &str, tell: &Sender<()>) -> Result<(), Box<dyn std::error::Error>> {
    let at = url::Url::parse(url)?;
    let host = at.host_str().unwrap_or_default().trim_matches(['[', ']']);
    let stream = TcpStream::connect((host, at.port_or_known_default().unwrap_or(443)))?;
    stream.set_read_timeout(Some(SILENCE))?;
    stream.set_write_timeout(Some(SILENCE))?;
    let mut request = url.into_client_request()?;
    request.headers_mut().insert("authorization", format!("Bearer {token}").parse()?);
    use rustls_platform_verifier::ConfigVerifierExt;
    let tls = Connector::Rustls(Arc::new(rustls::ClientConfig::with_platform_verifier()?));
    let (mut socket, _) = client_tls_with_config(request, stream, None, Some(tls)).map_err(|e| e.to_string())?;
    loop {
        match socket.read()? {
            Message::Text(text) if matters(&text) => tell.send(())?,
            Message::Close(_) => return Ok(()),
            _ => {}
        }
    }
}

fn matters(text: &str) -> bool {
    match serde_json::from_str(text) {
        Ok(LiveMessage::Changes { changes, .. }) => changes
            .iter()
            .any(|change| matches!(change, Change::Attention | Change::AgentSessions { .. } | Change::Links { .. })),
        // The first message, and those a newer server has.
        _ => true,
    }
}
