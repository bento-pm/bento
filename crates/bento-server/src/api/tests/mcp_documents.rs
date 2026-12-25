//! Descriptions as Markdown over `/mcp`: merged with what people type live.

use super::mcp::rpc;
use super::*;

#[actix_web::test]
async fn a_description_is_read_and_merged_with_what_is_typed_live() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    {
        let mut data = memory.data();
        let bob = data.users[1].0.id;
        data.workspaces[0].1.push((bob, Role::Member));
    }
    // ann's team, which bob sees and is not in.
    let ops = json!({ "key": "OPS", "name": "Ops", "private": false });
    assert_eq!(ann.json(Method::POST, &format!("{ws}/teams"), ops).await.0, 200);
    let (_, teams) =
        bob.json(Method::POST, &format!("{ws}/teams"), json!({ "key": "ENG", "name": "Eng", "private": false })).await;
    let id_of = |key: &str| teams.as_array().unwrap().iter().find(|t| t["key"] == key).unwrap()["id"].clone();
    let (eng, ops) = (id_of("ENG"), id_of("OPS"));
    let issue = async |who: &Client<'_, _>, team: &Value, body: Value| {
        let (status, made) =
            who.json(Method::POST, &format!("{ws}/teams/{}/issues", team.as_str().unwrap()), body).await;
        assert_eq!(status, 200, "{made}");
        made["id"].as_str().unwrap().to_owned()
    };
    issue(&bob, &eng, json!({ "title": "Plan", "description": "Plan\n\nShip it.\n" })).await;
    let typed = issue(&bob, &eng, json!({ "title": "Typed" })).await;
    let theirs = issue(&ann, &ops, json!({ "title": "Theirs", "description": "Ops." })).await;
    let key = async |scope: &str| {
        let made = bob.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "MCP", "scope": scope })).await;
        made.1["token"].as_str().unwrap().to_owned()
    };
    let (read, write) = (key("read").await, key("write").await);
    let call = async |token: &str, name: &str, args: Value| {
        let said = with_key(&app, token, rpc("tools/call", json!({ "name": name, "arguments": args }))).await.1;
        said["result"].clone()
    };
    let rest = async |name: &str| with_key(&app, &read, TestRequest::with_uri(&format!("{ws}/issues/{name}"))).await.1;

    let got = call(&read, "get_document", json!({ "document": "ENG-1" })).await;
    let plan = json!({ "document": "ENG-1", "markdown": "Plan\n\nShip it.\n", "version": 7 });
    assert_eq!(got["structuredContent"], plan, "{got}");
    assert_eq!(got["content"][0]["text"], "ENG-1, version 7:\nPlan\n\nShip it.\n");
    let read_theirs = call(&read, "get_document", json!({ "document": theirs })).await;
    assert_eq!(read_theirs["structuredContent"]["markdown"], "Ops.", "{read_theirs}");

    let edit = json!({ "document": "ENG-1", "markdown": "Plan\n\nShip it now.\n", "version": 7 });
    let refused = call(&read, "edit_document", edit.clone()).await;
    assert_eq!(
        (&refused["isError"], &refused["content"][0]["text"]),
        (&json!(true), &json!("This API key only reads."))
    );
    let edited = call(&write, "edit_document", edit).await;
    assert_eq!(edited["isError"], false, "{edited}");
    assert_eq!(rest("ENG-1").await["description"], "Plan\n\nShip it now.\n");

    // bob types live while an agent rewrites the first paragraph from the version it read.
    let live = format!("{ws}/live");
    let client = Document::default();
    let send = async |update: Vec<u8>| {
        let asked = [
            LiveRequest::Open { issue: typed.clone(), has: None },
            LiveRequest::Edit { issue: typed.clone(), update: Bytes(update) },
        ];
        assert_eq!(connect(&bob, &live, None, &frames(&asked)).await.0, 101);
    };
    send(client.set_markdown("Plan\n\nShip it.\n")).await;
    let seen = call(&read, "get_document", json!({ "document": typed })).await["structuredContent"].clone();
    assert_eq!((&seen["document"], &seen["version"]), (&json!("ENG-2"), &json!(8)));
    send(client.set_markdown("Plan\n\nShip it on Monday.\n")).await;
    let edit = json!({ "document": "ENG-2", "markdown": "Plan B\n\nShip it.\n", "version": seen["version"] });
    let edited = call(&write, "edit_document", edit).await;
    let merged = "Plan B\n\nShip it on Monday.\n";
    assert_eq!(edited["structuredContent"]["markdown"], merged, "{edited}");
    assert_eq!(rest("ENG-2").await["description"], merged);
    // What the live connections get: the update after theirs.
    for update in memory.data().typed(IssueId(typed.parse().unwrap())) {
        client.apply(&update).unwrap();
    }
    assert_eq!(client.markdown(), merged);

    // Only the team writes, and not in the trash.
    let edit = json!({ "document": theirs, "markdown": "Mine.", "version": 7 });
    let refused = call(&write, "edit_document", edit).await;
    assert_eq!(refused["content"][0]["text"], "Only the members of this team can do this.");
    assert_eq!(rest(&theirs).await["description"], "Ops.");
    assert_eq!(bob.send(TestRequest::delete().uri(&format!("{ws}/issues/ENG-1"))).await.0, 200);
    let edit = json!({ "document": "ENG-1", "markdown": "Gone.", "version": 7 });
    assert_eq!(call(&write, "edit_document", edit).await["content"][0]["text"], "Not found.");
    let project = json!({ "name": "Launch", "teams": [eng], "description": "Goals." });
    let (_, project) = bob.json(Method::POST, &format!("{ws}/projects"), project).await;
    let name = format!("project:{}", project["id"].as_str().unwrap());
    let got = call(&read, "get_document", json!({ "document": name })).await["structuredContent"].clone();
    assert_eq!(got, json!({ "document": name, "markdown": "Goals.", "version": 0 }));
    let nowhere = call(&read, "get_document", json!({ "document": "project:nope" })).await;
    assert_eq!(nowhere["content"][0]["text"], "Not found.");

    // An initiative's description and a doc's text, the same way; a new doc of a project.
    let (_, goal) =
        bob.json(Method::POST, &format!("{ws}/initiatives"), json!({ "name": "V1", "description": "Why." })).await;
    let name = format!("initiative:{}", goal["id"].as_str().unwrap());
    let got = call(&read, "get_document", json!({ "document": name })).await["structuredContent"].clone();
    assert_eq!(got["markdown"], "Why.", "{got}");
    let edit = json!({ "document": name, "markdown": "Why not.", "version": got["version"] });
    assert_eq!(call(&write, "edit_document", edit).await["structuredContent"]["markdown"], "Why not.");
    let new = json!({ "title": "Spec", "markdown": "Rules.", "project": project["id"] });
    assert_eq!(call(&read, "create_doc", new.clone()).await["content"][0]["text"], "This API key only reads.");
    let made = call(&write, "create_doc", new).await["structuredContent"].clone();
    let doc = made["document"].as_str().unwrap().to_owned();
    assert!(doc.starts_with("doc:") && made["markdown"] == "Rules.", "{made}");
    let edit = json!({ "document": doc, "markdown": "New rules.", "version": made["version"] });
    assert_eq!(call(&write, "edit_document", edit).await["structuredContent"]["markdown"], "New rules.");
    let id = doc.trim_start_matches("doc:");
    let (_, rest_doc) = bob.json(Method::GET, &format!("{ws}/docs/{id}"), Value::Null).await;
    assert_eq!((&rest_doc["content"], &rest_doc["project"]), (&json!("New rules."), &project["id"]));
}
