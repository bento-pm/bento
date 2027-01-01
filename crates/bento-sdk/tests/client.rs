//! The client against a server that says what it was asked.

use actix_web::web::{Json, Path};
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, web};
use bento_sdk::types::{IssuePage, NewComment, Problem, RelationKind};
use bento_sdk::{Client, Error};

/// What it was asked, as the `next` of an empty page.
async fn echo(req: HttpRequest) -> Json<IssuePage> {
    let auth = req.headers().get("Authorization").and_then(|v| v.to_str().ok()).unwrap_or_default();
    Json(IssuePage { issues: Vec::new(), next: Some(format!("{} {} {auth}", req.method(), req.uri())) })
}

async fn refuse(sent: Json<NewComment>) -> HttpResponse {
    HttpResponse::UnprocessableEntity().json(Problem { message: format!("No to {}.", sent.body) })
}

#[actix_web::test]
async fn a_call_carries_the_key_its_path_its_query_and_its_body() {
    let server = HttpServer::new(|| {
        App::new()
            .route("/api/v1/workspaces/{id}/teams/{team}/issues", web::get().to(echo))
            .route("/api/v1/workspaces/{id}/issues/{issue}/comments", web::post().to(refuse))
            .route(
                "/api/v1/workspaces/{id}/issues/{issue}/relations/{kind}/{other}",
                web::delete().to(|req: HttpRequest, _: Path<(String, String, String, String)>| async move {
                    HttpResponse::Ok().body(req.uri().to_string())
                }),
            )
    })
    .bind(("127.0.0.1", 0))
    .unwrap();
    let base = format!("http://127.0.0.1:{}/", server.addrs()[0].port());
    tokio::spawn(server.run());
    let bento = Client::new(base, "bento_test").unwrap();

    let page = bento.read_issues("w1", "t/1", Some(true), None, Some("bug fix"), None, None, None).await.unwrap();
    assert_eq!(
        page.next.unwrap(),
        "GET /api/v1/workspaces/w1/teams/t%2F1/issues?trashed=true&label=bug+fix Bearer bento_test"
    );

    let said = NewComment { body: "spam".into(), parent: None };
    match bento.create_comment("w1", "ENG-1", &said).await {
        Err(Error::Api { status, message }) => assert_eq!((status.as_u16(), message.as_str()), (422, "No to spam.")),
        other => panic!("{other:?}"),
    }

    // Its answer is not the JSON the API says: an error, not a panic.
    let wrong = bento.unrelate("w1", "ENG-1", RelationKind::BlockedBy, "ENG-2").await;
    assert!(matches!(wrong, Err(Error::Http(_))), "{wrong:?}");
}
