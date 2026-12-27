//! What an agent says of the criteria of its issue (#303): its word, sent with the claim of its session.

use super::mcp::rpc;
use super::*;

#[actix_web::test]
async fn a_session_proves_the_criteria_of_its_issue() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let ws = format!("/api/v1/workspaces/{}", made["current_workspace"].as_str().unwrap());
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let issues = format!("{ws}/teams/{team}/issues");
    let new = json!({ "title": "Save", "criteria": ["It saves", "It says so"] });
    let issue = ann.json(Method::POST, &issues, new).await.1["identifier"].as_str().unwrap().to_owned();
    let other = ann.json(Method::POST, &issues, json!({ "title": "Other", "criteria": ["Else"] })).await.1;
    let other = other["identifier"].as_str().unwrap().to_owned();
    let made = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "headless" })).await.1;
    let (agent, token) = (made["agent"]["id"].as_str().unwrap(), made["token"].as_str().unwrap());
    assert_eq!(ann.json(Method::PUT, &format!("{ws}/teams/{team}/members/{agent}"), json!({})).await.0, 200);
    let runs = format!("{ws}/issues/{issue}/agent-sessions");
    let take = async || {
        assert_eq!(ann.json(Method::POST, &runs, json!({ "agent": agent })).await.0, 200);
        let claim = TestRequest::post().uri(&format!("{ws}/agent-sessions/claim")).set_json(json!({ "name": "box" }));
        with_key(&app, token, claim).await.1
    };
    let finish = async |taken: &Value| {
        let (session, claim) = (taken["session"]["id"].as_str().unwrap(), taken["claim"].as_str().unwrap());
        let uri = format!("{ws}/agent-sessions/{session}/finish?claim={claim}");
        with_key(&app, token, TestRequest::post().uri(&uri).set_json(json!({ "status": "succeeded" }))).await
    };

    // A runner that knows nothing of evidence: it ends as before, and nothing is proved.
    let taken = take().await;
    assert_eq!(finish(&taken).await.1["status"], "succeeded");
    assert_eq!(ann.send(TestRequest::with_uri(&runs)).await.1[0]["evidence"], json!([]));

    let taken = take().await;
    let (session, claim) = (taken["session"]["id"].as_str().unwrap(), taken["claim"].as_str().unwrap());
    let criterion = |at: usize| taken["criteria"][at]["id"].as_str().unwrap().to_owned();
    assert_eq!(taken["criteria"][1]["text"], "It says so", "the runner gets them with the session");
    let png = [&[0x89, b'P', b'N', b'G'][..], &[0; 8]].concat();
    let upload = async |issue: &str| {
        let uri = format!("{ws}/issues/{issue}/attachments?name=shot.png");
        let (_, shot) = with_key(&app, token, TestRequest::post().uri(&uri).set_payload(png.clone())).await;
        shot["id"].as_str().unwrap().to_owned()
    };
    let (shot, elsewhere) = (upload(&issue).await, upload(&other).await);
    let prove = async |claim: &str, evidence: Value| {
        let uri = format!("{ws}/agent-sessions/{session}/evidence?claim={claim}");
        with_key(&app, token, TestRequest::put().uri(&uri).set_json(json!({ "evidence": evidence }))).await
    };
    let shown = json!({ "criterion": criterion(0), "result": "met", "kind": "capture", "text": " Saved ",
        "attachment": shot, "head": "abc1234" });
    let (status, now) = prove(claim, json!([shown])).await;
    assert_eq!((status, &now["status"]), (200, &json!("running")), "held a lease more");
    assert_eq!(prove(&uuid::Uuid::new_v4().to_string(), json!([shown])).await.0, 409, "another claim");

    let with = |field: &str, value: Value| {
        let mut proof = shown.clone();
        proof[field] = value;
        json!([proof])
    };
    let elses = ann.send(TestRequest::with_uri(&format!("{ws}/issues/{other}/criteria"))).await.1[0]["id"].clone();
    for bad in [
        json!([]),
        json!([shown, shown]),
        with("text", json!(" ")),
        with("text", json!("a".repeat(4097))),
        with("url", json!("ftp://x")),
        with("head", json!("a b")),
        with("criterion", elses),
        with("attachment", json!(elsewhere)),
    ] {
        assert_eq!(prove(claim, bad.clone()).await.0, 422, "{bad}");
    }

    // Over MCP: another criterion adds to the first, the same one takes its place.
    let call = async |name: &str, args: Value| {
        with_key(&app, token, rpc("tools/call", json!({ "name": name, "arguments": args }))).await.1["result"].clone()
    };
    let again = json!([
        { "criterion": criterion(0), "result": "not_met", "kind": "test", "text": "1 failed" },
        { "criterion": criterion(1), "result": "not_checked", "kind": "note", "text": "No screen here" },
    ]);
    let said = call("prove", json!({ "session": session, "claim": claim, "evidence": [again[1]] })).await;
    assert_eq!(said["isError"], false, "{said}");
    let kept = async || ann.send(TestRequest::with_uri(&runs)).await.1[0]["evidence"].clone();
    let now = kept().await;
    assert_eq!((&now[0]["result"], &now[0]["text"]), (&json!("met"), &json!("Saved")));
    assert_eq!((&now[1]["result"], &now[1]["wording"]), (&json!("not_checked"), &json!("It says so")));
    let read = call("get_issue", json!({ "issue": issue })).await;
    assert_eq!(read["structuredContent"]["evidence"]["proofs"], now, "the issue returns it");
    assert!(read["content"][0]["text"].as_str().unwrap().contains("not checked by anyone:\n- It saves: met. Saved"));

    // Its capture is read by who sees the issue, as any attachment.
    let capture = format!("{ws}/attachments/{shot}");
    assert_eq!(bob.bytes(Method::GET, &capture, b"").await.0, 200);
    memory.data().teams[0].2.private = true;
    assert_eq!(bob.bytes(Method::GET, &capture, b"").await.0, 404);
    assert_eq!(bob.send(TestRequest::with_uri(&runs)).await.0, 404, "nor what it says");
    memory.data().teams[0].2.private = false;

    assert_eq!(prove(claim, again).await.0, 200);
    assert_eq!(kept().await[0]["result"], "not_met");
    assert_eq!(finish(&taken).await.0, 200);
    assert_eq!(prove(claim, json!([shown])).await.0, 409, "ended");
}
