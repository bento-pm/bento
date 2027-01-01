use async_trait::async_trait;
use bento_domain::ports::{GitHubStore, Result, StoreError};
use bento_domain::{
    CiStatus, CommentId, Description, ExternalLink, GitHubApp, GitHubComment, GitHubIssue, GitHubSync, GitHubSyncId,
    GitHubSyncProblem, GitHubSyncStatus, IssueChange, IssueId, Kind, LabelId, LinkKind, LinkProvider, LinkState,
    MemberId, NewGitHubSync, NewIssue, NewNotification, ProjectId, StateCategory, TeamId, WorkflowStateId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, comments, error, inbox, issues, labels, links, log};

type Row = (i64, String, String, Vec<u8>, Option<Vec<u8>>, DateTime<Utc>);

#[derive(sqlx::FromRow)]
struct SyncRow {
    id: Uuid,
    workspace_id: Uuid,
    project_id: Uuid,
    team_id: Uuid,
    repository: String,
    member_id: Uuid,
    follow: bool,
    status: String,
    problem: Option<String>,
    total: Option<i32>,
    issues: i64,
    skipped: i32,
    read_since: Option<DateTime<Utc>>,
    read_at: Option<DateTime<Utc>>,
}

/// The columns of a `SyncRow`, of the sync `s`.
macro_rules! sync_columns {
    () => {
        "s.id, s.workspace_id, s.project_id, s.team_id, s.repository, s.member_id, s.follow, s.status, s.problem,
         s.total, s.skipped, s.read_since, s.read_at,
         (SELECT count(*) FROM issue_external_refs r WHERE r.workspace_id = s.workspace_id AND r.provider = 'github'
          AND r.repository = s.repository) AS issues"
    };
}

fn sync(row: SyncRow) -> Result<GitHubSync> {
    let unknown = |text: &str| StoreError::backend(format!("unknown state of a sync {text}"));
    let problem = row.problem.map(|text| GitHubSyncProblem::parse(&text).ok_or_else(|| unknown(&text)));
    Ok(GitHubSync {
        id: GitHubSyncId(row.id),
        workspace: WorkspaceId(row.workspace_id),
        project: ProjectId(row.project_id),
        team: TeamId(row.team_id),
        repository: row.repository,
        by: MemberId(row.member_id),
        follow: row.follow,
        status: GitHubSyncStatus::parse(&row.status).ok_or_else(|| unknown(&row.status))?,
        problem: problem.transpose()?,
        total: row.total,
        issues: row.issues,
        skipped: row.skipped,
        read_since: row.read_since,
        read_at: row.read_at,
    })
}

/// Until the end of the transaction, it is not stopped. `NotFound`: it was.
async fn hold(tx: &mut PgConnection, sync: &GitHubSync) -> Result<()> {
    sqlx::query_scalar("SELECT 1 FROM github_syncs WHERE workspace_id = $1 AND id = $2 FOR SHARE")
        .bind(sync.workspace.0)
        .bind(sync.id.0)
        .fetch_one(tx)
        .await
        .map(|_: i32| ())
        .map_err(error)
}

/// The issue of this number, in the trash or not.
async fn found(tx: &mut PgConnection, sync: &GitHubSync, number: i64) -> Result<Option<IssueId>> {
    let id: Option<Uuid> = sqlx::query_scalar(
        "SELECT issue_id FROM issue_external_refs
         WHERE workspace_id = $1 AND provider = 'github' AND repository = $2 AND number = $3",
    )
    .bind(sync.workspace.0)
    .bind(&sync.repository)
    .bind(number)
    .fetch_optional(tx)
    .await
    .map_err(error)?;
    Ok(id.map(IssueId))
}

/// The labels of these names an issue of the team can have, made if there are none. Of a group, only the first: an
/// issue has one of each.
async fn labeled(
    tx: &mut PgConnection,
    sync: &GitHubSync,
    team: TeamId,
    wanted: &[(String, String)],
) -> Result<Vec<LabelId>> {
    let mut ids = Vec::new();
    for (name, color) in wanted {
        let known: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM labels WHERE workspace_id = $1 AND (team_id IS NULL OR team_id = $2) AND lower(name) = lower($3)
             ORDER BY name = $3 DESC, team_id IS NULL, id LIMIT 1",
        )
        .bind(sync.workspace.0)
        .bind(team.0)
        .bind(name)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        ids.push(match known {
            Some(id) => LabelId(id),
            None => labels::shared(tx, sync.workspace, sync.by, name, color).await?,
        });
    }
    one_of_each_group(tx, &ids).await
}

/// Without those of a group another one before it is of.
async fn one_of_each_group(tx: &mut PgConnection, ids: &[LabelId]) -> Result<Vec<LabelId>> {
    let ids: Vec<Uuid> = ids.iter().map(|id| id.0).collect();
    let kept: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT ON (coalesce(l.group_id, l.id)) l.id FROM unnest($1::uuid[]) WITH ORDINALITY x (id, at)
         JOIN labels l ON l.id = x.id ORDER BY coalesce(l.group_id, l.id), x.at",
    )
    .bind(&ids)
    .fetch_all(tx)
    .await
    .map_err(error)?;
    Ok(kept.into_iter().map(LabelId).collect())
}

/// The state of the team of this kind, its done one or the first, or else one as open or as over.
async fn state_of(tx: &mut PgConnection, team: TeamId, kind: StateCategory) -> Result<WorkflowStateId> {
    let over = matches!(kind, StateCategory::Completed | StateCategory::Canceled);
    sqlx::query_scalar(
        "SELECT id FROM workflow_states WHERE team_id = $1
         ORDER BY category = $2 DESC, (category IN ('completed', 'canceled')) = $3 DESC,
                  (role = 'done') IS TRUE DESC, position, id LIMIT 1",
    )
    .bind(team.0)
    .bind(kind.as_str())
    .bind(over)
    .fetch_one(tx)
    .await
    .map(WorkflowStateId)
    .map_err(error)
}

/// Keeps what GitHub says of the issue, to tell what changes there next.
async fn remember(tx: &mut PgConnection, sync: &GitHubSync, id: IssueId, issue: &GitHubIssue) -> Result<()> {
    let names: Vec<&String> = issue.labels.iter().map(|(name, _)| name).collect();
    sqlx::query(
        "INSERT INTO github_issues (issue_id, workspace_id, title, description, state, labels)
         VALUES ($1, $2, $3, md5($4), $5, $6)
         ON CONFLICT (issue_id) DO UPDATE SET title = EXCLUDED.title, description = EXCLUDED.description,
             state = EXCLUDED.state, labels = EXCLUDED.labels",
    )
    .bind(id.0)
    .bind(sync.workspace.0)
    .bind(&issue.title)
    .bind(&issue.description)
    .bind(issue.state.as_str())
    .bind(names)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    let link = ExternalLink {
        issue: id,
        session: None,
        kind: LinkKind::Issue,
        provider: LinkProvider::Github,
        url: issue.url.clone(),
        title: Some(issue.title.clone()),
        state: Some(if issue.closed_at.is_some() { LinkState::Closed } else { LinkState::Open }),
        head: None,
        ci_status: CiStatus::default(),
        ci_url: None,
        attachment: None,
        attachment_at: None,
        mergeable: None,
        undone: None,
        merge: None,
        updated_at: Utc::now(),
    };
    links::write(tx, sync.workspace, sync.by, &link).await?;
    Ok(())
}

async fn create(tx: &mut PgConnection, sync: &GitHubSync, issue: &GitHubIssue) -> Result<()> {
    let workspace = sync.workspace;
    let new = NewIssue {
        title: issue.title.clone(),
        description: issue.description.clone(),
        state: Some(state_of(tx, sync.team, issue.state).await?),
        labels: labeled(tx, sync, sync.team, &issue.labels).await?,
        project: Some(sync.project),
        ..NewIssue::default()
    };
    // By no one: who asked for the import neither wrote it nor follows it, and it does not wait in triage.
    let id = issues::insert(tx, workspace, None, sync.team, &new).await?;
    sqlx::query(
        "UPDATE issues SET created_at = $2, started_at = CASE WHEN started_at IS NOT NULL THEN coalesce($3, now()) END,
             completed_at = CASE WHEN completed_at IS NOT NULL THEN coalesce($3, now()) END,
             canceled_at = CASE WHEN canceled_at IS NOT NULL THEN coalesce($3, now()) END WHERE id = $1",
    )
    .bind(id.0)
    .bind(issue.created_at)
    .bind(issue.closed_at)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    sqlx::query(
        "INSERT INTO issue_external_refs (issue_id, workspace_id, provider, repository, number)
         VALUES ($1, $2, 'github', $3, $4)",
    )
    .bind(id.0)
    .bind(workspace.0)
    .bind(&sync.repository)
    .bind(issue.number)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    remember(tx, sync, id, issue).await?;
    issues::retold(tx, workspace, id).await
}

/// Changes the fields that are not what GitHub said last: what people changed in the others stays.
async fn update(tx: &mut PgConnection, sync: &GitHubSync, id: IssueId, issue: &GitHubIssue) -> Result<()> {
    let old = match issues::lock_open(tx, sync.workspace, id).await {
        Err(StoreError::NotFound) => return Ok(()),
        old => old?,
    };
    let said: Option<(String, bool, String, Vec<String>)> =
        sqlx::query_as("SELECT title, description = md5($2), state, labels FROM github_issues WHERE issue_id = $1")
            .bind(id.0)
            .bind(&issue.description)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?;
    // Brought by something else, as `bento-git`: it is taken as it is, and followed from now on.
    let Some((title, same_text, state, names)) = said else { return remember(tx, sync, id, issue).await };
    let same_labels = names.iter().eq(issue.labels.iter().map(|(name, _)| name));
    if title == issue.title && same_text && state == issue.state.as_str() && same_labels {
        return Ok(());
    }
    let mut change = IssueChange::default();
    if title != issue.title {
        change.title = Some(issue.title.clone());
    }
    if !same_text {
        let version = sqlx::query_scalar(
            "SELECT d.last_seq FROM documents d JOIN issues i ON i.description_id = d.id WHERE i.id = $1 FOR UPDATE OF d",
        )
        .bind(id.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        change.description = Some(Description { text: issue.description.clone(), version });
    }
    if state != issue.state.as_str() {
        let now: String = sqlx::query_scalar("SELECT category FROM workflow_states WHERE id = $1")
            .bind(old.state.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
        let open = |kind: &str| !matches!(kind, "completed" | "canceled");
        // Open again there, while work on it had started here: it goes on.
        if now != issue.state.as_str() && !(open(&now) && open(issue.state.as_str())) {
            change.state = Some(state_of(tx, old.team, issue.state).await?);
        }
    }
    if !same_labels {
        let gone: Vec<String> =
            names.into_iter().filter(|name| issue.labels.iter().all(|(other, _)| other != name)).collect();
        let gone: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM labels WHERE workspace_id = $1 AND lower(name) = ANY(SELECT lower(x) FROM unnest($2::text[]) x)",
        )
        .bind(sync.workspace.0)
        .bind(gone)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let mut all = labeled(tx, sync, old.team, &issue.labels).await?;
        all.extend(old.labels.iter().filter(|label| !gone.contains(&label.0)));
        change.labels = Some(one_of_each_group(tx, &all).await?);
    }
    issues::change(tx, sync.workspace, sync.by, (id, &change), &[]).await?;
    remember(tx, sync, id, issue).await
}

#[async_trait]
impl GitHubStore for Postgres {
    async fn github_app(&self, workspace: WorkspaceId) -> Result<Option<GitHubApp>> {
        let mut tx = self.tenant(workspace).await?;
        let row: Option<Row> = sqlx::query_as(
            "SELECT app_id, slug, name, sealed_key, sealed_secret, created_at FROM github_apps WHERE workspace_id = $1",
        )
        .bind(workspace.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        Ok(row.map(|(app_id, slug, name, sealed_key, sealed_secret, created_at)| GitHubApp {
            app_id,
            slug,
            name,
            sealed_key,
            sealed_secret,
            created_at,
        }))
    }

    async fn connect_github(&self, workspace: WorkspaceId, by: MemberId, app: &GitHubApp) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query(
            "INSERT INTO github_apps (workspace_id, app_id, slug, name, sealed_key, sealed_secret)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(workspace.0)
        .bind(app.app_id)
        .bind(&app.slug)
        .bind(&app.name)
        .bind(&app.sealed_key)
        .bind(&app.sealed_secret)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "app_id": app.app_id, "slug": app.slug });
        log::event(&mut tx, workspace, by, "github.connected", ("workspace", workspace.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn disconnect_github(&self, workspace: WorkspaceId, by: MemberId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let (app_id, slug): (i64, String) =
            sqlx::query_as("DELETE FROM github_apps WHERE workspace_id = $1 RETURNING app_id, slug")
                .bind(workspace.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        let payload = json!({ "app_id": app_id, "slug": slug });
        log::event(&mut tx, workspace, by, "github.disconnected", ("workspace", workspace.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn github_syncs(&self, workspace: WorkspaceId, project: ProjectId) -> Result<Vec<GitHubSync>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<SyncRow> = sqlx::query_as(concat!(
            "SELECT ",
            sync_columns!(),
            " FROM github_syncs s WHERE s.workspace_id = $1 AND s.project_id = $2 ORDER BY s.repository"
        ))
        .bind(workspace.0)
        .bind(project.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter().map(sync).collect()
    }

    async fn start_github_sync(&self, workspace: WorkspaceId, by: MemberId, new: &NewGitHubSync) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        // One that is over leaves its place to another project; its issues stay where they are.
        let kept = sqlx::query(
            "INSERT INTO github_syncs AS s (id, workspace_id, project_id, team_id, repository, member_id, follow)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (workspace_id, lower(repository)) DO UPDATE SET
                 project_id = EXCLUDED.project_id, team_id = EXCLUDED.team_id, repository = EXCLUDED.repository,
                 member_id = EXCLUDED.member_id, follow = EXCLUDED.follow, status = 'waiting', problem = NULL,
                 skipped = 0, read_since = NULL, next_at = now()
             WHERE s.project_id = EXCLUDED.project_id OR (s.next_at IS NULL AND s.taken_at IS NULL)
                OR EXISTS (SELECT 1 FROM projects p WHERE p.id = s.project_id AND p.deleted_at IS NOT NULL)",
        )
        .bind(GitHubSyncId::new().0)
        .bind(workspace.0)
        .bind(new.project.0)
        .bind(new.team.0)
        .bind(&new.repository)
        .bind(by.0)
        .bind(new.follow)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        if kept.rows_affected() == 0 {
            // The refused row is locked all the same, and sqlx rolls back later: `take_github_sync` would pass it by.
            tx.rollback().await.map_err(error)?;
            return Err(StoreError::Conflict("github_syncs_repository".into()));
        }
        let payload = json!({ "repository": new.repository, "follow": new.follow, "team": new.team });
        log::event(&mut tx, workspace, by, "github.sync_started", ("project", new.project.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn stop_github_sync(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        project: ProjectId,
        repository: &str,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let repository: String = sqlx::query_scalar(
            "DELETE FROM github_syncs WHERE workspace_id = $1 AND project_id = $2 AND lower(repository) = lower($3)
             RETURNING repository",
        )
        .bind(workspace.0)
        .bind(project.0)
        .bind(repository)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "repository": repository });
        log::event(&mut tx, workspace, by, "github.sync_stopped", ("project", project.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn hurry_github_sync(&self, workspace: WorkspaceId, repository: &str) -> Result<bool> {
        let mut tx = self.tenant(workspace).await?;
        let hurried = sqlx::query(
            "UPDATE github_syncs SET next_at = now() WHERE workspace_id = $1 AND lower(repository) = lower($2) AND follow",
        )
        .bind(workspace.0)
        .bind(repository)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)?;
        Ok(hurried.rows_affected() > 0)
    }

    async fn take_github_sync(&self, lease: u32) -> Result<Option<GitHubSync>> {
        let row: Option<SyncRow> = sqlx::query_as(concat!(
            "UPDATE github_syncs s SET status = 'running', taken_at = now(), next_at = NULL
             WHERE s.id = (SELECT id FROM github_syncs
                           WHERE (next_at <= now() AND taken_at IS NULL)
                              OR taken_at < now() - make_interval(secs => $1)
                           ORDER BY next_at NULLS FIRST, id LIMIT 1 FOR UPDATE SKIP LOCKED)
             RETURNING ",
            sync_columns!()
        ))
        .bind(f64::from(lease))
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        row.map(sync).transpose()
    }

    async fn keep_github_sync(&self, sync: &GitHubSync, total: Option<i32>) -> Result<()> {
        let mut tx = self.tenant(sync.workspace).await?;
        let kept = sqlx::query("UPDATE github_syncs SET taken_at = now(), total = coalesce($2, total) WHERE id = $1")
            .bind(sync.id.0)
            .bind(total)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        tx.commit().await.map_err(error)?;
        if kept.rows_affected() == 0 { Err(StoreError::NotFound) } else { Ok(()) }
    }

    async fn finish_github_sync(
        &self,
        sync: &GitHubSync,
        outcome: std::result::Result<DateTime<Utc>, GitHubSyncProblem>,
        skipped: i32,
        again: u32,
    ) -> Result<()> {
        let mut tx = self.tenant(sync.workspace).await?;
        // Something may have been asked meanwhile: `next_at` says so, and is kept with what is to be read then.
        sqlx::query(
            "UPDATE github_syncs SET status = CASE WHEN $2::text IS NULL THEN 'done' ELSE 'failed' END, problem = $2,
                 skipped = CASE WHEN read_since IS NULL THEN 0 ELSE skipped END + $4, taken_at = NULL,
                 read_since = CASE WHEN next_at IS NOT NULL AND status = 'waiting' THEN NULL ELSE coalesce($3, read_since) END,
                 read_at = CASE WHEN $2::text IS NULL THEN now() ELSE read_at END,
                 next_at = coalesce(next_at, CASE WHEN follow THEN now() + make_interval(secs => $5) END)
             WHERE id = $1",
        )
        .bind(sync.id.0)
        .bind(outcome.err().map(GitHubSyncProblem::as_str))
        .bind(outcome.ok())
        .bind(skipped)
        .bind(f64::from(again))
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)
    }

    async fn take_github_issue(&self, sync: &GitHubSync, issue: &GitHubIssue) -> Result<()> {
        let mut tx = self.tenant(sync.workspace).await?;
        hold(&mut tx, sync).await?;
        match found(&mut tx, sync, issue.number).await? {
            Some(id) => update(&mut tx, sync, id, issue).await?,
            None => create(&mut tx, sync, issue).await?,
        }
        tx.commit().await.map_err(error)
    }

    async fn take_github_comment(&self, sync: &GitHubSync, comment: &GitHubComment) -> Result<()> {
        let mut tx = self.tenant(sync.workspace).await?;
        hold(&mut tx, sync).await?;
        let Some(issue) = found(&mut tx, sync, comment.issue).await? else { return Ok(()) };
        if matches!(issues::lock_open(&mut tx, sync.workspace, issue).await, Err(StoreError::NotFound)) {
            return Ok(());
        }
        let known: Option<(Uuid, DateTime<Utc>)> = sqlx::query_as(
            "SELECT comment_id, updated_at FROM github_comments WHERE workspace_id = $1 AND number = $2",
        )
        .bind(sync.workspace.0)
        .bind(comment.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let id = match known {
            Some((_, at)) if at >= comment.updated_at => return Ok(()),
            Some((id, _)) => {
                // Deleted in Bento: it stays so.
                match comments::rewrite(&mut tx, sync.workspace, sync.by, CommentId(id), &comment.body).await {
                    Ok(()) | Err(StoreError::NotFound) => CommentId(id),
                    Err(e) => return Err(e),
                }
            }
            None => {
                // `bento-git` and `bento-import` end theirs with the same address.
                let brought: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM comments WHERE issue_id = $1 AND right(body, length($2) + 1) = ' ' || $2 LIMIT 1",
                )
                .bind(issue.0)
                .bind(&comment.url)
                .fetch_optional(&mut *tx)
                .await
                .map_err(error)?;
                match brought {
                    Some(id) => CommentId(id),
                    None => {
                        let text = (comment.body.as_str(), Some(comment.created_at));
                        let id = comments::write(&mut tx, sync.workspace, sync.by, issue, None, text).await?;
                        if sync.read_since.is_some() {
                            let what = NewNotification::about_comment(Kind::Commented, issue, id);
                            inbox::notify_subscribers(&mut tx, sync.workspace, Some(sync.by), &what, &[]).await?;
                        }
                        id
                    }
                }
            }
        };
        sqlx::query(
            "INSERT INTO github_comments (workspace_id, number, comment_id, updated_at) VALUES ($1, $2, $3, $4)
             ON CONFLICT (workspace_id, number) DO UPDATE SET updated_at = EXCLUDED.updated_at",
        )
        .bind(sync.workspace.0)
        .bind(comment.id)
        .bind(id.0)
        .bind(comment.updated_at)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{CommentStore, IssueStore, MemberStore, ProjectStore, TeamStore};
    use bento_domain::{IssueFilter, IssueRef, ProjectDetails};
    use chrono::TimeZone;
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::{first_workspace, other_tenant};
    use crate::teams::tests::new_member;

    #[sqlx::test]
    async fn a_workspace_has_one_app_that_no_other_sees(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let other = WorkspaceId(other_tenant(&pg.0).await.0);
        let by = pg.members(workspace).await.unwrap().remove(0).id;
        let app = GitHubApp {
            app_id: 7,
            slug: "bento-umami".into(),
            name: "Bento Umami".into(),
            sealed_key: b"sealed key".to_vec(),
            sealed_secret: Some(b"sealed secret".to_vec()),
            created_at: DateTime::UNIX_EPOCH,
        };
        assert!(pg.github_app(workspace).await.unwrap().is_none());
        pg.connect_github(workspace, by, &app).await.unwrap();
        let kept = pg.github_app(workspace).await.unwrap().unwrap();
        assert!(kept == GitHubApp { created_at: kept.created_at, ..app.clone() });
        assert!(pg.github_app(other).await.unwrap().is_none());
        assert!(matches!(pg.connect_github(workspace, by, &app).await, Err(StoreError::Conflict(_))));

        pg.disconnect_github(workspace, by).await.unwrap();
        assert!(pg.github_app(workspace).await.unwrap().is_none());
        assert!(matches!(pg.disconnect_github(workspace, by).await, Err(StoreError::NotFound)));
        // What the events say is sent to the webhooks: never the keys.
        let said: Vec<String> = sqlx::query_scalar("SELECT payload::text FROM events WHERE name LIKE 'github.%'")
            .fetch_all(&pg.0)
            .await
            .unwrap();
        assert_eq!(said.len(), 2);
        assert!(said.iter().all(|p| p == r#"{"slug": "bento-umami", "app_id": 7}"#), "{said:?}");
    }

    #[sqlx::test]
    async fn an_issue_of_github_comes_once_and_only_what_changes_there_changes_here(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let by = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, by).await.unwrap().remove(0).id;
        let details =
            ProjectDetails { name: "P".into(), color: "#5e6ad2".into(), teams: vec![team], ..Default::default() };
        let project = pg.create_project(ws, by, &details, "").await.unwrap();
        let new = NewGitHubSync { project, team, repository: "umami/tea".into(), follow: true };
        assert!(pg.start_github_sync(ws, by, &new).await.is_err(), "no app to read it with");
        let app = GitHubApp {
            app_id: 7,
            slug: "x".into(),
            name: "X".into(),
            sealed_key: vec![1],
            sealed_secret: None,
            created_at: DateTime::UNIX_EPOCH,
        };
        pg.connect_github(ws, by, &app).await.unwrap();
        pg.start_github_sync(ws, by, &new).await.unwrap();
        let other = pg.create_project(ws, by, &details, "").await.unwrap();
        let elsewhere = NewGitHubSync { project: other, repository: "Umami/Tea".into(), ..new.clone() };
        assert!(matches!(pg.start_github_sync(ws, by, &elsewhere).await, Err(StoreError::Conflict(_))));
        // By another server, while this one does nothing: the refusal left no lock for later.
        let options = pg.0.connect_options().as_ref().clone();
        let taken = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime
                .block_on(async { Postgres(PgPool::connect_with(options).await.unwrap()).take_github_sync(600).await })
        });
        let sync = taken.join().unwrap().unwrap().unwrap();
        assert!(pg.take_github_sync(600).await.unwrap().is_none(), "one server reads it");

        // A name after `@` is an account of GitHub there, even if a member here has the same.
        new_member(&pg, ws, "octo@b.c").await;
        sqlx::query("UPDATE users SET name = 'octocat' WHERE email = 'octo@b.c'").execute(&pg.0).await.unwrap();

        let at = |day: u32| Utc.with_ymd_and_hms(2026, 1, day, 0, 0, 0).unwrap();
        let mut one = GitHubIssue {
            number: 3,
            url: "https://github.com/umami/tea/issues/3".into(),
            title: "Too hot".into(),
            description: "It burns.".into(),
            state: StateCategory::Completed,
            labels: vec![("bug".into(), "#d73a4a".into()), ("Hot".into(), "#ff0000".into())],
            created_at: at(1),
            closed_at: Some(at(2)),
        };
        pg.take_github_issue(&sync, &one).await.unwrap();
        pg.take_github_issue(&sync, &one).await.unwrap();
        let read = async || {
            let filter = IssueFilter { teams: vec![team], ..IssueFilter::default() };
            let list = IssueStore::list(&pg, ws, &filter, None, 9).await.unwrap();
            assert_eq!(list.len(), 1, "it comes once");
            IssueStore::read(&pg, ws, &IssueRef::Id(list[0].id)).await.unwrap()
        };
        let (issue, text) = read().await;
        assert_eq!((issue.title.as_str(), text.text.as_str(), issue.labels.len()), ("Too hot", "It burns.", 2));
        assert_eq!((issue.created_at, issue.completed_at, issue.project), (at(1), Some(at(2)), Some(project)));
        assert_eq!((issue.creator, issue.triage), (None, false));

        // What people change here stays, until the same field changes there.
        let mine = IssueChange { title: Some("Mine".into()), labels: Some(vec![]), ..IssueChange::default() };
        IssueStore::change(&pg, ws, by, issue.id, &mine).await.unwrap();
        one.description = "It burns a lot, @octocat.".into();
        one.state = StateCategory::Unstarted;
        one.closed_at = None;
        pg.take_github_issue(&sync, &one).await.unwrap();
        let (issue, text) = read().await;
        assert_eq!(
            (issue.title.as_str(), text.text.as_str(), issue.labels.len()),
            ("Mine", "It burns a lot, @octocat.", 0)
        );
        assert!(issue.completed_at.is_none(), "open again");
        one.title = "Far too hot".into();
        one.labels.pop();
        pg.take_github_issue(&sync, &one).await.unwrap();
        let (issue, _) = read().await;
        assert_eq!((issue.title.as_str(), issue.labels.len()), ("Far too hot", 1));

        // Comments: once, at their date, edited there, and those of a pull request left.
        let mut said = GitHubComment {
            id: 90,
            issue: 3,
            url: "https://github.com/umami/tea/issues/3#issuecomment-90".into(),
            body: "Yes\n\n— **ann** on GitHub: https://github.com/umami/tea/issues/3#issuecomment-90".into(),
            created_at: at(3),
            updated_at: at(3),
        };
        pg.take_github_comment(&sync, &said).await.unwrap();
        pg.take_github_comment(&sync, &said).await.unwrap();
        said.body = said.body.replace("Yes", "No, @octocat");
        said.updated_at = at(4);
        pg.take_github_comment(&sync, &said).await.unwrap();
        pg.take_github_comment(&sync, &GitHubComment { id: 91, issue: 4, ..said.clone() }).await.unwrap();
        let comments = CommentStore::list(&pg, ws, issue.id).await.unwrap();
        assert_eq!(comments.len(), 1);
        assert!(comments[0].body.starts_with("No") && comments[0].created_at == at(3), "{comments:?}");
        let told: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM notifications) + (SELECT count(*) FROM issue_subscribers)",
        )
        .fetch_one(&pg.0)
        .await
        .unwrap();
        assert_eq!(told, 0, "an import tells no one, and no one follows what it brings");

        // Read, then again when asked; what is in the trash stays there; stopped, nothing more comes.
        pg.finish_github_sync(&sync, Ok(at(5)), 1, 300).await.unwrap();
        let kept = pg.github_syncs(ws, project).await.unwrap().remove(0);
        assert_eq!((kept.status, kept.issues, kept.skipped), (GitHubSyncStatus::Done, 1, 1));
        assert!(pg.take_github_sync(600).await.unwrap().is_none(), "not so soon");
        assert!(pg.hurry_github_sync(ws, "umami/TEA").await.unwrap());
        let sync = pg.take_github_sync(600).await.unwrap().unwrap();
        assert_eq!(sync.read_since, Some(at(5)));
        pg.trash(ws, by, issue.id).await.unwrap();
        one.title = "Gone".into();
        pg.take_github_issue(&sync, &one).await.unwrap();
        let (issue, _) = IssueStore::read(&pg, ws, &IssueRef::Id(issue.id)).await.unwrap();
        assert!(issue.trashed_at.is_some() && issue.title != "Gone");
        pg.stop_github_sync(ws, by, project, "umami/tea").await.unwrap();
        assert!(matches!(pg.take_github_issue(&sync, &one).await, Err(StoreError::NotFound)));
        assert!(matches!(pg.keep_github_sync(&sync, None).await, Err(StoreError::NotFound)));

        // It goes with the app.
        pg.start_github_sync(ws, by, &new).await.unwrap();
        pg.disconnect_github(ws, by).await.unwrap();
        assert!(pg.github_syncs(ws, project).await.unwrap().is_empty());
    }
}
