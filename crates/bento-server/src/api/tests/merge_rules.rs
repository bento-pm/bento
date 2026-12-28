//! What may merge without a person (#319).

use super::*;

#[actix_web::test]
async fn only_an_admin_signed_in_writes_the_rules_and_only_the_forge_is_judged() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let ws = format!("/api/v1/workspaces/{}", made["current_workspace"].as_str().unwrap());
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let mut agents = Vec::new();
    for name in ["Fixer", "Forge"] {
        let made = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": name, "mode": "headless" })).await.1;
        let id = made["agent"]["id"].as_str().unwrap().to_owned();
        assert_eq!(ann.json(Method::PUT, &format!("{ws}/teams/{team}/members/{id}"), json!({})).await.0, 200);
        agents.push((id, made["token"].as_str().unwrap().to_owned()));
    }
    let [(fixer, fixer_key), (forge, forge_key)] = agents.try_into().unwrap();
    let own = ann.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "mine", "scope": "write" })).await.1;
    let own = own["token"].as_str().unwrap().to_owned();

    let all = format!("{ws}/merge-rules");
    let (status, first) = ann.json(Method::GET, &all, Value::Null).await;
    assert_eq!((status, &first["ruling"]["forge"], &first["trials"]), (200, &Value::Null, &json!(20)));
    assert!(first["ruling"]["person_paths"].as_array().unwrap().contains(&json!(".github")), "suggested at first");
    let rule = json!({ "name": "Docs", "agents": [fixer], "labels": [uuid::Uuid::nil()], "paths": ["docs/**"],
        "max_lines": 50 });
    let (status, saved) = ann.json(Method::POST, &all, rule.clone()).await;
    assert_eq!((status, &saved["rules"][0]["on"]), (200, &json!(false)), "in dry run");
    let one = format!("{all}/{}", saved["rules"][0]["id"].as_str().unwrap());
    for wrong in [
        json!({ "name": " " }),
        json!({ "name": "a\nb" }),
        json!({ "agents": [] }),
        json!({ "agents": ["x"] }),
        json!({ "labels": [] }),
        json!({ "paths": [] }),
        json!({ "paths": ["../a"] }),
        json!({ "max_lines": 0 }),
    ] {
        let mut sent = rule.clone();
        sent.as_object_mut().unwrap().extend(wrong.as_object().unwrap().clone());
        assert_eq!(ann.json(Method::POST, &all, sent).await.0, 422, "{wrong}");
    }
    let ruling = json!({ "stopped": false, "forge": forge, "person_paths": [".github"] });
    assert_eq!(ann.json(Method::PUT, &all, ruling.clone()).await.0, 200);
    assert_eq!(ann.json(Method::PATCH, &one, json!({ "on": true })).await.0, 409, "compared to nobody yet");
    for (method, at, sent) in [
        (Method::GET, &all, Value::Null),
        (Method::PUT, &all, ruling),
        (Method::POST, &all, rule.clone()),
        (Method::PUT, &one, rule),
        (Method::PATCH, &one, json!({ "on": false })),
        (Method::DELETE, &one, Value::Null),
    ] {
        assert_eq!(bob.json(method.clone(), at, sent.clone()).await.0, 404, "not in the workspace");
        // Even the key of an admin: whoever holds it may be an agent.
        for key in [&fixer_key, &forge_key, &own] {
            let sent = TestRequest::with_uri(at).method(method.clone()).set_json(sent.clone());
            assert!([401, 403].contains(&with_key(&app, key, sent).await.0), "{method} with a key");
        }
    }

    // The rules look at what the forge writes, with the diff it attached, and at nothing else.
    let issue = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "Docs" })).await.1;
    let issue = format!("{ws}/issues/{}", issue["identifier"].as_str().unwrap());
    let diff = "diff --git a/docs/a b/docs/a\nindex 1..2 100644\n--- a/docs/a\n+++ b/docs/a\n@@ -1 +1 @@\n-a\n+b\n";
    let upload = TestRequest::post().uri(&format!("{issue}/attachments?name=diff-abcdef0.diff")).set_payload(diff);
    let file = with_key(&app, &forge_key, upload).await.1["id"].as_str().unwrap().to_owned();
    let link = |state: &str| {
        let link = json!({ "kind": "merge_request", "url": "https://g.example/pr/1", "state": state,
            "head": "abcdef0", "ci_status": "success", "mergeable": true, "attachment": file });
        TestRequest::put().uri(&format!("{issue}/external_links")).set_json(link)
    };
    for key in [&fixer_key, &own] {
        assert_eq!(with_key(&app, key, link("open")).await.0, 200);
    }
    assert!(memory.data().judged.is_empty());
    for state in ["open", "draft", "merged"] {
        assert_eq!(with_key(&app, &forge_key, link(state)).await.0, 200);
    }
    let judged = memory.data().judged.clone();
    assert_eq!(judged.len(), 2, "a draft too, not what is over");
    let read = judged[0].touched.clone().unwrap();
    assert_eq!((read.paths.len(), read.lines, judged[0].diff.len()), (1, 2, 64));
    assert!(judged[0].place.contains("/one/issue/"), "{}", judged[0].place);

    // Whoever else writes the link is not told to merge what a rule asked for.
    let asked = bento_domain::LinkMerge {
        head: "abcdef0".into(),
        by: None,
        rule: Some(bento_domain::RuleSignature { name: "Docs".into(), author: MemberId::new() }),
        diff: Some("x".into()),
        at: DateTime::UNIX_EPOCH,
        message: "m".into(),
        state: bento_domain::MergeState::Asked,
        refusal: None,
        via: None,
    };
    for (_, link) in &mut memory.data().external_links {
        link.merge = Some(asked.clone());
    }
    assert_eq!(with_key(&app, &own, link("open")).await.1["merge"], Value::Null);
    assert_eq!(ann.json(Method::DELETE, &one, Value::Null).await.0, 204);
}
