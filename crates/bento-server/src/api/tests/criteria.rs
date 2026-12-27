//! What must be true for an issue to be done: people write it, agents only read it (#302).

use super::mcp::rpc;
use super::*;

#[actix_web::test]
async fn people_write_the_criteria_and_agents_only_read_them() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let ws = format!("/api/v1/workspaces/{}", made["current_workspace"].as_str().unwrap());
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let issues = format!("{ws}/teams/{team}/issues");
    let new = json!({ "title": "Save", "criteria": [" It saves "] });
    let issue = ann.json(Method::POST, &issues, new).await.1["identifier"].as_str().unwrap().to_owned();
    let of = format!("{ws}/issues/{issue}/criteria");
    let first = ann.send(TestRequest::with_uri(&of)).await.1;
    assert_eq!(first[0]["text"], "It saves", "trimmed");

    let list = json!([{ "text": "It says so" }, { "id": first[0]["id"], "text": "It saves twice" }]);
    let (status, now) = ann.json(Method::PUT, &of, list).await;
    assert_eq!((status, &now[1]["id"]), (200, &first[0]["id"]));
    let many: Vec<_> = (0..21).map(|n| json!({ "text": n.to_string() })).collect();
    let gone = json!([{ "id": uuid::Uuid::new_v4(), "text": "A" }]);
    for bad in
        [json!([{ "text": " " }]), json!([{ "text": "a\nb" }]), json!([{ "text": "é".repeat(501) }]), json!(many), gone]
    {
        assert_eq!(ann.json(Method::PUT, &of, bad.clone()).await.0, 422, "{bad}");
    }

    let agent = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "headless" })).await.1;
    let token = agent["token"].as_str().unwrap().to_owned();
    let join = format!("{ws}/teams/{team}/members/{}", agent["agent"]["id"].as_str().unwrap());
    assert_eq!(ann.json(Method::PUT, &join, json!({})).await.0, 200);
    let sent = TestRequest::put().uri(&of).set_json(json!([]));
    assert_eq!(with_key(&app, &token, sent).await.0, 403);
    let call = async |token: &str, name: &str, args: Value| {
        let said = with_key(&app, token, rpc("tools/call", json!({ "name": name, "arguments": args }))).await.1;
        said["result"].clone()
    };
    let refused = call(&token, "update_issue", json!({ "issue": issue, "title": "Easier", "criteria": [] })).await;
    assert_eq!(refused["isError"], true);
    let read = call(&token, "get_issue", json!({ "issue": issue })).await;
    assert_eq!(read["isError"], false, "{read}");
    assert_eq!(read["structuredContent"]["criteria"], now, "neither they nor the title changed");
    assert_eq!(read["structuredContent"]["title"], "Save");
    assert!(read["content"][0]["text"].as_str().unwrap().contains("Done when:\n- It says so (id "));
    let new = json!({ "team": team, "title": "Follow-up", "criteria": ["It holds"] });
    let made = call(&token, "create_issue", new).await;
    assert_eq!(made["structuredContent"]["criteria"][0]["text"], "It holds", "an agent gives them once");

    let key = ann.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "MCP", "scope": "write" })).await.1;
    let args = json!({ "issue": issue, "criteria": [{ "text": "It is quick" }] });
    let saved = call(key["token"].as_str().unwrap(), "update_issue", args).await;
    assert_eq!(saved["structuredContent"]["criteria"][0]["text"], "It is quick", "a person's assistant may");
}
