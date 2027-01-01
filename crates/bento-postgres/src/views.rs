use async_trait::async_trait;
use bento_domain::ports::{Result, SavedViewStore, StoreError};
use bento_domain::{ChangeOp, MemberId, SavedView, SavedViewDetails, SavedViewId, TeamId, WorkflowState, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, error, log};

type ViewRow = (Uuid, Uuid, Uuid, String, bool, Value, DateTime<Utc>, DateTime<Utc>);

fn view((id, team, owner, name, shared, filter, created_at, updated_at): ViewRow) -> SavedView {
    SavedView {
        id: SavedViewId(id),
        team: TeamId(team),
        owner: MemberId(owner),
        details: SavedViewDetails { name, shared, filter },
        created_at,
        updated_at,
    }
}

async fn one(tx: &mut PgConnection, workspace: WorkspaceId, id: SavedViewId) -> Result<SavedView> {
    let row = sqlx::query_as(
        "SELECT id, team_id, owner_id, name, shared, filter, created_at, updated_at FROM saved_views
         WHERE workspace_id = $1 AND id = $2",
    )
    .bind(workspace.0)
    .bind(id.0)
    .fetch_optional(tx)
    .await
    .map_err(error)?;
    row.map(view).ok_or(StoreError::NotFound)
}

/// Writes it in the events, and tells the clients that see it, before or after, to read the views again.
async fn logged(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    name: &str,
    view: &SavedView,
    shared: bool,
    op: ChangeOp,
) -> Result<()> {
    // Not its name: a personal view is its owner's business.
    let payload = json!({ "team": view.team, "owner": view.owner, "shared": shared });
    log::event(tx, workspace, by, name, ("view", view.id.0), &payload).await?;
    log::change(tx, workspace, ("view", view.id.0), op, &payload).await
}

/// Puts `to` wherever a filter holds `from`, once in each list. Whether it held it.
pub(crate) fn replace(filter: &mut Value, from: &Value, to: &Value) -> bool {
    if filter == from {
        to.clone_into(filter);
        return true;
    }
    // Every one of them: `any` would stop at the first.
    let mut found = false;
    match filter {
        Value::Array(list) => {
            list.iter_mut().for_each(|value| found |= replace(value, from, to));
            let mut kept = false;
            list.retain(|value| !found || value != to || !std::mem::replace(&mut kept, true));
        }
        Value::Object(fields) => fields.values_mut().for_each(|value| found |= replace(value, from, to)),
        _ => {}
    }
    found
}

/// The saved views of the team name its states: those that name `old` name `new` from now.
pub(crate) async fn follow_state(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    team: TeamId,
    (old, new): (&WorkflowState, &WorkflowState),
) -> Result<()> {
    // As the API's `StateName`.
    let named = |state: &WorkflowState| json!({ "category": state.category.as_str(), "name": state.name });
    let rows: Vec<ViewRow> = sqlx::query_as(
        "SELECT id, team_id, owner_id, name, shared, filter, created_at, updated_at FROM saved_views
         WHERE workspace_id = $1 AND team_id = $2 ORDER BY id FOR UPDATE",
    )
    .bind(workspace.0)
    .bind(team.0)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    for mut view in rows.into_iter().map(view) {
        if !replace(&mut view.details.filter, &named(old), &named(new)) {
            continue;
        }
        sqlx::query("UPDATE saved_views SET filter = $2, updated_at = now() WHERE id = $1")
            .bind(view.id.0)
            .bind(&view.details.filter)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        logged(tx, workspace, by, "view.updated", &view, view.details.shared, ChangeOp::Upsert).await?;
    }
    Ok(())
}

#[async_trait]
impl SavedViewStore for Postgres {
    async fn views(&self, workspace: WorkspaceId, owner: MemberId, teams: &[TeamId]) -> Result<Vec<SavedView>> {
        let mut tx = self.tenant(workspace).await?;
        let teams: Vec<Uuid> = teams.iter().map(|team| team.0).collect();
        let rows = sqlx::query_as(
            "SELECT id, team_id, owner_id, name, shared, filter, created_at, updated_at FROM saved_views
             WHERE workspace_id = $1 AND (owner_id = $2 OR (shared AND team_id = ANY($3))) ORDER BY lower(name), id",
        )
        .bind(workspace.0)
        .bind(owner.0)
        .bind(&teams)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        Ok(rows.into_iter().map(view).collect())
    }

    async fn view(&self, workspace: WorkspaceId, id: SavedViewId) -> Result<SavedView> {
        one(&mut *self.tenant(workspace).await?, workspace, id).await
    }

    async fn create_view(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        details: &SavedViewDetails,
    ) -> Result<SavedViewId> {
        let mut tx = self.tenant(workspace).await?;
        let id = SavedViewId::new();
        sqlx::query(
            "INSERT INTO saved_views (id, workspace_id, team_id, owner_id, name, shared, filter)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(team.0)
        .bind(by.0)
        .bind(&details.name)
        .bind(details.shared)
        .bind(&details.filter)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let saved = one(&mut tx, workspace, id).await?;
        logged(&mut tx, workspace, by, "view.created", &saved, details.shared, ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn change_view(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: SavedViewId,
        details: &SavedViewDetails,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let old = one(&mut tx, workspace, id).await?;
        if old.details == *details {
            return Ok(());
        }
        sqlx::query(
            "UPDATE saved_views SET name = $3, shared = $4, filter = $5, updated_at = now()
             WHERE workspace_id = $1 AND id = $2",
        )
        .bind(workspace.0)
        .bind(id.0)
        .bind(&details.name)
        .bind(details.shared)
        .bind(&details.filter)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let shared = old.details.shared || details.shared;
        logged(&mut tx, workspace, by, "view.updated", &old, shared, ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_view(&self, workspace: WorkspaceId, by: MemberId, id: SavedViewId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let old = one(&mut tx, workspace, id).await?;
        sqlx::query("DELETE FROM saved_views WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        logged(&mut tx, workspace, by, "view.deleted", &old, old.details.shared, ChangeOp::Delete).await?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{ChangeLog, EventStore, TeamStore};
    use bento_domain::{Changes, TeamDetails, TeamKey};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;
    use crate::teams::tests::{admin, new_member};

    fn details(name: &str, shared: bool) -> SavedViewDetails {
        SavedViewDetails { name: name.into(), shared, filter: json!({ "priorities": ["urgent"] }) }
    }

    #[sqlx::test]
    async fn a_view_is_its_owners_until_shared_with_the_team(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let ann = admin(&pg, ws).await;
        let bob = new_member(&pg, ws, "bob@b.c").await;
        let team = TeamStore::list(&pg, ws, ann).await.unwrap()[0].id;
        let mine = pg.create_view(ws, ann, team, &details("Mine", false)).await.unwrap();
        let ours = pg.create_view(ws, ann, team, &details("Ours", true)).await.unwrap();
        let names = |views: Vec<SavedView>| views.into_iter().map(|v| v.details.name).collect::<Vec<_>>();
        assert_eq!(names(pg.views(ws, ann, &[team]).await.unwrap()), ["Mine", "Ours"]);
        assert_eq!(names(pg.views(ws, bob, &[team]).await.unwrap()), ["Ours"]);
        assert!(pg.views(ws, bob, &[]).await.unwrap().is_empty(), "not without the team");

        let saved = pg.view(ws, ours).await.unwrap();
        assert_eq!((saved.owner, saved.team, &saved.details), (ann, team, &details("Ours", true)));
        pg.change_view(ws, ann, mine, &details("Shared now", true)).await.unwrap();
        assert_eq!(names(pg.views(ws, bob, &[team]).await.unwrap()), ["Ours", "Shared now"]);
        let changed = pg.view(ws, mine).await.unwrap();
        assert!(changed.updated_at >= changed.created_at);
        pg.delete_view(ws, ann, ours).await.unwrap();
        assert!(matches!(pg.view(ws, ours).await, Err(StoreError::NotFound)));
        assert!(matches!(pg.delete_view(ws, ann, ours).await, Err(StoreError::NotFound)));

        // Each one is logged, without its name.
        let Changes::Next(changes) = pg.since(ws, 0, 100).await.unwrap() else { panic!("expired") };
        let views: Vec<_> = changes.iter().filter(|c| c.entity == "view").collect();
        assert_eq!(views.len(), 4);
        assert_eq!(views[2].payload, json!({ "team": team, "owner": ann, "shared": true }));
        assert_eq!(views[3].op, ChangeOp::Delete);
        let events = pg.about(ws, mine.0, None, 10).await.unwrap();
        assert_eq!(events.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["view.created", "view.updated"]);
    }

    #[sqlx::test]
    async fn a_view_goes_with_its_team_and_only_in_its_workspace(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let ann = admin(&pg, ws).await;
        let key = TeamKey::try_from("OPS".to_string()).unwrap();
        let ops =
            TeamStore::create(&pg, ws, ann, &TeamDetails { key, name: "Ops".into(), private: false }).await.unwrap();
        let unknown = TeamId::new();
        assert!(matches!(pg.create_view(ws, ann, unknown, &details("X", false)).await, Err(StoreError::Invalid(_))));
        let too_long = details(&"x".repeat(65), false);
        assert!(matches!(pg.create_view(ws, ann, ops, &too_long).await, Err(StoreError::Invalid(_))));
        let not_object = SavedViewDetails { filter: json!([]), ..details("X", false) };
        assert!(matches!(pg.create_view(ws, ann, ops, &not_object).await, Err(StoreError::Invalid(_))));
        let view = pg.create_view(ws, ann, ops, &details("Ops", true)).await.unwrap();
        assert!(matches!(pg.view(WorkspaceId::new(), view).await, Err(StoreError::NotFound)));
        sqlx::query("DELETE FROM teams WHERE id = $1").bind(ops.0).execute(&pg.0).await.unwrap();
        assert!(matches!(pg.view(ws, view).await, Err(StoreError::NotFound)));
    }
}
