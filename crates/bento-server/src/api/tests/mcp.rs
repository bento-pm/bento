//! `/mcp`, in process.

use super::*;

/// A workspace of ann's, and a key of hers with `scope`.
async fn key_of_ann<S, B>(ann: &Client<'_, S>, scope: &str) -> String
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let workspace = made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == "one").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let made = json!({ "name": "MCP", "scope": scope });
    let made = ann.json(Method::POST, &format!("/api/v1/workspaces/{workspace}/api-keys"), made).await.1;
    made["token"].as_str().unwrap().to_owned()
}

pub(super) fn rpc(method: &str, params: Value) -> TestRequest {
    TestRequest::post().uri("/mcp").set_json(json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
}

#[actix_web::test]
async fn a_client_shakes_hands_and_asks_who_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let token = key_of_ann(&ann, "read").await;

    let (status, said) = with_key(&app, &token, rpc("initialize", json!({ "protocolVersion": "2025-06-18" }))).await;
    assert_eq!(status, 200);
    assert_eq!(said["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(said["result"]["serverInfo"]["name"], "bento");
    let (status, _) = with_key(&app, &token, rpc("initialize", json!({ "protocolVersion": "1999-01-01" }))).await;
    assert_eq!(status, 200, "an unknown version gets ours");

    let note =
        TestRequest::post().uri("/mcp").set_json(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    assert_eq!(with_key(&app, &token, note).await.0, 202);
    assert_eq!(with_key(&app, &token, rpc("ping", json!({}))).await.1["result"], json!({}));

    let tools = with_key(&app, &token, rpc("tools/list", json!({}))).await.1;
    let tools = tools["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "whoami" && t["inputSchema"]["type"] == "object"));

    let said = with_key(&app, &token, rpc("tools/call", json!({ "name": "whoami" }))).await.1;
    let result = &said["result"];
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["workspace"]["url_key"], "one");
    assert_eq!(result["structuredContent"]["access"], "read");
    assert_eq!(result["structuredContent"]["member"]["kind"], "person");
    assert!(result["content"][0]["text"].as_str().unwrap().contains("read"));

    let said = with_key(&app, &token, rpc("tools/call", json!({ "name": "nothing" }))).await.1;
    assert_eq!(said["error"]["code"], -32602);
    let said = with_key(&app, &token, rpc("resources/list", json!({}))).await.1;
    assert_eq!(said["error"]["code"], -32601);
    let garbage = TestRequest::post().uri("/mcp").set_payload("{").insert_header(("Content-Type", "application/json"));
    assert_eq!(with_key(&app, &token, garbage).await.1["error"]["code"], -32700);
    assert_eq!(with_key(&app, &token, TestRequest::get().uri("/mcp")).await.0, 405);
}

#[actix_web::test]
async fn only_a_key_gets_in_and_never_from_another_site() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let token = key_of_ann(&ann, "write").await;

    let response = app.call(rpc("ping", json!({})).to_request()).await.unwrap();
    assert_eq!(response.status(), 401);
    assert!(response.headers().get("WWW-Authenticate").unwrap().to_str().unwrap().starts_with("Bearer"));
    assert_eq!(ann.send(rpc("ping", json!({}))).await.0, 401, "a session cookie is not a key");
    assert_eq!(with_key(&app, "bento_nope", rpc("ping", json!({}))).await.0, 401);

    let elsewhere = rpc("ping", json!({})).insert_header(("Origin", "https://evil.example"));
    assert_eq!(with_key(&app, &token, elsewhere).await.0, 403);
    let here = rpc("ping", json!({})).insert_header(("Origin", "http://localhost:8080"));
    assert_eq!(with_key(&app, &token, here).await.0, 200);
    let said = with_key(&app, &token, rpc("tools/call", json!({ "name": "whoami" }))).await.1;
    assert_eq!(said["result"]["structuredContent"]["access"], "read-write");
}
