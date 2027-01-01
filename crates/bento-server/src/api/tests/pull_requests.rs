//! Where the issues of a team go along with their pull requests (#406).

use super::*;

#[actix_web::test]
async fn the_people_of_a_team_choose_where_its_pull_requests_move_its_issues() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    memory.add_user("eve@b.c", false);
    let app = app!(stores, files);
    let [ann, bob, eve] =
        [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await, sign_in_as(&app, "eve@b.c").await];
    let new = |name: &str| json!({ "name": name, "url_key": name, "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", new("one")).await.1;
    let ws = format!("/api/v1/workspaces/{}", made["current_workspace"].as_str().unwrap());
    eve.json(Method::POST, "/api/v1/workspaces", new("two")).await;
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let path = format!("{ws}/teams/{team}/pull_requests");
    let none = json!({ "draft": null, "open": null, "merged": null, "merged_completes": true });
    assert_eq!(ann.send(TestRequest::with_uri(&path)).await, (200, none.clone()), "what happens without a choice");

    let all = json!({ "draft": team, "open": team, "merged": team, "merged_completes": false });
    assert_eq!(ann.json(Method::PUT, &path, all.clone()).await, (200, all.clone()));
    assert_eq!(ann.send(TestRequest::with_uri(&path)).await.1, all);
    for bad in [
        json!({ "draft": "soon", "open": null, "merged": null, "merged_completes": true }),
        json!({ "draft": null, "open": uuid::Uuid::now_v7(), "merged": null, "merged_completes": true }),
        json!({ "draft": null, "open": null, "merged": team, "merged_completes": true }),
    ] {
        assert_eq!(ann.json(Method::PUT, &path, bad.clone()).await.0, 422, "{bad}");
    }

    // Outside the team, a member reads; whoever is not in the workspace sees nothing of it.
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));
    assert_eq!(bob.send(TestRequest::with_uri(&path)).await, (200, all.clone()));
    assert_eq!(bob.json(Method::PUT, &path, none.clone()).await.0, 403);
    assert_eq!(eve.send(TestRequest::with_uri(&path)).await.0, 404);
    assert_eq!(eve.json(Method::PUT, &path, none.clone()).await.0, 404);

    // A private team is not there for those outside it.
    let secret = json!({ "name": "Secret", "key": "SEC", "private": true });
    let teams = ann.json(Method::POST, &format!("{ws}/teams"), secret).await.1;
    let hidden = teams.as_array().unwrap().iter().find(|team| team["key"] == "SEC").unwrap()["id"].as_str().unwrap();
    let hidden = format!("{ws}/teams/{hidden}/pull_requests");
    assert_eq!(ann.send(TestRequest::with_uri(&hidden)).await.0, 200);
    assert_eq!(bob.send(TestRequest::with_uri(&hidden)).await.0, 404);
    assert_eq!(bob.json(Method::PUT, &hidden, none).await.0, 404);
    assert_eq!(ann.send(TestRequest::with_uri(&path)).await.1, all, "nothing of it was written");
}
