//! Connecting a workspace to GitHub (ADR-0049). A server of the test stands in for GitHub.

use actix_web::{HttpResponse, HttpServer, web};
use aws_lc_rs::hmac;

use super::*;
use crate::github::GitHub;
use crate::github::tests::{claims, new_key};

/// What GitHub answers, and what it was asked.
struct Fake {
    pem: String,
    public: Vec<u8>,
    /// By path. What is not there is a 404.
    answers: Mutex<HashMap<&'static str, (u16, Value)>>,
    asked: Mutex<Vec<String>>,
}

impl Fake {
    fn say(&self, path: &'static str, status: u16, body: Value) {
        self.answers.lock().unwrap().insert(path, (status, body));
    }
}

/// The app itself signs in with its key, and an installation with its token.
async fn answer(req: HttpRequest, fake: Data<Fake>) -> HttpResponse {
    let path = req.path().to_owned();
    fake.asked.lock().unwrap().push(path.clone());
    let bearer = req.headers().get("Authorization").map_or("", |v| v.to_str().unwrap()).replace("Bearer ", "");
    let known = match path.as_str() {
        "/installation/repositories" => bearer == "ghs_one",
        path if path.starts_with("/app-manifests/") => bearer.is_empty(),
        _ => claims(&fake.public, &bearer).is_some_and(|claims| claims["iss"] == "42"),
    };
    if !known {
        return HttpResponse::Unauthorized().finish();
    }
    match fake.answers.lock().unwrap().get(path.as_str()) {
        Some((status, body)) => HttpResponse::build(StatusCode::from_u16(*status).unwrap()).json(body),
        None => HttpResponse::NotFound().finish(),
    }
}

fn github() -> (Data<Fake>, GitHub) {
    let (pem, public) = new_key();
    let made = json!({
        "id": 42, "slug": "bento-umami", "name": "Bento Umami", "pem": pem, "webhook_secret": null,
        "client_secret": "never kept", "owner": { "login": "ann" },
    });
    let answers = HashMap::from([("/app-manifests/c0de/conversions", (201, made))]);
    let fake = Data::new(Fake { pem, public, answers: Mutex::new(answers), asked: Mutex::default() });
    let shared = fake.clone();
    let server = HttpServer::new(move || App::new().app_data(shared.clone()).default_service(web::to(answer)))
        .workers(1)
        .bind(("127.0.0.1", 0))
        .unwrap();
    let at = format!("http://{}", server.addrs()[0]);
    actix_web::rt::spawn(server.run());
    (fake, GitHub::at(at))
}

fn installation(permissions: Value, suspended: Value) -> Value {
    json!([{
        "id": 9, "account": { "login": "umami", "type": "Organization" }, "suspended_at": suspended,
        "html_url": "https://github.com/organizations/umami/settings/installations/9", "permissions": permissions,
    }])
}

async fn a_workspace<S, B>(ann: &Client<'_, S>) -> String
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    let body = json!({ "name": "Umami <b>", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let one = made["workspaces"].as_array().unwrap().iter().find(|w| w["url_key"] == "one").unwrap();
    one["id"].as_str().unwrap().to_owned()
}

/// The steps as `status`, or `status:problem:detail`.
fn steps(read: &Value) -> Vec<String> {
    let say = |check: &Value| {
        let parts = ["status", "problem", "detail"].map(|name| check[name].as_str());
        parts.into_iter().flatten().collect::<Vec<_>>().join(":")
    };
    read["checks"].as_array().unwrap().iter().map(say).collect()
}

/// The status, the address it leads to, and the page.
async fn open<S, B>(app: &S, url: &str) -> (u16, String, String)
where
    S: Service<actix_http::Request, Response = ServiceResponse<B>, Error = Error>,
    B: MessageBody,
{
    // Nobody is signed in there.
    let path = url.strip_prefix("http://localhost:8080").unwrap_or(url);
    let answer = app.call(TestRequest::get().uri(path).to_request()).await.unwrap();
    let to = answer.headers().get("Location").map_or("", |v| v.to_str().unwrap()).to_owned();
    let status = answer.status().as_u16();
    (status, to, String::from_utf8(read_body(answer).await.to_vec()).unwrap())
}

#[actix_web::test]
async fn an_admin_connects_github_and_each_step_says_how_it_goes() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let (fake, github) = github();
    let app = app!(stores, files, crate::mail::Mail::with(None), github);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let workspace = a_workspace(&ann).await;
    let at = format!("/api/v1/workspaces/{workspace}/github");
    let read = async || {
        let (status, read) = ann.send(TestRequest::with_uri(&at)).await;
        assert_eq!(status, 200, "{read}");
        read
    };
    assert_eq!(read().await, json!({ "ready": true, "app": null, "checks": [], "accounts": [] }));

    // The organization goes in the address of a form.
    let start = async |organization: Value| {
        ann.json(Method::POST, &format!("{at}/setup"), json!({ "organization": organization })).await
    };
    for wrong in ["a/b", "a\"b", "-a", &"a".repeat(40)] {
        assert_eq!(start(json!(wrong)).await.0, 422, "{wrong}");
    }
    let (status, page, html) = open(&app, start(json!(" umami ")).await.1["url"].as_str().unwrap()).await;
    assert_eq!((status, page.as_str()), (200, ""));
    assert!(html.contains(r#"action="https://github.com/organizations/umami/settings/apps/new?state="#), "{html}");
    assert!(html.contains("&quot;issues&quot;:&quot;read&quot;") && !html.contains("hook_attributes"), "{html}");
    assert!(html.contains("Umami &lt;b&gt;") && !html.contains("<b>"), "{html}");

    let url = start(Value::Null).await.1["url"].as_str().unwrap().to_owned();
    assert!(open(&app, &url).await.2.contains(r#"action="https://github.com/settings/apps/new?state="#));
    let state = url.split_once("state=").unwrap().1;
    let back = |code: &str, state: &str| format!("/api/v1/github/callback?code={code}&state={state}");
    // A state Bento did not make, one that was changed, and a code that would lead elsewhere on GitHub.
    let changed = format!("A{state}");
    for (code, state) in [("c0de", "x"), ("c0de", ""), ("c0de", changed.as_str()), ("..%2Fapp", state), ("", state)] {
        assert_eq!(open(&app, &back(code, state)).await.0, 400, "{code} {state}");
    }
    assert!(fake.asked.lock().unwrap().is_empty(), "GitHub is not asked for those");
    assert_eq!(open(&app, &back("other", state)).await.0, 400, "a code GitHub does not know");

    let (status, to, _) = open(&app, &back("c0de", state)).await;
    assert_eq!((status, to.as_str()), (303, "https://github.com/apps/bento-umami/installations/new"));
    assert_eq!(open(&app, &back("c0de", state)).await.0, 400, "it has one");
    assert_eq!(start(Value::Null).await.0, 409);
    let id = WorkspaceId(workspace.parse().unwrap());
    let kept = memory.data().github[&id].clone();
    assert!(kept.sealed_secret.is_none(), "no webhook: GitHub cannot reach localhost");
    let seal = crate::webhooks::Seal::new(TEST_KEY).unwrap();
    assert_eq!(seal.open(&kept.sealed_key).unwrap(), fake.pem.as_bytes(), "kept sealed");
    assert!(!kept.sealed_key.windows(20).any(|part| part == &fake.pem.as_bytes()[40..60]));

    // Then each step, as things change on GitHub.
    let gone = read().await;
    assert_eq!(steps(&gone), ["failed:app_gone", "waiting", "waiting", "waiting", "waiting"]);
    assert_eq!(gone["app"]["name"], "Bento Umami");
    assert!(!gone.to_string().contains("PRIVATE") && !gone.to_string().contains("sealed"), "{gone}");
    fake.say("/app", 502, json!({}));
    assert_eq!(steps(&read().await)[0], "failed:unreachable:502");
    fake.say("/app", 200, json!({ "id": 42 }));
    fake.say("/app/installations", 200, json!([]));
    assert_eq!(steps(&read().await), ["done", "waiting", "waiting", "waiting", "waiting"]);
    let good = json!({ "issues": "read", "metadata": "read" });
    fake.say("/app/installations", 200, installation(good.clone(), json!("2026-12-31T00:00:00Z")));
    assert_eq!(steps(&read().await)[1], "failed:suspended:umami");
    fake.say("/app/installations", 200, installation(json!({ "metadata": "read" }), Value::Null));
    assert_eq!(steps(&read().await)[2], "failed:permission_missing:issues");
    fake.say("/app/installations", 200, installation(good, Value::Null));
    fake.say("/app/installations/9/access_tokens", 201, json!({ "token": "ghs_one" }));
    fake.say("/installation/repositories", 200, json!({ "total_count": 0, "repositories": [] }));
    assert_eq!(steps(&read().await)[3], "failed:no_repository");
    let one = json!([{ "full_name": "umami/tea", "private": true, "id": 1 }]);
    fake.say("/installation/repositories", 200, json!({ "total_count": 1, "repositories": one }));
    let all = read().await;
    assert_eq!(steps(&all), ["done", "done", "done", "done", "skipped:no_webhook"]);
    let account = &all["accounts"][0];
    assert_eq!((&account["login"], &account["total"]), (&json!("umami"), &json!(1)));
    assert_eq!(account["repositories"], json!([{ "name": "umami/tea", "private": true }]));

    // With a webhook: what GitHub sent last says whether it arrives.
    let secret = b"a secret of GitHub";
    memory.data().github.get_mut(&id).unwrap().sealed_secret = seal.seal(secret);
    let delivery = |at: &str, event: &str, code: u16| json!({ "delivered_at": format!("2026-12-31T{at}:00Z"), "event": event, "status_code": code });
    for (sent, expected) in [
        (json!([delivery("10:00", "ping", 404)]), "waiting"),
        (json!([delivery("10:00", "ping", 404), delivery("10:01", "installation", 502)]), "failed:delivery_failed:502"),
        (json!([delivery("10:01", "installation", 502), delivery("10:02", "issues", 204)]), "done"),
        // A page of something in between.
        (json!([delivery("10:02", "issues", 200)]), "failed:delivery_failed:200"),
    ] {
        fake.say("/app/hook/deliveries", 200, sent);
        assert_eq!(steps(&read().await)[4], expected);
    }
    let hear = async |to: &str, signature: String| {
        let request = TestRequest::post().uri(&format!("/api/v1/github/webhooks/{to}")).set_payload("{}");
        app.call(request.insert_header(("X-Hub-Signature-256", signature)).to_request())
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret), b"{}");
    let good = format!("sha256={}", hex::encode(tag));
    assert_eq!(hear(&workspace, good.clone()).await, 204);
    assert_eq!(hear(&workspace, "sha256=00".into()).await, 401);
    assert_eq!(hear(&WorkspaceId::new().to_string(), good.clone()).await, 404);

    // Sealed with an instance key that is no more.
    memory.data().github.get_mut(&id).unwrap().sealed_key = vec![1; 40];
    assert_eq!(steps(&read().await)[0], "failed:key_unreadable");

    assert_eq!(ann.send(TestRequest::with_uri(&at).method(Method::DELETE)).await.0, 204);
    assert_eq!(read().await["app"], Value::Null);
    assert_eq!(hear(&workspace, good).await, 404);
}

#[actix_web::test]
async fn only_an_admin_connects_github() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let workspace = a_workspace(&ann).await;
    let at = format!("/api/v1/workspaces/{workspace}/github");
    let url = ann.json(Method::POST, &format!("{at}/setup"), json!({})).await.1["url"].as_str().unwrap().to_owned();
    assert_eq!(open(&app, &url).await.0, 200);

    // A link outlives the hour, not the role of who asked for it.
    let user = memory.data().users.iter().find(|(u, _)| u.email == "ann@b.c").unwrap().0.id;
    let id = WorkspaceId(workspace.parse().unwrap());
    for (workspace, people, _) in &mut memory.data().workspaces {
        if workspace.id == id {
            people.iter_mut().filter(|(person, _)| *person == user).for_each(|(_, role)| *role = Role::Member);
        }
    }
    assert_eq!(open(&app, &url).await.0, 400);
    for (method, path) in [(Method::GET, at.clone()), (Method::POST, format!("{at}/setup")), (Method::DELETE, at)] {
        assert_eq!(ann.json(method.clone(), &path, json!({})).await.0, 403, "{method}");
    }
}
