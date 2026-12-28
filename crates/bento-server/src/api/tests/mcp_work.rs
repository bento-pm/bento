//! The work tools over `/mcp`: what their REST routes say, with the same key.

use super::mcp::rpc;
use super::*;

#[actix_web::test]
async fn every_work_tool_says_what_its_route_says_with_the_same_key() {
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
    // ann's private team, which bob is not in.
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    assert_eq!(ann.json(Method::POST, &format!("{ws}/teams"), hidden).await.0, 200);
    let (_, teams) =
        bob.json(Method::POST, &format!("{ws}/teams"), json!({ "key": "ENG", "name": "Eng", "private": false })).await;
    let eng = teams.as_array().unwrap().iter().find(|t| t["key"] == "ENG").unwrap()["id"].as_str().unwrap().to_owned();
    let hid = memory.data().teams.iter().find(|t| t.2.key.to_string() == "HID").unwrap().1;
    let secret = json!({ "title": "Secret" });
    assert_eq!(ann.json(Method::POST, &format!("{ws}/teams/{hid}/issues"), secret).await.0, 200);
    let first = json!({ "title": "First bug" });
    assert_eq!(bob.json(Method::POST, &format!("{ws}/teams/{eng}/issues"), first).await.0, 200);
    let key = async |scope: &str| {
        let made = bob.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "MCP", "scope": scope })).await;
        made.1["token"].as_str().unwrap().to_owned()
    };
    let (read, write) = (key("read").await, key("write").await);
    let call = async |token: &str, name: &str, args: Value| {
        let said = with_key(&app, token, rpc("tools/call", json!({ "name": name, "arguments": args }))).await.1;
        said["result"].clone()
    };
    let rest = async |path: String| with_key(&app, &read, TestRequest::with_uri(&path)).await.1;

    let listed = with_key(&app, &read, rpc("tools/list", json!({}))).await.1;
    let names: Vec<_> = listed["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].clone()).collect();
    assert_eq!(names.len(), 36, "{names:?}");

    let reads = [
        ("list_teams", json!({}), rest(format!("{ws}/teams")).await, Some("teams")),
        ("list_projects", json!({}), rest(format!("{ws}/projects")).await, Some("projects")),
        ("list_initiatives", json!({}), rest(format!("{ws}/initiatives")).await, Some("initiatives")),
        ("list_docs", json!({}), rest(format!("{ws}/docs")).await, Some("docs")),
        ("list_labels", json!({}), rest(format!("{ws}/labels")).await, None),
        ("list_members", json!({}), rest(format!("{ws}/members")).await, Some("members")),
        ("read_inbox", json!({}), rest(format!("{ws}/notifications")).await, Some("notifications")),
        ("list_agents", json!({}), rest(format!("{ws}/agents")).await, Some("agents")),
        ("list_cycles", json!({ "team": "eng" }), rest(format!("{ws}/teams/{eng}/cycles")).await, None),
        ("get_issue", json!({ "issue": "ENG-2" }), rest(format!("{ws}/issues/ENG-2")).await, None),
        ("search_issues", json!({ "text": "bug" }), rest(format!("{ws}/search?q=bug")).await, None),
        ("search_issues", json!({ "team": eng }), rest(format!("{ws}/teams/{eng}/issues")).await, None),
    ];
    for token in [&read, &write] {
        for (name, args, route, field) in &reads {
            let result = call(token, name, args.clone()).await;
            assert_eq!(result["isError"], false, "{name}: {result}");
            let data = field.map_or(&result["structuredContent"], |field| &result["structuredContent"][field]);
            assert_eq!(data, route, "{name}");
            assert!(!result["content"][0]["text"].as_str().unwrap().is_empty());
        }
    }
    let found = call(&read, "search_issues", json!({ "team": "ENG", "state": "doing", "assignee": "me" })).await;
    assert_eq!(found["structuredContent"]["issues"], json!([]), "nothing is bob's yet");

    // A private team they are not in is not there, as over REST.
    assert_eq!(with_key(&app, &read, TestRequest::with_uri(&format!("{ws}/issues/HID-1"))).await.0, 404);
    for (name, args) in [("get_issue", json!({ "issue": "HID-1" })), ("search_issues", json!({ "team": "HID" }))] {
        let result = call(&read, name, args).await;
        assert_eq!((&result["isError"], &result["content"][0]["text"]), (&json!(true), &json!("Not found.")));
    }

    let writes = [
        ("create_issue", json!({ "team": "ENG", "title": "From MCP", "assignee": "me", "state": "Doing" })),
        (
            "update_issue",
            json!({ "issue": "ENG-2", "title": "Renamed", "priority": "high", "assignee": "me", "state": "doing" }),
        ),
        ("comment_issue", json!({ "issue": "ENG-2", "body": "Seen." })),
    ];
    for (name, args) in &writes {
        let refused = call(&read, name, args.clone()).await;
        assert_eq!(refused["isError"], true, "{name}");
        assert_eq!(refused["content"][0]["text"], "This API key only reads.");
        let result = call(&write, name, args.clone()).await;
        assert_eq!(result["isError"], false, "{name}: {result}");
    }
    let made = call(&write, "get_issue", json!({ "issue": "ENG-3" })).await["structuredContent"].clone();
    assert_eq!((&made["title"], &made["assignee"]), (&json!("From MCP"), &me_of(&bob).await));
    let changed = rest(format!("{ws}/issues/ENG-2")).await;
    assert_eq!(
        (&changed["title"], &changed["assignee"], &changed["state"]),
        (&json!("Renamed"), &me_of(&bob).await, &json!(eng))
    );
    let said = rest(format!("{ws}/issues/ENG-2/comments")).await;
    assert_eq!(said[0]["body"], "Seen.");
    let link = bento_domain::ExternalLink {
        issue: IssueId(changed["id"].as_str().unwrap().parse().unwrap()),
        session: None,
        kind: bento_domain::LinkKind::MergeRequest,
        provider: bento_domain::LinkProvider::Github,
        url: "https://github.com/o/r/pull/7".into(),
        title: Some("Fix it".into()),
        state: Some(bento_domain::LinkState::Open),
        head: None,
        ci_status: bento_domain::CiStatus::Failure,
        ci_url: None,
        attachment: None,
        attachment_at: None,
        mergeable: None,
        undone: None,
        merge: None,
        updated_at: Utc::now(),
    };
    let workspace = memory.data().workspaces[0].0.id;
    memory.data().external_links.push((workspace, link));
    let text = call(&read, "get_issue", json!({ "issue": "ENG-2" })).await["content"][0]["text"].clone();
    let text = text.as_str().unwrap();
    assert!(
        text.contains("Links:\n- github merge_request Fix it (open, failure): https://github.com/o/r/pull/7"),
        "{text}"
    );
    let read_back = call(&read, "list_comments", json!({ "issue": "ENG-2" })).await;
    assert_eq!(read_back["structuredContent"]["comments"], said);
    assert!(read_back["content"][0]["text"].as_str().unwrap().contains("Seen."));
    let hidden = call(&read, "list_comments", json!({ "issue": "HID-1" })).await;
    assert_eq!(hidden["content"][0]["text"], "Not found.");
    let wrong = call(&write, "update_issue", json!({ "issue": "ENG-2", "state": "Shipped" })).await;
    assert_eq!(wrong["content"][0]["text"], "This state is not one of the team's.");
}

/// The id of their membership: an account's, in this store.
async fn me_of<S, B>(who: &Client<'_, S>) -> Value
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    who.send(TestRequest::with_uri("/api/v1/me")).await.1["id"].clone()
}
