//! Initiatives: goals above projects, seen by every member. Each change writes its events and one change, for the
//! live feed to tell the whole workspace.

use async_trait::async_trait;
use bento_domain::ports::{InitiativeStore, Result, StoreError};
use bento_domain::{
    ChangeOp, Description, DocumentId, Initiative, InitiativeChange, InitiativeDetails, InitiativeId, InitiativeStatus,
    MemberId, WorkspaceId,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, documents, error, log};

const SELECT: &str = "SELECT i.id, i.name, i.status, i.owner_id, i.target_date, i.creator_id, i.created_at,
                             i.updated_at
                      FROM initiatives i ";

type Row = (Uuid, String, String, Option<Uuid>, Option<NaiveDate>, Option<Uuid>, DateTime<Utc>, DateTime<Utc>);

fn initiative((id, name, status, owner, target_date, creator, created_at, updated_at): Row) -> Result<Initiative> {
    let status = InitiativeStatus::parse(&status).ok_or_else(|| StoreError::backend(format!("status {status}")))?;
    Ok(Initiative {
        id: InitiativeId(id),
        details: InitiativeDetails { name, status, owner: owner.map(MemberId), target_date },
        creator: creator.map(MemberId),
        created_at,
        updated_at,
    })
}

/// Not deleted, in the workspace.
pub(crate) async fn exists(tx: &mut PgConnection, workspace: WorkspaceId, id: InitiativeId) -> Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM initiatives WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL)",
    )
    .bind(workspace.0)
    .bind(id.0)
    .fetch_one(tx)
    .await
    .map_err(error)
}

async fn lock(tx: &mut PgConnection, workspace: WorkspaceId, id: InitiativeId) -> Result<Initiative> {
    let row = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE i.workspace_id = $1 AND i.id = $2 AND i.deleted_at IS NULL FOR UPDATE"
    )))
    .bind(workspace.0)
    .bind(id.0)
    .fetch_optional(tx)
    .await
    .map_err(error)?;
    initiative(row.ok_or(StoreError::NotFound)?)
}

fn fields(details: &InitiativeDetails) -> serde_json::Map<String, Value> {
    serde_json::Map::from_iter([
        ("name".into(), json!(details.name)),
        ("status".into(), json!(details.status.as_str())),
        ("owner".into(), json!(details.owner)),
        ("target_date".into(), json!(details.target_date)),
    ])
}

/// Every member sees initiatives: the change names no team.
async fn told(tx: &mut PgConnection, workspace: WorkspaceId, id: InitiativeId, op: ChangeOp) -> Result<()> {
    log::change(tx, workspace, ("initiative", id.0), op, &json!({})).await
}

/// An owner who is an active person of the workspace.
async fn check(tx: &mut PgConnection, workspace: WorkspaceId, details: &InitiativeDetails) -> Result<()> {
    let Some(owner) = details.owner else { return Ok(()) };
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND id = $2
                        AND deactivated_at IS NULL AND kind = 'user')",
    )
    .bind(workspace.0)
    .bind(owner.0)
    .fetch_one(tx)
    .await
    .map_err(error)?;
    if active { Ok(()) } else { Err(StoreError::Invalid("owner".into())) }
}

async fn document(tx: &mut PgConnection, workspace: WorkspaceId, id: InitiativeId) -> Result<DocumentId> {
    sqlx::query_scalar("SELECT description_id FROM initiatives WHERE workspace_id = $1 AND id = $2")
        .bind(workspace.0)
        .bind(id.0)
        .fetch_optional(tx)
        .await
        .map_err(error)?
        .map(DocumentId)
        .ok_or(StoreError::NotFound)
}

/// Dates it and tells the clients, if its description `d` was written and it is time to tell.
async fn touch(tx: &mut PgConnection, workspace: WorkspaceId, id: InitiativeId, when: &'static str) -> Result<()> {
    let touched = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE initiatives i SET updated_at = clock_timestamp() FROM documents d
         WHERE i.workspace_id = $1 AND i.id = $2 AND i.deleted_at IS NULL AND d.id = i.description_id AND {when}"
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

/// Writes `name.updated` for the text of a document, once in ten minutes per person, as projects do.
pub(crate) async fn text_event(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    (name, subject): (&str, (&'static str, Uuid)),
    field: &str,
) -> Result<()> {
    let told: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM events WHERE workspace_id = $1 AND subject_id = $2 AND actor_id = $3
                        AND name = $4 AND payload->'after' ? $5
                        AND occurred_at > now() - interval '10 minutes')",
    )
    .bind(workspace.0)
    .bind(subject.1)
    .bind(by.0)
    .bind(name)
    .bind(field)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    if !told {
        let event = json!({ "before": { field: null }, "after": { field: null } });
        log::event(tx, workspace, by, name, subject, &event).await?;
    }
    Ok(())
}

#[async_trait]
impl InitiativeStore for Postgres {
    async fn initiatives(&self, workspace: WorkspaceId) -> Result<Vec<Initiative>> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(format!(
            "{SELECT} WHERE i.workspace_id = $1 AND i.deleted_at IS NULL ORDER BY lower(i.name), i.id"
        )))
        .bind(workspace.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?
        .into_iter()
        .map(initiative)
        .collect()
    }

    async fn initiative(&self, workspace: WorkspaceId, id: InitiativeId) -> Result<(Initiative, Description)> {
        let mut tx = self.tenant(workspace).await?;
        let row = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(format!(
            "{SELECT} WHERE i.workspace_id = $1 AND i.id = $2 AND i.deleted_at IS NULL"
        )))
        .bind(workspace.0)
        .bind(id.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let found = initiative(row.ok_or(StoreError::NotFound)?)?;
        let (text, version) = sqlx::query_as(
            "SELECT d.markdown, d.last_seq FROM documents d JOIN initiatives i ON i.description_id = d.id
             WHERE i.id = $1",
        )
        .bind(id.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)?;
        Ok((found, Description { text, version }))
    }

    async fn create_initiative(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        details: &InitiativeDetails,
        description: &str,
    ) -> Result<InitiativeId> {
        let mut tx = self.tenant(workspace).await?;
        check(&mut tx, workspace, details).await?;
        let document = documents::insert(&mut tx, workspace, description).await?;
        let id = InitiativeId::new();
        sqlx::query(
            "INSERT INTO initiatives (id, workspace_id, name, description_id, status, owner_id, target_date, creator_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(&details.name)
        .bind(document.0)
        .bind(details.status.as_str())
        .bind(details.owner.map(|m| m.0))
        .bind(details.target_date)
        .bind(by.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let event = Value::from(fields(details));
        log::event(&mut tx, workspace, by, "initiative.created", ("initiative", id.0), &event).await?;
        told(&mut tx, workspace, id, ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn change_initiative(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: InitiativeId,
        change: &InitiativeChange,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let old = lock(&mut tx, workspace, id).await?;
        let new = old.details.changed(change);
        let rewritten = match &change.description {
            Some(description) => {
                let document = document(&mut tx, workspace, id).await?;
                documents::rewrite(&mut tx, workspace, document, description).await?
            }
            None => false,
        };
        if new == old.details && !rewritten {
            return Ok(());
        }
        check(&mut tx, workspace, &new).await?;
        sqlx::query(
            "UPDATE initiatives SET name = $2, status = $3, owner_id = $4, target_date = $5,
                                    updated_at = clock_timestamp()
             WHERE id = $1",
        )
        .bind(id.0)
        .bind(&new.name)
        .bind(new.status.as_str())
        .bind(new.owner.map(|m| m.0))
        .bind(new.target_date)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let (mut before, mut after) = (fields(&old.details), fields(&new));
        before.retain(|name, value| after.get(name) != Some(value));
        after.retain(|name, _| before.contains_key(name));
        if rewritten {
            before.insert("description".into(), Value::Null);
            after.insert("description".into(), Value::Null);
        }
        let event = json!({ "before": before, "after": after });
        log::event(&mut tx, workspace, by, "initiative.updated", ("initiative", id.0), &event).await?;
        told(&mut tx, workspace, id, ChangeOp::Upsert).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_initiative(&self, workspace: WorkspaceId, by: MemberId, id: InitiativeId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        lock(&mut tx, workspace, id).await?;
        let projects: Vec<(Uuid, Vec<Uuid>)> = sqlx::query_as(
            "UPDATE projects p SET initiative_id = NULL, updated_at = clock_timestamp() WHERE p.initiative_id = $1
             RETURNING p.id, ARRAY(SELECT x.team_id FROM project_teams x WHERE x.project_id = p.id ORDER BY x.team_id)",
        )
        .bind(id.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let docs: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE docs SET initiative_id = NULL, updated_at = clock_timestamp() WHERE initiative_id = $1 RETURNING id",
        )
        .bind(id.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        sqlx::query("UPDATE initiatives SET deleted_at = now(), updated_at = clock_timestamp() WHERE id = $1")
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let event = json!({ "projects": projects.len(), "docs": docs.len() });
        log::event(&mut tx, workspace, by, "initiative.deleted", ("initiative", id.0), &event).await?;
        for (project, teams) in projects {
            let payload = json!({ "teams": teams, "before": teams });
            log::change(&mut tx, workspace, ("project", project), ChangeOp::Upsert, &payload).await?;
        }
        for doc in docs {
            crate::docs::told(&mut tx, workspace, bento_domain::DocId(doc), ChangeOp::Upsert).await?;
        }
        told(&mut tx, workspace, id, ChangeOp::Delete).await?;
        tx.commit().await.map_err(error)
    }

    async fn document(&self, workspace: WorkspaceId, id: InitiativeId) -> Result<DocumentId> {
        document(&mut *self.tenant(workspace).await?, workspace, id).await
    }

    async fn edit(&self, workspace: WorkspaceId, by: MemberId, id: InitiativeId, update: &[u8]) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        lock(&mut tx, workspace, id).await?;
        let document = document(&mut tx, workspace, id).await?;
        if !documents::edit(&mut tx, workspace, document, update).await? {
            return Ok(());
        }
        text_event(&mut tx, workspace, by, ("initiative.updated", ("initiative", id.0)), "description").await?;
        touch(&mut tx, workspace, id, "i.updated_at < clock_timestamp() - interval '10 seconds'").await?;
        tx.commit().await.map_err(error)
    }

    async fn settle(&self, workspace: WorkspaceId, id: InitiativeId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        touch(&mut tx, workspace, id, "i.updated_at < d.updated_at").await?;
        tx.commit().await.map_err(error)
    }
}
