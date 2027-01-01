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
    assert_eq!(names.len(), 47, "{names:?}");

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
        ("search", json!({ "text": "bug" }), rest(format!("{ws}/search/all?q=bug")).await, None),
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

    // Planning: refused to a key that only reads, then what the route says once it is saved.
    let me = me_of(&bob).await;
    let plan = async |name: &str, args: Value| {
        let refused = call(&read, name, args.clone()).await;
        assert_eq!(refused["content"][0]["text"], "This API key only reads.", "{name}");
        let result = call(&write, name, args).await;
        assert_eq!(result["isError"], false, "{name}: {result}");
        result["structuredContent"].clone()
    };
    let refused = async |name: &str, args: Value| {
        let result = call(&write, name, args).await;
        assert_eq!(result["isError"], true, "{name}: {result}");
        result["content"][0]["text"].as_str().unwrap().to_owned()
    };
    let id_of = |made: &Value| made["id"].as_str().unwrap().to_owned();

    let new = json!({ "name": "V1", "status": "active", "owner": "me", "target_date": "2027-03-31" });
    let goal = id_of(&plan("create_initiative", new).await);
    let goal_route = format!("{ws}/initiatives/{goal}");
    let saved = plan("update_initiative", json!({ "initiative": goal, "name": "V2", "target_date": null })).await;
    assert_eq!(saved, rest(goal_route.clone()).await);
    assert_eq!(
        (&saved["name"], &saved["status"], &saved["owner"], &saved["target_date"]),
        (&json!("V2"), &json!("active"), &me, &Value::Null)
    );

    let new = json!({
        "name": "Launch", "teams": ["eng"], "summary": "Ship it", "description": "Goals.", "status": "planned",
        "lead": "me", "initiative": goal, "start_date": "2027-01-01", "target_date": "2027-02-01", "color": "#26b5ce",
        "repositories": ["https://github.com/o/app", " git@codeberg.org:o/api.git "],
    });
    let made = plan("create_project", new).await;
    let project = id_of(&made);
    let route = format!("{ws}/projects/{project}");
    assert_eq!(made, rest(route.clone()).await);
    assert_eq!((&made["teams"], &made["lead"], &made["initiative"]), (&json!([eng]), &me, &json!(goal)));
    assert_eq!((&made["description"], &made["color"]), (&json!("Goals."), &json!("#26b5ce")));
    let change = json!({ "project": project, "status": "started", "lead": null, "teams": ["ENG"] });
    let saved = plan("update_project", change).await;
    assert_eq!(saved, rest(route.clone()).await);
    assert_eq!(
        (&saved["status"], &saved["lead"], &saved["target_date"]),
        (&json!("started"), &Value::Null, &json!("2027-02-01"))
    );
    let repositories = json!([
        { "address": "https://github.com/o/app", "provider": "github" },
        { "address": "git@codeberg.org:o/api.git", "provider": "forgejo" },
    ]);
    assert_eq!((&made["repositories"], &saved["repositories"]), (&repositories, &repositories), "kept when left out");
    assert_eq!(
        call(&read, "list_projects", json!({})).await["structuredContent"]["projects"][0]["repositories"],
        repositories
    );
    let token = json!({ "project": project, "repositories": ["https://me:s3cret@github.com/o/app"] });
    let why = refused("update_project", token).await;
    assert!(why.starts_with("Take the user, password or token out") && !why.contains("s3cret"), "{why}");
    let bare = plan("update_project", json!({ "project": project, "repositories": [] })).await;
    assert_eq!(bare["repositories"], json!([]));
    let teams = "A project needs one team at least, among those you see.";
    assert_eq!(refused("create_project", json!({ "name": "No", "teams": ["HID"] })).await, teams);
    assert_eq!(refused("update_project", json!({ "name": "No" })).await, "Id of the project, from list_projects.");

    let new = json!({ "project": project, "name": "Beta", "target_date": "2027-01-15" });
    let milestone = id_of(&plan("save_milestone", new).await["milestones"][0]);
    let saved = plan("save_milestone", json!({ "milestone": milestone, "name": "Public beta" })).await;
    assert_eq!(saved, rest(route.clone()).await);
    assert_eq!(
        (&saved["milestones"][0]["name"], &saved["milestones"][0]["target_date"]),
        (&json!("Public beta"), &json!("2027-01-15"))
    );
    for args in [json!({ "name": "No" }), json!({ "project": project, "milestone": milestone })] {
        assert!(refused("save_milestone", args).await.contains("not both"));
    }
    let got = call(&read, "get_project", json!({ "project": project })).await;
    assert_eq!(got["structuredContent"], rest(route).await);
    let text = got["content"][0]["text"].as_str().unwrap();
    assert!(text.contains(&format!("- Public beta, target 2027-01-15, 0% done (id {milestone})")), "{text}");

    let new = json!({
        "team": "ENG", "title": "Step", "due_date": "2027-01-10", "estimate": 3, "parent": "ENG-2",
        "project": project, "milestone": milestone,
    });
    let step = plan("create_issue", new).await;
    assert_eq!(step, rest(format!("{ws}/issues/{}", step["identifier"].as_str().unwrap())).await);
    assert_eq!(
        (&step["due_date"], &step["estimate"], &step["parent"], &step["milestone"]),
        (&json!("2027-01-10"), &json!(3), &changed["id"], &json!(milestone))
    );
    let change = json!({
        "issue": step["identifier"], "due_date": null, "estimate": 5, "parent": null, "milestone": null,
    });
    let step = plan("update_issue", change).await;
    assert_eq!(
        (&step["due_date"], &step["estimate"], &step["parent"], &step["milestone"], &step["project"]),
        (&Value::Null, &json!(5), &Value::Null, &Value::Null, &json!(project))
    );

    let label = plan("create_label", json!({ "name": "Regression", "color": "#eb5757", "team": "ENG" })).await;
    assert!(rest(format!("{ws}/labels")).await["labels"].as_array().unwrap().contains(&label));
    assert_eq!(label["team"], json!(eng));
    let shared = refused("create_label", json!({ "name": "Shared", "color": "#eb5757" })).await;
    assert_eq!(shared, "Only the admins of the workspace manage the shared labels.");

    let relation = json!({ "issue": "ENG-2", "kind": "blocked_by", "other": step["identifier"] });
    let links = plan("relate_issues", relation.clone()).await;
    assert_eq!(links, rest(format!("{ws}/issues/ENG-2/links")).await);
    assert_eq!(
        (&links["relations"][0]["kind"], &links["relations"][0]["issue"]["id"]),
        (&json!("blocked_by"), &step["id"])
    );
    let sub = plan("create_issue", json!({ "team": "ENG", "title": "Sub", "parent": "ENG-2" })).await;
    let got = call(&read, "get_issue", json!({ "issue": "ENG-2" })).await;
    let links = rest(format!("{ws}/issues/ENG-2/links")).await;
    let data = &got["structuredContent"];
    assert_eq!((&data["children"], &data["relations"]), (&links["children"], &links["relations"]));
    let text = got["content"][0]["text"].as_str().unwrap();
    let [step_name, sub_name] = [&step, &sub].map(|issue| issue["identifier"].as_str().unwrap());
    let around = format!("Sub-issues:\n- {sub_name} Sub\nRelations:\n- blocked_by {step_name} Step");
    assert!(text.contains(&around), "{text}");
    let got = call(&read, "get_issue", json!({ "issue": sub_name })).await;
    assert!(got["content"][0]["text"].as_str().unwrap().contains("Sub-issue of ENG-2 Renamed"), "{got}");
    // What is around it in a team they do not see stays hidden.
    let hidden = json!({ "kind": "relates", "issue": sub_name });
    assert_eq!(ann.json(Method::POST, &format!("{ws}/issues/HID-1/relations"), hidden).await.0, 200);
    let got = call(&read, "get_issue", json!({ "issue": sub_name })).await;
    assert!(got["structuredContent"].get("relations").is_none() && !got.to_string().contains("HID-1"), "{got}");
    let mut relation = relation;
    relation["remove"] = json!(true);
    assert_eq!(plan("relate_issues", relation).await["relations"], json!([]));
    let hidden = refused("relate_issues", json!({ "issue": "ENG-2", "kind": "relates", "other": "HID-1" })).await;
    assert_eq!(hidden, "The other issue is not one out of the trash, or it is this one.");
}

/// The id of their membership: an account's, in this store.
async fn me_of<S, B>(who: &Client<'_, S>) -> Value
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    who.send(TestRequest::with_uri("/api/v1/me")).await.1["id"].clone()
}

#[actix_web::test]
async fn an_issue_moves_to_another_team_of_the_member() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let new_team = async |key: &str| {
        let team = json!({ "key": key, "name": key, "private": false });
        assert_eq!(ann.json(Method::POST, &format!("{ws}/teams"), team).await.0, 200);
        memory.data().teams.iter().find(|t| t.2.key.to_string() == key).unwrap().1
    };
    let (eng, ops, out) = (new_team("ENG").await, new_team("OPS").await, new_team("OUT").await);
    // She sees it, and is not in it.
    memory.data().teams.iter_mut().filter(|t| t.1 == out).for_each(|t| t.3.clear());
    assert_eq!(ann.json(Method::POST, &format!("{ws}/teams/{eng}/issues"), json!({ "title": "Lost" })).await.0, 200);
    let made = ann.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "MCP", "scope": "write" })).await.1;
    let token = made["token"].as_str().unwrap();
    let call = async |method: &str, args: Value| with_key(&app, token, rpc(method, args)).await.1["result"].clone();
    let tool = async |name: &str, args: Value| call("tools/call", json!({ "name": name, "arguments": args })).await;

    let listed = call("tools/list", json!({})).await;
    let update = listed["tools"].as_array().unwrap().iter().find(|t| t["name"] == "update_issue").unwrap();
    assert_eq!(update["inputSchema"]["properties"]["team"]["type"], "string");

    let old = tool("search_issues", json!({ "team": "ENG" })).await["structuredContent"]["issues"][0].clone();
    let before = old["identifier"].as_str().unwrap();
    for (team, why) in [("OUT", "Only the members of this team can do this."), ("NOPE", "Not found.")] {
        let refused = tool("update_issue", json!({ "issue": before, "team": team })).await;
        assert_eq!((&refused["isError"], &refused["content"][0]["text"]), (&json!(true), &json!(why)));
    }
    let moved = tool("update_issue", json!({ "issue": before, "team": "ops", "state": "doing" })).await;
    let now = &moved["structuredContent"];
    assert!(now["identifier"].as_str().unwrap().starts_with("OPS-"), "{moved}");
    // Each team here has a state "Doing", with the id of the team.
    assert_eq!((&now["id"], &now["team"], &now["state"]), (&old["id"], &json!(ops), &json!(ops)));
    let found = tool("get_issue", json!({ "issue": before })).await;
    assert_eq!(found["structuredContent"]["identifier"], now["identifier"]);
}
