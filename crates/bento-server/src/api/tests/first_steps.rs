//! From an empty workspace to a first agent (#320).

use super::*;

#[actix_web::test]
async fn only_its_admins_see_the_first_steps_and_put_them_away() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let id = made["current_workspace"].as_str().unwrap().to_owned();
    let shown = |account: &Value| {
        let all = account["workspaces"].as_array().unwrap();
        all.iter().find(|w| w["id"] == json!(id)).unwrap()["first_steps"].clone()
    };
    assert_eq!(shown(&made), json!(true));
    let ws = format!("/api/v1/workspaces/{id}");
    let at = format!("{ws}/first-steps");

    let (status, steps) = ann.json(Method::GET, &at, Value::Null).await;
    assert_eq!((status, &steps["agent"], &steps["approved"]), (200, &Value::Null, &json!(false)));
    assert!(steps["url"].as_str().unwrap().starts_with("http"), "where a machine calls");
    let agent = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": "R", "mode": "interactive" })).await.1;
    assert_eq!(ann.json(Method::GET, &at, Value::Null).await.1["agent"]["name"], json!("R"));

    let key = agent["token"].as_str().unwrap();
    for method in [Method::GET, Method::DELETE] {
        assert_eq!(bob.json(method.clone(), &at, Value::Null).await.0, 403, "not one of its admins");
        let asked = TestRequest::with_uri(&at).method(method);
        assert!([401, 403].contains(&with_key(&app, key, asked).await.0), "never with a key");
    }
    let (status, account) = ann.json(Method::DELETE, &at, Value::Null).await;
    assert_eq!((status, shown(&account)), (200, json!(false)));
}
