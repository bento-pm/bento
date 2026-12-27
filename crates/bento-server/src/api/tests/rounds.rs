//! An agent launched with instructions, on from an earlier session (#305).

use super::mcp::rpc;
use super::*;

#[actix_web::test]
async fn a_runner_gets_what_to_do_and_where_to_go_on_from() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let ws = format!("/api/v1/workspaces/{}", made["current_workspace"].as_str().unwrap());
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let mut runs = Vec::new();
    for title in ["Save", "Other"] {
        let issue = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": title })).await.1;
        runs.push(format!("{ws}/issues/{}/agent-sessions", issue["identifier"].as_str().unwrap()));
    }
    let made = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "headless" })).await.1;
    let (agent, token) = (made["agent"]["id"].as_str().unwrap(), made["token"].as_str().unwrap());
    let take = async || {
        let claim = TestRequest::post().uri(&format!("{ws}/agent-sessions/claim")).set_json(json!({ "name": "box" }));
        with_key(&app, token, claim).await.1
    };

    assert_eq!(ann.json(Method::POST, &runs[0], json!({ "agent": agent })).await.0, 200);
    let first = take().await;
    assert_eq!((&first["follows"], &first["session"]["instructions"]), (&Value::Null, &Value::Null));
    let id = first["session"]["id"].as_str().unwrap();
    let end = json!({ "status": "succeeded", "summary": "Saved", "branch": "fix/save",
        "pull_request": "https://g.example/pr/1" });
    let uri = format!("{ws}/agent-sessions/{id}/finish?claim={}", first["claim"].as_str().unwrap());
    assert_eq!(with_key(&app, token, TestRequest::post().uri(&uri).set_json(end)).await.0, 200);

    let order = json!({ "agent": agent, "instructions": " Handle the empty case ", "follows": id });
    let with = |field: &str, value: Value| {
        let mut order = order.clone();
        order[field] = value;
        order
    };
    assert_eq!(ann.json(Method::POST, &runs[1], order.clone()).await.0, 422, "another issue's session");
    for bad in [
        with("follows", json!("nope")),
        with("instructions", json!("a".repeat(16 * 1024 + 1))),
        with("branch", json!("--upload-pack=x")),
        with("branch", json!("a b")),
    ] {
        assert_eq!(ann.json(Method::POST, &runs[0], bad).await.0, 422);
    }
    assert_eq!(ann.json(Method::POST, &runs[0], order).await.0, 200);
    let second = take().await;
    let session = &second["session"];
    assert_eq!(
        (&session["instructions"], &session["from_branch"]),
        (&json!("Handle the empty case"), &json!("fix/save"))
    );
    assert_eq!(
        second["follows"],
        json!({ "id": id, "summary": "Saved", "branch": "fix/save", "pull_request": "https://g.example/pr/1" })
    );
    let args = json!({ "session": session["id"], "claim": second["claim"] });
    let call = rpc("tools/call", json!({ "name": "get_session", "arguments": args }));
    let got = with_key(&app, token, call).await.1["result"].clone();
    assert_eq!(got["structuredContent"]["follows"], second["follows"]);
    let text = got["content"][0]["text"].as_str().unwrap();
    for part in ["Handle the empty case", "branch fix/save", "https://g.example/pr/1", "Saved"] {
        assert!(text.contains(part), "{part} in {text}");
    }
}
