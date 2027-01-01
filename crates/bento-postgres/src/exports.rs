use async_trait::async_trait;
use bento_domain::ports::{ExportStore, Result, StoreError};
use bento_domain::{Export, ExportId, ExportStatus, MemberId, WorkspaceId, export_key};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Postgres, error, log};

type ExportRow = (
    Uuid,
    Uuid,
    Uuid,
    String,
    Option<i64>,
    Option<String>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
);

macro_rules! columns {
    () => {
        "id, workspace_id, requested_by, status, size_bytes, error, created_at, finished_at, expires_at"
    };
}

fn export(row: ExportRow) -> Result<Export> {
    let (id, workspace, requested_by, status, size, error, created_at, finished_at, expires_at) = row;
    let status = match status.as_str() {
        "queued" => ExportStatus::Queued,
        "running" => ExportStatus::Running,
        "done" => ExportStatus::Done,
        "failed" => ExportStatus::Failed,
        other => return Err(StoreError::backend(format!("unknown export status {other}"))),
    };
    Ok(Export {
        id: ExportId(id),
        workspace: WorkspaceId(workspace),
        requested_by: MemberId(requested_by),
        status,
        size,
        error,
        created_at,
        finished_at,
        expires_at,
    })
}

/// The text of a document: issues, projects and initiatives keep theirs in one.
const TEXT: &str = "(SELECT d.markdown FROM documents d WHERE d.id = {})";

fn text(column: &str) -> String {
    TEXT.replace("{}", column)
}

/// The query of each file: one JSON value, of the workspace in `$1`. Format 1 of wiki/Export.md.
fn query(file: &str) -> Option<String> {
    let list =
        |select: &str, order: &str| format!("SELECT COALESCE(jsonb_agg(x ORDER BY {order}), '[]') FROM ({select}) x");
    let priority = "(ARRAY['none', 'urgent', 'high', 'medium', 'low'])[t.priority + 1]";
    Some(match file {
        "workspace" => "SELECT jsonb_build_object('id', id, 'name', name, 'url_key', url_key, 'color', color,
                         'created_at', created_at) FROM workspaces WHERE id = $1"
            .to_owned(),
        "members" => list(
            "SELECT m.id, m.kind, COALESCE(u.name, m.name) AS name, u.email, m.role, m.joined_at, m.deactivated_at
             FROM workspace_members m LEFT JOIN users u ON u.id = m.user_id WHERE m.workspace_id = $1",
            "x.joined_at, x.id",
        ),
        "teams" => list(
            "SELECT t.id, t.key, t.name, t.private, t.triage, t.created_at,
                    t.default_template_id AS default_template,
                    (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', s.id, 'name', s.name, 'category', s.category,
                             'color', s.color, 'role', s.role) ORDER BY s.position), '[]')
                     FROM workflow_states s WHERE s.team_id = t.id) AS states,
                    (SELECT COALESCE(jsonb_agg(tm.member_id ORDER BY tm.member_id), '[]')
                     FROM team_members tm WHERE tm.team_id = t.id) AS members
             FROM teams t WHERE t.workspace_id = $1 AND t.deleted_at IS NULL",
            "x.key",
        ),
        "labels" => list(
            "SELECT l.id, l.name, l.color, l.team_id AS team, g.name AS group
             FROM labels l LEFT JOIN label_groups g ON g.id = l.group_id WHERE l.workspace_id = $1",
            "x.name, x.id",
        ),
        "projects" => list(
            &format!(
                "SELECT t.id, t.name, t.summary, {description} AS description, t.status, t.color, t.lead_id AS lead,
                        t.start_date, t.target_date, t.initiative_id AS initiative, t.repositories,
                        t.creator_id AS creator, t.created_at, t.updated_at, t.started_at, t.completed_at, t.canceled_at, t.deleted_at,
                        (SELECT COALESCE(jsonb_agg(pt.team_id ORDER BY pt.team_id), '[]')
                         FROM project_teams pt WHERE pt.project_id = t.id) AS teams,
                        (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', m.id, 'name', m.name,
                                 'target_date', m.target_date) ORDER BY m.position), '[]')
                         FROM project_milestones m WHERE m.project_id = t.id) AS milestones,
                        (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', u.id, 'author', u.author_id,
                                 'health', u.health, 'body', u.body, 'created_at', u.created_at,
                                 'edited_at', u.edited_at) ORDER BY u.created_at, u.id), '[]')
                         FROM project_updates u WHERE u.project_id = t.id) AS updates
                 FROM projects t WHERE t.workspace_id = $1",
                description = text("t.description_id")
            ),
            "x.created_at, x.id",
        ),
        "cycles" => list(
            "SELECT id, team_id AS team, number, name, starts_at, ends_at, closed_at FROM cycles WHERE workspace_id = $1",
            "x.team, x.number",
        ),
        "initiatives" => list(
            &format!(
                "SELECT t.id, t.name, {description} AS description, t.status, t.owner_id AS owner, t.target_date,
                        t.creator_id AS creator, t.created_at, t.updated_at, t.deleted_at
                 FROM initiatives t WHERE t.workspace_id = $1",
                description = text("t.description_id")
            ),
            "x.created_at, x.id",
        ),
        "docs" => list(
            &format!(
                "SELECT t.id, t.title, {markdown} AS markdown, t.project_id AS project, t.initiative_id AS initiative,
                        t.creator_id AS creator, t.created_at, t.updated_at, t.deleted_at
                 FROM docs t WHERE t.workspace_id = $1",
                markdown = text("t.content_id")
            ),
            "x.created_at, x.id",
        ),
        "issues" => list(
            &format!(
                "SELECT t.id, tm.key || '-' || t.number AS identifier, t.team_id AS team, t.number, t.title,
                        {description} AS description, t.state_id AS state, {priority} AS priority, t.estimate,
                        t.due_date, t.creator_id AS creator, t.assignee_id AS assignee, t.parent_id AS parent,
                        t.project_id AS project, t.milestone_id AS milestone, t.cycle_id AS cycle,
                        t.recurring_task_id AS recurring_task, t.triage,
                        (SELECT COALESCE(jsonb_agg(il.label_id ORDER BY il.label_id), '[]')
                         FROM issue_labels il WHERE il.issue_id = t.id) AS labels,
                        (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', c.id, 'text', c.text, 'author', c.author_id)
                                 ORDER BY c.position), '[]')
                         FROM issue_criteria c WHERE c.issue_id = t.id) AS criteria,
                        (SELECT jsonb_build_object('provider', r.provider, 'repository', r.repository, 'number', r.number)
                         FROM issue_external_refs r WHERE r.issue_id = t.id) AS external_ref,
                        t.created_at, t.updated_at, t.started_at, t.completed_at, t.canceled_at,
                        t.deleted_at AS trashed_at
                 FROM issues t JOIN teams tm ON tm.id = t.team_id WHERE t.workspace_id = $1",
                description = text("t.description_id")
            ),
            "x.team, x.number",
        ),
        "comments" => list(
            "SELECT id, issue_id AS issue, parent_id AS parent, author_id AS author, body, created_at, edited_at
             FROM comments WHERE workspace_id = $1 AND deleted_at IS NULL",
            "x.issue, x.created_at, x.id",
        ),
        "relations" => list(
            "SELECT issue_id AS issue, related_id AS related, kind, created_at FROM issue_relations
             WHERE workspace_id = $1",
            "x.issue, x.related, x.kind",
        ),
        "links" => list(
            "SELECT id, issue_id AS issue, session_id AS session, kind, provider, url, title, state, head, ci_status, ci_url,
                    attachment_id AS attachment, commits_partial, undone, updated_at,
                    (SELECT COALESCE(jsonb_agg(c.sha ORDER BY c.sha), '[]') FROM link_commits c
                     WHERE c.link_id = external_links.id) AS commits
             FROM external_links WHERE workspace_id = $1",
            "x.issue, x.url",
        ),
        "reviews" => list(
            "SELECT id, issue_id AS issue, url, session_id AS session, head, author_id AS author, rule, rule_by, verdict, text, via,
                    created_at,
                    (SELECT COALESCE(jsonb_agg(jsonb_build_object('path', n.path, 'line', n.line, 'side', n.side,
                                                                  'text', n.text) ORDER BY n.position), '[]')
                     FROM review_notes n WHERE n.review_id = reviews.id) AS notes
             FROM reviews WHERE workspace_id = $1",
            "x.issue, x.created_at, x.id",
        ),
        "decisions" => list(
            "SELECT id, issue_id AS issue, session_id AS session, what, why, instead_of, question, answered_by, created_at
             FROM session_decisions WHERE workspace_id = $1",
            "x.id",
        ),
        "attachments" => list(
            "SELECT id, issue_id AS issue, comment_id AS comment, file_name, content_type, size_bytes AS size,
                    uploaded_by, created_at FROM attachments WHERE workspace_id = $1",
            "x.created_at, x.id",
        ),
        "views" => list(
            "SELECT id, team_id AS team, owner_id AS owner, name, shared, filter, created_at, updated_at
             FROM saved_views WHERE workspace_id = $1",
            "x.created_at, x.id",
        ),
        "recurring_tasks" => list(
            &format!(
                "SELECT t.id, t.team_id AS team, t.name, t.title, t.description, {priority} AS priority,
                        t.assignee_id AS assignee, t.cron, t.time_zone, t.paused, t.criteria, t.created_by, t.created_at,
                        (SELECT COALESCE(jsonb_agg(p.project_id ORDER BY p.project_id), '[]')
                         FROM recurring_task_projects p WHERE p.task_id = t.id) AS projects,
                        (SELECT COALESCE(jsonb_agg(l.label_id ORDER BY l.label_id), '[]')
                         FROM recurring_task_labels l WHERE l.task_id = t.id) AS labels
                 FROM recurring_tasks t WHERE t.workspace_id = $1"
            ),
            "x.created_at, x.id",
        ),
        "issue_templates" => list(
            &format!(
                "SELECT t.id, t.team_id AS team, t.name, t.title, t.description, {priority} AS priority,
                        t.assignee_id AS assignee, t.criteria, t.created_at,
                        (SELECT COALESCE(jsonb_agg(l.label_id ORDER BY l.label_id), '[]')
                         FROM issue_template_labels l WHERE l.template_id = t.id) AS labels
                 FROM issue_templates t WHERE t.workspace_id = $1"
            ),
            "x.created_at, x.id",
        ),
        _ => return None,
    })
}

#[async_trait]
impl ExportStore for Postgres {
    async fn request_export(&self, workspace: WorkspaceId, by: MemberId) -> Result<Export> {
        let id = ExportId::new();
        let mut tx = self.tenant(workspace).await?;
        let row: ExportRow = sqlx::query_as(concat!(
            "INSERT INTO workspace_exports (id, workspace_id, requested_by) VALUES ($1, $2, $3) RETURNING ",
            columns!(),
            ""
        ))
        .bind(id.0)
        .bind(workspace.0)
        .bind(by.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        log::event(&mut tx, workspace, by, "export.requested", ("export", id.0), &json!({})).await?;
        tx.commit().await.map_err(error)?;
        export(row)
    }

    async fn exports(&self, workspace: WorkspaceId) -> Result<Vec<Export>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<ExportRow> = sqlx::query_as(concat!(
            "SELECT ",
            columns!(),
            " FROM workspace_exports
             WHERE workspace_id = $1 AND (expires_at IS NULL OR expires_at > now()) ORDER BY created_at DESC"
        ))
        .bind(workspace.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter().map(export).collect()
    }

    async fn export(&self, workspace: WorkspaceId, id: ExportId) -> Result<Export> {
        let mut tx = self.tenant(workspace).await?;
        let row: ExportRow = sqlx::query_as(concat!(
            "SELECT ",
            columns!(),
            " FROM workspace_exports
             WHERE workspace_id = $1 AND id = $2 AND (expires_at IS NULL OR expires_at > now())"
        ))
        .bind(workspace.0)
        .bind(id.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        export(row)
    }

    async fn take_export(&self, lease: u32) -> Result<Option<Export>> {
        let row: Option<ExportRow> = sqlx::query_as(concat!(
            "UPDATE workspace_exports SET status = 'running', taken_at = now()
             WHERE id = (SELECT id FROM workspace_exports
                         WHERE status = 'queued' OR (status = 'running' AND taken_at < now() - make_interval(secs => $1))
                         ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED)
             RETURNING ", columns!(), ""
        ))
        .bind(f64::from(lease))
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        row.map(export).transpose()
    }

    async fn finish_export(
        &self,
        id: ExportId,
        outcome: std::result::Result<i64, String>,
        expires_at: DateTime<Utc>,
    ) -> Result<()> {
        let (status, size, error_text) = match outcome {
            Ok(size) => ("done", Some(size), None),
            Err(why) => ("failed", None, Some(why)),
        };
        sqlx::query(
            "UPDATE workspace_exports SET status = $2, size_bytes = $3, error = $4, finished_at = now(), expires_at = $5
             WHERE id = $1",
        )
        .bind(id.0)
        .bind(status)
        .bind(size)
        .bind(error_text)
        .bind(expires_at)
        .execute(self.everywhere())
        .await
        .map_err(error)?;
        Ok(())
    }

    async fn purge_exports(&self, now: DateTime<Utc>) -> Result<Vec<String>> {
        let rows: Vec<(Uuid, Uuid, String)> =
            sqlx::query_as("DELETE FROM workspace_exports WHERE expires_at <= $1 RETURNING workspace_id, id, status")
                .bind(now)
                .fetch_all(self.everywhere())
                .await
                .map_err(error)?;
        Ok(rows
            .into_iter()
            .filter(|(_, _, status)| status == "done")
            .map(|(workspace, id, _)| export_key(WorkspaceId(workspace), ExportId(id)))
            .collect())
    }

    async fn dump(&self, workspace: WorkspaceId, file: &str) -> Result<Value> {
        let mut tx = self.tenant(workspace).await?;
        // Built from the constants of `query` only: `file` picks one, it is never in the text.
        let query = query(file).ok_or_else(|| StoreError::Invalid(format!("no export file {file}")))?;
        sqlx::query_scalar(sqlx::AssertSqlSafe(query)).bind(workspace.0).fetch_one(&mut *tx).await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{CommentStore, IssueStore, MemberStore};
    use bento_domain::{EXPORT_FILES, NewIssue};
    use chrono::TimeDelta;
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    async fn admin(pg: &Postgres, workspace: WorkspaceId) -> MemberId {
        pg.members(workspace).await.unwrap().remove(0).id
    }

    #[sqlx::test]
    async fn one_export_at_a_time_then_it_expires(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let by = admin(&pg, workspace).await;
        let asked = pg.request_export(workspace, by).await.unwrap();
        assert_eq!(asked.status, ExportStatus::Queued);
        assert!(matches!(pg.request_export(workspace, by).await, Err(StoreError::Conflict(_))), "one is queued");

        let taken = pg.take_export(3600).await.unwrap().unwrap();
        assert_eq!((taken.id, taken.status), (asked.id, ExportStatus::Running));
        assert_eq!(pg.take_export(3600).await.unwrap(), None, "taken, and its lease runs");
        assert_eq!(pg.take_export(0).await.unwrap().map(|e| e.id), Some(asked.id), "its server stopped");

        let later = Utc::now().checked_add_signed(TimeDelta::days(7)).unwrap();
        pg.finish_export(asked.id, Ok(42), later).await.unwrap();
        let done = pg.export(workspace, asked.id).await.unwrap();
        assert_eq!((done.status, done.size), (ExportStatus::Done, Some(42)));
        let again = pg.request_export(workspace, by).await.unwrap();
        pg.finish_export(again.id, Err("The storage is full.".into()), later).await.unwrap();
        let list = pg.exports(workspace).await.unwrap();
        assert_eq!(list.iter().map(|e| e.id).collect::<Vec<_>>(), [again.id, asked.id], "the last first");
        assert_eq!(list[0].error.as_deref(), Some("The storage is full."));

        let keys = pg.purge_exports(later.checked_add_signed(TimeDelta::seconds(1)).unwrap()).await.unwrap();
        assert_eq!(keys, [export_key(workspace, asked.id)], "a failed one has no file");
        assert!(pg.exports(workspace).await.unwrap().is_empty());
        let events: i64 = sqlx::query_scalar("SELECT count(*) FROM events WHERE name = 'export.requested'")
            .fetch_one(&pg.0)
            .await
            .unwrap();
        assert_eq!(events, 2);
    }

    #[sqlx::test]
    async fn each_file_is_the_workspace_as_json(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let by = admin(&pg, workspace).await;
        let team: Uuid = sqlx::query_scalar("SELECT id FROM teams").fetch_one(&pg.0).await.unwrap();
        let team = bento_domain::TeamId(team);
        let new = NewIssue { title: "Tax table".into(), description: "In **CHF**.".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, workspace, by, team, &new).await.unwrap();
        CommentStore::create(&pg, workspace, by, issue, None, "Done?").await.unwrap();

        for file in EXPORT_FILES {
            let value = pg.dump(workspace, file).await.unwrap();
            assert!(value.is_array() || file == "workspace", "{file}: {value}");
        }
        let issues = pg.dump(workspace, "issues").await.unwrap();
        assert_eq!(issues[0]["identifier"], "BEN-1");
        assert_eq!(issues[0]["description"], "In **CHF**.");
        assert_eq!(issues[0]["priority"], "none");
        assert_eq!(issues[0]["labels"], json!([]));
        let teams = pg.dump(workspace, "teams").await.unwrap();
        assert_eq!(teams[0]["states"][0]["category"], "backlog");
        assert_eq!(issues[0]["state"], teams[0]["states"][0]["id"]);
        let comments = pg.dump(workspace, "comments").await.unwrap();
        assert_eq!(
            (comments[0]["body"].as_str(), comments[0]["issue"].as_str()),
            (Some("Done?"), Some(&*issue.to_string()))
        );
        let members = pg.dump(workspace, "members").await.unwrap();
        assert_eq!(members[0]["email"], "a@b.c");
        assert_eq!(pg.dump(workspace, "workspace").await.unwrap()["id"], workspace.to_string());
        assert!(matches!(pg.dump(workspace, "users").await, Err(StoreError::Invalid(_))));
    }
}
