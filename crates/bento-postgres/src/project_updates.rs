//! What people say of how a project goes (ADR-0056). Each change is told as a change of the project, whose health it
//! may move.

use async_trait::async_trait;
use bento_domain::ports::{ProjectUpdateStore, Result, StoreError};
use bento_domain::{Health, MemberId, ProjectId, ProjectUpdate, ProjectUpdateId, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::projects::{health, lock, logged};
use crate::{Postgres, error};

type Row = (Uuid, Uuid, Uuid, String, String, DateTime<Utc>, Option<DateTime<Utc>>);

fn update((id, project, author, how, body, created_at, edited_at): Row) -> Result<ProjectUpdate> {
    Ok(ProjectUpdate {
        id: ProjectUpdateId(id),
        project: ProjectId(project),
        author: MemberId(author),
        health: health(&how)?,
        body,
        created_at,
        edited_at,
    })
}

async fn one(tx: &mut PgConnection, workspace: WorkspaceId, id: ProjectUpdateId) -> Result<ProjectUpdate> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT id, project_id, author_id, health, body, created_at, edited_at FROM project_updates
         WHERE workspace_id = $1 AND id = $2",
    )
    .bind(workspace.0)
    .bind(id.0)
    .fetch_optional(tx)
    .await
    .map_err(error)?;
    update(row.ok_or(StoreError::NotFound)?)
}

#[async_trait]
impl ProjectUpdateStore for Postgres {
    async fn project_updates(&self, workspace: WorkspaceId, project: ProjectId) -> Result<Vec<ProjectUpdate>> {
        let mut tx = self.tenant(workspace).await?;
        // shortcut: all of them at once, as the comments of an issue; pages when projects have hundreds.
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, project_id, author_id, health, body, created_at, edited_at FROM project_updates
             WHERE workspace_id = $1 AND project_id = $2 ORDER BY created_at DESC, id DESC",
        )
        .bind(workspace.0)
        .bind(project.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter().map(update).collect()
    }

    async fn project_update(&self, workspace: WorkspaceId, id: ProjectUpdateId) -> Result<ProjectUpdate> {
        one(&mut *self.tenant(workspace).await?, workspace, id).await
    }

    async fn post_project_update(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        project: ProjectId,
        health: Health,
        body: &str,
    ) -> Result<ProjectUpdateId> {
        let mut tx = self.tenant(workspace).await?;
        let project = lock(&mut tx, workspace, project).await?;
        let id = ProjectUpdateId::new();
        // Not `now()`, which is before the lock: of two at once, the last one in is the latest.
        sqlx::query(
            "INSERT INTO project_updates (id, workspace_id, project_id, author_id, health, body, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, clock_timestamp())",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(project.id.0)
        .bind(by.0)
        .bind(health.as_str())
        .bind(body)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "update": id, "health": health.as_str() });
        logged(&mut tx, workspace, by, "project_update.created", &project, &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn edit_project_update(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: ProjectUpdateId,
        health: Health,
        body: &str,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let project = one(&mut tx, workspace, id).await?.project;
        let project = lock(&mut tx, workspace, project).await?;
        // Read again under the lock: gone, or changed meanwhile.
        let old = one(&mut tx, workspace, id).await?;
        if (old.health, old.body.as_str()) == (health, body) {
            return Ok(());
        }
        sqlx::query("UPDATE project_updates SET health = $2, body = $3, edited_at = now() WHERE id = $1")
            .bind(id.0)
            .bind(health.as_str())
            .bind(body)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let payload = json!({ "update": id, "health": health.as_str() });
        logged(&mut tx, workspace, by, "project_update.edited", &project, &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_project_update(&self, workspace: WorkspaceId, by: MemberId, id: ProjectUpdateId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let project = one(&mut tx, workspace, id).await?.project;
        let project = lock(&mut tx, workspace, project).await?;
        let deleted = sqlx::query("DELETE FROM project_updates WHERE id = $1")
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        if deleted.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        logged(&mut tx, workspace, by, "project_update.deleted", &project, &json!({ "update": id })).await?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{ChangeLog, ExportStore, ProjectStore, TeamStore};
    use bento_domain::{ChangeOp, Changes, ProjectDetails};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;
    use crate::teams::tests::admin;

    #[sqlx::test]
    async fn the_latest_update_gives_the_health_and_the_others_stay(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let ann = admin(&pg, ws).await;
        let team = TeamStore::list(&pg, ws, ann).await.unwrap()[0].id;
        let details = ProjectDetails {
            name: "Launch".into(),
            color: "#5e6ad2".into(),
            teams: vec![team],
            ..ProjectDetails::default()
        };
        let id = pg.create_project(ws, ann, &details, "").await.unwrap();
        let other = pg.create_project(ws, ann, &ProjectDetails { name: "Other".into(), ..details }, "").await.unwrap();
        let health = async || {
            let list = pg.projects(ws, &[team]).await.unwrap();
            let healths: Vec<_> = list.iter().map(|p| p.health).collect();
            assert_eq!(healths[0], pg.project(ws, id).await.unwrap().0.health, "the list and the page agree");
            assert_eq!(healths[1], None, "only its own");
            healths[0]
        };
        assert_eq!(health().await, None);

        sqlx::query(
            "INSERT INTO webhooks (id, workspace_id, url, sealed_secret, event_names)
             VALUES (gen_random_uuid(), $1, 'https://hooks.example', '', '{}')",
        )
        .bind(ws.0)
        .execute(&pg.0)
        .await
        .unwrap();
        let first = pg.post_project_update(ws, ann, id, Health::OnTrack, "All **well**.").await.unwrap();
        let second = pg.post_project_update(ws, ann, id, Health::OffTrack, "Blocked.").await.unwrap();
        assert_eq!(health().await, Some(Health::OffTrack));
        let list = pg.project_updates(ws, id).await.unwrap();
        assert_eq!(list.iter().map(|u| u.id).collect::<Vec<_>>(), [second, first], "the latest first");
        assert_eq!((list[1].author, list[1].body.as_str(), list[1].edited_at), (ann, "All **well**.", None));
        assert_eq!(pg.project_updates(ws, other).await.unwrap(), []);

        // An older one that is edited does not become the latest; the same text again is no edit.
        pg.edit_project_update(ws, ann, first, Health::OnTrack, "All **well**.").await.unwrap();
        assert_eq!(pg.project_update(ws, first).await.unwrap().edited_at, None);
        pg.edit_project_update(ws, ann, first, Health::AtRisk, "Late.").await.unwrap();
        assert!(pg.project_update(ws, first).await.unwrap().edited_at.is_some());
        assert_eq!(health().await, Some(Health::OffTrack));
        pg.edit_project_update(ws, ann, second, Health::OnTrack, "Unblocked.").await.unwrap();
        assert_eq!(health().await, Some(Health::OnTrack));

        let projects = pg.dump(ws, "projects").await.unwrap();
        let mine = projects.as_array().unwrap().iter().find(|p| p["name"] == "Launch").unwrap();
        let said: Vec<_> =
            mine["updates"].as_array().unwrap().iter().map(|u| (u["health"].clone(), u["body"].clone())).collect();
        assert_eq!(said, [(json!("at_risk"), json!("Late.")), (json!("on_track"), json!("Unblocked."))], "in order");
        assert_eq!(mine["updates"][0]["author"], json!(ann));

        pg.delete_project_update(ws, ann, second).await.unwrap();
        assert_eq!(health().await, Some(Health::AtRisk), "the one before is the latest again");
        assert!(matches!(pg.delete_project_update(ws, ann, second).await, Err(StoreError::NotFound)));
        let late = pg.edit_project_update(ws, ann, second, Health::AtRisk, "x").await;
        assert!(matches!(late, Err(StoreError::NotFound)));

        // Each is an event of the project, queued for the webhooks, and a change for who sees its teams.
        let names: Vec<(String, Uuid, serde_json::Value)> = sqlx::query_as(
            "SELECT e.name, e.subject_id, d.body->'payload' FROM events e JOIN webhook_deliveries d ON d.event_id = e.id
             WHERE e.name LIKE 'project_update.%' ORDER BY e.id",
        )
        .fetch_all(&pg.0)
        .await
        .unwrap();
        let told: Vec<_> = names.iter().map(|(name, _, _)| name.trim_start_matches("project_update.")).collect();
        assert_eq!(told, ["created", "created", "edited", "edited", "deleted"]);
        assert!(names.iter().all(|(_, subject, _)| *subject == id.0));
        assert_eq!(names[1].2, json!({ "update": second, "health": "off_track" }));
        let Changes::Next(changes) = pg.since(ws, 0, 500).await.unwrap() else { panic!("a gap") };
        let last = changes.last().unwrap();
        assert_eq!((last.entity.as_str(), last.entity_id, last.op), ("project", id.0, ChangeOp::Upsert));
        assert_eq!(last.payload["teams"], json!([team]));

        // They go with their project, as its milestones.
        pg.delete_project(ws, ann, id).await.unwrap();
        assert!(matches!(pg.project_update(ws, first).await, Err(StoreError::NotFound)));
        let gone = pg.post_project_update(ws, ann, id, Health::OnTrack, "Late.").await;
        assert!(matches!(gone, Err(StoreError::NotFound)));
        let elsewhere = pg.project_updates(WorkspaceId::new(), id).await.unwrap();
        assert_eq!(elsewhere, [], "another workspace");
    }
}
