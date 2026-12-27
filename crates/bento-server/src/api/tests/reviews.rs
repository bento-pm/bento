//! What people decide on a merge request (#306).

use super::*;

#[actix_web::test]
async fn people_review_a_commit_and_send_the_agent_back() {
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
    let issue = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "Save" })).await.1;
    let issue = format!("{ws}/issues/{}", issue["identifier"].as_str().unwrap());
    let made = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "headless" })).await.1;
    let (agent, token) = (made["agent"]["id"].as_str().unwrap(), made["token"].as_str().unwrap());
    assert_eq!(ann.json(Method::PUT, &format!("{ws}/teams/{team}/members/{agent}"), json!({})).await.0, 200);
    let bob_member = memory
        .members(WorkspaceId(ws.rsplit('/').next().unwrap().parse().unwrap()))
        .await
        .unwrap()
        .into_iter()
        .find(|m| m.user == bob_id);
    let bob_member = format!("{ws}/teams/{team}/members/{}", bob_member.unwrap().id);
    assert_eq!(ann.json(Method::PUT, &bob_member, json!({})).await.0, 200);
    let key = json!({ "name": "mine", "scope": "write" });
    let key = ann.json(Method::POST, &format!("{ws}/api-keys"), key).await.1["token"].as_str().unwrap().to_owned();

    // An agent's run, with its merge request.
    let runs = format!("{issue}/agent-sessions");
    assert_eq!(ann.json(Method::POST, &runs, json!({ "agent": agent })).await.0, 200);
    let take = async || {
        let claim = TestRequest::post().uri(&format!("{ws}/agent-sessions/claim")).set_json(json!({ "name": "box" }));
        with_key(&app, token, claim).await.1
    };
    let finish = async |taken: &Value| {
        let (session, claim) = (taken["session"]["id"].as_str().unwrap(), taken["claim"].as_str().unwrap());
        let uri = format!("{ws}/agent-sessions/{session}/finish?claim={claim}");
        let end = json!({ "status": "succeeded", "branch": "fix/save" });
        assert_eq!(with_key(&app, token, TestRequest::post().uri(&uri).set_json(end)).await.0, 200);
    };
    let first = take().await;
    finish(&first).await;
    let url = "https://g.example/pr/1";
    let push = async |head: &str| {
        let link = json!({ "kind": "merge_request", "url": url, "state": "open", "head": head,
            "session": first["session"]["id"] });
        assert_eq!(ann.json(Method::PUT, &format!("{issue}/external_links"), link).await.0, 200);
    };
    push("aaa").await;

    let reviews = format!("{issue}/reviews");
    let approve = json!({ "url": url, "head": "aaa", "verdict": "approved" });
    for token in [token, &key] {
        let sent = TestRequest::post().uri(&reviews).set_json(approve.clone());
        assert_eq!(with_key(&app, token, sent).await.0, 403, "only people review, not what acts for them");
    }
    let with = |fields: Value| {
        let mut sent = approve.clone();
        sent.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        sent
    };
    let note = |line: i32, text: &str| json!({ "path": "src/save.rs", "line": line, "text": text });
    for bad in [
        json!({ "verdict": "changes_requested", "text": " " }),
        json!({ "url": "https://g.example/pr/2" }),
        json!({ "notes": [note(0, "Why?")] }),
        json!({ "notes": [note(1, " ")] }),
        json!({ "text": "a".repeat(16 * 1024 + 1) }),
        json!({ "notes": vec![note(1, "Why?"); 101] }),
    ] {
        assert_eq!(ann.json(Method::POST, &reviews, with(bad)).await.0, 422);
    }
    assert_eq!(ann.json(Method::POST, &reviews, with(json!({ "head": "old" }))).await.0, 409);

    let (status, done) = ann.json(Method::POST, &reviews, approve.clone()).await;
    assert_eq!((status, &done["session"], &done["not_sent_back"]), (200, &Value::Null, &Value::Null));
    let marks = async || {
        let list = with_key(&app, token, TestRequest::with_uri(&reviews)).await.1;
        let list: Vec<_> =
            list.as_array().unwrap().iter().map(|r| (r["outdated"] == true, r["replaced"] == true)).collect();
        list
    };
    assert_eq!(marks().await, [(false, false)], "an agent reads them");

    // Merging is asked for by a person too, where an integration said it can.
    let merge = format!("{issue}/external_links/merge");
    let ask = json!({ "url": url, "head": "aaa" });
    assert_eq!(ann.json(Method::POST, &merge, ask.clone()).await.0, 409, "no one can");
    let link = json!({ "kind": "merge_request", "url": url, "state": "open", "head": "aaa", "mergeable": true });
    let links = format!("{issue}/external_links");
    assert_eq!(with_key(&app, token, TestRequest::put().uri(&links).set_json(link)).await.0, 200);
    for token in [token, &key] {
        let sent = TestRequest::post().uri(&merge).set_json(ask.clone());
        assert_eq!(with_key(&app, token, sent).await.0, 403, "no key merges");
    }
    let (status, asked) = ann.json(Method::POST, &merge, ask.clone()).await;
    assert_eq!((status, &asked["mergeable"], &asked["merge"]["state"]), (200, &json!(true), &json!("asked")));
    let message = asked["merge"]["message"].as_str().unwrap();
    assert!(message.contains("asked by") && message.contains("/one/issue/"), "{message}");
    let refused = |reason: &str| {
        let body = json!({ "url": url, "head": "aaa", "reason": reason });
        TestRequest::post().uri(&format!("{merge}/refusal")).set_json(body)
    };
    assert_eq!(with_key(&app, token, refused(" ")).await.0, 422);
    assert_eq!(with_key(&app, token, refused("There is a conflict.")).await.0, 204);
    let said = with_key(&app, token, TestRequest::with_uri(&links)).await.1;
    assert_eq!(said[0]["merge"]["refusal"], "There is a conflict.");
    push("bbb").await;
    assert_eq!(marks().await, [(true, false)], "no one read what was pushed since");
    assert_eq!(ann.json(Method::POST, &reviews, approve.clone()).await.0, 409);

    // Bob may not start this agent: what he says is kept.
    let ask = with(json!({ "head": "bbb", "verdict": "changes_requested", "text": "Almost.",
        "notes": [note(3, "Why?"), { "path": "b.rs", "line": 9, "side": "old", "text": "Keep it." }] }));
    let (status, done) = bob.json(Method::POST, &reviews, ask.clone()).await;
    assert_eq!((status, &done["not_sent_back"]), (200, &json!("not_granted")));
    let (status, done) = ann.json(Method::POST, &reviews, ask.clone()).await;
    assert_eq!((status, done["session"].is_string()), (200, true));
    assert_eq!(done["reviews"][0]["notes"][1]["side"], "old");
    assert_eq!(marks().await, [(false, false), (false, true), (true, false)]);
    let second = take().await["session"].clone();
    assert_eq!((&second["id"], &second["from_branch"]), (&done["session"], &json!("fix/save")));
    assert_eq!(second["follows"], first["session"]["id"]);
    let told = second["instructions"].as_str().unwrap();
    for part in ["Almost.", "`src/save.rs` line 3:\n\nWhy?", "`b.rs` line 9, before the change:\n\nKeep it."] {
        assert!(told.contains(part), "{part} in {told}");
    }
    assert_eq!(ann.json(Method::POST, &reviews, ask).await.1["not_sent_back"], "busy");

    let link = json!({ "kind": "merge_request", "url": url, "state": "merged", "head": "bbb" });
    assert_eq!(ann.json(Method::PUT, &format!("{issue}/external_links"), link).await.0, 200);
    assert_eq!(ann.json(Method::POST, &reviews, with(json!({ "head": "bbb" }))).await.0, 409, "merged");
}
