//! The rules the schema itself must hold, whatever the code above it does.

use bento_domain::ports::{AccountStore, DocumentStore, NewAdmin, NewWorkspace};
use bento_domain::{Slug, TeamKey, WorkspaceId};
use sqlx::PgPool;
use uuid::Uuid;

use crate::Postgres;

fn new_workspace() -> NewWorkspace {
    NewWorkspace {
        slug: Slug::try_from("acme".to_string()).unwrap(),
        name: "Acme".into(),
        team_key: TeamKey::try_from("ENG".to_string()).unwrap(),
        team_name: "Engineering".into(),
    }
}

pub async fn first_workspace(pg: &Postgres) -> WorkspaceId {
    pg.create_first_admin(NewAdmin { email: "a@b.c".into(), password_hash: "x".into() }).await.unwrap();
    pg.create_first_workspace(new_workspace()).await.unwrap().unwrap()
}

/// A second tenant with one team, one state, one member. Returns (workspace, team, state, member).
async fn other_tenant(pool: &PgPool) -> (Uuid, Uuid, Uuid, Uuid) {
    let [ws, team, state, member] = [(); 4].map(|()| Uuid::now_v7());
    sqlx::query("INSERT INTO workspaces (id, slug, name) VALUES ($1, 'other', 'Other')")
        .bind(ws)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO teams (id, workspace_id, key, name) VALUES ($1, $2, 'ENG', 'Same key')")
        .bind(team)
        .bind(ws)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO workflow_states (id, workspace_id, team_id, name, category, color, position) VALUES ($1, $2, $3, 'Todo', 'unstarted', '#000000', 0)")
        .bind(state).bind(ws).bind(team).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO members (id, workspace_id, kind, name, role) VALUES ($1, $2, 'agent', 'Bot', 'member')")
        .bind(member)
        .bind(ws)
        .execute(pool)
        .await
        .unwrap();
    (ws, team, state, member)
}

#[sqlx::test]
async fn the_first_boot_runs_once(pool: PgPool) {
    let pg = Postgres(pool.clone());
    assert!(!pg.has_users().await.unwrap());
    first_workspace(&pg).await;
    assert!(pg.has_users().await.unwrap());
    let (a, b) = tokio::join!(pg.create_first_workspace(new_workspace()), pg.create_first_workspace(new_workspace()));
    assert_eq!((a.unwrap(), b.unwrap()), (None, None));

    let states: Vec<String> =
        sqlx::query_scalar("SELECT name FROM workflow_states ORDER BY position").fetch_all(&pool).await.unwrap();
    assert_eq!(states, ["Backlog", "Todo", "In Progress", "In Review", "Done", "Canceled"]);
    let owners: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM members m JOIN team_members t ON t.member_id = m.id WHERE m.role = 'owner'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(owners, 1);
}

#[sqlx::test]
async fn an_issue_cannot_point_to_another_tenant(pool: PgPool) {
    let pg = Postgres(pool.clone());
    let ws = first_workspace(&pg).await;
    let (other, _, other_state, other_member) = other_tenant(&pool).await;
    let (team, state, member): (Uuid, Uuid, Uuid) = sqlx::query_as(
        "SELECT t.id, s.id, m.id FROM teams t JOIN workflow_states s ON s.team_id = t.id
         JOIN members m ON m.workspace_id = t.workspace_id WHERE t.workspace_id = $1 LIMIT 1",
    )
    .bind(ws.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    let doc = pg.create(ws, "").await.unwrap().0;
    let other_doc = pg.create(WorkspaceId(other), "").await.unwrap().0;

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
