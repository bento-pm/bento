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
    authorize_for(client, redirect, "")
}

fn authorize_for(client: &str, redirect: &str, scope: &str) -> TestRequest {
    let query = [
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", redirect),
        ("code_challenge", &challenge()),
        ("code_challenge_method", "S256"),
        ("state", "xyz"),
        ("scope", scope),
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
    consent_for(ann, client, "").await
}

async fn consent_for<S, B>(ann: &Client<'_, S>, client: &str, scope: &str) -> String
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let (status, to) = status_and_location(
        ann.app,
        authorize_for(client, "http://127.0.0.1:51234/cb", scope).cookie_0_18(ann.cookie.clone()),
    )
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

/// A token of `who`'s, for a client that asks for `scope` and gets `given`.
async fn granted<S, B>(who: &Client<'_, S>, client: &str, scope: &str, given: Value) -> (Value, String)
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let request = consent_for(who, client, scope).await;
    let (status, said) = who.json(Method::POST, &format!("/api/v1/oauth/requests/{request}/allow"), given).await;
    assert_eq!(status, 200, "{said}");
    let back = url::Url::parse(said["redirect_to"].as_str().unwrap()).unwrap();
    let code = back.query_pairs().find(|(k, _)| k == "code").unwrap().1.into_owned();
    let issued = tokens(who.app, client, &code, VERIFIER).await.1;
    let access = issued["access_token"].as_str().unwrap().to_owned();
    (issued, access)
}

#[actix_web::test]
async fn a_person_allows_no_more_than_what_is_asked() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let (workspace, client) = ready(&app, &ann).await;

    for (asks, access, sessions) in
        [("", true, false), ("offline_access", true, false), ("sessions", false, true), ("read sessions", true, true)]
    {
        let request = consent_for(&ann, &client, asks).await;
        let at = format!("/api/v1/oauth/requests/{request}");
        let asked = ann.send(TestRequest::with_uri(&at)).await.1;
        assert_eq!((&asked["access"], &asked["sessions"]), (&json!(access), &json!(sessions)), "{asks}");
        let mut more = vec![json!({ "workspace": workspace })];
        if !access {
            more.push(json!({ "workspace": workspace, "scope": "read", "sessions": true }));
        }
        if !sessions {
            more.push(json!({ "workspace": workspace, "scope": "read", "sessions": true }));
        }
        for sent in more {
            assert_eq!(ann.json(Method::POST, &format!("{at}/allow"), sent.clone()).await.0, 422, "{asks}: {sent}");
        }
    }
    let both = json!({ "workspace": workspace, "scope": "write", "sessions": true });
    let (issued, access) = granted(&ann, &client, "write sessions", both).await;
    assert_eq!(issued["scope"], "read write sessions");
    assert_eq!(with_key(&app, &access, whoami()).await.1["result"]["structuredContent"]["access"], "read-write");
    let listed = ann.send(TestRequest::with_uri(&format!("/api/v1/workspaces/{workspace}/oauth-grants"))).await.1;
    assert_eq!((&listed[0]["scope"], &listed[0]["sessions"]), (&json!("write"), &json!(true)));
}

#[actix_web::test]
async fn a_sessions_token_runs_the_interactive_sessions_its_person_started_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let (id, client) = ready(&app, &ann).await;
    let ws = format!("/api/v1/workspaces/{id}");
    let user = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    {
        let mut data = memory.data();
        let at = data.workspaces.iter().position(|(w, _, _)| w.id.to_string() == id).unwrap();
        data.workspaces[at].1.push((user, Role::Member));
        let of = data.workspaces[at].0.id;
        data.teams.iter_mut().find(|t| t.0 == of).unwrap().3.push(MemberId(user.0));
    }
    let bob = sign_in_as(&app, "bob@b.c").await;
    let team = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await.1[0]["id"].as_str().unwrap().to_owned();
    let mut agents = Vec::new();
    for (name, mode) in [("Shell", "interactive"), ("Robot", "headless")] {
        let made = ann.json(Method::POST, &format!("{ws}/agents"), json!({ "name": name, "mode": mode })).await.1;
        let agent = made["agent"]["id"].as_str().unwrap().to_owned();
        let grant = json!({ "member": user.0.to_string() });
        assert!(ann.json(Method::POST, &format!("{ws}/agents/{agent}/grants"), grant).await.0 < 300);
        agents.push(agent);
    }
    // One session per issue: each its own agent and person.
    let mut runs = Vec::new();
    for (who, agent) in [(&bob, &agents[0]), (&ann, &agents[0]), (&bob, &agents[1])] {
        let made = ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "T" })).await.1;
        let on = format!("{ws}/issues/{}/agent-sessions", made["identifier"].as_str().unwrap());
        let (status, made) = who.json(Method::POST, &on, json!({ "agent": agent })).await;
        assert_eq!(status, 200, "{made}");
        runs.push(made[0]["id"].as_str().unwrap().to_owned());
    }
    let [mine, anns, headless] = [&runs[0], &runs[1], &runs[2]];
    let (issued, token) = granted(&bob, &client, "sessions", json!({ "workspace": id, "sessions": true })).await;
    assert_eq!(issued["scope"], "sessions");
    let call = async |method: Method, path: &str, body: Value| {
        let request = TestRequest::with_uri(&format!("{ws}{path}")).method(method).set_json(body);
        with_key(&app, &token, request).await
    };
    let claim = async |session: Option<&String>| {
        let sent = json!({ "name": "browser", "session": session, "wait": 0 });
        call(Method::POST, "/agent-sessions/claim", sent).await
    };

    assert_eq!(claim(None).await.0, 422, "it says which");
    for other in [anns, headless] {
        assert_eq!(claim(Some(other)).await.0, 404);
        assert_eq!(call(Method::GET, &format!("/agent-sessions/{other}"), Value::Null).await.0, 404);
    }
    let (status, read) = call(Method::GET, &format!("/agent-sessions/{mine}"), Value::Null).await;
    assert_eq!((status, &read["issue"]["title"]), (200, &json!("T")), "{read}");
    let (status, taken) = claim(Some(mine)).await;
    assert_eq!(status, 200, "{taken}");
    let at = |what: &str| format!("/agent-sessions/{mine}{what}?claim={}", taken["claim"].as_str().unwrap());
    assert_eq!(call(Method::POST, &at("/heartbeat"), Value::Null).await.0, 200);
    let steps = json!({ "steps": [{ "kind": "message", "text": "Hi" }] });
    assert_eq!(call(Method::POST, &at("/steps"), steps).await.0, 200);
    let step = memory.data().events.iter().rfind(|e| e.name == "agent_session.step").cloned().unwrap();
    assert_eq!(step.actor.unwrap().to_string(), agents[0], "the agent's, as from its own key");
    let waits = json!({ "status": "waiting", "waiting_for": "Which?" });
    assert_eq!(call(Method::PATCH, &at(""), waits).await.0, 200);

    // Every other route of the API, and /mcp.
    let (mut tried, mut open) = (Vec::new(), Vec::new());
    let own = ["claim", "{session}", "heartbeat", "steps", "evidence", "finish"];
    let spec: Value = serde_json::from_str(include_str!("../../../../../openapi.json")).unwrap();
    for (path, operations) in spec["paths"].as_object().unwrap() {
        let runs = path.strip_prefix("/api/v1/workspaces/{id}/agent-sessions/");
        let mine = runs.is_some_and(|rest| own.contains(&rest.rsplit('/').next().unwrap()));
        for (method, operation) in operations.as_object().unwrap() {
            if mine || operation["security"].as_array().is_none_or(Vec::is_empty) {
                continue;
            }
            let mut to = path.replacen("{id}", &id, 1);
            while let Some((before, rest)) = to.split_once('{') {
                to = format!("{before}{}{}", uuid::Uuid::now_v7(), rest.split_once('}').unwrap().1);
            }
            let method = Method::from_bytes(method.to_uppercase().as_bytes()).unwrap();
            let request = TestRequest::with_uri(&to).method(method.clone()).set_json(json!({}));
            let status = with_status(&app, &token, request).await;
            if !(400..500).contains(&status) {
                open.push(format!("{method} {path}"));
            }
            tried.push(path);
        }
    }
    assert!(tried.len() > 100, "{tried:?}");
    let public = [
        "GET /api/v1/instance",
        "DELETE /api/v1/session",
        "GET /auth/callback",
        "GET /auth/start/{id}",
        "GET /health",
        "GET /ready",
    ];
    assert_eq!(open, public, "only what is open to anyone, signed in or not");
    for path in ["/teams", "/agents", "/agent-sessions/seen", "/runners", "/search?q=T"] {
        assert_eq!(call(Method::GET, path, Value::Null).await.0, 403, "{path}");
    }
    assert_eq!(with_key(&app, &token, whoami()).await.0, 403);

    // They lose the agent: it stops at the next call.
    memory.data().agents.iter_mut().for_each(|a| a.1.grants.clear());
    assert_eq!(call(Method::POST, &at("/heartbeat"), Value::Null).await.0, 404);
    assert_eq!(call(Method::POST, &at("/finish"), json!({ "status": "succeeded" })).await.0, 404);
}

/// Only the status: some answers are not JSON.
async fn with_status<S, B>(app: &S, token: &str, request: TestRequest) -> u16
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let request = request.insert_header(("Authorization", format!("Bearer {token}")));
    app.call(request.to_request()).await.map_or_else(|e| e.as_response_error().status_code(), |r| r.status()).as_u16()
}
