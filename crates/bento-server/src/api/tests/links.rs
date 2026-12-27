//! External links: written by whoever may change the issue, with an attachment of the issue.

use super::*;

#[actix_web::test]
async fn links_are_kept_once_per_url_by_the_team() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let team = teams[0]["id"].as_str().unwrap().to_owned();
    for title in ["Ship", "Other"] {
        ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": title })).await;
    }
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let of = format!("{ws}/issues/COR-1/external_links");
    let png = [&[0x89, b'P', b'N', b'G'][..], &[0; 8]].concat();
    let upload = async |issue: &str| {
        let (_, shot) = ann.bytes(Method::POST, &format!("{ws}/issues/{issue}/attachments?name=shot.png"), &png).await;
        shot["id"].as_str().unwrap().to_owned()
    };
    let (shot, newer, elsewhere) = (upload("COR-1").await, upload("COR-1").await, upload("COR-2").await);

    let page = json!({ "url": " https://pages.example/p/1 ", "kind": "page", "provider": "vitrine",
        "title": "Dashboard", "attachment": shot });
    let (status, link) = ann.json(Method::PUT, &of, page.clone()).await;
    assert_eq!((status, &link["url"], &link["ci_status"]), (200, &json!("https://pages.example/p/1"), &json!("none")));
    assert_eq!((&link["attachment"], link["attachment_at"].is_string()), (&json!(shot), true));
    assert_eq!(bob.json(Method::PUT, &of, page.clone()).await.0, 403, "not in the team");
    let (status, list) = bob.send(TestRequest::with_uri(&of)).await;
    assert_eq!((status, list.as_array().map(Vec::len)), (200, Some(1)), "but reads them");

    // Not valid: no http URL, a state on a page, another issue's attachment.
    for bad in [
        json!({ "url": "ftp://x", "kind": "page" }),
        json!({ "url": "https://pages.example/p/1", "kind": "page", "state": "open" }),
        json!({ "url": "https://pages.example/p/1", "kind": "page", "attachment": elsewhere }),
        json!({ "url": "https://pages.example/p/1", "kind": "page", "attachment": "nope" }),
    ] {
        assert_eq!(ann.json(Method::PUT, &of, bad.clone()).await.0, 422, "{bad}");
    }

    // The same URL changes it; a new attachment replaces the old, whose bytes go.
    let renamed = json!({ "url": "https://pages.example/p/1", "kind": "page", "title": "Board", "attachment": newer });
    let (_, link) = ann.json(Method::PUT, &of, renamed).await;
    assert_eq!((&link["title"], &link["provider"]), (&json!("Board"), &json!("other")), "guessed when not sent");
    let key = |id: &str| attachment_key(memory.data().workspaces[0].0.id, AttachmentId(id.parse().unwrap()));
    assert!(files.get(&key(&shot)).await.is_none());
    let mr = json!({ "url": "https://github.com/o/r/pull/1", "kind": "merge_request", "state": "merged",
        "ci_status": "success", "ci_url": "https://github.com/o/r/actions/runs/1" });
    let (_, link) = ann.json(Method::PUT, &of, mr.clone()).await;
    assert_eq!((&link["provider"], &link["state"]), (&json!("github"), &json!("merged")));
    assert_eq!(link["head"], Value::Null, "who does not say it still writes links");

    // The commits it brought lead back to it, for who sees its issue.
    let with = |head: &str, commits: Value| {
        let mut mr = mr.clone();
        (mr["head"], mr["commits"]) = (json!(head), commits);
        mr
    };
    let (_, link) = ann.json(Method::PUT, &of, with("abc", json!(["abc", "def"]))).await;
    assert_eq!(link["head"], "abc");
    for bad in [with("a b", json!([])), with("abc", json!([""])), with("abc", json!(vec!["a"; 301]))] {
        assert_eq!(ann.json(Method::PUT, &of, bad).await.0, 422);
    }
    let brought = async |who: &Client<_>, sha: &str| {
        let (status, found) = who.send(TestRequest::with_uri(&format!("{ws}/external_links?commit={sha}"))).await;
        assert_eq!(status, 200);
        found
    };
    let found = brought(&bob, "def").await;
    assert_eq!(
        (&found[0]["link"]["url"], &found[0]["partial"]),
        (&json!("https://github.com/o/r/pull/1"), &json!(false))
    );
    assert_eq!(brought(&ann, "fed").await, json!([]));
    memory.data().teams[0].2.private = true;
    assert_eq!(brought(&bob, "def").await, json!([]), "as one that is not there");
    memory.data().teams[0].2.private = false;
    let (_, list) = ann.send(TestRequest::with_uri(&of)).await;
    assert_eq!(list.as_array().map(Vec::len), Some(2));

    // Deleted with its attachment, by URL.
    let at = |url: &str| format!("{of}?url={}", url.replace(':', "%3A").replace('/', "%2F"));
    assert_eq!(bob.bytes(Method::DELETE, &at("https://pages.example/p/1"), b"").await.0, 403);
    assert_eq!(ann.bytes(Method::DELETE, &at("https://pages.example/p/1"), b"").await.0, 204);
    assert!(files.get(&key(&newer)).await.is_none(), "its capture is gone too");
    assert_eq!(ann.bytes(Method::DELETE, &at("https://pages.example/p/1"), b"").await.0, 404);
}

#[actix_web::test]
async fn an_issue_is_found_by_where_it_is_on_a_forge_and_admins_name_the_forges() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let team = teams[0]["id"].as_str().unwrap().to_owned();
    for title in ["Ship", "Other"] {
        ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": title })).await;
    }
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    let of = |issue: &str| format!("{ws}/issues/{issue}/external_ref");

    assert_eq!(ann.send(TestRequest::with_uri(&of("COR-1"))).await.0, 404, "none yet");
    let at = json!({ "provider": "forgejo", "repository": " o/r ", "number": 12 });
    let (status, saved) = ann.json(Method::PUT, &of("COR-1"), at.clone()).await;
    assert_eq!((status, &saved["repository"]), (200, &json!("o/r")));
    assert_eq!(bob.send(TestRequest::with_uri(&of("COR-1"))).await.1, saved, "read by who sees it");
    assert_eq!(bob.json(Method::PUT, &of("COR-2"), at.clone()).await.0, 403, "not in the team");
    assert_eq!(ann.json(Method::PUT, &of("COR-2"), at.clone()).await.0, 409, "taken");
    for bad in [
        json!({ "provider": "forgejo", "repository": "", "number": 1 }),
        json!({ "provider": "forgejo", "repository": "o/r", "number": 0 }),
    ] {
        assert_eq!(ann.json(Method::PUT, &of("COR-2"), bad.clone()).await.0, 422, "{bad}");
    }
    let lookup = format!("{ws}/external_refs?provider=forgejo&repository=o%2Fr&number=12");
    let (status, found) = bob.send(TestRequest::with_uri(&lookup)).await;
    assert_eq!((status, &found["identifier"]), (200, &json!("COR-1")));
    assert_eq!(ann.bytes(Method::DELETE, &of("COR-1"), b"").await.0, 204);
    assert_eq!(bob.send(TestRequest::with_uri(&lookup)).await.0, 404);

    // A self-hosted forge, once named, is what its links are.
    let forges = format!("{ws}/forges");
    let named = json!([{ "host": " Git.Example ", "provider": "forgejo" }]);
    assert_eq!(bob.json(Method::PUT, &forges, named.clone()).await.0, 403, "admins only");
    for bad in [
        json!([{ "host": "git.example:3000", "provider": "forgejo" }]),
        json!([{ "host": "git.example", "provider": "other" }]),
        json!([{ "host": "a.b", "provider": "github" }, { "host": "a.b", "provider": "gitlab" }]),
    ] {
        assert_eq!(ann.json(Method::PUT, &forges, bad.clone()).await.0, 422, "{bad}");
    }
    let (status, saved) = ann.json(Method::PUT, &forges, named).await;
    assert_eq!((status, saved), (200, json!([{ "host": "git.example", "provider": "forgejo" }])));
    assert_eq!(bob.send(TestRequest::with_uri(&forges)).await.1[0]["host"], "git.example");
    let mr = json!({ "url": "https://git.example/o/r/pulls/3", "kind": "merge_request" });
    let (_, link) = ann.json(Method::PUT, &format!("{ws}/issues/COR-1/external_links"), mr).await;
    assert_eq!(link["provider"], "forgejo");
}
