//! The session tools of `/mcp`, against the runner protocol they map onto.

use super::*;

fn tool(name: &str, arguments: Value) -> TestRequest {
    let params = json!({ "name": name, "arguments": arguments });
    TestRequest::post()
        .uri("/mcp")
        .set_json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params }))
}

#[actix_web::test]
async fn an_agent_runs_its_session_over_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let one = made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == "one").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ws = format!("/api/v1/workspaces/{one}");
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let issue = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "Fix it" })).await.1;
    let issue = issue["identifier"].as_str().unwrap().to_owned();
    let agent = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "headless" })).await.1;
    let (agent, token) =
        (agent["agent"]["id"].as_str().unwrap().to_owned(), agent["token"].as_str().unwrap().to_owned());
    ann.json(Method::POST, &format!("{ws}/issues/{issue}/agent-sessions"), json!({ "agent": agent })).await;

    // The runner claims through REST, and hands the session and the claim to the agent.
    let claim = TestRequest::post().uri(&format!("{ws}/agent-sessions/claim")).set_json(json!({ "name": "box" }));
    let taken = with_key(&app, &token, claim).await.1;
    assert_eq!(memory.data().by_person, [false]);
    let (session, claim) = (taken["session"]["id"].as_str().unwrap(), taken["claim"].as_str().unwrap());
    let run = async |name: &str, mut args: Value| {
        args["session"] = json!(session);
        args["claim"] = json!(claim);
        with_key(&app, &token, tool(name, args)).await.1["result"].clone()
    };
    let sessions = format!("{ws}/issues/{issue}/agent-sessions");
    let on_the_issue = async || ann.send(TestRequest::with_uri(&sessions)).await.1[0].clone();

    let got = run("get_session", json!({})).await;
    assert_eq!(got["isError"], false);
    assert_eq!(
        (&got["structuredContent"]["issue"]["title"], &got["structuredContent"]["session"]["status"]),
        (&json!("Fix it"), &json!("running"))
    );
    assert!(got["content"][0]["text"].as_str().unwrap().contains("Fix it"));

    let step = run(
        "report_step",
        json!({ "steps": [{ "kind": "message", "text": "Reading" }], "usage": { "input_tokens": 7 } }),
    )
    .await;
    assert_eq!(step["isError"], false);
    assert_eq!(run("report_step", json!({ "steps": [] })).await["isError"], true, "as REST: one step at least");
    assert_eq!(on_the_issue().await["input_tokens"], 7, "the store kept the step and its usage");

    let asked = run("ask", json!({ "question": "Approve the plan?", "choices": ["Approve", "Reject"] })).await;
    assert_eq!(asked["structuredContent"]["status"], "waiting");
    let now = on_the_issue().await;
    assert_eq!((&now["status"], &now["waiting_for"]), (&json!("waiting"), &json!("Approve the plan?")));
    assert_eq!(run("get_answer", json!({})).await["structuredContent"]["answer"], Value::Null, "none yet");

    let answer = format!("{sessions}/{session}/answer");
    assert_eq!(ann.json(Method::POST, &answer, json!({ "answer": "Approve" })).await.0, 200);
    let answered = run("get_answer", json!({})).await;
    assert_eq!(
        (&answered["structuredContent"]["answer"], &answered["content"][0]["text"]),
        (&json!("Approve"), &json!("Approve"))
    );
    assert_eq!(on_the_issue().await["status"], "running", "taken up");

    let end = json!({ "status": "succeeded", "summary": "Fixed", "branch": "fix/it", "pull_request": "https://g.example/pr/1", "usage": { "output_tokens": 3 } });
    assert_eq!(run("finish", end.clone()).await["structuredContent"]["status"], "succeeded");
    let done = on_the_issue().await;
    assert_eq!((&done["status"], &done["pull_request"]), (&json!("succeeded"), &json!("https://g.example/pr/1")));
    assert_eq!(done["output_tokens"], 3, "finish adds its usage");
    assert_eq!(run("finish", end).await["isError"], true, "ended already");
}

#[actix_web::test]
async fn a_wrong_claim_or_a_persons_key_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let one = made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == "one").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ws = format!("/api/v1/workspaces/{one}");
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let issue = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "T" })).await.1;
    let issue = issue["identifier"].as_str().unwrap().to_owned();
    let agent = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "headless" })).await.1;
    let (agent, token) =
        (agent["agent"]["id"].as_str().unwrap().to_owned(), agent["token"].as_str().unwrap().to_owned());
    ann.json(Method::POST, &format!("{ws}/issues/{issue}/agent-sessions"), json!({ "agent": agent })).await;
    let claim = TestRequest::post().uri(&format!("{ws}/agent-sessions/claim")).set_json(json!({ "name": "box" }));
    let session = with_key(&app, &token, claim).await.1["session"]["id"].as_str().unwrap().to_owned();
    let stale = uuid::Uuid::new_v4().to_string();

    // REST says 409 to a claim that does not hold the session; MCP gives the same refusal.
    let rest = TestRequest::post().uri(&format!("{ws}/agent-sessions/{session}/heartbeat?claim={stale}"));
    let (status, problem) = with_key(&app, &token, rest).await;
    assert_eq!(status, 409);
    let said = with_key(&app, &token, tool("get_answer", json!({ "session": session, "claim": stale }))).await.1;
    assert_eq!(
        (&said["result"]["isError"], &said["result"]["content"][0]["text"]),
        (&json!(true), &problem["message"])
    );
    let said = with_key(&app, &token, tool("ask", json!({ "session": session, "question": "?" }))).await.1;
    assert_eq!(said["result"]["isError"], true, "no claim");

    let made = ann.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "MCP", "scope": "write" })).await.1;
    let person = made["token"].as_str().unwrap();
    let said = with_key(&app, person, tool("report_step", json!({ "session": session, "claim": stale }))).await.1;
    assert_eq!(said["result"]["content"][0]["text"], "Only an agent's key reports a session.");
}
