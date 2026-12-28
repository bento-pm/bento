//! From a commit to its reasons (#316): what an agent decided, what it was answered, and who approved.

use super::mcp::rpc;
use super::*;

#[actix_web::test]
async fn a_commit_leads_to_its_issue_and_what_was_decided() {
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
    let new = async |title: &str| {
        let sent = json!({ "title": title, "criteria": ["It saves"] });
        let issue = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), sent).await.1;
        issue["identifier"].as_str().unwrap().to_owned()
    };
    let (issue, by_hand) = (new("Save").await, new("By hand").await);
    let made = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "headless" })).await.1;
    let (agent, token) = (made["agent"]["id"].as_str().unwrap(), made["token"].as_str().unwrap());
    assert_eq!(ann.json(Method::PUT, &format!("{ws}/teams/{team}/members/{agent}"), json!({})).await.0, 200);
    let runs = format!("{ws}/issues/{issue}/agent-sessions");
    let take = async |order: Value| {
        assert_eq!(ann.json(Method::POST, &runs, order).await.0, 200);
        let claim = TestRequest::post().uri(&format!("{ws}/agent-sessions/claim")).set_json(json!({ "name": "box" }));
        let taken = with_key(&app, token, claim).await.1;
        (taken["session"]["id"].as_str().unwrap().to_owned(), taken["claim"].as_str().unwrap().to_owned())
    };
    let url = "https://github.com/o/r/pull/1";
    let decision = json!({ "what": " Retry only on 503 ", "why": "A 500 is not safe to repeat" });
    let finish = async |(session, claim): &(String, String), decisions: Value| {
        let uri = format!("{ws}/agent-sessions/{session}/finish?claim={claim}");
        let end = json!({ "status": "succeeded", "pull_request": url, "decisions": decisions });
        with_key(&app, token, TestRequest::post().uri(&uri).set_json(end)).await
    };

    // The first round asks, and is answered; what it says is not valid ends nothing.
    let first = take(json!({ "agent": agent })).await;
    let at = format!("{ws}/agent-sessions/{}", first.0);
    let waiting = json!({ "status": "waiting", "waiting_for": "Local storage?" });
    let uri = format!("{at}?claim={}", first.1);
    assert_eq!(with_key(&app, token, TestRequest::patch().uri(&uri).set_json(waiting)).await.0, 200);
    assert_eq!(ann.json(Method::POST, &format!("{runs}/{}/answer", first.0), json!({ "answer": "Yes" })).await.0, 200);
    for bad in [
        json!(vec![decision.clone(); 11]),
        json!([{ "what": "X", "why": " " }]),
        json!([{ "what": " ", "why": "X" }]),
        json!([{ "what": "a".repeat(500), "why": "a".repeat(500), "instead_of": "a".repeat(25) }]),
    ] {
        assert_eq!(finish(&first, bad.clone()).await.0, 422, "{bad}");
    }
    assert_eq!(finish(&first, json!([])).await.0, 200, "none is fine");

    // The second goes on from it, over MCP.
    let (session, claim) = take(json!({ "agent": agent, "follows": first.0 })).await;
    let end = json!({ "session": session, "claim": claim, "status": "succeeded", "summary": "Saved", "pull_request": url,
        "decisions": [decision] });
    let said = with_key(&app, token, rpc("tools/call", json!({ "name": "finish", "arguments": end }))).await.1;
    assert_eq!(said["result"]["isError"], false, "{said}");
    let shown = ann.send(TestRequest::with_uri(&runs)).await.1;
    assert_eq!(shown[0]["decisions"][0]["what"], "Retry only on 503");

    let link = async |issue: &str, url: &str, session: Value, state: &str, commits: Value| {
        let link = json!({ "url": url, "kind": "merge_request", "state": state, "head": "abc1", "commits": commits,
            "session": session });
        assert_eq!(ann.json(Method::PUT, &format!("{ws}/issues/{issue}/external_links"), link).await.0, 200);
    };
    link(&issue, url, json!(session), "open", json!([])).await;
    let review = json!({ "url": url, "head": "abc1", "verdict": "approved", "text": "Good", "notes": [] });
    assert_eq!(ann.json(Method::POST, &format!("{ws}/issues/{issue}/reviews"), review).await.0, 200);
    link(&issue, url, json!(session), "merged", json!(["abc1", "def2"])).await;
    link(&by_hand, "https://github.com/o/r/pull/2", Value::Null, "merged", json!(["fed3"])).await;

    let why = async |who: &Client<_>, commits: &str| {
        who.send(TestRequest::with_uri(&format!("{ws}/why?commit={commits}"))).await
    };
    let (status, found) = why(&bob, "def2,nope,fed3,abc1,def2").await;
    assert_eq!((status, found.as_array().map(Vec::len)), (200, Some(2)), "one per merge request: {found}");
    let agents = &found[0];
    assert_eq!((&agents["commits"], &agents["identifier"]), (&json!(["def2", "abc1"]), &json!(issue)));
    assert_eq!((&agents["criteria"][0]["text"], &agents["approval"]["text"]), (&json!("It saves"), &json!("Good")));
    let rounds = &agents["sessions"];
    assert_eq!((rounds.as_array().map(Vec::len), &rounds[1]["summary"]), (Some(2), &json!("Saved")));
    let answer = &rounds[0]["decisions"][0];
    assert_eq!((&answer["what"], &answer["question"]), (&json!("Yes"), &json!("Local storage?")));
    assert!(answer["answered_by"].is_string());
    assert_eq!(rounds[1]["decisions"][0]["why"], "A 500 is not safe to repeat");
    // A person's, with no session nor review.
    assert_eq!((&found[1]["identifier"], &found[1]["sessions"]), (&json!(by_hand), &json!([])));
    assert_eq!(found[1]["approval"], Value::Null);

    // An assistant is told the same, and what is not known.
    let ask = async |commits: Value| {
        let call = rpc("tools/call", json!({ "name": "why", "arguments": { "commits": commits } }));
        with_key(&app, token, call).await.1["result"].clone()
    };
    let told = ask(json!(["def2", "nope"])).await;
    assert_eq!(told["structuredContent"]["why"][0], why(&ann, "def2").await.1[0]);
    let text = told["content"][0]["text"].as_str().unwrap();
    for part in ["> Retry only on 503", "> Because: A 500 is not safe", "> It asked: Local", "not know why for nope"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert_eq!(ask(json!([])).await["isError"], true);

    for bad in ["", "a,,b", &vec!["a"; 21].join(",")] {
        assert_eq!(why(&ann, bad).await.0, 422, "{bad}");
    }
    memory.data().teams[0].2.private = true;
    assert_eq!(why(&bob, "def2").await, why(&bob, "nope").await, "as one that is not known");
    assert_eq!(why(&ann, "def2").await.1.as_array().map(Vec::len), Some(1));
}
