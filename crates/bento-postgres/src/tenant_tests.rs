//! What a transaction of one workspace reads and writes when a query forgets its filter (ADR-0046).

use std::time::{Duration, Instant};

use bento_domain::ports::{CommentStore, IssueStore, LabelStore};
use bento_domain::{IssueId, LabelDetails, MemberId, NewIssue, TeamId, WorkspaceId};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{AssertSqlSafe, PgConnection, PgPool};
use uuid::Uuid;

use crate::Postgres;
use crate::schema_tests::{first_workspace, other_tenant};

/// Those `fill` writes one row of, the four that name their workspace another way included.
const FILLED: [&str; 10] = [
    "label_groups",
    "labels",
    "issue_labels",
    "comments",
    "issues",
    "webhooks",
    "reviews",
    "review_notes",
    "users",
    "workspaces",
];

/// One row of each table of `FILLED` in this workspace.
async fn fill(pg: &Postgres, ws: WorkspaceId) -> (IssueId, MemberId) {
    let (team, by): (Uuid, Uuid) = sqlx::query_as(
        "SELECT t.id, m.id FROM teams t JOIN workspace_members m USING (workspace_id)
         WHERE workspace_id = $1 AND m.deactivated_at IS NULL",
    )
    .bind(ws.0)
    .fetch_one(&pg.0)
    .await
    .unwrap();
    let by = MemberId(by);
    pg.create_group(ws, by, None, "Kind").await.unwrap();
    let details = LabelDetails { name: "Bug".into(), color: "#eb5757".into(), group: None };
    let label = pg.create_label(ws, by, None, &details).await.unwrap();
    let new = NewIssue { title: "One".into(), labels: vec![label], ..NewIssue::default() };
    let issue = IssueStore::create(pg, ws, by, TeamId(team), &new).await.unwrap();
    let more = format!(
        "INSERT INTO webhooks (id, workspace_id, url, sealed_secret, event_names)
             VALUES (gen_random_uuid(), '{ws}', 'https://a.example', '', '{{}}');
         WITH r AS (INSERT INTO reviews (id, workspace_id, issue_id, author_id, url, head, verdict, text)
                    VALUES (gen_random_uuid(), '{ws}', '{issue}', '{by}', 'https://a.example/1', 'abcdef0', 'approved', '') RETURNING id)
             INSERT INTO review_notes (review_id, position, path, line, side, text) SELECT id, 0, 'a', 1, 'new', 'x' FROM r;
         WITH u AS (INSERT INTO users (email, name) SELECT '{ws}@b.c', 'Gone'
                    WHERE NOT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = '{ws}' AND user_id IS NOT NULL)
                    RETURNING id)
             INSERT INTO workspace_members (workspace_id, user_id, role, deactivated_at) SELECT '{ws}', id, 'member', now() FROM u",
        ws = ws.0,
        issue = issue.0,
        by = by.0,
    );
    sqlx::raw_sql(AssertSqlSafe(more)).execute(&pg.0).await.unwrap();
    // Last: its event goes to the webhook.
    CommentStore::create(pg, ws, by, issue, None, "Seen").await.unwrap();
    (issue, by)
}

async fn count(tx: &mut PgConnection, table: &str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}"))).fetch_one(tx).await.unwrap()
}

async fn two_tenants(pool: PgPool) -> (Postgres, WorkspaceId, WorkspaceId) {
    let pg = Postgres(pool);
    let ws = first_workspace(&pg).await;
    let other = WorkspaceId(other_tenant(&pg.0).await.0);
    fill(&pg, ws).await;
    fill(&pg, other).await;
    (pg, ws, other)
}

/// A query straight on the pool is held by no policy: it says so, with `everywhere`.
#[test]
fn each_query_goes_through_one_of_the_two_doors() {
    let sources = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap();
    for path in sources.map(|file| file.unwrap().path()).filter(|path| !path.ends_with("lib.rs")) {
        let source = std::fs::read_to_string(&path).unwrap();
        let code = source.split("#[cfg(test)]").next().unwrap();
        assert!(!code.contains("self.0"), "{}: use tenant or everywhere", path.display());
    }
}

#[sqlx::test]
async fn a_query_without_its_filter_sees_one_workspace(pool: PgPool) {
    let (pg, ws, other) = two_tenants(pool).await;
    for table in FILLED {
        assert_eq!(count(&mut pg.0.acquire().await.unwrap(), table).await, 2, "{table}: the owner sees both");
        for ws in [ws, other] {
            assert_eq!(count(&mut pg.tenant(ws).await.unwrap(), table).await, 1, "{table}");
        }
        let mut tx = pg.tenant(ws).await.unwrap();
        sqlx::query("SET LOCAL bento.workspace = ''").execute(&mut *tx).await.unwrap();
        assert_eq!(count(&mut tx, table).await, 0, "{table}: no workspace, no row");
    }
}

/// A table of `bento_tenant` without its policy is read whole, by every workspace.
#[sqlx::test]
async fn every_table_in_reach_has_its_policy(pool: PgPool) {
    let (pg, ws, other) = two_tenants(pool).await;
    // As each start does: it opens a new table that has a `workspace_id`, even if its migration forgot to.
    sqlx::query("SELECT bento_guard()").execute(&pg.0).await.unwrap();
    let tables: Vec<(String, bool, Vec<String>)> = sqlx::query_as(
        "SELECT c.relname::text,
                EXISTS (SELECT 1 FROM pg_attribute a WHERE a.attrelid = c.oid AND a.attname = 'workspace_id'),
                ARRAY(SELECT pg_get_expr(p.polqual, p.polrelid) FROM pg_policy p
                      WHERE p.polrelid = c.oid AND p.polcmd = '*' AND p.polwithcheck IS NULL AND c.relrowsecurity)
         FROM pg_class c WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p')
           AND has_any_column_privilege('bento_tenant', c.oid, 'SELECT, INSERT, UPDATE')",
    )
    .fetch_all(&pg.0)
    .await
    .unwrap();
    assert!(tables.len() > 60, "{}", tables.len());
    for (table, named, policies) in tables {
        assert_eq!(policies.len(), 1, "{table}: one policy");
        if named {
            assert_eq!(policies[0], "(workspace_id = bento_workspace())", "{table}");
            // Whatever `fill` left there, in the log and the search too: read without a filter, only theirs.
            let sql = format!("SELECT count(*) FROM {table} WHERE workspace_id = $1");
            for ws in [ws, other] {
                let theirs: i64 =
                    sqlx::query_scalar(AssertSqlSafe(sql.clone())).bind(ws.0).fetch_one(&pg.0).await.unwrap();
                assert_eq!(count(&mut pg.tenant(ws).await.unwrap(), &table).await, theirs, "{table}");
            }
        }
    }
    for ws in [ws, other] {
        let sql = "SELECT count(*) FROM webhook_deliveries d JOIN webhooks w ON w.id = d.webhook_id WHERE w.workspace_id = $1";
        let theirs: i64 = sqlx::query_scalar(sql).bind(ws.0).fetch_one(&pg.0).await.unwrap();
        assert!(theirs > 0);
        assert_eq!(count(&mut pg.tenant(ws).await.unwrap(), "webhook_deliveries").await, theirs);
    }
}

#[sqlx::test]
async fn a_write_stays_in_its_workspace(pool: PgPool) {
    let (pg, ws, other) = two_tenants(pool).await;
    let mut tx = pg.tenant(ws).await.unwrap();
    assert_eq!(sqlx::query("UPDATE comments SET body = 'Mine'").execute(&mut *tx).await.unwrap().rows_affected(), 1);
    assert_eq!(sqlx::query("DELETE FROM labels").execute(&mut *tx).await.unwrap().rows_affected(), 1);
    let stolen = sqlx::query("INSERT INTO labels (id, workspace_id, name, color) VALUES ($1, $2, 'No', '#000000')")
        .bind(Uuid::now_v7())
        .bind(other.0)
        .execute(&mut *tx)
        .await;
    assert_eq!(stolen.unwrap_err().as_database_error().unwrap().code().unwrap(), "42501");
}

#[sqlx::test]
async fn secrets_of_the_instance_are_out_of_reach(pool: PgPool) {
    let pg = Postgres(pool);
    let ws = first_workspace(&pg).await;
    for read in ["token_hash FROM sessions", "token_hash FROM oauth_tokens", "password_hash FROM users"] {
        let mut tx = pg.tenant(ws).await.unwrap();
        let refused = sqlx::query(AssertSqlSafe(format!("SELECT {read}"))).execute(&mut *tx).await;
        assert_eq!(refused.unwrap_err().as_database_error().unwrap().code().unwrap(), "42501", "{read}");
    }
}

#[sqlx::test]
async fn nothing_of_a_workspace_stays_on_the_connection(options: PgPoolOptions, connect: PgConnectOptions) {
    let pg = Postgres(options.max_connections(1).connect_with(connect).await.unwrap());
    let ws = first_workspace(&pg).await;
    let state = async || -> (bool, String) {
        sqlx::query_as("SELECT current_user = session_user, coalesce(current_setting('bento.workspace', true), '')")
            .fetch_one(&pg.0)
            .await
            .unwrap()
    };
    pg.tenant(ws).await.unwrap().commit().await.unwrap();
    assert_eq!(state().await, (true, String::new()), "committed");
    drop(pg.tenant(ws).await.unwrap());
    assert_eq!(state().await, (true, String::new()), "dropped");
    let mut tx = pg.tenant(ws).await.unwrap();
    sqlx::query("SELECT 1 / 0").execute(&mut *tx).await.unwrap_err();
    drop(tx);
    assert_eq!(state().await, (true, String::new()), "failed");
}

/// Several replicas start at once.
#[sqlx::test]
async fn servers_that_start_together_all_start(_: PgPoolOptions, connect: PgConnectOptions) {
    use sqlx::ConnectOptions;
    let url = connect.to_url_lossy();
    let starts: Vec<_> = (0..8)
        .map(|_| {
            let url = url.clone();
            tokio::spawn(async move { Postgres::connect(url.as_str()).await.map(drop) })
        })
        .collect();
    for start in starts {
        start.await.unwrap().unwrap();
    }
}

#[sqlx::test]
async fn without_the_role_bento_works_as_before(options: PgPoolOptions, connect: PgConnectOptions) {
    use sqlx::ConnectOptions;
    let pg = Postgres::unguarded(options, connect.to_url_lossy().as_str()).await.unwrap();
    let ws = first_workspace(&pg).await;
    let (issue, _) = fill(&pg, ws).await;
    assert_eq!(CommentStore::list(&pg, ws, issue).await.unwrap().len(), 1);
    let taken: bool = sqlx::query_scalar("SELECT current_user <> session_user")
        .fetch_one(&mut *pg.tenant(ws).await.unwrap())
        .await
        .unwrap();
    assert!(!taken);
}

/// The numbers of ADR-0046: `cargo test --release -p bento-postgres what_it_costs -- --ignored --nocapture`.
#[sqlx::test]
#[ignore = "a measure, not a test"]
async fn what_it_costs(pool: PgPool) {
    let (pg, ws, other) = two_tenants(pool).await;
    // 200 issues of 50 comments in each workspace.
    for ws in [ws, other] {
        let (issue, _) = fill_more(&pg, ws).await;
        assert_eq!(CommentStore::list(&pg, ws, issue).await.unwrap().len(), 50);
    }
    sqlx::query("ANALYZE").execute(&pg.0).await.unwrap();
    let issue: Uuid =
        sqlx::query_scalar("SELECT issue_id FROM comments WHERE workspace_id = $1 AND body = 'x' LIMIT 1")
            .bind(ws.0)
            .fetch_one(&pg.0)
            .await
            .unwrap();
    let sql = "SELECT id, body FROM comments WHERE workspace_id = $1 AND issue_id = $2 ORDER BY created_at, id";
    let (mut trip, mut direct, mut plain, mut tenant) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    // Taken in turn, so that a slow moment weighs on all of them.
    for round in 0..2200 {
        let at = Instant::now();
        sqlx::query("SELECT 1").execute(&pg.0).await.unwrap();
        let one = at.elapsed();
        let at = Instant::now();
        sqlx::query(sql).bind(ws.0).bind(issue).fetch_all(&pg.0).await.unwrap();
        let two = at.elapsed();
        let at = Instant::now();
        let mut tx = pg.0.begin().await.unwrap();
        sqlx::query(sql).bind(ws.0).bind(issue).fetch_all(&mut *tx).await.unwrap();
        drop(tx);
        let three = at.elapsed();
        let at = Instant::now();
        let mut tx = pg.tenant(ws).await.unwrap();
        sqlx::query(sql).bind(ws.0).bind(issue).fetch_all(&mut *tx).await.unwrap();
        drop(tx);
        let four = at.elapsed();
        if round >= 200 {
            trip.push(one);
            direct.push(two);
            plain.push(three);
            tenant.push(four);
        }
    }
    for (name, times) in [("SELECT 1", trip), ("direct", direct), ("BEGIN", plain), ("tenant", tenant)] {
        println!("{name:>9}: {}", spread(times));
    }
    // The wide read: every comment of the workspace, where a policy weighs on each row.
    let mut wide = [Vec::new(), Vec::new()];
    for round in 0..400 {
        let guarded = round % 2 == 1;
        let mut tx = if guarded { pg.tenant(ws).await.unwrap() } else { pg.0.begin().await.unwrap() };
        let at = Instant::now();
        let sql = "SELECT count(*) FROM comments WHERE workspace_id = $1 AND body ILIKE '%y%'";
        sqlx::query(sql).bind(ws.0).execute(&mut *tx).await.unwrap();
        wide[usize::from(guarded)].push(at.elapsed());
    }
    let [owner, tenant] = wide;
    println!("wide, owner: {}\nwide, tenant: {}", spread(owner), spread(tenant));
    let explain = AssertSqlSafe(format!(
        "EXPLAIN SELECT id, body FROM comments WHERE workspace_id = '{}' AND issue_id = '{issue}' ORDER BY created_at, id",
        ws.0
    ));
    let plan: Vec<String> = sqlx::query_scalar(explain).fetch_all(&mut *pg.tenant(ws).await.unwrap()).await.unwrap();
    println!("{}", plan.join("\n"));
}

async fn fill_more(pg: &Postgres, ws: WorkspaceId) -> (IssueId, MemberId) {
    let (team, by): (Uuid, Uuid) = sqlx::query_as(
        "SELECT t.id, m.id FROM teams t JOIN workspace_members m USING (workspace_id)
         WHERE workspace_id = $1 AND m.deactivated_at IS NULL",
    )
    .bind(ws.0)
    .fetch_one(&pg.0)
    .await
    .unwrap();
    let mut last = IssueId(Uuid::nil());
    for _ in 0..200 {
        let new = NewIssue { title: "Many".into(), ..NewIssue::default() };
        last = IssueStore::create(pg, ws, MemberId(by), TeamId(team), &new).await.unwrap();
        sqlx::query(
            "INSERT INTO comments (id, workspace_id, issue_id, author_id, body)
             SELECT gen_random_uuid(), $1, $2, $3, 'x' FROM generate_series(1, 50)",
        )
        .bind(ws.0)
        .bind(last.0)
        .bind(by)
        .execute(&pg.0)
        .await
        .unwrap();
    }
    (last, MemberId(by))
}

fn spread(mut times: Vec<Duration>) -> String {
    times.sort();
    let at = |part: usize| times[times.len().saturating_mul(part) / 100].as_micros();
    format!("median {} µs, p95 {} µs", at(50), at(95))
}
