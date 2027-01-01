//! The rules the schema itself must hold, whatever the code above it does.

use bento_domain::ports::{AccountStore, DocumentStore, WorkspaceStore};
use bento_domain::{TeamDetails, TeamKey, UserId, WorkspaceId};
use sqlx::PgPool;
use uuid::Uuid;

use crate::Postgres;

pub async fn new_user(pg: &Postgres, email: &str) -> UserId {
    sqlx::query_scalar("INSERT INTO users (email, name, password_hash, email_confirmed) VALUES ($1, 'Someone', 'x', TRUE) RETURNING id")
        .bind(email)
        .fetch_one(&pg.0)
        .await
        .map(UserId)
        .unwrap()
}

/// The workspace of a fresh install, with its admin `a@b.c` and one team.
pub async fn first_workspace(pg: &Postgres) -> WorkspaceId {
    pg.create_first_admin("a@b.c", "x").await.unwrap();
    sqlx::query_scalar("SELECT id FROM workspaces").fetch_one(&pg.0).await.map(WorkspaceId).unwrap()
}

/// A workspace and its owner on a database of an older migration, which the code of today may not write to.
pub async fn old_workspace(pg: &Postgres) -> WorkspaceId {
    sqlx::query_scalar(
        "WITH u AS (INSERT INTO users (email, name, password_hash) VALUES ('a@b.c', 'Ann', 'x') RETURNING id),
              w AS (INSERT INTO workspaces (url_key, name) VALUES ('bento', 'Bento') RETURNING id)
         INSERT INTO workspace_members (workspace_id, user_id, role) SELECT w.id, u.id, 'owner' FROM w, u
         RETURNING workspace_id",
    )
    .fetch_one(&pg.0)
    .await
    .map(WorkspaceId)
    .unwrap()
}

pub fn first_team() -> TeamDetails {
    TeamDetails { key: TeamKey::try_from("ENG".to_string()).unwrap(), name: "Engineering".into(), private: false }
}

/// A second tenant with one team, one state, one member. Returns (workspace, team, state, member).
pub async fn other_tenant(pool: &PgPool) -> (Uuid, Uuid, Uuid, Uuid) {
    let [ws, team, state, member] = [(); 4].map(|()| Uuid::now_v7());
    sqlx::query("INSERT INTO workspaces (id, url_key, name) VALUES ($1, 'other', 'Other')")
        .bind(ws)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO teams (id, workspace_id, key, name) VALUES ($1, $2, 'BEN', 'Same key')")
        .bind(team)
        .bind(ws)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO workflow_states (id, workspace_id, team_id, name, category, color, position) VALUES ($1, $2, $3, 'Todo', 'unstarted', '#000000', 0)")
        .bind(state).bind(ws).bind(team).execute(pool).await.unwrap();
    sqlx::query(
        "INSERT INTO workspace_members (id, workspace_id, kind, name, role) VALUES ($1, $2, 'agent', 'Bot', 'member')",
    )
    .bind(member)
    .bind(ws)
    .execute(pool)
    .await
    .unwrap();
    (ws, team, state, member)
}

#[sqlx::test]
async fn a_team_starts_with_its_states_and_people(pool: PgPool) {
    first_workspace(&Postgres(pool.clone())).await;
    let states: Vec<String> =
        sqlx::query_scalar("SELECT name FROM workflow_states ORDER BY position").fetch_all(&pool).await.unwrap();
    assert_eq!(states, ["Backlog", "Todo", "In Progress", "In Review", "Done", "Canceled"]);
    let people: i64 = sqlx::query_scalar("SELECT count(*) FROM team_members").fetch_one(&pool).await.unwrap();
    assert_eq!(people, 1);
}

#[sqlx::test]
async fn a_workspace_is_deleted_with_everything_in_it(pool: PgPool) {
    let pg = Postgres(pool.clone());
    let ws = first_workspace(&pg).await;
    let [doc, project_doc] = [pg_doc(&pg, ws).await, pg_doc(&pg, ws).await];
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE TEMP TABLE t AS SELECT t.workspace_id ws, t.id team, s.id state, m.id member, gen_random_uuid() x
             FROM teams t JOIN workflow_states s ON s.team_id = t.id
             JOIN workspace_members m ON m.workspace_id = t.workspace_id LIMIT 1;
         INSERT INTO projects (id, workspace_id, name, description_id, lead_id)
             SELECT x, ws, 'P', '{project_doc}', member FROM t;
         INSERT INTO project_milestones (id, workspace_id, project_id, name, position) SELECT x, ws, x, 'M', 0 FROM t;
         INSERT INTO cycles (id, workspace_id, team_id, number, starts_at, ends_at)
             SELECT x, ws, team, 1, now(), now() + interval '1 day' FROM t;
         INSERT INTO issues (id, workspace_id, team_id, number, title, description_id, state_id, creator_id, assignee_id,
                             project_id, milestone_id, cycle_id)
             SELECT x, ws, team, 1, 'T', '{doc}', state, member, member, x, x, x FROM t;
         INSERT INTO comments (id, workspace_id, issue_id, author_id, body) SELECT x, ws, x, member, 'B' FROM t;
         INSERT INTO attachments (id, workspace_id, issue_id, comment_id, file_name, content_type, size_bytes, uploaded_by)
             SELECT x, ws, x, x, 'f', 'text/plain', 1, member FROM t;
         INSERT INTO agent_sessions (id, workspace_id, issue_id, agent_id, started_by)
             SELECT x, ws, x, member, member FROM t;"
    )))
    .execute(&pool)
    .await
    .unwrap();
    WorkspaceStore::delete(&pg, ws).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT (SELECT count(*) FROM comments) + (SELECT count(*) FROM documents)")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

async fn pg_doc(pg: &Postgres, ws: WorkspaceId) -> Uuid {
    DocumentStore::create(pg, ws, "").await.unwrap().0
}

#[sqlx::test]
async fn an_issue_cannot_point_to_another_tenant(pool: PgPool) {
    let pg = Postgres(pool.clone());
    let ws = first_workspace(&pg).await;
    let (other, _, other_state, other_member) = other_tenant(&pool).await;
    let (team, state, member): (Uuid, Uuid, Uuid) = sqlx::query_as(
        "SELECT t.id, s.id, m.id FROM teams t JOIN workflow_states s ON s.team_id = t.id
         JOIN workspace_members m ON m.workspace_id = t.workspace_id WHERE t.workspace_id = $1 LIMIT 1",
    )
    .bind(ws.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    let doc = pg_doc(&pg, ws).await;
    let other_doc = pg_doc(&pg, WorkspaceId(other)).await;

    let insert = async |doc: Uuid, state: Uuid, creator: Uuid, assignee: Uuid| {
        sqlx::query(
            "INSERT INTO issues (id, workspace_id, team_id, number, title, description_id, state_id, creator_id, assignee_id)
             VALUES ($1, $2, $3, 1, 'T', $4, $5, $6, $7)",
        )
        .bind(Uuid::now_v7()).bind(ws.0).bind(team).bind(doc).bind(state).bind(creator).bind(assignee)
        .execute(&pool)
        .await
        .map_err(|e| e.into_database_error().and_then(|e| e.constraint().map(str::to_string)).unwrap_or_default())
    };
    assert_eq!(insert(other_doc, state, member, member).await.unwrap_err(), "issues_workspace_id_description_id_fkey");
    assert_eq!(insert(doc, other_state, member, member).await.unwrap_err(), "issues_team_id_state_id_fkey");
    assert_eq!(insert(doc, state, other_member, member).await.unwrap_err(), "issues_workspace_id_creator_id_fkey");
    assert_eq!(insert(doc, state, member, other_member).await.unwrap_err(), "issues_workspace_id_assignee_id_fkey");
    insert(doc, state, member, member).await.unwrap();
}

#[sqlx::test]
async fn cycles_of_a_team_do_not_overlap(pool: PgPool) {
    let pg = Postgres(pool.clone());
    let ws = first_workspace(&pg).await;
    let (other, other_team, ..) = other_tenant(&pool).await;
    let team: Uuid =
        sqlx::query_scalar("SELECT id FROM teams WHERE workspace_id = $1").bind(ws.0).fetch_one(&pool).await.unwrap();
    let insert = async |ws: Uuid, team: Uuid, number: i32, from: &str, to: &str| {
        sqlx::query(
            "INSERT INTO cycles (id, workspace_id, team_id, number, starts_at, ends_at)
             VALUES ($1, $2, $3, $4, $5::timestamptz, $6::timestamptz)",
        )
        .bind(Uuid::now_v7())
        .bind(ws)
        .bind(team)
        .bind(number)
        .bind(from)
        .bind(to)
        .execute(&pool)
        .await
        .is_ok()
    };
    assert!(insert(ws.0, team, 1, "2027-01-04Z", "2027-01-18Z").await);
    assert!(!insert(ws.0, team, 2, "2027-01-17Z", "2027-01-31Z").await);
    assert!(insert(ws.0, team, 2, "2027-01-18Z", "2027-02-01Z").await, "back to back");
    assert!(insert(other, other_team, 1, "2027-01-04Z", "2027-01-18Z").await, "another team");
}
