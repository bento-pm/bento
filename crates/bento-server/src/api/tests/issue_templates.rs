//! Templates of issues (#405): who reads and changes them, and the issues made from them.

use bento_domain::ports::IssueTemplateStore;
use bento_domain::{IssueTemplate, IssueTemplateId, NamedTemplate};

use super::*;

/// What a template may hold is tested with the database.
#[async_trait]
impl IssueTemplateStore for Memory {
    async fn issue_templates(&self, workspace: WorkspaceId, teams: &[TeamId]) -> Result<Vec<NamedTemplate>> {
        let data = self.data();
        let seen = |saved: &NamedTemplate| saved.team.is_none_or(|team| teams.contains(&team));
        let theirs = data.templates.iter().filter(|(ws, saved)| *ws == workspace && seen(saved));
        let named = theirs.map(|(_, saved)| NamedTemplate {
            default_for: saved.default_for.iter().filter(|team| teams.contains(team)).copied().collect(),
            ..saved.clone()
        });
        Ok(named.collect())
    }
    async fn create_issue_template(
        &self,
        workspace: WorkspaceId,
        _: MemberId,
        team: Option<TeamId>,
        name: &str,
        template: &IssueTemplate,
    ) -> Result<IssueTemplateId> {
        let id = IssueTemplateId::new();
        let (name, template) = (name.to_owned(), template.clone());
        self.data().templates.push((workspace, NamedTemplate { id, team, name, template, default_for: Vec::new() }));
        Ok(id)
    }
    async fn change_issue_template(
        &self,
        _: WorkspaceId,
        _: MemberId,
        id: IssueTemplateId,
        name: &str,
        template: &IssueTemplate,
    ) -> Result<()> {
        let mut data = self.data();
        let (_, saved) = data.templates.iter_mut().find(|(_, t)| t.id == id).ok_or(StoreError::NotFound)?;
        (saved.name, saved.template) = (name.to_owned(), template.clone());
        Ok(())
    }
    async fn delete_issue_template(&self, _: WorkspaceId, _: MemberId, id: IssueTemplateId) -> Result<()> {
        self.data().templates.retain(|(_, saved)| saved.id != id);
        Ok(())
    }
    async fn set_default_template(
        &self,
        _: WorkspaceId,
        _: MemberId,
        team: TeamId,
        template: Option<IssueTemplateId>,
    ) -> Result<()> {
        let mut data = self.data();
        let fits = |saved: &NamedTemplate| Some(saved.id) == template && saved.team.is_none_or(|of| of == team);
        if template.is_some() && !data.templates.iter().any(|(_, saved)| fits(saved)) {
            return Err(StoreError::Invalid("template".into()));
        }
        for (_, saved) in &mut data.templates {
            saved.default_for.retain(|of| *of != team);
            if Some(saved.id) == template {
                saved.default_for.push(team);
            }
        }
        Ok(())
    }
}

/// The workspace of Ann, who owns it and is in its first team `COR`, which Bob is in too, but not in the private `HID`.
/// Returns the path of the workspace and the two teams.
async fn core<S, B>(memory: &Memory, ann: &Client<'_, S>, role: Role) -> (String, String, String)
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let id = me["current_workspace"].as_str().unwrap().to_owned();
    let ws = format!("/api/v1/workspaces/{id}");
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    assert_eq!(ann.json(Method::POST, &format!("{ws}/teams"), hidden).await.0, 200);
    let mut data = memory.data();
    let hidden = data.teams.last().unwrap().1.to_string();
    let bob = data.users[1].0.id;
    data.workspaces.iter_mut().find(|w| w.0.id.to_string() == id).unwrap().1.push((bob, role));
    data.teams.iter_mut().find(|t| t.1.to_string() == team).unwrap().3.push(MemberId(bob.0));
    drop(data);
    (ws, team, hidden)
}

fn id_of(made: &Value) -> String {
    made["id"].as_str().unwrap().to_owned()
}

#[actix_web::test]
async fn a_member_manages_those_of_their_team_and_an_admin_those_of_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let (ann, bob) = (sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await);
    let (ws, team, hidden) = core(&memory, &ann, Role::Member).await;
    let path = format!("{ws}/issue-templates");
    let new = |team: Option<&str>| json!({ "name": " Bug ", "team": team, "template": { "title": "Bug:" } });

    let (status, made) = bob.json(Method::POST, &path, new(Some(&team))).await;
    assert_eq!(
        (status, &made["name"], &made["team"], &made["default_for"]),
        (200, &json!("Bug"), &json!(team), &json!([]))
    );
    assert_eq!(bob.json(Method::POST, &path, new(None)).await.0, 403, "the admins manage the shared ones");
    assert_eq!(bob.json(Method::POST, &path, new(Some(&hidden))).await.0, 404, "a team they do not see");
    assert_eq!(bob.json(Method::POST, &path, new(Some("nope"))).await.0, 404);
    let (status, shared) = ann.json(Method::POST, &path, new(None)).await;
    assert_eq!((status, &shared["team"]), (200, &Value::Null));
    let secret = ann.json(Method::POST, &path, new(Some(&hidden))).await.1;
    for bad in [
        json!({ "name": " ", "template": { "title": "T" } }),
        json!({ "name": "N", "template": { "title": " " } }),
        json!({ "name": "N", "template": { "title": "T", "assignee": "nope" } }),
        json!({ "name": "N", "template": { "title": "T", "labels": ["nope"] } }),
        json!({ "name": "N", "template": { "title": "T", "criteria": [" "] } }),
    ] {
        assert_eq!(ann.json(Method::POST, &path, bad.clone()).await.0, 422, "{bad}");
    }

    // Each sees the shared ones, and those of the teams they see.
    let ids = |list: Value| list.as_array().unwrap().iter().map(id_of).collect::<Vec<_>>();
    let list = bob.send(TestRequest::with_uri(&path)).await.1;
    assert_eq!(ids(list), [id_of(&made), id_of(&shared)]);
    assert_eq!(ann.send(TestRequest::with_uri(&path)).await.1.as_array().unwrap().len(), 3);

    let one = |saved: &Value| format!("{path}/{}", id_of(saved));
    let (status, changed) = bob.json(Method::PATCH, &one(&made), json!({ "name": "Crash" })).await;
    assert_eq!((status, &changed["name"], &changed["template"]["title"]), (200, &json!("Crash"), &json!("Bug:")));
    for (saved, refused) in [(&shared, 403), (&secret, 404)] {
        assert_eq!(bob.json(Method::PATCH, &one(saved), json!({ "name": "Mine" })).await.0, refused);
        assert_eq!(bob.send(TestRequest::delete().uri(&one(saved))).await.0, refused);
    }

    // What a team starts from: one of its own or a shared one, chosen by its members.
    let default = |team: &str| format!("{ws}/teams/{team}/default-template");
    let (status, list) = bob.json(Method::PUT, &default(&team), json!({ "template": shared["id"] })).await;
    assert_eq!((status, &list[1]["default_for"]), (200, &json!([team])));
    assert_eq!(bob.json(Method::PUT, &default(&hidden), json!({ "template": null })).await.0, 404);
    ann.json(Method::PUT, &default(&hidden), json!({ "template": shared["id"] })).await;
    let list = bob.send(TestRequest::with_uri(&path)).await.1;
    assert_eq!(list[1]["default_for"], json!([team]), "nothing of a team they do not see");
    for other in [&secret["id"], &json!("nope")] {
        assert_eq!(ann.json(Method::PUT, &default(&team), json!({ "template": other })).await.0, 422);
    }
    let (_, list) = bob.json(Method::PUT, &default(&team), json!({ "template": null })).await;
    assert_eq!(list[1]["default_for"], json!([]));

    // A key that reads reads.
    let key = ann.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "CI", "scope": "read" })).await.1;
    let key = key["token"].as_str().unwrap();
    assert_eq!(with_key(&app, key, TestRequest::with_uri(&path)).await.0, 200);
    assert_eq!(with_key(&app, key, TestRequest::delete().uri(&one(&made))).await.0, 403);

    let (status, left) = bob.send(TestRequest::delete().uri(&one(&made))).await;
    assert_eq!((status, ids(left)), (200, vec![id_of(&shared)]));
    assert_eq!(bob.send(TestRequest::delete().uri(&one(&made))).await.0, 404);

    // Out of the workspace, nothing of it.
    let out = memory.data().users[1].0.id;
    memory.data().workspaces.iter_mut().for_each(|w| w.1.retain(|(user, _)| *user != out));
    assert_eq!(bob.send(TestRequest::with_uri(&path)).await.0, 404);
}

#[actix_web::test]
async fn a_guest_reads_them_and_a_member_outside_the_team_does_not_change_them() {
    let dir = tempfile::tempdir().unwrap();
    for role in [Role::Guest, Role::Member] {
        let (memory, stores, files) = fixture(dir.path()).await;
        let app = app!(stores, files);
        let (ann, bob) = (sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await);
        let (ws, team, _) = core(&memory, &ann, role).await;
        if role == Role::Member {
            memory.data().teams[0].3.pop();
        }
        let path = format!("{ws}/issue-templates");
        let new = json!({ "name": "Bug", "team": team, "template": { "title": "Bug:" } });
        let made = ann.json(Method::POST, &path, new.clone()).await.1;
        let one = format!("{path}/{}", id_of(&made));
        assert_eq!(bob.send(TestRequest::with_uri(&path)).await.1, json!([made]), "{role:?}");
        assert_eq!(bob.json(Method::POST, &path, new).await.0, 403, "{role:?}");
        assert_eq!(bob.json(Method::PATCH, &one, json!({ "name": "Mine" })).await.0, 403, "{role:?}");
        assert_eq!(bob.send(TestRequest::delete().uri(&one)).await.0, 403, "{role:?}");
        let default = format!("{ws}/teams/{team}/default-template");
        assert_eq!(bob.json(Method::PUT, &default, json!({ "template": made["id"] })).await.0, 403, "{role:?}");
    }
}

#[actix_web::test]
async fn an_issue_is_created_from_a_template() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let (ann, bob) = (sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await);
    let (ws, team, hidden) = core(&memory, &ann, Role::Member).await;
    let bob_id = memory.data().users[1].0.id.to_string();
    let label = ann.json(Method::POST, &format!("{ws}/labels"), json!({ "name": "Crash", "color": "#eb5757" })).await.1;
    let label = id_of(&label);
    let path = format!("{ws}/issue-templates");
    let template = json!({
        "title": "Bug: ", "description": "## Steps", "priority": "high", "assignee": bob_id, "labels": [label],
        "criteria": ["It is fixed"],
    });
    let save = async |team: Option<&str>| {
        let (status, made) =
            ann.json(Method::POST, &path, json!({ "name": "Bug", "team": team, "template": template })).await;
        assert_eq!(status, 200, "{made}");
        id_of(&made)
    };
    let (own, shared, secret) = (save(Some(&team)).await, save(None).await, save(Some(&hidden)).await);
    let issues = format!("{ws}/teams/{team}/issues");
    let create = async |body: Value| ann.json(Method::POST, &issues, body).await;

    // Nothing but the template: all of it.
    for from in [&own, &shared] {
        let (status, made) = create(json!({ "template": from })).await;
        assert_eq!((status, &made["title"], &made["priority"]), (200, &json!("Bug:"), &json!("high")), "{made}");
        assert_eq!((&made["assignee"], &made["labels"]), (&json!(bob_id), &json!([label])));
        let of = format!("{ws}/issues/{}", made["identifier"].as_str().unwrap());
        assert_eq!(ann.send(TestRequest::with_uri(&of)).await.1["description"], "## Steps");
        let criteria = ann.send(TestRequest::with_uri(&format!("{of}/criteria"))).await.1;
        assert_eq!(criteria[0]["text"], "It is fixed");
    }
    // What the request says stays.
    let ann_id = memory.data().users[0].0.id.to_string();
    let (_, made) = create(json!({
        "title": "It crashes", "template": own, "priority": "low", "assignee": ann_id, "description": "Alone",
    }))
    .await;
    assert_eq!((&made["title"], &made["priority"]), (&json!("It crashes"), &json!("low")));
    assert_eq!((&made["assignee"], &made["labels"]), (&json!(ann_id), &json!([label])));

    // No title anywhere, no such template, or one of another team.
    assert_eq!(create(json!({})).await.0, 422);
    for from in [secret.as_str(), "nope", "0199a298-e62e-7b76-8fa3-bec16c03325a"] {
        let (status, said) = create(json!({ "title": "T", "template": from })).await;
        assert!(status == 422 && said["message"].as_str().unwrap().contains("template"), "{said}");
    }
    let (status, _) = bob.json(Method::POST, &issues, json!({ "template": secret })).await;
    assert_eq!(status, 422, "the same as one that does not exist");

    // A shared one names Bob, who is not in the other team: nobody.
    let (status, made) =
        ann.json(Method::POST, &format!("{ws}/teams/{hidden}/issues"), json!({ "template": shared })).await;
    assert_eq!((status, &made["assignee"]), (200, &Value::Null), "{made}");

    // With a key too.
    let key = ann.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "CI", "scope": "write" })).await.1;
    let sent = TestRequest::post().uri(&issues).set_json(json!({ "template": own }));
    let (status, made) = with_key(&app, key["token"].as_str().unwrap(), sent).await;
    assert_eq!((status, &made["title"]), (200, &json!("Bug:")));

    // Someone outside a team with triage files a request from its template: it assigns nobody.
    let id = memory.data().teams[0].1;
    memory.data().teams[0].3.retain(|member| member.to_string() != bob_id);
    memory.data().flows.insert(id, bento_domain::TeamFlow { triage: true, ..Default::default() });
    let ann_member = MemberId(memory.data().users[0].0.id.0);
    memory.data().templates[0].1.template.assignee = Some(ann_member);
    let (status, made) = bob.json(Method::POST, &issues, json!({ "template": own })).await;
    assert_eq!((status, &made["title"], &made["assignee"]), (200, &json!("Bug:"), &Value::Null), "{made}");
}
