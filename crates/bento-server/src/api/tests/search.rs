//! The search over the whole workspace, over REST and `/mcp`. How the words match and rank is tested with the database.

use bento_domain::{DocParent, Found, FoundWhat, Search};

use super::mcp::rpc;
use super::*;

#[async_trait]
impl bento_domain::ports::SearchStore for Memory {
    async fn search(&self, _: WorkspaceId, search: &Search) -> Result<Vec<Found>> {
        let data = self.data();
        let typed = search.text.to_lowercase();
        let holds = |text: String| typed.split_whitespace().all(|word| text.to_lowercase().contains(word));
        let sees = |project: ProjectId| {
            let mut mine = data.projects.iter().filter(|(p, _)| p.id == project);
            mine.any(|(p, _)| p.details.teams.iter().any(|team| search.teams.contains(team)))
        };
        let issues = data.issues.iter().filter(|(_, i, _)| search.teams.contains(&i.team) && i.trashed_at.is_none());
        let issues = issues.filter(|(_, i, text)| holds(format!("{} {} {text}", i.identifier(), i.title)));
        let issues = issues.map(|(_, i, _)| {
            let what = FoundWhat::Issue {
                identifier: i.identifier(),
                state: "Todo".into(),
                category: bento_domain::StateCategory::Unstarted,
                color: "#000000".into(),
            };
            Found { id: i.id.0, title: i.title.clone(), what }
        });
        let projects = data.projects.iter().filter(|(p, _)| sees(p.id));
        let projects = projects.filter(|(p, text)| holds(format!("{} {text}", p.details.name)));
        let projects =
            projects.map(|(p, _)| Found { id: p.id.0, title: p.details.name.clone(), what: FoundWhat::Project });
        let docs = data.docs.iter().filter(|(d, _)| match d.parent {
            DocParent::Project(project) => sees(project),
            _ => true,
        });
        let docs = docs.filter(|(d, text)| holds(format!("{} {text}", d.title)));
        let docs = docs.map(|(d, _)| Found { id: d.id.0, title: d.title.clone(), what: FoundWhat::Doc });
        let goals = data.initiatives.iter().filter(|(i, text)| holds(format!("{} {text}", i.details.name)));
        let goals =
            goals.map(|(i, _)| Found { id: i.id.0, title: i.details.name.clone(), what: FoundWhat::Initiative });
        let all = issues.chain(projects.chain(docs).chain(goals).filter(|_| !search.issues_only));
        let all: Vec<Found> = all.collect();
        let from = search
            .before
            .map_or(0, |id| all.iter().position(|f| f.id == id).map_or(all.len(), |at| at.saturating_add(1)));
        Ok(all.into_iter().skip(from).take(search.limit.map_or(usize::MAX, usize::from)).collect())
    }
}

#[actix_web::test]
async fn one_search_finds_each_kind_for_whoever_may_open_it() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    let (_, teams) = ann.json(Method::POST, &format!("{ws}/teams"), hidden).await;
    let make = async |path: &str, body: Value| {
        let (status, made) = ann.json(Method::POST, &format!("{ws}/{path}"), body).await;
        assert_eq!(status, 200, "{made}");
        made["id"].as_str().unwrap().to_owned()
    };
    for (team, name) in [(&teams[0]["id"], "Open"), (&teams[1]["id"], "Secret")] {
        let issues = format!("teams/{}/issues", team.as_str().unwrap());
        make(&issues, json!({ "title": format!("{name} rocket issue") })).await;
        let project = make("projects", json!({ "name": format!("{name} rocket project"), "teams": [team] })).await;
        make("docs", json!({ "title": format!("{name} doc"), "project": project, "content": "A rocket" })).await;
    }
    make("initiatives", json!({ "name": "Launch", "description": "The rocket" })).await;

    let search = async |who: &Client<_>, query: &str| {
        let (status, page) = who.send(TestRequest::with_uri(&format!("{ws}/search/all?q={query}"))).await;
        let found = page["results"].as_array().into_iter().flatten();
        let found: Vec<String> =
            found.map(|r| format!("{} {}", r["kind"].as_str().unwrap(), r["title"].as_str().unwrap())).collect();
        (status, found)
    };
    assert_eq!(search(&ann, "rocket").await.1.len(), 7);
    assert_eq!(search(&bob, "rocket").await, (404, vec![]), "not in this workspace");
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let open = ["issue Open rocket issue", "project Open rocket project", "doc Open doc", "initiative Launch"];
    assert_eq!(search(&bob, "rocket").await, (200, open.map(String::from).to_vec()));
    assert_eq!(search(&bob, "secret").await, (200, vec![]));
    for bad in ["", "%20%20", "a%00b", &"x".repeat(201)] {
        assert_eq!(search(&bob, bad).await.0, 422, "{bad:?}");
    }

    let (_, page) = bob.send(TestRequest::with_uri(&format!("{ws}/search/all?q=rocket"))).await;
    assert_eq!((&page["next"], &page["results"][0]["identifier"]), (&Value::Null, &json!("COR-1")));
    assert_eq!(page["results"][0]["state"]["category"], "unstarted");
    assert_eq!(page["results"][1]["state"], Value::Null);

    // Pages follow each other without a hole or a repeat.
    for n in 0..55 {
        make("docs", json!({ "title": format!("Page {n}") })).await;
    }
    let (_, one) = bob.send(TestRequest::with_uri(&format!("{ws}/search/all?q=page"))).await;
    let next = one["next"].as_str().unwrap();
    let (_, two) = bob.send(TestRequest::with_uri(&format!("{ws}/search/all?q=page&before={next}"))).await;
    assert_eq!((one["results"].as_array().unwrap().len(), two["results"].as_array().unwrap().len()), (50, 5));
    assert_eq!((&two["results"][0]["title"], &two["next"]), (&json!("Page 50"), &Value::Null));

    // The tool tells each apart, by the name the others take.
    let key = bob.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "MCP", "scope": "read" })).await.1;
    let key = key["token"].as_str().unwrap();
    let call = rpc("tools/call", json!({ "name": "search", "arguments": { "text": "rocket" } }));
    let said = with_key(&app, key, call).await.1["result"].clone();
    assert_eq!(said["structuredContent"], page);
    let text = said["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("- issue COR-1: Open rocket issue [Todo]") && !text.contains("Secret"), "{text}");
    for (at, name) in [(1, "project"), (2, "doc"), (3, "initiative")] {
        let id = page["results"][at]["id"].as_str().unwrap();
        assert!(text.contains(&format!("- {name}:{id}: ")), "{text}");
        let read =
            rpc("tools/call", json!({ "name": "get_document", "arguments": { "document": format!("{name}:{id}") } }));
        assert_eq!(with_key(&app, key, read).await.1["result"]["isError"], false, "{name}");
    }
}
