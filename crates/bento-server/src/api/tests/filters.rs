//! The conditions of a list, on Postgres and by HTTP (ADR-0052). What the server finds in SQL is held against
//! `bento_api::Conditions`, which the app filters with.

use std::collections::BTreeSet;

use bento_api::{Conditions, Issue, Operator, Property};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{ConnectOptions, PgPool};
use uuid::Uuid;

use super::*;
use crate::{OpenId, Postgres};

/// The server on the database of the test, where Ann, its first admin, and Bob have an account.
async fn on_postgres(options: &PgConnectOptions, dir: &std::path::Path) -> (Data<Stores>, Data<Storage>) {
    let pg = Arc::new(Postgres::connect(options.to_url_lossy().as_str()).await.unwrap());
    let stores = Data::new(Stores::on(&pg, Arc::new(OpenId::new().unwrap())));
    stores.accounts.create_first_admin("ann@b.c", &crate::auth::hash_password("right").unwrap()).await.unwrap();
    let settings = HashMap::from([("fs_path".to_owned(), dir.to_string_lossy().into_owned())]);
    stores.instance.save_settings(&settings).await.unwrap();
    let files = Data::new(Storage::start(stores.instance.as_ref()).await.unwrap());
    (stores, files)
}

/// An account, and its membership of `ws`.
async fn member(pool: &PgPool, ws: &str, email: &str, role: &str) -> String {
    let id: Uuid = sqlx::query_scalar(
        "WITH u AS (INSERT INTO users (email, name, password_hash, email_confirmed) VALUES ($1, $1, $2, TRUE) RETURNING id)
         INSERT INTO workspace_members (workspace_id, user_id, role) SELECT $3, id, $4 FROM u RETURNING id",
    )
    .bind(email)
    .bind(crate::auth::hash_password("right").unwrap())
    .bind(Uuid::try_parse(ws).unwrap())
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap();
    id.to_string()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_else(|| panic!("{value} is no text")).to_owned()
}

/// `path` filtered by `conditions`.
fn filtered(path: &str, conditions: &Value) -> String {
    let filter: String = url::form_urlencoded::byte_serialize(conditions.to_string().as_bytes()).collect();
    format!("{path}{}filter={filter}", if path.contains('?') { '&' } else { '?' })
}

fn titles(page: &Value) -> Vec<String> {
    let mut titles: Vec<String> = page["issues"].as_array().unwrap().iter().map(|i| text(&i["title"])).collect();
    titles.sort();
    titles
}

fn all(conditions: Value) -> Value {
    json!({ "groups": [{ "conditions": conditions }] })
}

fn is(property: &str, op: &str, value: &str) -> Value {
    json!({ "property": property, "op": op, "values": [value] })
}

#[sqlx::test(migrations = false)]
async fn the_server_finds_what_the_app_keeps(_: PgPoolOptions, options: PgConnectOptions) {
    let dir = tempfile::tempdir().unwrap();
    let (stores, files) = on_postgres(&options, dir.path()).await;
    let pool = PgPool::connect_with(options).await.unwrap();
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let (_, me) = ann.send(TestRequest::with_uri("/api/v1/me")).await;
    let ws_id = text(&me["workspaces"][0]["id"]);
    let ws = format!("/api/v1/workspaces/{ws_id}");
    let ann_id = text(&me["workspaces"][0]["member"]);
    let bob = member(&pool, &ws_id, "bob@b.c", "member").await;
    let (_, teams) = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await;
    let team = text(&teams[0]["id"]);
    ann.bytes(Method::PUT, &format!("{ws}/teams/{team}/members/{bob}"), b"").await;
    let (_, states) = ann.send(TestRequest::with_uri(&format!("{ws}/teams/{team}/states"))).await;

    let project = json!({ "name": "Web", "teams": [team] });
    let (status, project) = ann.json(Method::POST, &format!("{ws}/projects"), project).await;
    assert_eq!(status, 200, "{project}");
    let project_path = format!("{ws}/projects/{}", text(&project["id"]));
    let (_, whole) = ann.json(Method::POST, &format!("{project_path}/milestones"), json!({ "name": "One" })).await;
    let milestone = &whole["milestones"][0]["id"];
    let settings = json!({ "weeks": 2, "cooldown": 0, "start_day": 0, "upcoming": 2 });
    let (status, cycles) = ann.json(Method::PUT, &format!("{ws}/teams/{team}/cycles"), settings).await;
    assert_eq!(status, 200, "{cycles}");
    let cycle = &cycles["cycles"][0]["id"];
    let mut labels = Vec::new();
    for name in ["Bug", "Interface"] {
        let label = json!({ "name": name, "color": "#eb5757" });
        labels.push(ann.json(Method::POST, &format!("{ws}/labels"), label).await.1["id"].clone());
    }

    let list = format!("{ws}/teams/{team}/issues");
    for (title, new) in [
        ("bare", json!({})),
        ("bob's", json!({ "assignee": bob, "project": project["id"], "due_date": "2026-12-30", "priority": "high" })),
        ("ann's", json!({ "assignee": ann_id, "project": project["id"], "due_date": "2026-12-30", "estimate": 3 })),
        ("late", json!({ "project": project["id"], "milestone": milestone, "due_date": "2027-02-01", "estimate": 0 })),
        (
            "early",
            json!({ "project": project["id"], "due_date": "2026-12-31", "labels": [labels[0]], "priority": "low" }),
        ),
        ("both", json!({ "labels": labels, "cycle": cycle, "priority": "urgent", "state": states[2]["id"] })),
        ("one", json!({ "labels": [labels[1]], "assignee": bob, "state": states[4]["id"], "priority": "high" })),
    ] {
        let mut new = new;
        new["title"] = json!(title);
        let (status, made) = ann.json(Method::POST, &list, new).await;
        assert_eq!(status, 200, "{title}: {made}");
    }
    // Days that a time zone, or a second, would change; a CI status; and who made one.
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "SET TIME ZONE 'Asia/Tokyo';
         UPDATE issues SET created_at = '2026-12-10T23:59:59.999999Z', updated_at = '2026-12-11T00:00:00Z' WHERE title = 'bare';
         UPDATE issues SET created_at = '2026-12-11T00:00:00Z', updated_at = '2026-12-11T12:00:00Z' WHERE title = 'late';
         UPDATE issues SET completed_at = '2026-12-11T15:30:00Z' WHERE title = 'one';
         UPDATE issues SET creator_id = '{bob}' WHERE title IN ('early', 'one');
         INSERT INTO external_links (id, workspace_id, issue_id, kind, provider, url, state, ci_status)
             SELECT gen_random_uuid(), workspace_id, id, 'merge_request', 'github', 'https://f/' || s.ci, 'open', s.ci
             FROM issues, (VALUES ('success'), ('failure')) s(ci) WHERE title = 'late' OR title = 'both' AND s.ci = 'success';"
    )))
    .execute(&pool)
    .await
    .unwrap();

    let (_, page) = ann.send(TestRequest::with_uri(&list)).await;
    let issues: Vec<Issue> = serde_json::from_value(page["issues"].clone()).unwrap();
    assert_eq!(issues.len(), 7);
    let agree = async |conditions: &Value| {
        let kept: Conditions = serde_json::from_value(conditions.clone()).unwrap();
        let mut here: Vec<String> = issues.iter().filter(|i| kept.keep(i)).map(|i| i.title.clone()).collect();
        here.sort();
        let (status, page) = ann.send(TestRequest::with_uri(&filtered(&list, conditions))).await;
        assert_eq!(status, 200, "{conditions}: {page}");
        assert_eq!(titles(&page), here, "{conditions}");
        here
    };

    // Each property, with each operator it takes, on each value an issue has, one none has, and nothing.
    use Property as P;
    let properties = [
        (P::State, Some(Uuid::now_v7().to_string())),
        (P::Priority, Some("medium".into())),
        (P::Assignee, Some(Uuid::now_v7().to_string())),
        (P::Creator, Some(Uuid::now_v7().to_string())),
        (P::Label, Some(Uuid::now_v7().to_string())),
        (P::Project, Some(Uuid::now_v7().to_string())),
        (P::Milestone, Some(Uuid::now_v7().to_string())),
        (P::Cycle, Some(Uuid::now_v7().to_string())),
        (P::Estimate, Some("8".into())),
        (P::Ci, Some("running".into())),
        (P::RecurringTask, Some(Uuid::now_v7().to_string())),
        (P::DueDate, Some("2026-12-31".into())),
        (P::Created, Some("2026-12-10".into())),
        (P::Updated, Some("2026-12-11".into())),
        (P::Completed, Some("2026-12-12".into())),
    ];
    let mut singles = Vec::new();
    for (property, other) in properties {
        let held = issues.iter().flat_map(|issue| property.held(issue)).map(|v| v.map(|v| v.into_owned()));
        let mut values: BTreeSet<Option<String>> = held.chain([other]).collect();
        if property.may_be_empty() {
            values.insert(None);
            singles.extend([Operator::Empty, Operator::NotEmpty].map(|op| json!({ "property": property, "op": op })));
        }
        singles.extend(
            [Operator::AnyOf, Operator::NoneOf].map(|op| json!({ "property": property, "op": op, "values": values })),
        );
        for value in &values {
            let mut ops = vec![Operator::Is, Operator::IsNot];
            if property.is_date() && value.is_some() {
                ops.extend([Operator::Before, Operator::After]);
            }
            singles.extend(ops.into_iter().map(|op| json!({ "property": property, "op": op, "values": [value] })));
        }
    }
    assert!(singles.len() > 100, "{}", singles.len());
    for one in &singles {
        agree(&all(json!([one]))).await;
    }
    // Joined, in every way the three joins can be.
    let (and, or) = (json!("and"), json!("or"));
    let joins = [&and, &or].into_iter().flat_map(|all| {
        [(&and, &and), (&and, &or), (&or, &and), (&or, &or)].map(|(first, second)| (all, first, second))
    });
    // Steps that share no factor with each other pair conditions far apart in the list.
    let far = |by: usize| singles.iter().cycle().step_by(by);
    for (((all, first, second), one), (two, (three, four))) in
        joins.cycle().zip(far(1)).zip(far(7).zip(far(11).zip(far(17)))).skip(1).take(60)
    {
        let groups = json!([
            { "join": first, "conditions": [one, two] }, { "join": second, "conditions": [three, four] },
        ]);
        agree(&json!({ "join": all, "groups": groups })).await;
    }

    // What the issue asks for: of a project, not Bob's, due before a day. And two groups, either of which will do.
    let asked = json!([
        is("project", "is", &text(&project["id"])),
        is("assignee", "is_not", &bob),
        is("due_date", "before", "2026-12-31"),
    ]);
    assert_eq!(agree(&all(asked.clone())).await, ["ann's"]);
    let either = json!({ "join": "or", "groups": [
        { "conditions": asked },
        { "conditions": [is("priority", "is", "urgent"), is("label", "is", &text(&labels[0]))] },
    ] });
    assert_eq!(agree(&either).await, ["ann's", "both"]);

    // The other lists take the same.
    let high = all(json!([is("priority", "is", "high")]));
    for (path, found) in [
        (format!("{ws}/my-issues?role=creator"), vec!["bob's"]),
        (format!("{ws}/members/{bob}/issues?role=assignee"), vec!["bob's", "one"]),
        (format!("{project_path}/issues"), vec!["bob's"]),
        (format!("{ws}/cycles/{}/issues", text(cycle)), vec![]),
        (format!("{ws}/search?q=bob"), vec!["bob's"]),
    ] {
        let (status, page) = ann.send(TestRequest::with_uri(&filtered(&path, &high))).await;
        assert_eq!((status, titles(&page)), (200, found.into_iter().map(str::to_owned).collect()), "{path}");
    }
}

#[sqlx::test(migrations = false)]
async fn a_filter_shows_nothing_one_does_not_see_and_is_bounded(_: PgPoolOptions, options: PgConnectOptions) {
    let dir = tempfile::tempdir().unwrap();
    let (stores, files) = on_postgres(&options, dir.path()).await;
    let pool = PgPool::connect_with(options).await.unwrap();
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let (_, me) = ann.send(TestRequest::with_uri("/api/v1/me")).await;
    let ws_id = text(&me["workspaces"][0]["id"]);
    let ws = format!("/api/v1/workspaces/{ws_id}");
    let hidden = json!({ "key": "HID", "name": "Hidden", "private": true });
    let (_, teams) = ann.json(Method::POST, &format!("{ws}/teams"), hidden).await;
    let team = |private: bool| {
        let of = teams.as_array().unwrap().iter().find(|t| t["private"] == json!(private));
        text(&of.unwrap()["id"])
    };
    for (private, title) in [(false, "open"), (true, "secret")] {
        let new = json!({ "title": title, "description": "Each", "priority": "high" });
        assert_eq!(ann.json(Method::POST, &format!("{ws}/teams/{}/issues", team(private)), new).await.0, 200);
    }
    let secret = json!({ "name": "Secret", "teams": [team(true)] });
    let (_, secret) = ann.json(Method::POST, &format!("{ws}/projects"), secret).await;
    let bob = member(&pool, &ws_id, "bob@b.c", "member").await;
    member(&pool, &ws_id, "gus@b.c", "guest").await;
    // Eve is of another workspace.
    let other = Uuid::now_v7();
    sqlx::query("INSERT INTO workspaces (id, url_key, name) VALUES ($1, 'other', 'Other')")
        .bind(other)
        .execute(&pool)
        .await
        .unwrap();
    let eve_id = member(&pool, &other.to_string(), "eve@b.c", "owner").await;

    // A condition that every issue fits, or none: neither widens what one sees.
    let wide = json!({ "join": "or", "groups": [
        { "conditions": [is("priority", "is", "high")] }, { "conditions": [is("priority", "is_not", "high")] },
    ] });
    let found = async |who: &str, path: String| {
        let (status, page) = sign_in_as(&app, who).await.send(TestRequest::with_uri(&filtered(&path, &wide))).await;
        (status, if status == 200 { titles(&page) } else { Vec::new() })
    };
    let [open, private] = [false, true].map(|private| format!("{ws}/teams/{}/issues", team(private)));
    let search = || format!("{ws}/search?q=e");
    let just = |title: &str| (200, vec![title.to_owned()]);
    assert_eq!(found("ann@b.c", search()).await, (200, vec!["open".into(), "secret".into()]));
    assert_eq!((found("bob@b.c", search()).await, found("bob@b.c", open.clone()).await), (just("open"), just("open")));
    assert_eq!(found("bob@b.c", private.clone()).await.0, 404, "a private team");
    assert_eq!(found("gus@b.c", search()).await, (200, vec![]), "a guest sees their teams only");
    assert_eq!(found("gus@b.c", open.clone()).await.0, 404);
    for path in [open.clone(), search(), format!("{ws}/my-issues?role=creator")] {
        assert_eq!(found("eve@b.c", path).await.0, 404, "another workspace");
    }

    // A view names nothing its maker does not see, and says no more of it than of what does not exist.
    let views = format!("{ws}/views?format=2");
    let bob_in = sign_in_as(&app, "bob@b.c").await;
    let save = async |condition: Value| {
        let filter = json!({ "conditions": all(json!([condition])) });
        bob_in.json(Method::POST, &views, json!({ "name": "V", "team": team(false), "filter": filter })).await
    };
    let refused = save(is("project", "is", &text(&secret["id"]))).await;
    assert_eq!(refused, save(is("project", "is", &Uuid::now_v7().to_string())).await);
    assert_eq!(refused.0, 422);
    assert_eq!(save(is("assignee", "is", &eve_id)).await.0, 422);
    let (status, view) = save(is("assignee", "is_not", &bob)).await;
    assert_eq!(status, 200, "{view}");

    // What cannot be read is refused with its reason; nothing typed reaches the SQL.
    let condition = |n: usize| vec![is("priority", "is", "high"); n];
    for (wrong, why) in [
        (json!({ "groups": [{ "conditions": [] }] }), "no condition"),
        (json!({ "groups": vec![json!({ "conditions": condition(1) }); 11] }), "10 groups"),
        (json!({ "groups": [{ "conditions": condition(51) }] }), "50 conditions"),
        (all(json!([{ "property": "priority", "op": "any_of", "values": vec!["low"; 101] }])), "100 values"),
        (json!({ "groups": [{ "conditions": [{ "join": "or", "conditions": condition(2) }] }] }), "cannot be read"),
        (all(json!([is("title", "is", "x")])), "cannot be read"),
        (all(json!([is("priority", "like", "x")])), "cannot be read"),
        (all(json!([is("priority", "is", "' OR 1=1 --")])), "priority"),
        (all(json!([is("assignee", "is", "'; DROP TABLE issues; --")])), "not an id"),
        (all(json!([is("due_date", "before", "tomorrow")])), "2026-12-31"),
        (all(json!([is("due_date", "after", "2026-02-30")])), "2026-12-31"),
        (all(json!([is("estimate", "is", "-1")])), "estimate"),
        (all(json!([is("state", "before", "2026-12-31")])), "before or after"),
        (all(json!([{ "property": "state", "op": "empty" }])), "every issue has one"),
        (all(json!([{ "property": "assignee", "op": "is", "values": [] }])), "number of values"),
        (all(json!([{ "property": "assignee", "op": "empty", "values": [bob] }])), "number of values"),
        (json!("x".repeat(17_000)), "50 conditions"),
    ] {
        let (status, problem) = ann.send(TestRequest::with_uri(&filtered(&open, &wrong))).await;
        let message = text(&problem["message"]);
        assert!(status == 422 && message.contains(why), "{status} {message}, for {why}");
    }
    let brackets = format!("{open}?filter={}", "%5B".repeat(5000));
    assert_eq!(ann.send(TestRequest::with_uri(&brackets)).await.0, 422, "nested without end");
    let most = json!({ "groups": vec![json!({ "conditions": condition(5) }); 10] });
    assert_eq!(ann.send(TestRequest::with_uri(&filtered(&open, &most))).await.0, 200, "as large as it may be");
}

#[actix_web::test]
async fn an_app_that_does_not_read_the_filters_is_told_to_update() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", text(&me["current_workspace"]));
    let (_, teams) = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await;
    let views = format!("{ws}/views");
    assert_eq!(ann.send(TestRequest::with_uri(&views)).await, (200, json!([])), "nothing to miss yet");

    // As an app of before writes it.
    let old = json!({ "name": "Hot", "team": teams[0]["id"], "shared": false, "filter": {
        "states": [], "priorities": ["high"], "assignees": [], "labels": [], "recurring_task": null, "tab": "all",
        "hide_closed": false, "group": "state", "order": "priority", "board": false } });
    let told = |(status, problem): (u16, Value)| {
        assert_eq!(status, 426, "{problem}");
        assert!(text(&problem["message"]).contains("Update Bento"), "{problem}");
    };
    told(ann.json(Method::POST, &views, old).await);

    let new = json!({ "name": "Hot", "team": teams[0]["id"] });
    let (status, view) = ann.json(Method::POST, &format!("{views}?format=2"), new.clone()).await;
    assert_eq!(status, 200, "{view}");
    let one = format!("{views}/{}", text(&view["id"]));
    for path in [&views, &format!("{views}?format=1"), &one] {
        told(ann.send(TestRequest::with_uri(path)).await);
    }
    told(ann.json(Method::PATCH, &one, json!({ "name": "Cold" })).await);
    told(ann.bytes(Method::DELETE, &one, b"").await);
    let (status, list) = ann.send(TestRequest::with_uri(&format!("{views}?format=2"))).await;
    assert_eq!((status, list.as_array().unwrap().len()), (200, 1));

    // A key follows the API, and says nothing of it.
    let key = json!({ "name": "CI", "scope": "write" });
    let (_, key) = ann.json(Method::POST, &format!("{ws}/api-keys"), key).await;
    let auth = ("Authorization", format!("Bearer {}", text(&key["token"])));
    let by_key = TestRequest::with_uri(&views).insert_header(auth).to_request();
    assert_eq!(app.call(by_key).await.unwrap().status(), 200);
}

const MIGRATION: &str = include_str!("../../../../bento-postgres/migrations/0065_view_conditions.sql");

#[sqlx::test(migrations = false)]
async fn the_views_saved_before_find_the_same_issues(_: PgPoolOptions, options: PgConnectOptions) {
    let dir = tempfile::tempdir().unwrap();
    let (stores, files) = on_postgres(&options, dir.path()).await;
    let pool = PgPool::connect_with(options).await.unwrap();
    let app = app!(stores, files);
    let ann = sign_in_as(&app, "ann@b.c").await;
    let (_, me) = ann.send(TestRequest::with_uri("/api/v1/me")).await;
    let ws_id = text(&me["workspaces"][0]["id"]);
    let ws = format!("/api/v1/workspaces/{ws_id}");
    let ann_id = text(&me["workspaces"][0]["member"]);
    let (_, teams) = ann.send(TestRequest::with_uri(&format!("{ws}/teams"))).await;
    let team = text(&teams[0]["id"]);
    let (_, states) = ann.send(TestRequest::with_uri(&format!("{ws}/teams/{team}/states"))).await;
    let label = json!({ "name": "Bug", "color": "#eb5757" });
    let label = text(&ann.json(Method::POST, &format!("{ws}/labels"), label).await.1["id"]);
    let list = format!("{ws}/teams/{team}/issues");
    for (title, new) in [
        ("plain", json!({})),
        ("urgent", json!({ "priority": "urgent", "assignee": ann_id })),
        ("bug", json!({ "labels": [label], "state": states[1]["id"] })),
        ("done", json!({ "priority": "high", "state": states[4]["id"] })),
        ("made", json!({ "priority": "high", "assignee": ann_id })),
    ] {
        let mut new = new;
        new["title"] = json!(title);
        assert_eq!(ann.json(Method::POST, &list, new).await.0, 200, "{title}");
    }
    let task = Uuid::now_v7().to_string();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO recurring_tasks (id, workspace_id, team_id, name, title, cron, time_zone, next_run_at, created_by)
             VALUES ('{task}', '{ws_id}', '{team}', 'Deps', 'Deps', '0 9 * * 1', 'UTC', now(), '{ann_id}');
         UPDATE issues SET recurring_task_id = '{task}' WHERE title = 'made';
         INSERT INTO external_links (id, workspace_id, issue_id, kind, provider, url, state, ci_status)
             SELECT gen_random_uuid(), workspace_id, id, 'merge_request', 'github', 'https://f/1', 'open', 'failure'
             FROM issues WHERE title = 'bug';"
    )))
    .execute(&pool)
    .await
    .unwrap();

    let state = |at: usize| json!({ "category": states[at]["category"], "name": states[at]["name"] });
    let gone = json!({ "category": "started", "name": "Gone" });
    let every = ["bug", "done", "made", "plain", "urgent"];
    let before: Vec<(Value, Vec<&str>)> = vec![
        (json!({}), every.to_vec()),
        (
            json!({ "states": [], "priorities": [], "assignees": [], "labels": [], "ci": [], "recurring_task": null }),
            every.to_vec(),
        ),
        (json!({ "states": [state(1)] }), vec!["bug"]),
        (json!({ "states": [state(1), state(4)] }), vec!["bug", "done"]),
        (json!({ "states": [gone.clone()] }), vec![]),
        (json!({ "states": [gone, state(4)] }), vec!["done"]),
        (json!({ "priorities": ["urgent", "high"] }), vec!["done", "made", "urgent"]),
        (json!({ "assignees": [null] }), vec!["bug", "done", "plain"]),
        (json!({ "assignees": [ann_id] }), vec!["made", "urgent"]),
        (json!({ "assignees": [null, ann_id] }), every.to_vec()),
        (json!({ "labels": [label] }), vec!["bug"]),
        (json!({ "ci": ["failure"] }), vec!["bug"]),
        (json!({ "recurring_task": "any" }), vec!["made"]),
        (json!({ "recurring_task": task }), vec!["made"]),
        (json!({ "priorities": ["high"], "assignees": [ann_id], "recurring_task": "any" }), vec!["made"]),
        (json!({ "priorities": ["high"], "labels": [label] }), vec![]),
    ];
    for (at, (filter, _)) in before.iter().enumerate() {
        let mut filter = filter.clone();
        for (key, value) in [("tab", json!("active")), ("hide_closed", json!(true)), ("board", json!(true))] {
            filter[key] = value;
        }
        sqlx::query(
            "INSERT INTO saved_views (id, workspace_id, team_id, owner_id, name, filter) VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(Uuid::try_parse(&ws_id).unwrap())
        .bind(Uuid::try_parse(&team).unwrap())
        .bind(Uuid::try_parse(&ann_id).unwrap())
        .bind(format!("{at:02}"))
        .bind(filter)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Once as the update runs it; twice, nothing is lost either.
    for _ in 0..2 {
        sqlx::raw_sql(MIGRATION).execute(&pool).await.unwrap();
        let (status, views) = ann.send(TestRequest::with_uri(&format!("{ws}/views?format=2"))).await;
        assert_eq!((status, views.as_array().unwrap().len()), (200, before.len()), "{views}");
        for view in views.as_array().unwrap() {
            let (filter, found) = &before[text(&view["name"]).parse::<usize>().unwrap()];
            let now = &view["filter"];
            assert_eq!(
                (&now["tab"], &now["hide_closed"], &now["board"]),
                (&json!("active"), &json!(true), &json!(true))
            );
            let conditions = now.get("conditions").cloned().unwrap_or_else(|| json!({}));
            let (status, page) = ann.send(TestRequest::with_uri(&filtered(&list, &conditions))).await;
            assert_eq!((status, titles(&page)), (200, found.iter().map(|t| (*t).to_owned()).collect()), "{filter}");
        }
    }

    // A state that takes another name keeps its issues.
    let (_, views) = ann.send(TestRequest::with_uri(&format!("{ws}/views?format=2"))).await;
    let view = views.as_array().unwrap().iter().find(|v| v["name"] == "02").unwrap();
    sqlx::query("UPDATE workflow_states SET name = 'Soon' WHERE id = $1")
        .bind(Uuid::try_parse(states[1]["id"].as_str().unwrap()).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let (_, page) = ann.send(TestRequest::with_uri(&filtered(&list, &view["filter"]["conditions"]))).await;
    assert_eq!(titles(&page), ["bug"]);
}
