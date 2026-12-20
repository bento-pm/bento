//! The real routes over stores kept in memory.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use actix_web::body::MessageBody;
use actix_web::dev::{Service, ServiceResponse};
use actix_web::http::Method;
use actix_web::test::{TestRequest, init_service, read_body};
use actix_web::{App, Error};
use async_trait::async_trait;
use bento_domain::ports::{AccountStore, InstanceStore, Result, WorkspaceStore};
use bento_domain::{Credentials, Role, StoredImage, User, UserId, Workspace, WorkspaceDetails, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use utoipa_actix_web::AppExt;

use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

type WorkspaceRow = (Workspace, Vec<(UserId, Role)>, Option<StoredImage>);

#[derive(Default)]
struct Rows {
    users: Vec<(User, String)>,
    sessions: HashMap<String, UserId>,
    workspaces: Vec<WorkspaceRow>,
    photos: HashMap<UserId, StoredImage>,
    settings: HashMap<String, String>,
}

#[derive(Default)]
struct Memory(Mutex<Rows>);

impl Memory {
    fn data(&self) -> MutexGuard<'_, Rows> {
        self.0.lock().unwrap()
    }

    fn add_user(&self, email: &str, is_admin: bool) -> UserId {
        let id = UserId::new();
        let user = User {
            id,
            email: email.into(),
            name: "Ann".into(),
            current_workspace_id: None,
            is_admin,
            avatar_key: None,
        };
        self.data().users.push((user, auth::hash_password("right").unwrap()));
        id
    }
}

#[async_trait]
impl AccountStore for Memory {
    async fn has_users(&self) -> Result<bool> {
        Ok(true)
    }
    async fn create_first_admin(&self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    async fn credentials(&self, email: &str) -> Result<Option<Credentials>> {
        Ok(self
            .data()
            .users
            .iter()
            .find(|(u, _)| u.email == email)
            .map(|(u, hash)| Credentials { user: u.id, password_hash: hash.clone() }))
    }
    async fn open_session(&self, token_hash: &str, user: UserId, _: DateTime<Utc>) -> Result<()> {
        self.data().sessions.insert(token_hash.into(), user);
        Ok(())
    }
    async fn session_user(&self, token_hash: &str) -> Result<Option<User>> {
        let data = self.data();
        let id = data.sessions.get(token_hash);
        Ok(data.users.iter().find(|(u, _)| Some(&u.id) == id).map(|(u, _)| u.clone()))
    }
    async fn close_session(&self, token_hash: &str) -> Result<()> {
        self.data().sessions.remove(token_hash);
        Ok(())
    }
    async fn rename(&self, user: UserId, name: &str) -> Result<()> {
        self.data().users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(u, _)| u.name = name.into());
        Ok(())
    }
    async fn set_avatar(&self, user: UserId, image: Option<&StoredImage>) -> Result<Option<String>> {
        let mut data = self.data();
        let old = match image {
            Some(image) => data.photos.insert(user, image.clone()),
            None => data.photos.remove(&user),
        };
        let key = image.map(|i| i.key.clone());
        data.users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(u, _)| u.avatar_key = key.clone());
        Ok(old.map(|i| i.key))
    }
    async fn avatar(&self, user: UserId, _: UserId) -> Result<Option<StoredImage>> {
        Ok(self.data().photos.get(&user).cloned())
    }
}

#[async_trait]
impl WorkspaceStore for Memory {
    async fn of(&self, user: UserId) -> Result<Vec<Workspace>> {
        let data = self.data();
        Ok(data
            .workspaces
            .iter()
            .filter_map(|(w, members, icon)| {
                let role = members.iter().find(|(id, _)| *id == user)?.1;
                Some(Workspace { role, has_icon: icon.is_some(), ..w.clone() })
            })
            .collect())
    }
    async fn create(&self, d: &WorkspaceDetails, admin: UserId) -> Result<WorkspaceId> {
        let mut data = self.data();
        if data.workspaces.iter().any(|(w, _, _)| w.url_key == d.url_key) {
            return Err(StoreError::Conflict("url_key".into()));
        }
        let id = WorkspaceId::new();
        let workspace = Workspace {
            id,
            name: d.name.clone(),
            url_key: d.url_key.clone(),
            color: d.color.clone(),
            has_icon: false,
            version: 1,
            role: Role::Admin,
            members: 1,
        };
        data.workspaces.push((workspace, vec![(admin, Role::Admin)], None));
        data.users.iter_mut().filter(|(u, _)| u.id == admin).for_each(|(u, _)| u.current_workspace_id = Some(id));
        Ok(id)
    }
    async fn update(&self, id: WorkspaceId, d: &WorkspaceDetails) -> Result<()> {
        let mut data = self.data();
        if data.workspaces.iter().any(|(w, _, _)| w.url_key == d.url_key && w.id != id) {
            return Err(StoreError::Conflict("url_key".into()));
        }
        for (w, _, _) in data.workspaces.iter_mut().filter(|(w, _, _)| w.id == id) {
            (w.name, w.url_key, w.color) = (d.name.clone(), d.url_key.clone(), d.color.clone());
        }
        Ok(())
    }
    async fn delete(&self, id: WorkspaceId) -> Result<Option<String>> {
        self.data().workspaces.retain(|(w, _, _)| w.id != id);
        Ok(None)
    }
    async fn switch(&self, user: UserId, to: WorkspaceId) -> Result<()> {
        if self.of(user).await?.iter().any(|w| w.id == to) {
            let mut data = self.data();
            data.users.iter_mut().filter(|(u, _)| u.id == user).for_each(|(u, _)| u.current_workspace_id = Some(to));
        }
        Ok(())
    }
    async fn set_icon(&self, id: WorkspaceId, image: Option<&StoredImage>) -> Result<Option<String>> {
        let mut data = self.data();
        let found = data.workspaces.iter_mut().find(|(w, _, _)| w.id == id).ok_or(StoreError::NotFound)?;
        Ok(std::mem::replace(&mut found.2, image.cloned()).map(|i| i.key))
    }
    async fn icon(&self, id: WorkspaceId, _: UserId) -> Result<Option<StoredImage>> {
        Ok(self.data().workspaces.iter().find(|(w, _, _)| w.id == id).and_then(|(_, _, i)| i.clone()))
    }
}

#[async_trait]
impl InstanceStore for Memory {
    async fn settings(&self) -> Result<HashMap<String, String>> {
        Ok(self.data().settings.clone())
    }
    async fn save_settings(&self, settings: &HashMap<String, String>) -> Result<()> {
        self.data().settings.extend(settings.clone());
        Ok(())
    }
    async fn files(&self) -> Result<Vec<String>> {
        Ok(self.data().photos.values().map(|i| i.key.clone()).collect())
    }
}

/// An instance admin `ann@b.c` and a member `bob@b.c`, whose files live in `dir`.
async fn fixture(dir: &std::path::Path) -> (Arc<Memory>, Data<Stores>, Data<Storage>) {
    let memory = Arc::new(Memory::default());
    memory.add_user("ann@b.c", true);
    memory.add_user("bob@b.c", false);
    memory.data().settings.insert("fs_path".into(), dir.join("one").to_string_lossy().into());
    let stores = Data::new(Stores { accounts: memory.clone(), workspaces: memory.clone(), instance: memory.clone() });
    let files = Data::new(Storage::start(memory.as_ref()).await.unwrap());
    (memory, stores, files)
}

macro_rules! app {
    ($stores:expr, $files:expr) => {
        init_service(
            App::new()
                .into_utoipa_app()
                .configure(crate::openapi::routes)
                .into_app()
                .app_data($stores.clone())
                .app_data($files.clone()),
        )
        .await
    };
}

struct Client<'a, S> {
    app: &'a S,
    cookie: Cookie<'static>,
}

impl<S, B> Client<'_, S>
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    async fn send(&self, request: TestRequest) -> (u16, Value) {
        let response = self.app.call(request.cookie(self.cookie.clone()).to_request()).await.unwrap();
        let status = response.status().as_u16();
        let body = read_body(response).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    async fn json(&self, method: Method, path: &str, body: Value) -> (u16, Value) {
        self.send(TestRequest::with_uri(path).method(method).set_json(body)).await
    }

    async fn bytes(&self, method: Method, path: &str, body: &[u8]) -> (u16, Value) {
        self.send(TestRequest::with_uri(path).method(method).set_payload(body.to_vec())).await
    }
}

async fn sign_in_as<'a, S, B>(app: &'a S, email: &str) -> Client<'a, S>
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let body = json!({ "email": email, "password": "right" });
    let response = app.call(TestRequest::post().uri("/api/v1/session").set_json(body).to_request()).await.unwrap();
    assert_eq!(response.status(), 200);
    let cookie = response.response().cookies().next().unwrap().into_owned();
    Client { app, cookie }
}

#[actix_web::test]
async fn signing_in_and_out() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let nobody = Client { app: &app, cookie: Cookie::new("none", "") };

    for (email, password) in [("ann@b.c", "wrong"), ("who@b.c", "right")] {
        let body = json!({ "email": email, "password": password });
        let (status, problem) = nobody.json(Method::POST, "/api/v1/session", body).await;
        assert_eq!((status, &problem["message"]), (401, &json!("Incorrect email or password.")));
    }
    assert_eq!(nobody.send(TestRequest::with_uri("/api/v1/me")).await.0, 401);

    let ann = sign_in_as(&app, " ANN@b.c ").await;
    assert_eq!(ann.cookie.http_only(), Some(true));
    assert_eq!(ann.cookie.same_site(), Some(actix_web::cookie::SameSite::Lax));
    let (status, me) = ann.send(TestRequest::with_uri("/api/v1/me")).await;
    assert_eq!((status, &me["email"], &me["current_workspace"]), (200, &json!("ann@b.c"), &Value::Null));
    assert!(!me.to_string().contains(ann.cookie.value()), "the token stays in the cookie");

    assert_eq!(ann.send(TestRequest::delete().uri("/api/v1/session")).await.0, 204);
    assert_eq!(ann.send(TestRequest::with_uri("/api/v1/me")).await.0, 401);
}

/// What a page of another site can send without asking: these content types, with GET or POST.
#[actix_web::test]
async fn a_form_of_another_site_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let spec = serde_json::to_value(crate::openapi::document()).unwrap();
    let paths = spec["paths"].as_object().unwrap();
    let posts: Vec<_> = paths.iter().filter(|(_, item)| item["post"].is_object()).map(|(path, _)| path).collect();
    assert!(posts.len() >= 2, "only {posts:?}: the check is broken");
    for path in posts {
        for kind in ["text/plain", "application/x-www-form-urlencoded", "multipart/form-data; boundary=x"] {
            let body = json!({ "email": "ann@b.c", "password": "right", "name": "X", "url_key": "xx", "color": "red" });
            let request = TestRequest::post().uri(path).insert_header(("content-type", kind));
            let (status, _) = ann.send(request.set_payload(body.to_string())).await;
            assert!((400..500).contains(&status), "{path} took {kind}: {status}");
        }
    }
    assert!(memory.data().workspaces.is_empty());
    assert_eq!(memory.data().sessions.len(), 1);
}

#[actix_web::test]
async fn profile() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;

    let (status, me) = ann.json(Method::PATCH, "/api/v1/me", json!({ "name": "  Ann Lee " })).await;
    assert_eq!((status, &me["name"]), (200, &json!("Ann Lee")));
    for bad in [" ".to_string(), "x".repeat(65)] {
        let (status, problem) = ann.json(Method::PATCH, "/api/v1/me", json!({ "name": bad })).await;
        assert_eq!((status, &problem["message"]), (422, &json!(rules::NAME_INVALID)));
    }

    let (status, me) = ann.bytes(Method::PUT, "/api/v1/me/avatar", PNG).await;
    assert_eq!(status, 200);
    assert!(me["avatar"].as_str().unwrap().starts_with("/users/"));
    let (status, problem) = ann.bytes(Method::PUT, "/api/v1/me/avatar", b"<svg onload=alert(1)>").await;
    assert_eq!((status, &problem["message"]), (422, &json!(rules::IMAGE_UNKNOWN)));
    let mut big = PNG.to_vec();
    big.resize(rules::IMAGE_MAX, 0);
    assert_eq!(ann.bytes(Method::PUT, "/api/v1/me/avatar", &big).await.0, 200);
    big.push(0);
    let (status, problem) = ann.bytes(Method::PUT, "/api/v1/me/avatar", &big).await;
    assert_eq!((status, &problem["message"]), (413, &json!(rules::IMAGE_TOO_BIG)));
    let (status, me) = ann.bytes(Method::DELETE, "/api/v1/me/avatar", b"").await;
    assert_eq!((status, &me["avatar"]), (200, &Value::Null));
}

#[actix_web::test]
async fn workspaces_belong_to_their_admins() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let details = |name: &str, key: &str| json!({ "name": name, "url_key": key, "color": "puce" });

    let (status, me) = ann.json(Method::POST, "/api/v1/workspaces", details("My Team!", "")).await;
    assert_eq!(status, 200);
    let one = me["workspaces"][0].clone();
    assert_eq!((&one["url_key"], &one["color"], &one["role"]), (&json!("my-team"), &json!("indigo"), &json!("admin")));
    assert_eq!(me["current_workspace"], one["id"]);
    let path = format!("/api/v1/workspaces/{}", one["id"].as_str().unwrap());

    let (status, problem) = ann.json(Method::POST, "/api/v1/workspaces", details("Other", "my-team")).await;
    assert_eq!((status, &problem["message"]), (409, &json!(workspace::URL_TAKEN)));
    let (status, problem) = ann.json(Method::POST, "/api/v1/workspaces", details("Other", "-no")).await;
    assert_eq!((status, &problem["message"]), (422, &json!(rules::URL_KEY_INVALID)));

    // Bob is first a stranger, then a plain member.
    for role in [None, Some(Role::Member)] {
        if let Some(role) = role {
            let bob = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
            memory.data().workspaces[0].1.push((bob, role));
        }
        assert_eq!(bob.json(Method::PATCH, &path, details("Mine", "mine")).await.0, 403);
        assert_eq!(bob.json(Method::DELETE, &path, json!({ "confirm": "My Team!" })).await.0, 403);
        assert_eq!(bob.bytes(Method::PUT, &format!("{path}/icon"), PNG).await.0, 403);
        assert_eq!(bob.bytes(Method::DELETE, &format!("{path}/icon"), b"").await.0, 403);
    }

    let (status, me) = ann.bytes(Method::PUT, &format!("{path}/icon"), PNG).await;
    assert_eq!(status, 200);
    assert!(me["workspaces"][0]["icon"].as_str().unwrap().starts_with("/workspaces/"));
    assert_eq!(ann.json(Method::PATCH, &path, details("Team", "team")).await.1["workspaces"][0]["name"], "Team");

    ann.json(Method::POST, "/api/v1/workspaces", details("Two", "two")).await;
    let (status, me) = ann.json(Method::PUT, "/api/v1/me/current-workspace", json!({ "id": one["id"] })).await;
    assert_eq!((status, &me["current_workspace"]), (200, &one["id"]));

    let (status, problem) = ann.json(Method::DELETE, &path, json!({ "confirm": "team" })).await;
    assert_eq!((status, &problem["message"]), (422, &json!("The name did not match, nothing was deleted.")));
    let (status, me) = ann.json(Method::DELETE, &path, json!({ "confirm": "Team" })).await;
    assert_eq!((status, me["workspaces"].as_array().unwrap().len()), (200, 1));
}

#[actix_web::test]
async fn storage_is_for_instance_admins_and_keeps_its_secret() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    memory.data().settings.insert(SECRET.into(), "hunter2".into());
    let files =
        Data::new(Storage::start(memory.as_ref()).await.unwrap_or_else(|_| panic!("{}", files.config().describe())));
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    const PATH: &str = "/api/v1/admin/storage";

    assert_eq!(bob.send(TestRequest::with_uri(PATH)).await.0, 404);
    assert_eq!(bob.json(Method::PUT, PATH, json!({ "backend": "fs" })).await.0, 404);

    ann.bytes(Method::PUT, "/api/v1/me/avatar", PNG).await;
    let (status, body) = ann.send(TestRequest::with_uri(PATH)).await;
    assert_eq!((status, &body["files"], &body["error"]), (200, &json!(1), &Value::Null));
    assert!(!body.to_string().contains("hunter2"), "the secret never leaves the server");
    let secret = body["settings"].as_array().unwrap().iter().find(|s| s["key"] == SECRET).unwrap();
    assert_eq!((&secret["value"], &secret["is_set"]), (&json!(""), &json!(true)));

    let (status, problem) = ann.json(Method::PUT, PATH, json!({ "backend": "s3" })).await;
    assert_eq!((status, &problem["message"]), (422, &json!("Bucket is required for S3.")));

    let two = dir.path().join("two");
    let (status, body) = ann.json(Method::PUT, PATH, json!({ "fs_path": two, SECRET: "" })).await;
    assert_eq!((status, &body["copied"]), (200, &json!(1)));
    assert_eq!(memory.data().settings[SECRET], "hunter2", "empty keeps the secret");
}
