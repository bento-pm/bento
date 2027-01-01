//! Tells the people connected what changes in their workspace, over a WebSocket.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use actix_web::http::StatusCode;
use actix_web::http::header::ORIGIN;
use actix_web::web::{Data, Path, Payload, Query};
use actix_web::{HttpRequest, HttpResponse, get};
use actix_ws::{AggregatedMessage, AggregatedMessageStream, CloseCode, CloseReason, Closed, Session};
use bento_api::{Bytes, Change, LiveMessage, LiveRequest, Problem, Selection, Viewer};
use bento_collab::Document;
use bento_domain::ports::{ChangeLog, Result, StoreError};
use bento_domain::{
    ChangeOp, Changes, DocId, DocumentId, InitiativeId, IssueId, MemberId, Notice, Presence, ProjectId, Sign, TeamId,
    UserId, Workspace, WorkspaceId,
};
use serde::Deserialize;
use tokio::sync::broadcast::{Receiver, Sender, channel, error::RecvError};
use tokio::time::{Instant, interval, sleep, timeout};
use uuid::Uuid;

use super::teams::{self, own_workspace};
use super::{Refusal, caller, comments, initiatives, issues, projects};
use crate::Stores;
use crate::auth::Caller;
use crate::config::PUBLIC_URL;

/// Changes in one message.
const BATCH: u16 = 200;
/// The largest message a client may send, in bytes.
const MESSAGE_MAX: usize = 2 * 1024 * 1024;
/// How many messages a client may send between two beats.
const MESSAGES_MAX: u32 = 1000;
/// How many documents one connection may open at once.
const ROOMS_MAX: usize = 20;
const BEAT: Duration = Duration::from_secs(30);
/// Who says nothing for this long left without a word: their server stopped.
const ABSENT: Duration = Duration::from_secs(75);
/// The largest position in a document, in bytes.
const PLACE_MAX: usize = 64;
/// How long a client may take to make room for a message.
const SLOW: Duration = Duration::from_secs(10);

/// Passes what the store tells on to every connection.
pub struct Live(pub(super) Sender<Notice>, Mutex<HashMap<MemberId, u8>>);

/// How many calls of one member may wait for a change at once: each one keeps a request open.
const WAITS_MAX: u8 = 4;

/// A call that waits, counted until it is dropped.
pub struct Wait<'a>(&'a Live, MemberId);

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        let mut waits = self.0.1.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = waits.get_mut(&self.1) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                waits.remove(&self.1);
            }
        }
    }
}

impl Live {
    pub fn new() -> Self {
        Self(channel(1024).0, Mutex::default())
    }

    /// What every server hears from now on.
    pub fn hear(&self) -> Receiver<Notice> {
        self.0.subscribe()
    }

    /// Counts one more call of `member` that waits. `None`: too many do.
    pub fn wait(&self, member: MemberId) -> Option<Wait<'_>> {
        let mut waits = self.1.lock().unwrap_or_else(PoisonError::into_inner);
        let n = waits.entry(member).or_default();
        if *n >= WAITS_MAX {
            return None;
        }
        *n = n.saturating_add(1);
        Some(Wait(self, member))
    }

    /// For as long as the server runs.
    pub async fn follow(&self, changes: Arc<dyn ChangeLog>) {
        loop {
            let heard = |notice| {
                // An error only means that nobody is connected.
                drop(self.0.send(notice));
            };
            if let Err(e) = changes.watch(&heard).await {
                tracing::error!(error = ?e, "cannot follow the changes, next try in 5 seconds");
            }
            sleep(Duration::from_secs(5)).await;
        }
    }
}

/// Browsers let any site open a WebSocket here, and always say which one does. Other clients send no origin.
pub(super) fn same_site(origin: &str, host: &str, public_url: &str) -> bool {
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
/// To write the description of an issue with others, send `LiveRequest`s, as JSON texts too. Whoever sees the issue
/// may follow it; only the members of its team write, and not in the trash. An edit is saved before anyone gets it.
/// After a lost connection, open the document again with the state vector of one's copy, and send what `has` lacks.
/// Everyone who has it open is told who else does, and where they are in it.
///
/// An API key that reads and writes may connect too (ADR-0009): its member's name is the one the others see.
///
/// A connection closed with the code 1008 must not be opened again before signing in.
#[utoipa::path(tag = "workspaces", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("after" = Option<i64>, Query, description = "The `last` number received. Left out: start from now"),
), responses(
    (status = 101, description = "Connected. The messages that follow", body = LiveMessage),
    (status = 403, description = "Opened by the page of another site, or with an API key that only reads", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = []), ("api_key" = [])))]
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
    // A key that only reads could write in the documents.
    let (user, name) = match caller(&req, &stores).await? {
        Caller::Person(user) => (Some(user.id), user.name),
        Caller::Key(key) if key.scopes.write => (None, key.name),
        Caller::Key(_) => return Err(Refusal::new(StatusCode::FORBIDDEN, "This API key only reads.").into()),
        Caller::Sessions(_) => return Err(super::sessions_refused().into()),
        Caller::Runner(_) => return Err(super::runner_refused().into()),
    };
    let member = own_workspace(&req, &stores, *id).await?.member;
    // Before the first read: a change made in between is not missed.
    let changed = live.0.subscribe();
    let (response, session, messages) = actix_ws::handle(&req, body)?;
    let messages = messages.max_frame_size(MESSAGE_MAX).aggregate_continuations().max_continuation_size(MESSAGE_MAX);
    let (id, after, rooms) = (*id, query.after, HashMap::new());
    let connection = Connection { req, stores, id, after, session, rooms, me: Uuid::now_v7(), member, user, name };
    actix_web::rt::spawn(connection.run(messages, changed));
    Ok(response)
}

struct Connection {
    req: HttpRequest,
    stores: Data<Stores>,
    id: WorkspaceId,
    after: Option<i64>,
    session: Session,
    /// The documents they have open.
    rooms: HashMap<DocumentId, Room>,
    /// What the others know them by.
    me: Uuid,
    member: MemberId,
    /// Whose session it is. None: a key's.
    user: Option<UserId>,
    name: String,
}

/// What a description is of. Messages name a project's as `project:<id>`, an issue's by its id.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Subject {
    Issue(IssueId),
    Project(ProjectId),
    Initiative(InitiativeId),
    Doc(DocId),
}

impl std::fmt::Display for Subject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Issue(id) => write!(f, "{id}"),
            Self::Project(id) => write!(f, "{PROJECT}{id}"),
            Self::Initiative(id) => write!(f, "{INITIATIVE}{id}"),
            Self::Doc(id) => write!(f, "{DOC}{id}"),
        }
    }
}

pub(super) const PROJECT: &str = "project:";
pub(super) const INITIATIVE: &str = "initiative:";
pub(super) const DOC: &str = "doc:";

struct Room {
    issue: Subject,
    /// The number of the last update they got.
    last: i64,
    writable: bool,
    /// They wrote in it, and the log of changes may not be told yet.
    edited: bool,
    /// Where they are, as they said.
    here: Option<(Vec<u8>, Vec<u8>)>,
    /// The other connections that have it open, and when they were last heard.
    others: HashMap<Uuid, Instant>,
}

/// What was heard and not looked at yet.
#[derive(Default)]
struct Heard {
    workspace: bool,
    documents: HashSet<DocumentId>,
    presences: Vec<Presence>,
}

/// `Err`: the connection ends, with this code or because the other side left.
type Go<T = ()> = std::result::Result<T, Option<CloseCode>>;

fn failed(e: &StoreError) -> Option<CloseCode> {
    tracing::error!(error = ?e, "a live connection failed");
    Some(CloseCode::Error)
}

impl Connection {
    async fn run(mut self, mut messages: AggregatedMessageStream, mut changed: Receiver<Notice>) {
        let _counted = crate::metrics::LiveConnection::open();
        let code = self.serve(&mut messages, &mut changed).await;
        // If it fails, it is logged, and the text itself is saved.
        let code = self.settle().await.err().unwrap_or(code);
        for document in self.rooms.keys() {
            self.tell(*document, Sign::Gone).await;
        }
        if let Some(code) = code {
            // It may be gone already.
            drop(timeout(SLOW, self.session.close(Some(CloseReason::from(code)))).await);
        }
    }

    /// Until it ends. `None`: the other side left.
    async fn serve(
        &mut self,
        messages: &mut AggregatedMessageStream,
        changed: &mut Receiver<Notice>,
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
                        Ok(AggregatedMessage::Text(text)) => {
                            let Ok(request) = serde_json::from_str(&text) else {
                                return Some(CloseCode::Unsupported);
                            };
                            if let Err(code) = self.answer(request).await {
                                return code;
                            }
                        }
                        Ok(AggregatedMessage::Binary(_)) => return Some(CloseCode::Unsupported),
                        Err(_) => return Some(CloseCode::Protocol),
                    }
                }
                notice = changed.recv() => {
                    let mut heard = Heard::default();
                    self.hear(notice, &mut heard)?;
                    // Several changes at once are read once.
                    while !changed.is_empty() {
                        let notice = changed.recv().await;
                        self.hear(notice, &mut heard)?;
                    }
                    if let Err(code) = self.pass_on(heard).await {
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
                    if let Err(code) = self.settle().await {
                        return code;
                    }
                    if let Err(code) = self.still_here().await {
                        return code;
                    }
                }
            }
        }
    }

    /// `None`: the server stops.
    fn hear(&self, notice: std::result::Result<Notice, RecvError>, heard: &mut Heard) -> Option<()> {
        match notice {
            Ok(Notice::Workspace(workspace)) => heard.workspace |= workspace == self.id,
            Ok(Notice::Document(document)) => {
                heard.documents.extend(self.rooms.contains_key(&document).then_some(document));
            }
            // Maybe this one: looked at first thing by `catch_up`.
            Ok(Notice::SignedOut(user)) => heard.workspace |= self.user == Some(user),
            Ok(Notice::Pending(_) | Notice::Deliveries) => {}
            Ok(Notice::Presence(told)) => {
                if told.connection != self.me && self.rooms.contains_key(&told.document) {
                    heard.presences.push(*told);
                }
            }
            // Too many to hear them all: there may be some here.
            Ok(Notice::Missed) | Err(RecvError::Lagged(_)) => {
                heard.workspace = true;
                heard.documents.extend(self.rooms.keys());
            }
            Err(RecvError::Closed) => return None,
        }
        Some(())
    }

    async fn pass_on(&mut self, heard: Heard) -> Go {
        // First: they may have lost sight of a document.
        if heard.workspace {
            self.catch_up().await?;
        }
        for document in heard.documents {
            self.send_edits(document).await?;
        }
        for presence in heard.presences {
            self.meet(presence).await?;
        }
        Ok(())
    }

    /// Nothing is lost if it fails: it is told again at the next beat.
    async fn tell(&self, document: DocumentId, sign: Sign) {
        let presence = Presence { document, connection: self.me, member: self.member, name: self.name.clone(), sign };
        if let Err(e) = self.stores.changes.tell(&presence).await {
            tracing::warn!(error = ?e, "cannot tell who has a document open");
        }
    }

    /// Passes on where someone else is.
    async fn meet(&mut self, presence: Presence) -> Go {
        let Some(room) = self.rooms.get_mut(&presence.document) else { return Ok(()) };
        let (issue, connection) = (room.issue.to_string(), presence.connection.to_string());
        let selection = match presence.sign {
            Sign::Gone if room.others.remove(&presence.connection).is_none() => return Ok(()),
            Sign::Gone => return self.send(&LiveMessage::Gone { issue, connection }).await,
            Sign::Arrived => {
                let here = room.here.clone();
                self.tell(presence.document, Sign::Here(here)).await;
                None
            }
            Sign::Here(selection) => {
                selection.map(|(anchor, focus)| Selection { anchor: Bytes(anchor), focus: Bytes(focus) })
            }
        };
        if let Some(room) = self.rooms.get_mut(&presence.document) {
            room.others.insert(presence.connection, Instant::now());
        }
        let person = Viewer { connection, member: presence.member.to_string(), name: presence.name, selection };
        self.send(&LiveMessage::Here { issue, person }).await
    }

    /// Tells the others again, and forgets those who do not.
    async fn still_here(&mut self) -> Go {
        let mut gone = Vec::new();
        for room in self.rooms.values_mut() {
            let issue = room.issue;
            let left = room.others.extract_if(|_, heard| heard.elapsed() > ABSENT);
            gone.extend(left.map(|(connection, _)| (issue, connection)));
        }
        for (document, room) in &self.rooms {
            self.tell(*document, Sign::Here(room.here.clone())).await;
        }
        for (issue, connection) in gone {
            let (issue, connection) = (issue.to_string(), connection.to_string());
            self.send(&LiveMessage::Gone { issue, connection }).await?;
        }
        Ok(())
    }

    async fn workspace(&self) -> Go<Workspace> {
        own_workspace(&self.req, &self.stores, self.id).await.map_err(|refusal| {
            let ours = refusal.status.is_server_error();
            Some(if ours { CloseCode::Error } else { CloseCode::Policy })
        })
    }

    async fn send(&mut self, message: &LiveMessage) -> Go {
        let text = serde_json::to_string(message).map_err(|e| {
            tracing::error!(error = ?e, "cannot write a live message");
            Some(CloseCode::Error)
        })?;
        match timeout(SLOW, self.session.text(text)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(Closed)) | Err(_) => Err(None),
        }
    }

    async fn answer(&mut self, request: LiveRequest) -> Go {
        match request {
            LiveRequest::Open { issue, has } => self.open(issue, has).await,
            LiveRequest::Edit { issue, update } => self.edit(issue, &update.0).await,
            LiveRequest::Close { issue } => match self.room(&issue) {
                Some(document) => self.leave(document).await,
                None => Ok(()),
            },
            LiveRequest::Here { issue, selection } => {
                let here = selection.map(|place| (place.anchor.0, place.focus.0));
                if here.as_ref().is_some_and(|(anchor, focus)| anchor.len().max(focus.len()) > PLACE_MAX) {
                    return Err(Some(CloseCode::Invalid));
                }
                // It may have just been closed.
                let Some(document) = self.room(&issue) else { return Ok(()) };
                if let Some(room) = self.rooms.get_mut(&document) {
                    room.here.clone_from(&here);
                }
                self.tell(document, Sign::Here(here)).await;
                Ok(())
            }
        }
    }

    fn room(&self, issue: &str) -> Option<DocumentId> {
        self.rooms.iter().find(|(_, room)| room.issue.to_string() == issue).map(|(document, _)| *document)
    }

    /// Whether they may write in the description of an issue or a project. `None`: they may not even read it.
    async fn access(&self, name: &str) -> Go<Option<(Subject, bool)>> {
        let workspace = self.workspace().await?;
        let writes = !workspace.is_guest();
        let found = if let Some(id) = name.strip_prefix(PROJECT) {
            let Ok(id) = Uuid::try_parse(id).map(ProjectId) else { return Ok(None) };
            projects::visible(&self.stores, &workspace, id).await.map(|_| (Subject::Project(id), writes))
        } else if let Some(id) = name.strip_prefix(INITIATIVE) {
            let Ok(id) = Uuid::try_parse(id).map(InitiativeId) else { return Ok(None) };
            self.stores
                .initiatives
                .initiative(workspace.id, id)
                .await
                .map(|_| (Subject::Initiative(id), writes))
                .map_err(|e| {
                    if matches!(e, StoreError::NotFound) { super::teams::not_found() } else { Refusal::failed(&e) }
                })
        } else if let Some(id) = name.strip_prefix(DOC) {
            let Ok(id) = Uuid::try_parse(id).map(DocId) else { return Ok(None) };
            initiatives::visible_doc(&self.stores, &workspace, id).await.map(|_| (Subject::Doc(id), writes))
        } else {
            issues::find(&self.stores, &workspace, name)
                .await
                .map(|(issue, _, team)| (Subject::Issue(issue.id), team.joined && issue.trashed_at.is_none()))
        };
        match found {
            Ok(found) => Ok(Some(found)),
            Err(refusal) if refusal.status.is_server_error() => Err(Some(CloseCode::Error)),
            Err(_) => Ok(None),
        }
    }

    async fn document(&self, subject: Subject) -> Result<DocumentId> {
        match subject {
            Subject::Issue(id) => self.stores.issues.document(self.id, id).await,
            Subject::Project(id) => self.stores.projects.document(self.id, id).await,
            Subject::Initiative(id) => self.stores.initiatives.document(self.id, id).await,
            Subject::Doc(id) => self.stores.docs.document(self.id, id).await,
        }
    }

    async fn settle_one(&self, subject: Subject) -> Go {
        let settled = match subject {
            Subject::Issue(id) => self.stores.issues.settle(self.id, id).await,
            Subject::Project(id) => self.stores.projects.settle(self.id, id).await,
            Subject::Initiative(id) => self.stores.initiatives.settle(self.id, id).await,
            Subject::Doc(id) => self.stores.docs.settle(self.id, id).await,
        };
        settled.map_err(|e| failed(&e))
    }

    async fn open(&mut self, issue: String, has: Option<Bytes>) -> Go {
        if let Some(document) = self.room(&issue) {
            self.leave(document).await?;
        }
        if self.rooms.len() >= ROOMS_MAX {
            return Err(Some(CloseCode::Policy));
        }
        let Some((id, writable)) = self.access(&issue).await? else {
            return self.send(&LiveMessage::DocumentClosed { issue }).await;
        };
        let document = self.document(id).await.map_err(|e| failed(&e))?;
        let (updates, last) = self.stores.documents.updates(self.id, document, -1).await.map_err(|e| failed(&e))?;
        let copy =
            Document::from_updates(updates.iter().map(Vec::as_slice)).map_err(|e| failed(&StoreError::backend(e)))?;
        let update = match has {
            Some(has) => copy.since(&has.0).map_err(|_| Some(CloseCode::Invalid))?,
            None => copy.encode(),
        };
        self.rooms
            .insert(document, Room { issue: id, last, writable, edited: false, here: None, others: HashMap::new() });
        // The name it has in the messages that follow, even if it was opened by its identifier.
        let issue = id.to_string();
        self.send(&LiveMessage::Document { issue, update: Bytes(update), has: Bytes(copy.version()) }).await?;
        self.tell(document, Sign::Arrived).await;
        Ok(())
    }

    async fn edit(&mut self, issue: String, update: &[u8]) -> Go {
        let document = self.room(&issue);
        let Some(room) = document.and_then(|id| self.rooms.get_mut(&id)).filter(|room| room.writable) else {
            return self.close(issue).await;
        };
        // Read again each time: the session may be over.
        let id = room.issue;
        room.edited = true;
        let by = self.workspace().await?.member;
        let edited = match id {
            Subject::Issue(id) => self.stores.issues.edit(self.id, by, id, update).await,
            Subject::Project(id) => self.stores.projects.edit(self.id, by, id, update).await,
            Subject::Initiative(id) => self.stores.initiatives.edit(self.id, by, id, update).await,
            Subject::Doc(id) => self.stores.docs.edit(self.id, by, id, update).await,
        };
        match edited {
            Ok(()) => Ok(()),
            // Invalid: not an update, or the document is full. Closing the connection would have them send it again.
            Err(StoreError::NotFound | StoreError::Invalid(_)) => self.close(issue).await,
            Err(e) => Err(failed(&e)),
        }
    }

    /// Tells them that they may not go on.
    async fn close(&mut self, issue: String) -> Go {
        if let Some(document) = self.room(&issue) {
            self.leave(document).await?;
        }
        self.send(&LiveMessage::DocumentClosed { issue }).await
    }

    async fn leave(&mut self, document: DocumentId) -> Go {
        let left = self.rooms.remove(&document);
        if left.is_some() {
            self.tell(document, Sign::Gone).await;
        }
        match left {
            Some(room) if room.edited => self.settle_one(room.issue).await,
            _ => Ok(()),
        }
    }

    /// Tells the log of changes about what they wrote.
    async fn settle(&mut self) -> Go {
        let edited: Vec<Subject> = self
            .rooms
            .values_mut()
            .filter(|room| room.edited)
            .map(|room| {
                room.edited = false;
                room.issue
            })
            .collect();
        for subject in edited {
            self.settle_one(subject).await?;
        }
        Ok(())
    }

    async fn send_edits(&mut self, document: DocumentId) -> Go {
        let Some(room) = self.rooms.get_mut(&document) else { return Ok(()) };
        let found = self.stores.documents.updates(self.id, document, room.last).await;
        let (updates, last) = match found {
            Ok(found) => found,
            // Deleted: the log of changes tells them.
            Err(StoreError::NotFound) => return Ok(()),
            Err(e) => return Err(failed(&e)),
        };
        room.last = last;
        if updates.is_empty() {
            return Ok(());
        }
        let issue = room.issue.to_string();
        self.send(&LiveMessage::Edits { issue, updates: updates.into_iter().map(Bytes).collect() }).await
    }

    /// Looks again at what they may do in the documents a message is about.
    async fn check(&mut self, message: &LiveMessage) -> Go {
        let concerned = |subject: &Subject| match message {
            LiveMessage::Changes { changes, .. } => changes.iter().any(|change| match (change, subject) {
                (Change::Issue(changed), Subject::Issue(issue)) => changed.id == issue.to_string(),
                (Change::IssueGone { id }, Subject::Issue(issue)) => *id == issue.to_string(),
                (Change::Projects, Subject::Project(_) | Subject::Doc(_)) => true,
                (Change::Initiatives, Subject::Initiative(_)) => true,
                (Change::Docs, Subject::Doc(_)) => true,
                _ => false,
            }),
            _ => true,
        };
        let rooms = self.rooms.iter().filter(|(_, room)| concerned(&room.issue));
        for (document, issue) in rooms.map(|(document, room)| (*document, room.issue)).collect::<Vec<_>>() {
            match self.access(&issue.to_string()).await? {
                Some((_, writable)) => {
                    if let Some(room) = self.rooms.get_mut(&document) {
                        room.writable = writable;
                    }
                }
                None => self.close(issue.to_string()).await?,
            }
        }
        Ok(())
    }

    /// Sends everything that follows the last number.
    async fn catch_up(&mut self) -> Go {
        loop {
            let workspace = self.workspace().await?;
            let next = next(&self.stores, &workspace, self.after).await.map_err(|e| failed(&e))?;
            let Some((last, message, more)) = next else { return Ok(()) };
            self.after = Some(last);
            self.send(&message).await?;
            self.check(&message).await?;
            if !more {
                return Ok(());
            }
        }
    }
}

/// What comes after a number, as one person may see it, the last number it holds, and whether more may follow it.
/// `None`: they are up to date.
pub(super) async fn next(
    stores: &Stores,
    workspace: &Workspace,
    after: Option<i64>,
) -> Result<Option<(i64, LiveMessage, bool)>> {
    let reload = async || {
        let last = stores.changes.last(workspace.id).await?;
        Ok(Some((last, LiveMessage::Reload { last }, true)))
    };
    let Some(after) = after else { return reload().await };
    let Changes::Next(list) = stores.changes.since(workspace.id, after, BATCH).await? else { return reload().await };
    let Some(last) = list.last().map(|change| change.seq) else { return Ok(None) };
    let more = list.len() >= usize::from(BATCH);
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
            ("comment", _) if seen(named("team")).is_some() => {
                let Some(comment) = comments::logged(change.entity_id, payload) else {
                    tracing::error!("the change {} of {} is not a comment", change.seq, workspace.id);
                    return reload().await;
                };
                changes.push(Change::Comment(Box::new(comment)));
            }
            ("comment", _) => {}
            // Their own, and those shared, before or after, in a team they see.
            ("view", _) => {
                let owner = payload.get("owner").and_then(|owner| serde_json::from_value(owner.clone()).ok());
                let theirs = owner == Some(workspace.member);
                let shared = payload.get("shared").and_then(serde_json::Value::as_bool) == Some(true);
                if (theirs || (shared && seen(named("team")).is_some())) && !changes.contains(&Change::Views) {
                    changes.push(Change::Views);
                }
            }
            ("label" | "label_group", _) => {
                let team = named("team");
                if (payload.get("team").is_some_and(serde_json::Value::is_null) || seen(team).is_some())
                    && !changes.contains(&Change::Labels)
                {
                    changes.push(Change::Labels);
                }
            }
            ("workflow_state", _) => {
                let Some(team) = seen(named("team")) else { continue };
                // Many issues may have moved at once: they are not named one by one.
                if payload.get("moved").and_then(serde_json::Value::as_bool) == Some(true) {
                    return reload().await;
                }
                let change = Change::States { team: team.id.to_string() };
                if !changes.contains(&change) {
                    changes.push(change);
                }
            }
            // Those who see the team read its cycles again.
            ("cycles", _) => {
                let team = seen(Some(TeamId(change.entity_id))).map(|team| team.id.to_string());
                changes.extend(team.map(|team| Change::Cycles { team }));
            }
            // Those who see one of its teams, before or after, read the projects again.
            ("project", _) => {
                let teams_in = |name: &str| -> Vec<TeamId> {
                    payload.get(name).and_then(|list| serde_json::from_value(list.clone()).ok()).unwrap_or_default()
                };
                let concerned =
                    teams_in("teams").into_iter().chain(teams_in("before")).any(|team| seen(Some(team)).is_some());
                if concerned && !changes.contains(&Change::Projects) {
                    changes.push(Change::Projects);
                }
            }
            // Every member sees initiatives.
            ("initiative", _) => {
                if !changes.contains(&Change::Initiatives) {
                    changes.push(Change::Initiatives);
                }
            }
            // A doc of no project is everyone's; one of a project, of those who see one of its teams, before or after.
            ("doc", _) => {
                let teams_in = |name: &str| -> Option<Vec<TeamId>> {
                    payload.get(name).and_then(|list| serde_json::from_value(list.clone()).ok())
                };
                let concerned = match teams_in("teams") {
                    None => true,
                    Some(teams) => teams
                        .into_iter()
                        .chain(teams_in("before").unwrap_or_default())
                        .any(|team| seen(Some(team)).is_some()),
                };
                if concerned && !changes.contains(&Change::Docs) {
                    changes.push(Change::Docs);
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
            // Their own role changed, or they were taken out: what they see changes with it.
            ("member", _) if change.entity_id == workspace.member.0 => return reload().await,
            // The others load the people of a team when they need them; invitations are for the settings.
            ("member" | "invitation", _) => {}
            // Only its recipient hears that their inbox moved, once per message.
            ("notification", _) => {
                let theirs = named_member(payload) == Some(workspace.member);
                if theirs && !changes.contains(&Change::Inbox) {
                    changes.push(Change::Inbox);
                }
            }
            ("agent_session", _) if seen(named("team")).is_some() => {
                let issue = payload.get("issue").and_then(serde_json::Value::as_str).map(str::to_owned);
                if let Some(issue) = issue {
                    let change = Change::AgentSessions { issue };
                    if !changes.contains(&change) {
                        changes.push(change);
                    }
                    // Its steps move no one's queue.
                    let moved = ["status", "answer", "member"].iter().any(|name| payload.get(name).is_some());
                    if moved && !changes.contains(&Change::Attention) {
                        changes.push(Change::Attention);
                    }
                }
            }
            ("agent_session", _) => {}
            ("links", _) if seen(named("team")).is_some() => {
                let change = Change::Links { issue: change.entity_id.to_string() };
                if !changes.contains(&change) {
                    changes.push(change);
                }
                if !changes.contains(&Change::Attention) {
                    changes.push(Change::Attention);
                }
            }
            ("links", _) => {}
            ("attention", _) => {
                if change.entity_id == workspace.member.0 && !changes.contains(&Change::Attention) {
                    changes.push(Change::Attention);
                }
            }
            ("suggestion", _) if seen(named("team")).is_some() => {
                let change = Change::Suggestion { issue: change.entity_id.to_string() };
                if !changes.contains(&change) {
                    changes.push(change);
                }
            }
            ("suggestion", _) => {}
            // Nobody gets what this does not know how to hide.
            (entity, _) => tracing::warn!("changes of {entity} are not sent"),
        }
    }
    Ok(Some((last, LiveMessage::Changes { last, changes }, more)))
}

fn named_member(payload: &serde_json::Value) -> Option<bento_domain::MemberId> {
    serde_json::from_value(payload.get("member")?.clone()).ok()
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
