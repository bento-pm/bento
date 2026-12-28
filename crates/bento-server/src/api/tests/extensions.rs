//! The extensions an admin adds (#284). Their manifests are served by the test.

use bento_domain::{Extension, ExtensionId, Manifest};

use super::*;
use crate::api::oauth::SERVED;

/// Enough for the routes. The rules of the store are tested with the database.
#[async_trait]
impl ExtensionStore for Memory {
    async fn extensions(&self, workspace: WorkspaceId) -> Result<Vec<Extension>> {
        Ok(self.data().extensions.iter().filter(|e| e.workspace == workspace).cloned().collect())
    }
    async fn add_extension(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        manifest: &Manifest,
        approved: Scopes,
    ) -> Result<ExtensionId> {
        let mut data = self.data();
        if data.extensions.iter().any(|e| e.workspace == workspace && e.manifest.client_id == manifest.client_id) {
            return Err(StoreError::Conflict("extensions".into()));
        }
        let (id, read_at) = (ExtensionId::new(), DateTime::UNIX_EPOCH);
        data.extensions.push(Extension { id, workspace, manifest: manifest.clone(), approved, read_at, problem: None });
        Ok(id)
    }
    async fn reread_extension(
        &self,
        _: WorkspaceId,
        _: Option<MemberId>,
        id: ExtensionId,
        read: std::result::Result<&Manifest, &str>,
    ) -> Result<()> {
        let mut data = self.data();
        let found = data.extensions.iter_mut().find(|e| e.id == id).ok_or(StoreError::NotFound)?;
        match read {
            Ok(new) => {
                (found.approved, found.problem) = (found.approved.both(new.scopes), None);
                found.manifest = new.clone();
            }
            Err(why) => found.problem = Some(why.into()),
        }
        Ok(())
    }
    async fn approve_scopes(&self, _: WorkspaceId, _: MemberId, id: ExtensionId, scopes: Scopes) -> Result<()> {
        let mut data = self.data();
        let found = data.extensions.iter_mut().find(|e| e.id == id).ok_or(StoreError::NotFound)?;
        let mut names = found.approved.names();
        names.extend(scopes.both(found.manifest.scopes).names());
        found.approved = Scopes::of(&names);
        Ok(())
    }
    async fn remove_extension(&self, _: WorkspaceId, _: MemberId, id: ExtensionId) -> Result<()> {
        let mut data = self.data();
        let at = data.extensions.iter().position(|e| e.id == id).ok_or(StoreError::NotFound)?;
        data.extensions.remove(at);
        Ok(())
    }
    async fn extensions_to_read(&self, _: i64) -> Result<Vec<Extension>> {
        Ok(self.data().extensions.clone())
    }
}

const SHELL: &str = "http://localhost:8080/shell/.well-known/bento-extension.json";

fn serve(version: &str, scope: &str) {
    let doc = json!({
        "client_id": SHELL, "client_name": "Shell", "redirect_uris": ["https://shell.example/cb"], "scope": scope,
        "bento": { "version": version, "api": "1", "actions": [{
            "on": "agent_session", "label": { "en": "Open" }, "url": "http://localhost:8080/shell/?s={session.id}",
        }] },
    });
    SERVED.with_borrow_mut(|served| served.insert(SHELL.into(), serde_json::to_vec(&doc).unwrap()));
}

#[actix_web::test]
async fn an_admin_adds_an_extension_and_nobody_gives_it_more_than_is_approved() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores.clone(), files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let id = ann.json(Method::POST, "/api/v1/workspaces", body).await.1["current_workspace"].clone();
    let at = format!("/api/v1/workspaces/{}/extensions", id.as_str().unwrap());

    // Looked at first: nothing is kept.
    serve("1.0.0", "sessions");
    let typed = json!({ "url": "http://localhost:8080/shell/" });
    assert_eq!(bob.json(Method::POST, &format!("{at}/read"), typed.clone()).await.0, 403, "admins only");
    let (status, seen) = ann.json(Method::POST, &format!("{at}/read"), typed.clone()).await;
    assert_eq!((status, &seen["scopes"], &seen["url"]), (200, &json!(["sessions"]), &json!(SHELL)), "{seen}");
    assert_eq!(ann.json(Method::GET, &at, Value::Null).await.1, json!([]));
    assert_eq!(ann.json(Method::POST, &format!("{at}/read"), json!({ "url": "http://10.0.0.1/x" })).await.0, 422);

    // It asks for more by the time it is added: only what was seen is approved.
    serve("1.1.0", "sessions write");
    let add = json!({ "url": "http://localhost:8080/shell/", "scopes": ["sessions"] });
    assert_eq!(bob.json(Method::POST, &at, add.clone()).await.0, 403);
    let (status, list) = ann.json(Method::POST, &at, add.clone()).await;
    assert_eq!((status, &list[0]["waiting"]), (200, &json!(["read", "write"])), "{list}");
    assert_eq!(ann.json(Method::POST, &at, add).await.0, 409);
    let its = format!("{at}/{}", list[0]["id"].as_str().unwrap());

    // What a person allows is cut down to it.
    let allow = async |scope: &str, consent: Value| {
        let query = format!(
            "response_type=code&client_id={SHELL}&redirect_uri=https://shell.example/cb&code_challenge={}\
             &code_challenge_method=S256&scope={scope}&resource=http://localhost:8080/mcp",
            "a".repeat(43)
        );
        let request = TestRequest::with_uri(&format!("/oauth/authorize?{query}")).cookie_0_18(ann.cookie.clone());
        let request = request.to_request();
        let to = app.call(request).await.unwrap().headers().get("Location").unwrap().to_str().unwrap().to_owned();
        let token = to.strip_prefix("/oauth/consent?request=").unwrap();
        ann.json(Method::POST, &format!("/api/v1/oauth/requests/{token}/allow"), consent).await
    };
    let both = json!({ "workspace": id, "scope": "write", "sessions": true });
    assert_eq!(allow("write%20sessions", both.clone()).await.0, 200);
    let given = || memory.data().oauth_requests.last().unwrap().2.clone().unwrap().1.scopes.names();
    assert_eq!(given(), ["sessions"]);
    let (status, why) = allow("write", json!({ "workspace": id, "scope": "write" })).await;
    assert_eq!(status, 422, "{why}");
    let (status, list) = ann.json(Method::POST, &format!("{its}/scopes"), json!({ "scopes": ["write"] })).await;
    assert_eq!((status, &list[0]["waiting"]), (200, &json!([])), "{list}");
    assert_eq!(allow("write%20sessions", both).await.0, 200);
    assert_eq!(given(), ["read", "write", "sessions"]);

    // Read each day: an older version is not taken, unless an admin asks.
    serve("1.0.9", "sessions");
    let daily = memory.data().extensions[0].clone();
    crate::api::extensions::reread(&stores, &daily, None).await.unwrap();
    let list = ann.json(Method::GET, &at, Value::Null).await.1;
    assert_eq!(list[0]["manifest"]["version"], "1.1.0");
    assert!(list[0]["problem"].as_str().unwrap().contains("older"), "{list}");
    let (status, list) = ann.json(Method::POST, &format!("{its}/refresh"), Value::Null).await;
    assert_eq!((status, &list[0]["manifest"]["version"]), (200, &json!("1.0.9")), "{list}");
    assert_eq!((&list[0]["problem"], &list[0]["waiting"]), (&Value::Null, &json!([])));

    for (method, path) in [
        (Method::GET, at.clone()),
        (Method::POST, format!("{its}/refresh")),
        (Method::POST, format!("{its}/scopes")),
        (Method::DELETE, its.clone()),
    ] {
        assert_eq!(bob.json(method, &path, json!({ "scopes": [] })).await.0, 403, "{path}");
    }
    assert_eq!(ann.json(Method::DELETE, &its, Value::Null).await, (200, json!([])));
    assert_eq!(ann.json(Method::DELETE, &its, Value::Null).await.0, 404);
}
