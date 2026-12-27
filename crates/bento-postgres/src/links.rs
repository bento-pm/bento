use async_trait::async_trait;
use bento_domain::ports::{LinkStore, Result, StoreError};
use bento_domain::{
    AgentSessionId, AttachmentId, ChangeOp, CiStatus, ExternalLink, ExternalRef, Forge, IssueId, LinkCommits, LinkKind,
    LinkProvider, LinkState, MemberId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::issues::lock_open;
use crate::{Postgres, error, log};

#[derive(sqlx::FromRow)]
struct Row {
    issue_id: Uuid,
    session_id: Option<Uuid>,
    kind: String,
    provider: String,
    url: String,
    title: Option<String>,
    state: Option<String>,
    head: Option<String>,
    ci_status: String,
    ci_url: Option<String>,
    attachment_id: Option<Uuid>,
    attachment_at: Option<DateTime<Utc>>,
    commits_partial: bool,
    updated_at: DateTime<Utc>,
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT l.issue_id, l.session_id, l.kind, l.provider, l.url, l.title, l.state, l.head, l.ci_status, l.ci_url,
                    l.attachment_id, a.created_at AS attachment_at, l.commits_partial, l.updated_at
             FROM external_links l LEFT JOIN attachments a ON a.id = l.attachment_id ",
            $rest
        )
    };
}

fn unknown(what: &str, value: &str) -> StoreError {
    StoreError::backend(format!("unknown link {what} {value}"))
}

fn link(row: Row) -> Result<ExternalLink> {
    Ok(ExternalLink {
        issue: IssueId(row.issue_id),
        session: row.session_id.map(AgentSessionId),
        kind: LinkKind::parse(&row.kind).ok_or_else(|| unknown("kind", &row.kind))?,
        provider: LinkProvider::parse(&row.provider).ok_or_else(|| unknown("provider", &row.provider))?,
        url: row.url,
        title: row.title,
        state: row.state.map(|s| LinkState::parse(&s).ok_or_else(|| unknown("state", &s))).transpose()?,
        head: row.head,
        ci_status: CiStatus::parse(&row.ci_status).ok_or_else(|| unknown("CI status", &row.ci_status))?,
        ci_url: row.ci_url,
        attachment: row.attachment_id.map(AttachmentId),
        attachment_at: row.attachment_at,
        updated_at: row.updated_at,
    })
}

fn body(link: &ExternalLink) -> Value {
    json!({
        "session": link.session, "kind": link.kind.as_str(), "provider": link.provider.as_str(), "url": link.url,
        "title": link.title, "state": link.state.map(LinkState::as_str), "head": link.head, "ci_status": link.ci_status.as_str(),
        "ci_url": link.ci_url, "attachment": link.attachment,
    })
}

pub(crate) async fn one(tx: &mut PgConnection, issue: IssueId, url: &str) -> Result<Option<ExternalLink>> {
    let row: Option<Row> = sqlx::query_as(select!("WHERE l.issue_id = $1 AND l.url = $2"))
        .bind(issue.0)
        .bind(url)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
    row.map(link).transpose()
}

/// Its event for the webhooks, and the change that tells the clients who see its team to read the links again.
pub(crate) async fn told(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    issue: IssueId,
    (before, after): (Option<&ExternalLink>, Option<&ExternalLink>),
) -> Result<()> {
    let payload = json!({ "before": before.map(body), "after": after.map(body) });
    log::event(tx, workspace, by, "issue.link_changed", ("issue", issue.0), &payload).await?;
    let team: Uuid = sqlx::query_scalar("SELECT team_id FROM issues WHERE id = $1")
        .bind(issue.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    log::change(tx, workspace, ("links", issue.0), ChangeOp::Upsert, &json!({ "team": team, "issue": issue })).await
}

/// Deletes `old`, which the link at `url` no longer shows, unless a review was made on it. `closed`: those kept for its
/// reviews too. Returns the ids of those deleted.
async fn forget(
    tx: &mut PgConnection,
    (issue, url): (IssueId, &str),
    old: Option<AttachmentId>,
    closed: bool,
) -> Result<Vec<AttachmentId>> {
    let gone: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM attachments a
         WHERE a.issue_id = $1
           AND (a.id = $3 OR a.id IN (SELECT r.attachment_id FROM reviews r WHERE r.issue_id = $1 AND r.url = $2))
           AND ($4 OR NOT EXISTS (SELECT 1 FROM reviews r WHERE r.attachment_id = a.id))
           AND NOT EXISTS (SELECT 1 FROM external_links l WHERE l.attachment_id = a.id)
         RETURNING a.id",
    )
    .bind(issue.0)
    .bind(url)
    .bind(old.map(|a| a.0))
    .bind(closed)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    Ok(gone.into_iter().map(AttachmentId).collect())
}

/// Writes a link in the caller's transaction, which holds its issue. Returns it and the attachments it deleted.
pub(crate) async fn write(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    new: &ExternalLink,
) -> Result<(ExternalLink, Vec<AttachmentId>)> {
    let old = one(tx, new.issue, &new.url).await?;
    sqlx::query(
        "INSERT INTO external_links (id, workspace_id, issue_id, session_id, kind, provider, url, title, state,
                                     ci_status, ci_url, attachment_id, head)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
         ON CONFLICT (issue_id, url) DO UPDATE SET
             session_id = coalesce(EXCLUDED.session_id, external_links.session_id), kind = EXCLUDED.kind,
             provider = EXCLUDED.provider, title = EXCLUDED.title, state = EXCLUDED.state,
             ci_status = EXCLUDED.ci_status, ci_url = EXCLUDED.ci_url, head = EXCLUDED.head,
             attachment_id = coalesce(EXCLUDED.attachment_id, external_links.attachment_id), updated_at = now()",
    )
    .bind(Uuid::now_v7())
    .bind(workspace.0)
    .bind(new.issue.0)
    .bind(new.session.map(|s| s.0))
    .bind(new.kind.as_str())
    .bind(new.provider.as_str())
    .bind(&new.url)
    .bind(&new.title)
    .bind(new.state.map(LinkState::as_str))
    .bind(new.ci_status.as_str())
    .bind(&new.ci_url)
    .bind(new.attachment.map(|a| a.0))
    .bind(&new.head)
    .execute(&mut *tx)
    .await
    .map_err(|e| match error(e) {
        StoreError::Invalid(c) if c.contains("attachment") => StoreError::Invalid("attachment".into()),
        StoreError::Invalid(c) if c.contains("session") => StoreError::Invalid("session".into()),
        e => e,
    })?;
    let old_attachment = old.as_ref().and_then(|old| old.attachment);
    let replaced = old_attachment.filter(|_| new.attachment.is_some() && new.attachment != old_attachment);
    let closed = matches!(new.state, Some(LinkState::Merged | LinkState::Closed));
    let gone = forget(tx, (new.issue, &new.url), replaced, closed).await?;
    let now = one(tx, new.issue, &new.url).await?.ok_or(StoreError::NotFound)?;
    told(tx, workspace, by, new.issue, (old.as_ref(), Some(&now))).await?;
    Ok((now, gone))
}

/// Makes these the commits of the link, in the caller's transaction, which wrote it.
async fn write_commits(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    link: &ExternalLink,
    commits: &LinkCommits,
) -> Result<()> {
    let id: Uuid = sqlx::query_scalar(
        "UPDATE external_links SET commits_partial = $3 WHERE issue_id = $1 AND url = $2 RETURNING id",
    )
    .bind(link.issue.0)
    .bind(&link.url)
    .bind(commits.partial)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    sqlx::query("DELETE FROM link_commits WHERE link_id = $1 AND sha <> ALL($2)")
        .bind(id)
        .bind(&commits.shas)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    sqlx::query(
        "INSERT INTO link_commits (workspace_id, link_id, sha) SELECT $1, $2, unnest($3::text[])
         ON CONFLICT DO NOTHING",
    )
    .bind(workspace.0)
    .bind(id)
    .bind(&commits.shas)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    Ok(())
}

/// A session's pull request, in the caller's transaction: a link of the session and of its issue. One there already
/// keeps what it says and passes to this session.
pub(crate) async fn pull_request(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    (issue, session): (IssueId, AgentSessionId),
    url: &str,
) -> Result<()> {
    let found = one(tx, issue, url).await?;
    let link = match found {
        Some(link) => link,
        None => ExternalLink {
            issue,
            session: None,
            kind: LinkKind::MergeRequest,
            provider: LinkProvider::guess(url, &forges(&mut *tx, workspace).await?),
            url: url.to_owned(),
            title: None,
            state: Some(LinkState::Open),
            head: None,
            ci_status: CiStatus::None,
            ci_url: None,
            attachment: None,
            attachment_at: None,
            updated_at: Utc::now(),
        },
    };
    write(tx, workspace, by, &ExternalLink { session: Some(session), ..link }).await.map(drop)
}

/// The links that show an attachment about to be deleted, in the caller's transaction. Call `unattached` with them
/// once it is gone.
pub(crate) async fn showing(tx: &mut PgConnection, attachments: &[Uuid]) -> Result<Vec<ExternalLink>> {
    let rows: Vec<Row> = sqlx::query_as(select!("WHERE l.attachment_id = ANY($1)"))
        .bind(attachments)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
    rows.into_iter().map(link).collect()
}

/// Tells that these links lost their attachment, which the database took off them.
pub(crate) async fn unattached(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    links: Vec<ExternalLink>,
) -> Result<()> {
    for before in links {
        let after = ExternalLink { attachment: None, attachment_at: None, ..before.clone() };
        told(tx, workspace, by, before.issue, (Some(&before), Some(&after))).await?;
    }
    Ok(())
}

async fn forges(tx: &mut PgConnection, workspace: WorkspaceId) -> Result<Vec<Forge>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT host, provider FROM workspace_forges WHERE workspace_id = $1 ORDER BY host")
            .bind(workspace.0)
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?;
    rows.into_iter()
        .map(|(host, provider)| {
            let provider = LinkProvider::parse(&provider).ok_or_else(|| unknown("provider", &provider))?;
            Ok(Forge { host, provider })
        })
        .collect()
}

fn ref_body(external_ref: Option<&ExternalRef>) -> Value {
    external_ref.map_or(
        Value::Null,
        |r| json!({ "provider": r.provider.as_str(), "repository": r.repository, "number": r.number }),
    )
}

#[async_trait]
impl LinkStore for Postgres {
    async fn list(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<ExternalLink>> {
        let rows: Vec<Row> = sqlx::query_as(select!("WHERE l.workspace_id = $1 AND l.issue_id = $2 ORDER BY l.id"))
            .bind(workspace.0)
            .bind(issue.0)
            .fetch_all(&self.0)
            .await
            .map_err(error)?;
        rows.into_iter().map(link).collect()
    }

    async fn upsert(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        link: &ExternalLink,
        commits: Option<&LinkCommits>,
    ) -> Result<(ExternalLink, Vec<AttachmentId>)> {
        let mut tx = self.0.begin().await.map_err(error)?;
        lock_open(&mut tx, workspace, link.issue).await?;
        let written = write(&mut tx, workspace, by, link).await?;
        if let Some(commits) = commits {
            write_commits(&mut tx, workspace, link, commits).await?;
        }
        tx.commit().await.map_err(error)?;
        Ok(written)
    }

    async fn links_of_commit(&self, workspace: WorkspaceId, sha: &str) -> Result<Vec<(ExternalLink, bool)>> {
        let rows: Vec<Row> = sqlx::query_as(select!(
            "JOIN link_commits c ON c.link_id = l.id WHERE c.workspace_id = $1 AND c.sha = $2 ORDER BY l.id"
        ))
        .bind(workspace.0)
        .bind(sha)
        .fetch_all(&self.0)
        .await
        .map_err(error)?;
        let partly = |row: Row| {
            let partial = row.commits_partial;
            Ok((link(row)?, partial))
        };
        rows.into_iter().map(partly).collect()
    }

    async fn delete(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        url: &str,
    ) -> Result<Vec<AttachmentId>> {
        let mut tx = self.0.begin().await.map_err(error)?;
        lock_open(&mut tx, workspace, issue).await?;
        let old = one(&mut tx, issue, url).await?.ok_or(StoreError::NotFound)?;
        sqlx::query("DELETE FROM external_links WHERE issue_id = $1 AND url = $2")
            .bind(issue.0)
            .bind(url)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let gone = forget(&mut tx, (issue, url), old.attachment, true).await?;
        told(&mut tx, workspace, by, issue, (Some(&old), None)).await?;
        tx.commit().await.map_err(error)?;
        Ok(gone)
    }

    async fn external_ref(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Option<ExternalRef>> {
        let row: Option<(String, String, i64)> = sqlx::query_as(
            "SELECT provider, repository, number FROM issue_external_refs WHERE workspace_id = $1 AND issue_id = $2",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .fetch_optional(&self.0)
        .await
        .map_err(error)?;
        row.map(|(provider, repository, number)| {
            let provider = LinkProvider::parse(&provider).ok_or_else(|| unknown("provider", &provider))?;
            Ok(ExternalRef { provider, repository, number })
        })
        .transpose()
    }

    async fn set_external_ref(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        issue: IssueId,
        external_ref: Option<&ExternalRef>,
    ) -> Result<()> {
        let before = self.external_ref(workspace, issue).await?;
        let mut tx = self.0.begin().await.map_err(error)?;
        lock_open(&mut tx, workspace, issue).await?;
        sqlx::query("DELETE FROM issue_external_refs WHERE issue_id = $1")
            .bind(issue.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        if let Some(r) = external_ref {
            sqlx::query(
                "INSERT INTO issue_external_refs (issue_id, workspace_id, provider, repository, number)
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(issue.0)
            .bind(workspace.0)
            .bind(r.provider.as_str())
            .bind(&r.repository)
            .bind(r.number)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        }
        if before.as_ref() != external_ref {
            let event = json!({
                "before": { "external_ref": ref_body(before.as_ref()) },
                "after": { "external_ref": ref_body(external_ref) },
            });
            log::event(&mut tx, workspace, by, "issue.updated", ("issue", issue.0), &event).await?;
        }
        tx.commit().await.map_err(error)
    }

    async fn find_external_ref(&self, workspace: WorkspaceId, external_ref: &ExternalRef) -> Result<IssueId> {
        sqlx::query_scalar(
            "SELECT issue_id FROM issue_external_refs
             WHERE workspace_id = $1 AND provider = $2 AND repository = $3 AND number = $4",
        )
        .bind(workspace.0)
        .bind(external_ref.provider.as_str())
        .bind(&external_ref.repository)
        .bind(external_ref.number)
        .fetch_optional(&self.0)
        .await
        .map_err(error)?
        .map(IssueId)
        .ok_or(StoreError::NotFound)
    }

    async fn forges(&self, workspace: WorkspaceId) -> Result<Vec<Forge>> {
        forges(&mut *self.0.acquire().await.map_err(error)?, workspace).await
    }

    async fn set_forges(&self, workspace: WorkspaceId, by: MemberId, list: &[Forge]) -> Result<()> {
        let mut tx = self.0.begin().await.map_err(error)?;
        sqlx::query("DELETE FROM workspace_forges WHERE workspace_id = $1")
            .bind(workspace.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        for forge in list {
            sqlx::query("INSERT INTO workspace_forges (workspace_id, host, provider) VALUES ($1, $2, $3)")
                .bind(workspace.0)
                .bind(&forge.host)
                .bind(forge.provider.as_str())
                .execute(&mut *tx)
                .await
                .map_err(error)?;
        }
        let payload = json!({ "forges": list.iter().map(|f| json!({ "host": f.host, "provider": f.provider.as_str() })).collect::<Vec<_>>() });
        log::event(&mut tx, workspace, by, "workspace.forges_changed", ("workspace", workspace.0), &payload).await?;
        tx.commit().await.map_err(error)
    }
}
