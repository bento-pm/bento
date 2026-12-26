//! `link_issue` over `/mcp`: what an agent published, linked with its capture (#209).

use super::mcp::rpc;
use super::*;

#[actix_web::test]
async fn an_agent_links_a_page_with_its_capture_and_in_its_session() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let team = teams[0]["id"].as_str().unwrap().to_owned();
    for title in ["Ship", "Other"] {
        ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": title })).await;
    }
    let agent = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "headless" })).await.1;
    let (agent, token) =
        (agent["agent"]["id"].as_str().unwrap().to_owned(), agent["token"].as_str().unwrap().to_owned());
    // As over REST: it writes on the issues of the teams it is in.
    let unseen = with_key(
        &app,
        &token,
        rpc(
            "tools/call",
            json!({ "name": "link_issue", "arguments": { "issue": "COR-1", "url": "https://pages.example/p/0" } }),
        ),
    )
    .await
    .1;
    assert_eq!(unseen["result"]["content"][0]["text"], "Only the members of this team can do this.");
    ann.bytes(Method::PUT, &format!("{ws}/teams/{team}/members/{agent}"), b"").await;
    let made = ann.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "Reads", "scope": "read" })).await;
    let reads = made.1["token"].as_str().unwrap().to_owned();
    let call = async |token: &str, args: Value| {
        let said = with_key(&app, token, rpc("tools/call", json!({ "name": "link_issue", "arguments": args }))).await;
        said.1["result"].clone()
    };
    let png = [&[0x89, b'P', b'N', b'G'][..], &[0; 8]].concat();
    let upload = async |issue: &str| {
        let at = TestRequest::post()
            .uri(&format!("{ws}/issues/{issue}/attachments?name=capture.png"))
            .set_payload(png.clone());
        let (status, made) = with_key(&app, &token, at).await;
        made["id"].as_str().unwrap_or_else(|| panic!("{status} {made}")).to_owned()
    };
    let links = async || ann.send(TestRequest::with_uri(&format!("{ws}/issues/COR-1/external_links"))).await.1;
    let url = "https://pages.example/p/1";

    let refused = call(&reads, json!({ "issue": "COR-1", "url": url })).await;
    assert_eq!(
        (&refused["isError"], &refused["content"][0]["text"]),
        (&json!(true), &json!("This API key only reads."))
    );

    let shot = upload("COR-1").await;
    let linked = call(&token, json!({ "issue": "COR-1", "url": url, "title": "Dashboard", "attachment": shot })).await;
    assert_eq!(linked["isError"], false, "{linked}");
    let link = &linked["structuredContent"];
    assert_eq!(
        (&link["kind"], &link["provider"], &link["attachment"]),
        (&json!("page"), &json!("other"), &json!(shot))
    );
    assert!(linked["content"][0]["text"].as_str().unwrap().ends_with("with its capture."));

    // Again without a capture: it keeps the one it has. With a new one: it replaces it, whose bytes go.
    let again = call(&token, json!({ "issue": "COR-1", "url": url, "title": "Board", "provider": "vitrine" })).await;
    assert_eq!(
        (&again["structuredContent"]["attachment"], &again["structuredContent"]["title"]),
        (&json!(shot), &json!("Board"))
    );
    let newer = upload("COR-1").await;
    call(&token, json!({ "issue": "COR-1", "url": url, "title": "Board", "provider": "vitrine", "attachment": newer }))
        .await;
    let key = |id: &str| attachment_key(memory.data().workspaces[0].0.id, AttachmentId(id.parse().unwrap()));
    assert!(files.get(&key(&shot)).await.is_none());
    assert_eq!(links().await.as_array().map(Vec::len), Some(1), "one link per URL");

    let elsewhere = upload("COR-2").await;
    let wrong = call(&token, json!({ "issue": "COR-1", "url": url, "attachment": elsewhere })).await;
    assert_eq!(
        (&wrong["isError"], &wrong["content"][0]["text"]),
        (&json!(true), &json!("The attachment is not one of this issue."))
    );

    // In a session: its claim is checked, and the link is the session's too.
    ann.json(Method::POST, &format!("{ws}/issues/COR-1/agent-sessions"), json!({ "agent": agent })).await;
    let claim = TestRequest::post().uri(&format!("{ws}/agent-sessions/claim")).set_json(json!({ "name": "box" }));
    let taken = with_key(&app, &token, claim).await.1;
    let (session, claim) = (taken["session"]["id"].as_str().unwrap(), taken["claim"].as_str().unwrap());
    let other = "https://pages.example/p/2";
    let forged = call(&token, json!({ "issue": "COR-1", "url": other, "session": session, "claim": session })).await;
    assert_eq!(forged["isError"], true, "not its claim");
    let held = call(&token, json!({ "issue": "COR-1", "url": other, "session": session, "claim": claim })).await;
    assert_eq!(held["structuredContent"]["session"], json!(session), "{held}");
    let list = links().await;
    let on_session = list.as_array().unwrap().iter().find(|l| l["url"] == other).unwrap();
    assert_eq!(on_session["session"], json!(session));

    // The next agent finds the page on the issue.
    let issue =
        with_key(&app, &token, rpc("tools/call", json!({ "name": "get_issue", "arguments": { "issue": "COR-1" } })))
            .await
            .1;
    assert!(issue["result"]["content"][0]["text"].as_str().unwrap().contains(&format!("vitrine page Board: {url}")));
}
