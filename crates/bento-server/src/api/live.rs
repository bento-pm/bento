//! Tells the people connected what changes in their workspace, over a WebSocket.

use std::sync::Arc;
use std::time::Duration;

use actix_web::http::StatusCode;
use actix_web::http::header::ORIGIN;
use actix_web::web::{Data, Path, Payload, Query};
use actix_web::{HttpRequest, HttpResponse, get};
use actix_ws::{AggregatedMessage, AggregatedMessageStream, CloseCode, CloseReason, Closed, Session};
use bento_api::{Change, LiveMessage, Problem};
use bento_domain::ports::{ChangeLog, Result};
use bento_domain::{ChangeOp, Changes, TeamId, Workspace, WorkspaceId};
use serde::Deserialize;

use tokio::sync::broadcast::{Receiver, Sender, channel, error::RecvError};
use tokio::time::{interval, sleep, timeout};

use super::teams::{self, own_workspace};
use super::{Refusal, issues};
use crate::Stores;
use crate::config::PUBLIC_URL;

/// Changes in one message.
const BATCH: u16 = 200;
/// The largest message a client may send, in bytes.
const MESSAGE_MAX: usize = 64 * 1024;
/// How many messages a client may send between two beats.
const MESSAGES_MAX: u32 = 300;
const BEAT: Duration = Duration::from_secs(30);
/// How long a client may take to make room for a message.
const SLOW: Duration = Duration::from_secs(10);

/// Wakes the connections of a workspace when it changes, or all of them for `None`.
pub struct Live(Sender<Option<WorkspaceId>>);

impl Live {
    pub fn new() -> Self {
        Self(channel(256).0)
    }

    /// Passes on what the store tells, for as long as the server runs.
    pub async fn follow(&self, changes: Arc<dyn ChangeLog>) {
        loop {
            let heard = |workspace| {
                // An error only means that nobody is connected.
                drop(self.0.send(workspace));
            };
            if let Err(e) = changes.watch(&heard).await {
                tracing::error!(error = ?e, "cannot follow the changes, next try in 5 seconds");
            }
            sleep(Duration::from_secs(5)).await;
        }
    }
}

/// Browsers let any site open a WebSocket here, and always say which one does. Other clients send no origin.
fn same_site(origin: &str, host: &str, public_url: &str) -> bool {
    let Some((_, from)) = origin.split_once("://") else { return false };
    let public = public_url.split('/').take(3).collect::<Vec<_>>().join("/");
    from.eq_ignore_ascii_case(host) || origin.eq_ignore_ascii_case(&public)
}

#[derive(Deserialize)]
pub struct LiveQuery {
    after: Option<i64>,
}

/// Follow the changes of a workspace
///
/// A WebSocket. The server sends `LiveMessage`s, as JSON texts. The first connection is answered by a `reload`,
/// which gives the number to start from; load the workspace after it. When the connection is lost, open another
/// one with the `last` number received. Changes of a private team only reach those who see it.
///
/// A connection closed with the code 1008 must not be opened again before signing in.
#[utoipa::path(tag = "workspaces", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("after" = Option<i64>, Query, description = "The `last` number received. Left out: start from now"),
), responses(
    (status = 101, description = "Connected. The messages that follow", body = LiveMessage),
    (status = 403, description = "Opened by the page of another site", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/live")]
pub async fn follow(
    req: HttpRequest,
    stores: Data<Stores>,
    live: Data<Live>,
    id: Path<WorkspaceId>,
    query: Query<LiveQuery>,
    body: Payload,
) -> std::result::Result<HttpResponse, actix_web::Error> {
    if let Some(origin) = req.headers().get(ORIGIN) {
        let public_url = PUBLIC_URL.get().map_or("", String::as_str);
        if !origin.to_str().is_ok_and(|origin| same_site(origin, req.connection_info().host(), public_url)) {
            return Err(Refusal::new(StatusCode::FORBIDDEN, "Another site cannot connect here.").into());
        }
    }
    own_workspace(&req, &stores, *id).await?;
    // Before the first read: a change made in between is not missed.
    let changed = live.0.subscribe();
    let (response, session, messages) = actix_ws::handle(&req, body)?;
    let messages = messages.max_frame_size(MESSAGE_MAX).aggregate_continuations().max_continuation_size(MESSAGE_MAX);
    let connection = Connection { req, stores, id: *id, after: query.after, session };
    actix_web::rt::spawn(connection.run(messages, changed));
    Ok(response)
}

struct Connection {
    req: HttpRequest,
    stores: Data<Stores>,
    id: WorkspaceId,
    after: Option<i64>,
    session: Session,
}

impl Connection {
    async fn run(mut self, mut messages: AggregatedMessageStream, mut changed: Receiver<Option<WorkspaceId>>) {
        let code = self.serve(&mut messages, &mut changed).await;
        if let Some(code) = code {
            // It may be gone already.
            drop(timeout(SLOW, self.session.close(Some(CloseReason::from(code)))).await);
        }
    }

    /// Until it ends. `None`: the other side left.
    async fn serve(
        &mut self,
        messages: &mut AggregatedMessageStream,
        changed: &mut Receiver<Option<WorkspaceId>>,
    ) -> Option<CloseCode> {
        let mut beat = interval(BEAT);
        beat.reset();
        let mut received = 0u32;
        let mut silent = false;
        if let Err(code) = self.catch_up().await {
            return code;
        }
        loop {
            tokio::select! {
                message = messages.recv() => {
                    silent = false;
                    received = received.saturating_add(1);
                    if received > MESSAGES_MAX {
                        return Some(CloseCode::Policy);
                    }
                    match message? {
                        Ok(AggregatedMessage::Ping(bytes)) => self.session.pong(&bytes).await.ok()?,
                        Ok(AggregatedMessage::Pong(_)) => {}
                        Ok(AggregatedMessage::Close(_)) => return Some(CloseCode::Normal),
                        // Clients have nothing to say yet.
                        Ok(AggregatedMessage::Text(_) | AggregatedMessage::Binary(_)) => {
                            return Some(CloseCode::Unsupported);
                        }
                        Err(_) => return Some(CloseCode::Protocol),
                    }
                }
                heard = changed.recv() => {
                    let mut ours = self.concerns(heard)?;
                    // Several changes at once are read once.
                    while !changed.is_empty() {
                        let heard = changed.recv().await;
                        ours |= self.concerns(heard)?;
                    }
                    if ours && let Err(code) = self.catch_up().await {
                        return code;
                    }
                }
                _ = beat.tick() => {
                    if silent {
                        return None;
                    }
                    (silent, received) = (true, 0);
                    self.session.ping(b"").await.ok()?;
                    // Someone who signed out, or left the workspace, is let go.
                    if let Err(code) = self.workspace().await {
                        return code;
                    }
                }
            }
        }
    }

    /// `None`: the server stops. Too many changes to hear them all: there may be some here.
    fn concerns(&self, heard: std::result::Result<Option<WorkspaceId>, RecvError>) -> Option<bool> {
        match heard {
            Ok(workspace) => Some(workspace.is_none_or(|workspace| workspace == self.id)),
            Err(RecvError::Lagged(_)) => Some(true),
            Err(RecvError::Closed) => None,
        }
    }

    async fn workspace(&self) -> std::result::Result<Workspace, Option<CloseCode>> {
        own_workspace(&self.req, &self.stores, self.id).await.map_err(|refusal| {
            let ours = refusal.status.is_server_error();
            Some(if ours { CloseCode::Error } else { CloseCode::Policy })
        })
    }

    /// Sends everything that follows the last number.
    async fn catch_up(&mut self) -> std::result::Result<(), Option<CloseCode>> {
        loop {
            let workspace = self.workspace().await?;
            let message = next(&self.stores, &workspace, self.after).await.map_err(|e| {
                tracing::error!(error = ?e, "cannot read the changes");
                Some(CloseCode::Error)
            })?;
            let Some(message) = message else { return Ok(()) };
            let (LiveMessage::Reload { last } | LiveMessage::Changes { last, .. }) = &message;
            self.after = Some(*last);
            let text = serde_json::to_string(&message).map_err(|e| {
                tracing::error!(error = ?e, "cannot write the changes");
                Some(CloseCode::Error)
            })?;
            match timeout(SLOW, self.session.text(text)).await {
                Ok(Ok(())) => {}
                Ok(Err(Closed)) | Err(_) => return Err(None),
            }
        }
    }
}

/// What comes after a number, as one person may see it. `None`: they are up to date.
pub(super) async fn next(stores: &Stores, workspace: &Workspace, after: Option<i64>) -> Result<Option<LiveMessage>> {
    let reload = async || Ok(Some(LiveMessage::Reload { last: stores.changes.last(workspace.id).await? }));
    let Some(after) = after else { return reload().await };
    let Changes::Next(list) = stores.changes.since(workspace.id, after, BATCH).await? else { return reload().await };
    let Some(last) = list.last().map(|change| change.seq) else { return Ok(None) };
    // After the changes: whoever just lost a team does not get what followed.
    let teams = stores.teams.list(workspace.id, workspace.member).await?;
    let mut changes = Vec::new();
    for change in list {
        let payload = &change.payload;
        let named = |name: &str| -> Option<TeamId> { serde_json::from_value(payload.get(name)?.clone()).ok() };
        let seen = |id: Option<TeamId>| teams.iter().find(|team| Some(team.id) == id);
        match (change.entity.as_str(), change.op) {
            ("issue", ChangeOp::Upsert) if seen(named("team")).is_some() => {
                let Some(issue) = issues::logged(change.entity_id, payload) else {
                    tracing::error!("the change {} of {} is not an issue", change.seq, workspace.id);
                    return reload().await;
                };
                changes.push(Change::Issue(Box::new(issue)));
            }
            // Gone, or moved to a team they do not see.
            ("issue", op) => {
                let from = if op == ChangeOp::Delete { "team" } else { "from" };
                if seen(named(from)).is_some() {
                    changes.push(Change::IssueGone { id: change.entity_id.to_string() });
                }
            }
            ("team", _) => {
                let was = |name: &str| payload.get("before").is_some_and(|old| old.get(name) != payload.get(name));
                let team = seen(Some(TeamId(change.entity_id)));
                // They see more or fewer issues than they have, or all the identifiers are new.
                if was("private") || (team.is_some() && was("key")) {
                    return reload().await;
                }
                changes.extend(team.cloned().map(|team| Change::Team(teams::body(team))));
            }
            ("team_member", _) => {
                if change.entity_id == workspace.member.0 {
                    return reload().await;
                }
                changes.extend(seen(named("team")).cloned().map(|team| Change::Team(teams::body(team))));
            }
            // Nobody gets what this does not know how to hide.
            (entity, _) => tracing::warn!("changes of {entity} are not sent"),
        }
    }
    Ok(Some(LiveMessage::Changes { last, changes }))
}

#[cfg(test)]
mod tests {
    use super::same_site;

    #[test]
    fn only_our_own_pages_connect() {
        let ours = |origin| same_site(origin, "bento.test:8080", "https://Bento.example/");
        assert!(ours("http://bento.test:8080") && ours("https://bento.example"));
        for other in ["null", "", "http://bento.test", "https://evil.test", "https://bento.example.evil.test"] {
            assert!(!ours(other), "{other}");
        }
        assert!(!same_site("null", "bento.test", ""));
        assert!(!same_site("", "bento.test", ""));
    }
}
