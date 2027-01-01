//! The states of a team, as its people edit them (#403).

use super::*;

#[actix_web::test]
async fn the_people_of_a_team_edit_its_states() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let doing = teams[0]["id"].as_str().unwrap();
    let states = format!("{ws}/teams/{doing}/states");
    let new = |name: &str, category: &str| json!({ "name": name, "category": category, "color": "#26B5CE" });

    let (status, all) = ann.json(Method::POST, &states, new(" QA ", "started")).await;
    let qa = all[1].clone();
    assert_eq!((status, &qa["name"], &qa["color"]), (200, &json!("QA"), &json!("#26b5ce")), "trimmed, lower case");
    let qa = format!("{states}/{}", qa["id"].as_str().unwrap());
    assert_eq!(ann.json(Method::POST, &states, new("qa", "completed")).await.0, 409, "taken, whatever its case");
    for wrong in [new("  ", "started"), new(&"x".repeat(65), "started"), json!({ "name": "A", "category": "started" })]
    {
        assert!([400, 422].contains(&ann.json(Method::POST, &states, wrong).await.0));
    }
    assert!([400, 422].contains(&ann.json(Method::POST, &states, new("A", "paused")).await.0), "no other category");
    let red = json!({ "name": "A", "category": "started", "color": "red" });
    assert_eq!(ann.json(Method::POST, &states, red).await.0, 422);

    let change = json!({ "name": "Testing", "role": "review", "place": 0 });
    let (status, all) = ann.json(Method::PATCH, &qa, change).await;
    assert_eq!((status, &all[1]["name"], &all[1]["role"]), (200, &json!("Testing"), &json!("review")));
    assert_eq!(ann.json(Method::PATCH, &qa, json!({ "role": "done" })).await.0, 422, "not a completed one");
    assert_eq!(ann.json(Method::PATCH, &qa, json!({ "name": "" })).await.0, 422);
    assert_eq!(ann.json(Method::PATCH, &qa, json!({ "color": "#12" })).await.0, 422);
    let category = ann.json(Method::PATCH, &qa, json!({ "category": "completed" })).await.0;
    assert!([400, 422].contains(&category), "it stays in its category");
    let unknown = format!("{states}/{}", uuid::Uuid::now_v7());
    assert_eq!(ann.json(Method::PATCH, &unknown, json!({ "name": "X" })).await.0, 404);

    let delete = async |path: String| ann.json(Method::DELETE, &path, Value::Null).await;
    assert_eq!(delete(qa.clone()).await.0, 422, "says where the issues go");
    assert_eq!(delete(format!("{qa}?to={}", uuid::Uuid::now_v7())).await.0, 422);
    assert_eq!(delete(format!("{unknown}?to={doing}")).await.0, 404);
    let (status, left) = delete(format!("{qa}?to={doing}")).await;
    assert_eq!((status, left.as_array().unwrap().len()), (200, 1));
    let (_, all) = ann.json(Method::POST, &states, new("Done", "completed")).await;
    let done = all[1]["id"].as_str().unwrap();
    let (status, why) = delete(format!("{states}/{doing}?to={done}")).await;
    assert_eq!(status, 409, "the only one of its category: {why}");
}

#[actix_web::test]
async fn guests_strangers_and_keys_that_read_do_not_edit_states() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let bob_id = memory.data().users.iter().find(|(u, _)| u.email == "bob@b.c").unwrap().0.id;
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    let (_, teams) = ann.json(Method::POST, &format!("{ws}/teams"), hidden).await;
    let [open, hidden] = [0, 1].map(|n| teams[n]["id"].as_str().unwrap().to_owned());

    // What the three ways to edit the states of a team answer.
    let tried = async |who: &Client<'_, _>, team: &str| {
        let states = format!("{ws}/teams/{team}/states");
        let new = json!({ "name": "QA", "category": "started", "color": "#26b5ce" });
        [
            who.json(Method::POST, &states, new).await.0,
            who.json(Method::PATCH, &format!("{states}/{team}"), json!({ "color": "#26b5ce" })).await.0,
            who.json(Method::DELETE, &format!("{states}/{team}?to={team}"), Value::Null).await.0,
        ]
    };
    assert_eq!(tried(&bob, &open).await, [404; 3], "another workspace");
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    assert_eq!(tried(&bob, &hidden).await, [404; 3], "a private team");
    assert_eq!(tried(&bob, &open).await, [403; 3], "not in the team");
    let join = |role: Role| {
        let mut data = memory.data();
        data.workspaces[0].1.iter_mut().filter(|(id, _)| *id == bob_id).for_each(|(_, r)| *r = role);
        data.teams.iter_mut().filter(|t| !t.3.contains(&MemberId(bob_id.0))).for_each(|t| t.3.push(MemberId(bob_id.0)));
    };
    join(Role::Guest);
    assert_eq!(tried(&bob, &open).await, [403; 3], "a guest, in the team");
    assert_eq!(bob.json(Method::GET, &format!("{ws}/teams/{open}/states"), Value::Null).await.0, 200, "reads them");

    let made =
        ann.json(Method::POST, &format!("{ws}/api-keys"), json!({ "name": "R", "scope": "read", "days": 30 })).await.1;
    let path = format!("{ws}/teams/{open}/states");
    let new = json!({ "name": "QA", "category": "started", "color": "#26b5ce" });
    let asked = TestRequest::with_uri(&path).method(Method::POST).set_json(new);
    assert_eq!(with_key(&app, made["token"].as_str().unwrap(), asked).await.0, 403, "a key that only reads");

    join(Role::Member);
    assert_eq!(tried(&bob, &open).await, [200, 200, 422], "a member of the team");
    assert_eq!(tried(&bob, &hidden).await, [200, 200, 422]);
}
