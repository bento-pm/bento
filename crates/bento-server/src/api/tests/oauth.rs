//! OAuth for `/mcp`, in process: a client registers, a person allows it, it trades the code for tokens.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

use super::*;

const VERIFIER: &str = "a-verifier-of-43-characters-at-the-least-ok";
const REDIRECT: &str = "http://127.0.0.1/cb";

fn challenge() -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER))
}

async fn status_and_location<S, B>(app: &S, request: TestRequest) -> (u16, String)
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let response = app.call(request.to_request()).await.unwrap();
    let to = response.headers().get("Location").map(|l| l.to_str().unwrap().to_owned()).unwrap_or_default();
    (response.status().as_u16(), to)
}

/// A workspace of ann's, and a client registered to come back to `REDIRECT`.
async fn ready<S, B>(app: &S, ann: &Client<'_, S>) -> (String, String)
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
    let sent =
        json!({ "redirect_uris": [REDIRECT], "client_name": "Claude Code", "token_endpoint_auth_method": "none" });
    let response = app.call(TestRequest::post().uri("/oauth/register").set_json(sent).to_request()).await.unwrap();
    assert_eq!(response.status(), 201);
    let client: Value = serde_json::from_slice(&read_body(response).await).unwrap();
    assert_eq!(client["token_endpoint_auth_method"], "none");
    (workspace, client["client_id"].as_str().unwrap().to_owned())
}

fn authorize(client: &str, redirect: &str) -> TestRequest {
    let query = [
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", redirect),
        ("code_challenge", &challenge()),
        ("code_challenge_method", "S256"),
        ("state", "xyz"),
        ("resource", "http://localhost:8080/mcp"),
    ];
    let query = query.iter().map(|(k, v)| format!("{k}={}", urlencode(v))).collect::<Vec<_>>().join("&");
    TestRequest::with_uri(&format!("/oauth/authorize?{query}"))
}

fn urlencode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// The request token of the consent page ann is sent to.
async fn consent<S, B>(ann: &Client<'_, S>, client: &str) -> String
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let (status, to) =
        status_and_location(ann.app, authorize(client, "http://127.0.0.1:51234/cb").cookie_0_18(ann.cookie.clone()))
            .await;
    assert_eq!(status, 303);
    to.strip_prefix("/oauth/consent?request=").unwrap().to_owned()
}

/// The code ann's answer sends back, for `scope`.
async fn allowed<S, B>(ann: &Client<'_, S>, client: &str, workspace: &str, scope: &str) -> String
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let request = consent(ann, client).await;
    let body = json!({ "workspace": workspace, "scope": scope });
    let (status, said) = ann.json(Method::POST, &format!("/api/v1/oauth/requests/{request}/allow"), body).await;
    assert_eq!(status, 200);
    let back = url::Url::parse(said["redirect_to"].as_str().unwrap()).unwrap();
    assert_eq!(back.port(), Some(51234), "the port it asked for");
    let pairs: HashMap<String, String> = back.query_pairs().into_owned().collect();
    assert_eq!((pairs["state"].as_str(), pairs["iss"].as_str()), ("xyz", "http://localhost:8080"));
    pairs["code"].clone()
}

async fn trade<S, B>(app: &S, form: &[(&str, &str)]) -> (u16, Value)
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let response = app.call(TestRequest::post().uri("/oauth/token").set_form(form).to_request()).await.unwrap();
    let status = response.status().as_u16();
    (status, serde_json::from_slice(&read_body(response).await).unwrap())
}

async fn tokens<S, B>(app: &S, client: &str, code: &str, verifier: &str) -> (u16, Value)
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", "http://127.0.0.1:51234/cb"),
        ("client_id", client),
        ("code_verifier", verifier),
        ("resource", "http://localhost:8080/mcp"),
    ];
    trade(app, &form).await
}

fn whoami() -> TestRequest {
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "whoami" } });
    TestRequest::post().uri("/mcp").set_json(call)
}

#[actix_web::test]
async fn a_client_finds_the_server_from_the_401_of_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);

    let response = app.call(whoami().to_request()).await.unwrap();
    let challenge = response.headers().get("WWW-Authenticate").unwrap().to_str().unwrap().to_owned();
    assert!(
        challenge.contains(r#"resource_metadata="http://localhost:8080/.well-known/oauth-protected-resource/mcp""#)
    );
    for path in ["/.well-known/oauth-protected-resource/mcp", "/.well-known/oauth-protected-resource"] {
        let response = app.call(TestRequest::with_uri(path).to_request()).await.unwrap();
        let said: Value = serde_json::from_slice(&read_body(response).await).unwrap();
        assert_eq!(said["resource"], "http://localhost:8080/mcp");
        assert_eq!(said["authorization_servers"], json!(["http://localhost:8080"]));
    }
    let response = app.call(TestRequest::with_uri("/.well-known/oauth-authorization-server").to_request()).await;
    let said: Value = serde_json::from_slice(&read_body(response.unwrap()).await).unwrap();
    assert_eq!(said["issuer"], "http://localhost:8080");
    assert_eq!(said["token_endpoint"], "http://localhost:8080/oauth/token");
    assert_eq!(said["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(said["client_id_metadata_document_supported"], true);
}

#[actix_web::test]
async fn a_client_allowed_acts_as_its_member_and_rotates_its_refresh_token() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let (workspace, client) = ready(&app, &ann).await;

    // Signed out, the person signs in first, then comes back to the consent page.
    let (status, to) = status_and_location(&app, authorize(&client, REDIRECT)).await;
    assert_eq!(status, 303);
    assert!(to.starts_with("http://localhost:8080/login?next=%2Foauth%2Fconsent%3Frequest%3D"), "{to}");

    let request = consent(&ann, &client).await;
    let (status, asked) = ann.send(TestRequest::with_uri(&format!("/api/v1/oauth/requests/{request}"))).await;
    assert_eq!((status, &asked["client_name"]), (200, &json!("Claude Code")));
    assert!(asked["workspaces"].as_array().unwrap().iter().any(|w| w["id"] == json!(workspace)));

    let code = allowed(&ann, &client, &workspace, "write").await;
    let (status, issued) = tokens(&app, &client, &code, VERIFIER).await;
    assert_eq!((status, &issued["token_type"], &issued["expires_in"]), (200, &json!("Bearer"), &json!(3600)));
    let access = issued["access_token"].as_str().unwrap().to_owned();
    let refresh = issued["refresh_token"].as_str().unwrap().to_owned();
    assert!(access.starts_with("bento_at_") && refresh.starts_with("bento_rt_"));
    assert!(memory.data().oauth_tokens.iter().all(|t| t.0 != access && t.0 != refresh), "only the hashes are kept");
    assert_eq!(tokens(&app, &client, &code, VERIFIER).await.1["error"], "invalid_grant", "a code works once");

    let said = with_key(&app, &access, whoami()).await.1;
    assert_eq!(said["result"]["structuredContent"]["access"], "read-write");
    assert_eq!(said["result"]["structuredContent"]["workspace"]["id"], json!(workspace));
    assert_eq!(with_key(&app, &refresh, whoami()).await.0, 401, "a refresh token is not an access token");
    let read = with_key(&app, &access, TestRequest::with_uri(&format!("/api/v1/oauth/requests/{request}"))).await;
    assert_eq!(read.0, 403, "consent is for a person, signed in");
    // Never what a key cannot: another key.
    let keys = TestRequest::post().uri(&format!("/api/v1/workspaces/{workspace}/api-keys"));
    assert_eq!(with_key(&app, &access, keys.set_json(json!({ "name": "CI", "scope": "write" }))).await.0, 403);

    let refreshed = async |old: &str| {
        trade(&app, &[("grant_type", "refresh_token"), ("refresh_token", old), ("client_id", &client)]).await
    };
    let (status, again) = refreshed(&refresh).await;
    assert_eq!((status, &again["scope"]), (200, &json!("read write")));
    let (access, newer) =
        (again["access_token"].as_str().unwrap().to_owned(), again["refresh_token"].as_str().unwrap());
    assert_eq!(with_key(&app, &access, whoami()).await.0, 200);
    let (status, said) = refreshed(&refresh).await;
    assert_eq!((status, &said["error"]), (400, &json!("invalid_grant")), "the old one stops working");
    assert_eq!(with_key(&app, &access, whoami()).await.0, 401, "and its reuse revokes the grant");
    assert_eq!(refreshed(newer).await.0, 400);
}

#[actix_web::test]
async fn a_wrong_verifier_or_redirect_uri_gets_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let (workspace, client) = ready(&app, &ann).await;

    let code = allowed(&ann, &client, &workspace, "read").await;
    let wrong = "another-verifier-of-43-characters-at-least-";
    assert_eq!(tokens(&app, &client, &code, wrong).await.1["error"], "invalid_grant");
    assert_eq!(tokens(&app, &client, &code, VERIFIER).await.0, 400, "the code is gone");

    let elsewhere = authorize(&client, "http://evil.example/cb").cookie_0_18(ann.cookie.clone());
    let (status, to) = status_and_location(&app, elsewhere).await;
    assert_eq!((status, to.as_str()), (400, ""), "never sent to a URI the client did not register");
    let (status, _) =
        status_and_location(&app, authorize(&client, "http://127.0.0.1/other").cookie_0_18(ann.cookie.clone())).await;
    assert_eq!(status, 400);
    let (status, _) = status_and_location(&app, authorize("unknown", REDIRECT)).await;
    assert_eq!(status, 400);

    let plain = TestRequest::with_uri(&format!(
        "/oauth/authorize?response_type=code&client_id={client}&redirect_uri={}&code_challenge=abc&code_challenge_method=plain&state=s",
        urlencode(REDIRECT)
    ));
    let (status, to) = status_and_location(&app, plain).await;
    assert_eq!(status, 303);
    assert!(to.starts_with("http://127.0.0.1/cb?error=invalid_request&") && to.contains("state=s"), "{to}");
    let other =
        TestRequest::post().uri("/oauth/register").set_json(json!({ "redirect_uris": ["http://evil.example/cb"] }));
    assert_eq!(app.call(other.to_request()).await.unwrap().status(), 400);
}

#[actix_web::test]
async fn a_person_denies_or_revokes_and_a_reader_does_not_write() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let (workspace, client) = ready(&app, &ann).await;

    let request = consent(&ann, &client).await;
    let (status, said) = ann.send(TestRequest::delete().uri(&format!("/api/v1/oauth/requests/{request}"))).await;
    assert_eq!(status, 200);
    assert_eq!(
        said["redirect_to"],
        "http://127.0.0.1:51234/cb?error=access_denied&state=xyz&iss=http%3A%2F%2Flocalhost%3A8080"
    );
    assert_eq!(ann.send(TestRequest::with_uri(&format!("/api/v1/oauth/requests/{request}"))).await.0, 404);

    let code = allowed(&ann, &client, &workspace, "read").await;
    let access = tokens(&app, &client, &code, VERIFIER).await.1["access_token"].as_str().unwrap().to_owned();
    let labels = format!("/api/v1/workspaces/{workspace}/labels");
    assert_eq!(with_key(&app, &access, TestRequest::with_uri(&labels)).await.0, 200);
    let bug = TestRequest::post().uri(&labels).set_json(json!({ "name": "Bug", "color": "#eb5757" }));
    assert_eq!(with_key(&app, &access, bug).await.0, 403, "it only reads");
    assert_eq!(with_key(&app, &access, whoami()).await.1["result"]["structuredContent"]["access"], "read");

    let grants = format!("/api/v1/workspaces/{workspace}/oauth-grants");
    let (status, listed) = ann.send(TestRequest::with_uri(&grants)).await;
    assert_eq!((status, &listed[0]["client_name"], &listed[0]["scope"]), (200, &json!("Claude Code"), &json!("read")));
    assert!(listed[0]["last_used_at"].is_string());
    assert_eq!(with_key(&app, &access, TestRequest::with_uri(&grants)).await.0, 403, "a token does not list them");
    let id = listed[0]["id"].as_str().unwrap();
    let (status, left) = ann.send(TestRequest::delete().uri(&format!("{grants}/{id}"))).await;
    assert_eq!((status, left), (200, json!([])));
    assert_eq!(with_key(&app, &access, whoami()).await.0, 401, "revoked");
    assert_eq!(ann.send(TestRequest::delete().uri(&format!("{grants}/{id}"))).await.0, 404);
}
