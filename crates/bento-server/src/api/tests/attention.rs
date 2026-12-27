//! What needs a person (#307).

use bento_domain::{AttentionItem, AttentionKind, CiStatus, IssueSummary, StateCategory, ToReview};

use super::*;

fn item(kind: AttentionKind, since: i64, ci: Option<CiStatus>) -> AttentionItem {
    AttentionItem {
        id: uuid::Uuid::now_v7(),
        kind,
        since: DateTime::from_timestamp(since, 5000).unwrap(),
        issue: IssueSummary {
            id: IssueId::new(),
            identifier: "ENG-1".into(),
            title: format!("{since}"),
            state: "Doing".into(),
            category: StateCategory::Started,
            color: "#fff".into(),
        },
        session: Some(bento_domain::AgentSessionId::new()),
        agent: None,
        question: None,
        choices: vec![],
        summary: None,
        review: ci.map(|ci_status| ToReview {
            url: "https://g.example/1".into(),
            title: None,
            head: "abc".into(),
            ci_status,
            ci_url: None,
            diff_bytes: None,
        }),
        criteria: 0,
        proved: 0,
        cost_micros: 0,
    }
}

#[actix_web::test]
async fn what_holds_others_up_comes_first_by_pages() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "W", "url_key": "one", "color": bento_api::rules::COLORS[0] });
    let made = ann.json(Method::POST, "/api/v1/workspaces", body).await.1;
    let id: WorkspaceId = made["current_workspace"].as_str().unwrap().parse().map(WorkspaceId).unwrap();
    let me = memory.members(id).await.unwrap()[0].id;
    let queue = format!("/api/v1/workspaces/{id}/attention");
    let read = async |query: &str| ann.send(TestRequest::with_uri(&format!("{queue}{query}"))).await;
    assert_eq!(read("").await.1, json!({ "items": [], "count": 0, "next": null }));

    let failed = item(AttentionKind::Failed, 1, None);
    let session = failed.session.unwrap();
    let mut all = vec![
        failed,
        item(AttentionKind::Review, 2, Some(CiStatus::Failure)),
        item(AttentionKind::Review, 4, Some(CiStatus::Success)),
        item(AttentionKind::Review, 3, Some(CiStatus::Success)),
    ];
    all.extend((10..58).map(|since| item(AttentionKind::Answer, since, None)));
    memory.data().attention = all.into_iter().map(|item| (me, item)).collect();
    let titles = |page: &Value| -> Vec<String> {
        page["items"].as_array().unwrap().iter().map(|i| i["issue"]["title"].as_str().unwrap().to_owned()).collect()
    };
    let first = read("").await.1;
    assert_eq!((first["count"].as_u64(), titles(&first).len()), (Some(52), 50));
    assert_eq!(titles(&first)[..2], ["10", "11"], "the question asked first");
    assert_eq!(titles(&first)[48..], ["3", "4"], "then those whose CI is green");
    let last = read(&format!("?after={}", first["next"].as_str().unwrap())).await.1;
    assert_eq!((titles(&last), &last["next"]), (vec!["1".to_owned(), "2".to_owned()], &Value::Null));
    assert_eq!(last["items"][1]["review"]["ci_status"], "failure", "it says so");
    assert_eq!(read("?after=nope").await.0, 422);

    let dismissed = ann.send(TestRequest::delete().uri(&format!("{queue}/{session}"))).await;
    assert_eq!((dismissed.0, dismissed.1["count"].as_u64()), (200, Some(51)));
    assert_eq!(ann.send(TestRequest::delete().uri(&format!("{queue}/{session}"))).await.0, 404);
}
