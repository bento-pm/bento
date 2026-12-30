//! Docs: pages of the workspace, written as descriptions are (ADR-0005). A doc of a project is seen by whoever sees
//! the project: its change names the project's teams, as a project's does.

use async_trait::async_trait;
use bento_domain::ports::{DocStore, Result, StoreError};
use bento_domain::{
    ChangeOp, Description, Doc, DocChange, DocId, DocParent, DocumentId, InitiativeId, MemberId, ProjectId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, documents, error, log};

const SELECT: &str =
    "SELECT d.id, d.title, d.project_id, d.initiative_id, d.creator_id, d.created_at, d.updated_at FROM docs d ";

type Row = (Uuid, String, Option<Uuid>, Option<Uuid>, Option<Uuid>, DateTime<Utc>, DateTime<Utc>);

fn doc((id, title, project, initiative, creator, created_at, updated_at): Row) -> Doc {
    let parent = match (project, initiative) {
        (Some(project), _) => DocParent::Project(ProjectId(project)),
        (None, Some(initiative)) => DocParent::Initiative(InitiativeId(initiative)),
        (None, None) => DocParent::Workspace,
    };
    Doc { id: DocId(id), title, parent, creator: creator.map(MemberId), created_at, updated_at }
}

fn columns(parent: DocParent) -> (Option<Uuid>, Option<Uuid>) {
    match parent {
        DocParent::Workspace => (None, None),
        DocParent::Project(project) => (Some(project.0), None),
        DocParent::Initiative(initiative) => (None, Some(initiative.0)),
    }
}

fn fields(title: &str, parent: DocParent) -> serde_json::Map<String, Value> {
    let (project, initiative) = columns(parent);
    serde_json::Map::from_iter([
        ("title".into(), json!(title)),
        ("project".into(), json!(project)),
        ("initiative".into(), json!(initiative)),
    ])
}

async fn lock(tx: &mut PgConnection, workspace: WorkspaceId, id: DocId) -> Result<Doc> {
    let row = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE d.workspace_id = $1 AND d.id = $2 AND d.deleted_at IS NULL FOR UPDATE"
    )))
    .bind(workspace.0)
    .bind(id.0)
    .fetch_optional(tx)
    .await
    .map_err(error)?;
    Ok(doc(row.ok_or(StoreError::NotFound)?))
}

/// Tells the clients: everyone, or those who see one of the teams of its project, before or after.
pub(crate) async fn told(tx: &mut PgConnection, workspace: WorkspaceId, id: DocId, op: ChangeOp) -> Result<()> {
    told_with(tx, workspace, id, op, &[]).await
}

async fn told_with(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    id: DocId,
    op: ChangeOp,
    before: &[Uuid],
) -> Result<()> {
    let teams: Option<Vec<Uuid>> = sqlx::query_scalar(
        "SELECT ARRAY(SELECT x.team_id FROM project_teams x WHERE x.project_id = d.project_id ORDER BY x.team_id)
         FROM docs d WHERE d.id = $1 AND d.project_id IS NOT NULL",
    )
    .bind(id.0)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    // `teams` null: the whole workspace sees it.
    let payload = json!({ "teams": teams, "before": before });
    log::change(tx, workspace, ("doc", id.0), op, &payload).await
}

/// The teams of its project, if it has one: those who saw it before a move are told it went.
async fn teams_of(tx: &mut PgConnection, id: DocId) -> Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT x.team_id FROM docs d JOIN project_teams x ON x.project_id = d.project_id WHERE d.id = $1
         ORDER BY x.team_id",
    )
    .bind(id.0)
    .fetch_all(tx)
    .await
    .map_err(error)
}

/// A project or an initiative of the workspace, not deleted.
async fn check(tx: &mut PgConnection, workspace: WorkspaceId, parent: DocParent) -> Result<()> {
    let found: bool = match parent {
        DocParent::Workspace => true,
        DocParent::Project(project) => sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM projects WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL)",
        )
        .bind(workspace.0)
        .bind(project.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?,
        DocParent::Initiative(initiative) => crate::initiatives::exists(tx, workspace, initiative).await?,
    };
    if found { Ok(()) } else { Err(StoreError::Invalid("parent".into())) }
}

async fn document(tx: &mut PgConnection, workspace: WorkspaceId, id: DocId) -> Result<DocumentId> {
    sqlx::query_scalar("SELECT content_id FROM docs WHERE workspace_id = $1 AND id = $2")
        .bind(workspace.0)
        .bind(id.0)
        .fetch_optional(tx)
        .await
        .map_err(error)?
        .map(DocumentId)
        .ok_or(StoreError::NotFound)
}

async fn touch(tx: &mut PgConnection, workspace: WorkspaceId, id: DocId, when: &'static str) -> Result<()> {
    let touched = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE docs p SET updated_at = clock_timestamp() FROM documents d
         WHERE p.workspace_id = $1 AND p.id = $2 AND p.deleted_at IS NULL AND d.id = p.content_id AND {when}"
    )))
    .bind(workspace.0)
    .bind(id.0)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    if touched.rows_affected() > 0 {
        told(tx, workspace, id, ChangeOp::Upsert).await?;
    }
    Ok(())
}

/// The docs of a project that goes, in its transaction.
pub(crate) async fn delete_of_project(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    project: ProjectId,
) -> Result<()> {
    let gone: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE docs SET deleted_at = now(), updated_at = clock_timestamp()
         WHERE project_id = $1 AND deleted_at IS NULL RETURNING id",
    )
    .bind(project.0)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    for id in gone {
        log::event(&mut *tx, workspace, by, "doc.deleted", ("doc", id), &json!({ "project": project })).await?;
        told(tx, workspace, DocId(id), ChangeOp::Delete).await?;
    }
    Ok(())
}

#[async_trait]
impl DocStore for Postgres {
    async fn docs(&self, workspace: WorkspaceId) -> Result<Vec<Doc>> {
        let mut tx = self.tenant(workspace).await?;
        let rows = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(format!(
            "{SELECT} WHERE d.workspace_id = $1 AND d.deleted_at IS NULL ORDER BY d.updated_at DESC, d.id"
        )))
        .bind(workspace.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        Ok(rows.into_iter().map(doc).collect())
    }

    async fn doc(&self, workspace: WorkspaceId, id: DocId) -> Result<(Doc, Description)> {
        let mut tx = self.tenant(workspace).await?;
        let row = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(format!(
            "{SELECT} WHERE d.workspace_id = $1 AND d.id = $2 AND d.deleted_at IS NULL"
        )))
        .bind(workspace.0)
        .bind(id.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let found = doc(row.ok_or(StoreError::NotFound)?);
        let (text, version) = sqlx::query_as(
            "SELECT t.markdown, t.last_seq FROM documents t JOIN docs d ON d.content_id = t.id WHERE d.id = $1",
        )
        .bind(id.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)?;
        Ok((found, Description { text, version }))
    }

    async fn create_doc(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        title: &str,
        parent: DocParent,
        content: &str,
    ) -> Result<DocId> {
        let mut tx = self.tenant(workspace).await?;
        check(&mut tx, workspace, parent).await?;
        let document = documents::insert(&mut tx, workspace, content).await?;
        let id = DocId::new();
        let (project, initiative) = columns(parent);
        sqlx::query(
            "INSERT INTO docs (id, workspace_id, title, content_id, project_id, initiative_id, creator_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(title)
        .bind(document.0)
        .bind(project)
        .bind(initiative)
        .bind(by.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let event = Value::from(fields(title, parent));
        log::event(&mut tx, workspace, by, "doc.created", ("doc", id.0), &event).await?;
        told(&mut tx, workspace, id, ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn change_doc(&self, workspace: WorkspaceId, by: MemberId, id: DocId, change: &DocChange) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let old = lock(&mut tx, workspace, id).await?;
        let title = change.title.clone().unwrap_or_else(|| old.title.clone());
        let parent = change.parent.unwrap_or(old.parent);
        let rewritten = match &change.content {
            Some(content) => {
                let document = document(&mut tx, workspace, id).await?;
                documents::rewrite(&mut tx, workspace, document, content).await?
            }
            None => false,
        };
        if title == old.title && parent == old.parent && !rewritten {
            return Ok(());
        }
        check(&mut tx, workspace, parent).await?;
        let before_teams = teams_of(&mut tx, id).await?;
        let (project, initiative) = columns(parent);
        sqlx::query(
            "UPDATE docs SET title = $2, project_id = $3, initiative_id = $4, updated_at = clock_timestamp()
             WHERE id = $1",
        )
        .bind(id.0)
        .bind(&title)
        .bind(project)
        .bind(initiative)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let (mut before, mut after) = (fields(&old.title, old.parent), fields(&title, parent));
        before.retain(|name, value| after.get(name) != Some(value));
        after.retain(|name, _| before.contains_key(name));
        if rewritten {
            before.insert("content".into(), Value::Null);
            after.insert("content".into(), Value::Null);
        }
        let event = json!({ "before": before, "after": after });
        log::event(&mut tx, workspace, by, "doc.updated", ("doc", id.0), &event).await?;
        told_with(&mut tx, workspace, id, ChangeOp::Upsert, &before_teams).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_doc(&self, workspace: WorkspaceId, by: MemberId, id: DocId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let old = lock(&mut tx, workspace, id).await?;
        sqlx::query("UPDATE docs SET deleted_at = now(), updated_at = clock_timestamp() WHERE id = $1")
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let event = Value::from(fields(&old.title, old.parent));
        log::event(&mut tx, workspace, by, "doc.deleted", ("doc", id.0), &event).await?;
        told(&mut tx, workspace, id, ChangeOp::Delete).await?;
        tx.commit().await.map_err(error)
    }

    async fn document(&self, workspace: WorkspaceId, id: DocId) -> Result<DocumentId> {
        document(&mut *self.tenant(workspace).await?, workspace, id).await
    }

    async fn edit(&self, workspace: WorkspaceId, by: MemberId, id: DocId, update: &[u8]) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        lock(&mut tx, workspace, id).await?;
        let document = document(&mut tx, workspace, id).await?;
        if !documents::edit(&mut tx, workspace, document, update).await? {
            return Ok(());
        }
        crate::initiatives::text_event(&mut tx, workspace, by, ("doc.updated", ("doc", id.0)), "content").await?;
        touch(&mut tx, workspace, id, "p.updated_at < clock_timestamp() - interval '10 seconds'").await?;
        tx.commit().await.map_err(error)
    }

    async fn settle(&self, workspace: WorkspaceId, id: DocId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        touch(&mut tx, workspace, id, "p.updated_at < d.updated_at").await?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{ChangeLog, InitiativeStore, ProjectStore, TeamStore};
    use bento_domain::{Changes, InitiativeChange, InitiativeDetails, InitiativeStatus, ProjectChange, ProjectDetails};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;
    use crate::teams::tests::admin;

    #[sqlx::test]
    async fn initiatives_group_projects_and_docs_follow_what_they_belong_to(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let by = admin(&pg, ws).await;
        let team = TeamStore::list(&pg, ws, by).await.unwrap()[0].id;
        let goal = InitiativeDetails { name: "Launch v1".into(), owner: Some(by), ..InitiativeDetails::default() };
        let initiative = pg.create_initiative(ws, by, &goal, "Ship it.").await.unwrap();
        let details = ProjectDetails {
            name: "Billing".into(),
            color: "#5e6ad2".into(),
            teams: vec![team],
            initiative: Some(initiative),
            ..ProjectDetails::default()
        };
        let project = pg.create_project(ws, by, &details, "").await.unwrap();
        assert_eq!(pg.project(ws, project).await.unwrap().0.details.initiative, Some(initiative));
        let missing = ProjectChange { initiative: Some(Some(InitiativeId::new())), ..ProjectChange::default() };
        assert!(
            matches!(pg.change_project(ws, by, project, &missing).await, Err(StoreError::Invalid(w)) if w == "initiative")
        );

        let change = InitiativeChange { status: Some(InitiativeStatus::Active), ..InitiativeChange::default() };
        pg.change_initiative(ws, by, initiative, &change).await.unwrap();
        let (found, text) = pg.initiative(ws, initiative).await.unwrap();
        assert_eq!((found.details.status, text.text.as_str()), (InitiativeStatus::Active, "Ship it."));

        let plan = pg.create_doc(ws, by, "Plan", DocParent::Initiative(initiative), "# Plan").await.unwrap();
        let spec = pg.create_doc(ws, by, "Spec", DocParent::Project(project), "").await.unwrap();
        let free = pg.create_doc(ws, by, "Handbook", DocParent::Workspace, "").await.unwrap();
        let bad = pg.create_doc(ws, by, "Lost", DocParent::Project(ProjectId::new()), "").await;
        assert!(matches!(bad, Err(StoreError::Invalid(w)) if w == "parent"));
        pg.change_doc(ws, by, free, &DocChange { title: Some("Guide".into()), ..DocChange::default() }).await.unwrap();
        let titles: Vec<String> = pg.docs(ws).await.unwrap().into_iter().map(|d| d.title).collect();
        assert_eq!(titles, ["Guide", "Spec", "Plan"], "the last changed first");

        // The doc of a project names its teams, for the live feed.
        let Changes::Next(changes) = pg.since(ws, 0, 500).await.unwrap() else { panic!("a gap") };
        let told = changes.iter().rev().find(|c| c.entity == "doc" && c.entity_id == spec.0).unwrap();
        assert_eq!(told.payload["teams"], json!([team]));
        let told = changes.iter().rev().find(|c| c.entity == "doc" && c.entity_id == free.0).unwrap();
        assert_eq!(told.payload["teams"], Value::Null);

        pg.delete_initiative(ws, by, initiative).await.unwrap();
        assert_eq!(pg.project(ws, project).await.unwrap().0.details.initiative, None, "the project stays");
        assert_eq!(pg.doc(ws, plan).await.unwrap().0.parent, DocParent::Workspace, "its doc stays");
        assert!(matches!(pg.initiative(ws, initiative).await, Err(StoreError::NotFound)));

        pg.delete_project(ws, by, project).await.unwrap();
        assert!(matches!(pg.doc(ws, spec).await, Err(StoreError::NotFound)), "the doc of a project goes with it");
        pg.delete_doc(ws, by, free).await.unwrap();
        assert_eq!(pg.docs(ws).await.unwrap().len(), 1);
    }
}
