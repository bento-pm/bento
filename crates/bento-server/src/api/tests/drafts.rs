//! What the model writes for a person, and above all what it may read.

use super::*;
use crate::api::drafts::material;

#[actix_web::test]
async fn a_model_reads_what_its_team_allows_and_who_asks_sees() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let new = |key: &str, private: bool| json!({ "key": key, "name": key, "private": private });
    ann.json(Method::POST, &format!("{ws}/teams"), new("HID", true)).await;
    let (_, teams) = ann.json(Method::POST, &format!("{ws}/teams"), new("OFF", false)).await;
    let team = |key: &str| {
        let found = teams.as_array().unwrap().iter().find(|team| team["key"] == json!(key));
        found.unwrap()["id"].as_str().unwrap().to_owned()
    };
    let ids = [team("COR"), team("HID"), team("OFF")];
    let project = json!({ "name": "Launch", "teams": ids });
    let (_, project) = ann.json(Method::POST, &format!("{ws}/projects"), project).await;
    let mut names = Vec::new();
    for (id, title) in ids.iter().zip(["Open one", "Private one", "Unread one"]) {
        let issue = json!({ "title": title, "project": project["id"], "criteria": ["It works."] });
        let (_, issue) = ann.json(Method::POST, &format!("{ws}/teams/{id}/issues"), issue).await;
        names.push(issue["identifier"].as_str().unwrap().to_owned());
    }
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));

    let drafts = format!("{ws}/ai/drafts");
    let text = |team: &str| json!({ "kind": "text", "text": "Helo", "team": team });
    assert_eq!(ann.json(Method::POST, &drafts, text(&ids[0])).await.0, 409, "AI is off");
    let llm = json!({ "mode": "llm", "llm_url": "https://llm.example/v1/chat/completions", "llm_model": "small" });
    assert_eq!(ann.json(Method::PUT, &format!("{ws}/ai"), llm).await.0, 200);
    ann.json(Method::PUT, &format!("{ws}/teams/{}/flow", ids[2]), json!({ "ai": "off" })).await;

    for (who, ask, status, why) in [
        (&ann, text(&ids[2]), 409, "off for this team"),
        (&bob, text(&ids[0]), 403, "not in the team"),
        (&bob, text(&ids[1]), 404, "does not see the team"),
        (&bob, json!({ "kind": "discussion", "about": names[1] }), 404, "does not see the issue"),
        (&bob, json!({ "kind": "discussion", "about": names[0] }), 403, "not in its team"),
        (&ann, json!({ "kind": "split", "about": names[2] }), 409, "off for its team"),
        (&ann, json!({ "kind": "review", "about": names[0] }), 422, "no merge request"),
        (&ann, json!({ "kind": "project" }), 404, "of nothing"),
        (&ann, json!({ "kind": "text", "text": " " }), 422, "nothing written"),
        (&ann, json!({ "kind": "text", "text": "a".repeat(20_001) }), 422, "too long"),
        (&ann, json!({ "kind": "insights", "text": "{}", "language": "xx" }), 422, "unknown language"),
    ] {
        assert_eq!(who.json(Method::POST, &drafts, ask).await.0, status, "{why}");
    }

    // Straight to what the model would be sent.
    let ann_id = memory.credentials("ann@b.c").await.unwrap().unwrap().user;
    let workspace = stores.workspaces.of(ann_id).await.unwrap().remove(0);
    let read = async |ask: Value| {
        let ask = serde_json::from_value(ask).unwrap();
        material(&stores, &files, &workspace, &ask).await.expect("a material")
    };
    let update = read(json!({ "kind": "project", "about": project["id"], "language": "fr" })).await;
    let sent = update.about.to_string();
    assert!(sent.contains("Open one") && update.language == Some("French"), "{sent}");
    assert!(!sent.contains("Private one"), "who reads the update may not see this team");
    assert!(!sent.contains("Unread one"), "this team wants no AI");
    assert_eq!(update.about["some_issues_left_out"], json!(true));

    for n in 0..5 {
        let comment = json!({ "body": format!("{n}{}", "x".repeat(9_000)) });
        assert_eq!(ann.json(Method::POST, &format!("{ws}/issues/{}/comments", names[0]), comment).await.0, 200);
    }
    let talk = read(json!({ "kind": "discussion", "about": names[0] })).await.about;
    assert_eq!(talk["issue"]["criteria"], json!(["It works."]));
    assert_eq!(talk["discussion"]["comments"].as_array().unwrap().len(), 4, "the last that fit");
    assert_eq!(talk["discussion"]["older_comments_left_out"], json!(1));
    assert!(talk["discussion"]["comments"][3]["text"].as_str().unwrap().starts_with('4'), "in order");

    let hunks = format!("diff --git a/a.rs b/a.rs\n@@ -1 +1 @@\n-old\n+{}\n", "é".repeat(7_000));
    let path = format!("{ws}/issues/{}/attachments?name=1a2b3c4.diff", names[0]);
    let (_, kept) = ann.bytes(Method::POST, &path, hunks.as_bytes()).await;
    let link = json!({ "kind": "merge_request", "url": "https://g.example/pr/1", "state": "open", "head": "1a2b3c4",
        "attachment": kept["id"] });
    assert_eq!(ann.json(Method::PUT, &format!("{ws}/issues/{}/external_links", names[0]), link).await.0, 200);
    let review = read(json!({ "kind": "review", "about": names[0] })).await.about;
    let file = &review["merge_request"]["files"][0];
    assert_eq!((&file["path"], &file["code_cut"]), (&json!("a.rs"), &json!(true)));
    assert!(file["code"].as_str().unwrap().contains("+é"));
}
