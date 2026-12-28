//! What agents may spend (#319).

use super::*;

#[actix_web::test]
async fn only_an_admin_signed_in_sets_what_agents_may_spend() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let ws = format!("/api/v1/workspaces/{}", made["current_workspace"].as_str().unwrap());
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let agent = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "headless" })).await.1;
    let key = agent["token"].as_str().unwrap();
    let (whole, own) = (format!("{ws}/budget"), format!("{ws}/teams/{team}/budget"));
    let limits = json!({ "session_micros": 5_000_000, "month_micros": null, "running": 2, "priced_only": true });

    for at in [&whole, &own] {
        let (status, read) = ann.json(Method::GET, at, Value::Null).await;
        assert_eq!((status, &read["budget"]["session_micros"]), (200, &Value::Null), "no limit at first");
        let (status, saved) = ann.json(Method::PUT, at, limits.clone()).await;
        assert_eq!((status, &saved["budget"]), (200, &limits));
        for wrong in [json!({ "session_micros": 0 }), json!({ "month_micros": -1 }), json!({ "running": 0 })] {
            assert_eq!(ann.json(Method::PUT, at, wrong).await.0, 422);
        }
        assert_eq!(bob.json(Method::GET, at, Value::Null).await.0, 404, "not in the workspace");
        let set = TestRequest::put().uri(at).set_json(json!({}));
        assert!([401, 403].contains(&with_key(&app, key, set).await.0), "never with a key");
        assert_eq!(ann.json(Method::GET, at, Value::Null).await.1["budget"], limits, "nothing changed");
    }
    assert_eq!(with_key(&app, key, TestRequest::with_uri(&own)).await.0, 200, "an agent may know its limits");
}
