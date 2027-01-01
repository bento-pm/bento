//! What people say of how a project goes (#408): who posts, who reads, and who changes it.

use bento_domain::ports::ProjectUpdateStore;
use bento_domain::{Health, ProjectUpdate, ProjectUpdateId};

use super::mcp::rpc;
use super::*;

impl Rows {
    /// The latest update gives the health, as the database has it.
    fn weigh(&mut self, project: ProjectId) {
        let latest = self.project_updates.iter().rfind(|u| u.project == project).map(|u| u.health);
        self.projects.iter_mut().filter(|(p, _)| p.id == project).for_each(|(p, _)| p.health = latest);
    }
}

#[async_trait]
impl ProjectUpdateStore for Memory {
    async fn project_updates(&self, _: WorkspaceId, project: ProjectId) -> Result<Vec<ProjectUpdate>> {
        Ok(self.data().project_updates.iter().rev().filter(|u| u.project == project).cloned().collect())
    }
    async fn project_update(&self, _: WorkspaceId, id: ProjectUpdateId) -> Result<ProjectUpdate> {
        self.data().project_updates.iter().find(|u| u.id == id).cloned().ok_or(StoreError::NotFound)
    }
    async fn post_project_update(
        &self,
        _: WorkspaceId,
        author: MemberId,
        project: ProjectId,
        how: Health,
        body: &str,
    ) -> Result<ProjectUpdateId> {
        let id = ProjectUpdateId::new();
        let created_at = Utc::now();
        let update = ProjectUpdate { id, project, author, health: how, body: body.into(), created_at, edited_at: None };
        let mut data = self.data();
        data.project_updates.push(update);
        data.weigh(project);
        Ok(id)
    }
    async fn edit_project_update(
        &self,
        _: WorkspaceId,
        _: MemberId,
        id: ProjectUpdateId,
        how: Health,
        body: &str,
    ) -> Result<()> {
        let mut data = self.data();
        let update = data.project_updates.iter_mut().find(|u| u.id == id).ok_or(StoreError::NotFound)?;
        (update.health, update.body, update.edited_at) = (how, body.into(), Some(Utc::now()));
        let project = update.project;
        data.weigh(project);
        Ok(())
    }
    async fn delete_project_update(&self, _: WorkspaceId, _: MemberId, id: ProjectUpdateId) -> Result<()> {
        let mut data = self.data();
        let at = data.project_updates.iter().position(|u| u.id == id).ok_or(StoreError::NotFound)?;
        let project = data.project_updates.remove(at).project;
        data.weigh(project);
        Ok(())
    }
}

fn update(how: &str, body: &str) -> Value {
    json!({ "health": how, "body": body })
}

#[actix_web::test]
async fn members_post_updates_and_change_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let new = json!({ "name": "Launch", "teams": [teams[0]["id"]] });
    let (_, project) = ann.json(Method::POST, &format!("{ws}/projects"), new).await;
    assert_eq!(project["health"], Value::Null, "nobody said");
    let route = format!("{ws}/projects/{}", project["id"].as_str().unwrap());
    let updates = format!("{route}/updates");
    assert_eq!(ann.json(Method::GET, &updates, Value::Null).await, (200, json!([])));

    let (status, first) = ann.json(Method::POST, &updates, update("on_track", "  All **well**.\n")).await;
    assert_eq!((status, &first["health"], &first["body"]), (200, &json!("on_track"), &json!("All **well**.")));
    assert_eq!((&first["project"], &first["edited_at"]), (&project["id"], &Value::Null));
    let (status, second) = bob.json(Method::POST, &updates, update("at_risk", "The bank is late.")).await;
    assert_eq!(status, 200, "a member who is not in the team changes projects, so posts too: {second}");
    for wrong in [
        update("fine", "x"),
        update("on_track", "  "),
        update("on_track", &"é".repeat(10_001)),
        update("on_track", "a\0b"),
        json!({ "body": "x" }),
        json!({ "health": "on_track" }),
    ] {
        assert!([400, 422].contains(&ann.json(Method::POST, &updates, wrong.clone()).await.0), "{wrong}");
    }
    let (_, all) = ann.json(Method::GET, &updates, Value::Null).await;
    assert_eq!(all, json!([second, first]), "the latest first");
    let how = async || {
        let (_, list) = ann.json(Method::GET, &format!("{ws}/projects"), Value::Null).await;
        let (_, one) = ann.json(Method::GET, &route, Value::Null).await;
        assert_eq!(list[0]["health"], one["health"]);
        one["health"].clone()
    };
    assert_eq!(how().await, "at_risk");

    let at = |update: &Value| format!("{ws}/project-updates/{}", update["id"].as_str().unwrap());
    let (status, changed) = bob.json(Method::PATCH, &at(&second), json!({ "health": "off_track" })).await;
    assert_eq!(
        (status, &changed["health"], &changed["body"]),
        (200, &json!("off_track"), &json!("The bank is late.")),
        "what is left out stays"
    );
    assert!(changed["edited_at"].is_string());
    assert_eq!(how().await, "off_track");
    assert_eq!(bob.json(Method::PATCH, &at(&second), json!({ "body": " " })).await.0, 422);
    for (other, not) in [(&first, &bob), (&second, &ann)] {
        let said = not.json(Method::PATCH, &at(other), json!({ "body": "Mine" })).await;
        assert_eq!(said, (403, json!({ "message": "Only its author can change an update." })), "an admin neither");
        assert_eq!(not.json(Method::DELETE, &at(other), Value::Null).await.0, 403);
    }
    let (status, left) = bob.json(Method::DELETE, &at(&second), Value::Null).await;
    assert_eq!((status, left), (200, json!([first])));
    assert_eq!(how().await, "on_track", "the one before is the latest again");
    assert_eq!(bob.json(Method::DELETE, &at(&second), Value::Null).await.0, 404);
}

#[actix_web::test]
async fn guests_strangers_and_keys_that_read_post_no_update() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    let (_, teams) = ann.json(Method::POST, &format!("{ws}/teams"), hidden).await;
    let mut places = Vec::new();
    for team in teams.as_array().unwrap() {
        let new = json!({ "name": "Launch", "teams": [team["id"]] });
        let (_, project) = ann.json(Method::POST, &format!("{ws}/projects"), new).await;
        let updates = format!("{ws}/projects/{}/updates", project["id"].as_str().unwrap());
        let (_, posted) = ann.json(Method::POST, &updates, update("on_track", "Secret.")).await;
        places.push((updates, format!("{ws}/project-updates/{}", posted["id"].as_str().unwrap())));
    }
    let [open, hidden] = [&places[0], &places[1]];

    // Reading, posting, changing and deleting.
    let tried = async |(updates, one): &(String, String)| {
        [
            bob.json(Method::GET, updates, Value::Null).await.0,
            bob.json(Method::POST, updates, update("at_risk", "Hi.")).await.0,
            bob.json(Method::PATCH, one, json!({ "body": "Hi." })).await.0,
            bob.json(Method::DELETE, one, Value::Null).await.0,
        ]
    };
    assert_eq!(tried(open).await, [404; 4], "another workspace");
    // Its own workspace does not open the others' updates either.
    let body = json!({ "name": "Bobs", "url_key": "bobs", "color": "red" });
    memory.data().users.iter_mut().filter(|(u, _)| u.id == bob_id).for_each(|(u, _)| u.is_admin = true);
    bob.json(Method::POST, "/api/v1/workspaces", body).await;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    assert_eq!(tried(hidden).await, [404; 4], "a private team");
    assert_eq!(tried(open).await, [200, 200, 403, 403], "someone else's");
    let role = |role: Role| {
        let mut data = memory.data();
        data.workspaces[0].1.iter_mut().filter(|(id, _)| *id == bob_id).for_each(|(_, r)| *r = role);
        data.teams.iter_mut().for_each(|t| t.3.push(MemberId(bob_id.0)));
    };
    role(Role::Guest);
    assert_eq!(tried(open).await, [200, 403, 403, 403], "a guest reads");
    // The lead posts, even as a guest.
    memory.data().projects.iter_mut().for_each(|(p, _)| p.details.lead = Some(MemberId(bob_id.0)));
    assert_eq!(tried(open).await, [200, 200, 403, 403], "the lead");

    let made =
        ann.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "R", "scope": "read", "days": 30 })).await.1;
    let key = made["token"].as_str().unwrap();
    assert_eq!(with_key(&app, key, TestRequest::with_uri(&open.0)).await.0, 200);
    let asked = TestRequest::with_uri(&open.0).method(Method::POST).set_json(update("on_track", "x"));
    assert_eq!(with_key(&app, key, asked).await.0, 403, "a key that only reads");
}

#[actix_web::test]
async fn an_assistant_reads_and_posts_updates() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let new = json!({ "name": "Launch", "teams": [teams[0]["id"]] });
    let (_, project) = ann.json(Method::POST, &format!("{ws}/projects"), new).await;
    let key = async |scope: &str| {
        let made = ann.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "MCP", "scope": scope })).await;
        made.1["token"].as_str().unwrap().to_owned()
    };
    let (read, write) = (key("read").await, key("write").await);
    let call = async |token: &str, name: &str, args: Value| {
        let said = with_key(&app, token, rpc("tools/call", json!({ "name": name, "arguments": args }))).await.1;
        said["result"].clone()
    };
    let post = json!({ "project": project["id"], "health": "at_risk", "body": "Late." });
    assert_eq!(call(&read, "save_project_update", post.clone()).await["isError"], true, "a key that only reads");
    let posted = call(&write, "save_project_update", post).await;
    assert_eq!(posted["isError"], false, "{posted}");
    let id = posted["structuredContent"]["id"].clone();
    let change = json!({ "update": id, "body": "Late by a week." });
    assert_eq!(call(&write, "save_project_update", change).await["structuredContent"]["health"], "at_risk");
    for wrong in [
        json!({ "body": "x" }),
        json!({ "project": project["id"], "update": id, "body": "x" }),
        json!({ "project": project["id"], "body": "No health" }),
        json!({ "project": project["id"], "health": "on_track", "body": "" }),
    ] {
        assert_eq!(call(&write, "save_project_update", wrong.clone()).await["isError"], true, "{wrong}");
    }
    let list = call(&read, "list_project_updates", json!({ "project": project["id"] })).await;
    assert_eq!(list["structuredContent"]["updates"][0]["body"], "Late by a week.");
    assert!(list["content"][0]["text"].as_str().unwrap().contains("At risk: Late by a week."), "{list}");
    assert_eq!(list["structuredContent"]["updates"].as_array().unwrap().len(), 1);
    let read = call(&read, "get_project", json!({ "project": project["id"] })).await;
    assert!(read["content"][0]["text"].as_str().unwrap().starts_with("Launch, Backlog, at risk, 0% done"), "{read}");
}
