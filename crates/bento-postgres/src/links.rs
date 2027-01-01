use async_trait::async_trait;
use bento_domain::ports::{LinkStore, Result, StoreError};
use bento_domain::{
    AgentSessionId, AttachmentId, ChangeOp, CiStatus, ExternalLink, ExternalRef, Forge, IssueId, Kind, LinkCommits,
    LinkKind, LinkMerge, LinkProvider, LinkState, MemberId, MergeState, NewNotification, PullRequestStates,
    RuleSignature, TeamId, Verdict, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::issues::lock_open;
use crate::{Postgres, error, inbox, log, pull_requests};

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
    mergeable: Option<bool>,
    undone: bool,
    merge_head: Option<String>,
    merge_by: Option<Uuid>,
    merge_at: Option<DateTime<Utc>>,
    merge_message: Option<String>,
    merge_state: Option<String>,
    merge_refusal: Option<String>,
    merge_via: Option<String>,
    merge_rule: Option<String>,
    merge_rule_by: Option<Uuid>,
    merge_diff: Option<String>,
    updated_at: DateTime<Utc>,
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT l.issue_id, l.session_id, l.kind, l.provider, l.url, l.title, l.state, l.head, l.ci_status, l.ci_url,
                    l.attachment_id, a.created_at AS attachment_at, l.commits_partial, l.mergeable, l.undone, l.merge_head,
                    l.merge_by, l.merge_at, l.merge_message, l.merge_state, l.merge_refusal, l.merge_via, l.merge_rule,
                    l.merge_rule_by, l.merge_diff, l.updated_at
             FROM external_links l LEFT JOIN attachments a ON a.id = l.attachment_id ",
            $rest
        )
    };
}

fn unknown(what: &str, value: &str) -> StoreError {
    StoreError::backend(format!("unknown link {what} {value}"))
}

fn link(row: Row) -> Result<ExternalLink> {
    let merge = match (row.merge_head, row.merge_at, row.merge_message, row.merge_state) {
        (Some(head), Some(at), Some(message), Some(state)) => Some(LinkMerge {
            head,
            by: row.merge_by.map(MemberId),
            rule: row.merge_rule.zip(row.merge_rule_by).map(|(name, by)| RuleSignature { name, author: MemberId(by) }),
            diff: row.merge_diff,
            at,
            message,
            state: MergeState::parse(&state).ok_or_else(|| unknown("merge", &state))?,
            refusal: row.merge_refusal,
            via: row.merge_via,
        }),
        _ => None,
    };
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
        mergeable: row.mergeable,
        undone: Some(row.undone),
        merge,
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
    links_changed(tx, workspace, issue).await
}

pub(crate) async fn links_changed(tx: &mut PgConnection, workspace: WorkspaceId, issue: IssueId) -> Result<()> {
    let team: Uuid = sqlx::query_scalar("SELECT team_id FROM issues WHERE id = $1")
        .bind(issue.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    log::change(tx, workspace, ("links", issue.0), ChangeOp::Upsert, &json!({ "team": team, "issue": issue })).await
}

/// The event of a merge, and the change that tells the clients to read the links again.
pub(crate) async fn merge_told(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: impl Into<Option<MemberId>>,
    issue: IssueId,
    (name, payload): (&str, &Value),
) -> Result<()> {
    log::event(tx, workspace, by, name, ("issue", issue.0), payload).await?;
    links_changed(tx, workspace, issue).await
}

/// Calls off the merge asked for on this link, in the caller's transaction, which holds its issue.
pub(crate) async fn call_off_merge(tx: &mut PgConnection, issue: IssueId, url: &str) -> Result<()> {
    sqlx::query(
        "UPDATE external_links SET merge_state = 'outdated' WHERE issue_id = $1 AND url = $2 AND merge_state = 'asked'",
    )
    .bind(issue.0)
    .bind(url)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    Ok(())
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
    if new.attachment.is_some() && new.attachment != old.as_ref().and_then(|old| old.attachment) {
        // People review what a file named as a diff says: once an admin named who writes for the forge, it is theirs.
        let forged: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM attachments a JOIN merge_rulings r ON r.workspace_id = a.workspace_id
                            WHERE a.id = $1 AND a.file_name LIKE 'diff-%.diff' AND a.uploaded_by <> r.forge_id)",
        )
        .bind(new.attachment.map(|a| a.0))
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        if forged {
            return Err(StoreError::Invalid("diff".into()));
        }
    }
    sqlx::query(
        "INSERT INTO external_links (id, workspace_id, issue_id, session_id, kind, provider, url, title, state,
                                     ci_status, ci_url, attachment_id, head, mergeable, undone)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, coalesce($15, false))
         ON CONFLICT (issue_id, url) DO UPDATE SET
             session_id = coalesce(EXCLUDED.session_id, external_links.session_id), kind = EXCLUDED.kind,
             provider = EXCLUDED.provider, title = EXCLUDED.title, state = EXCLUDED.state,
             ci_status = EXCLUDED.ci_status, ci_url = EXCLUDED.ci_url, head = EXCLUDED.head,
             attachment_id = coalesce(EXCLUDED.attachment_id, external_links.attachment_id), updated_at = now(),
             mergeable = coalesce(EXCLUDED.mergeable, external_links.mergeable),
             undone = coalesce($15, external_links.undone),
             merge_state = CASE WHEN external_links.merge_state = 'asked'
                                 AND (EXCLUDED.head IS DISTINCT FROM external_links.merge_head
                                      OR EXCLUDED.attachment_id <> external_links.attachment_id
                                      OR (EXCLUDED.attachment_id IS NOT NULL AND external_links.attachment_id IS NULL)
                                      OR EXCLUDED.state = 'closed')
                                THEN 'outdated' ELSE external_links.merge_state END",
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
    .bind(new.mergeable)
    .bind(new.undone)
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
/// keeps what it says and passes to this session. Returns it as it was and as it is.
pub(crate) async fn pull_request(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    (issue, session): (IssueId, AgentSessionId),
    url: &str,
) -> Result<(Option<ExternalLink>, ExternalLink)> {
    let found = one(tx, issue, url).await?;
    let link = match found.clone() {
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
            mergeable: None,
            undone: None,
            merge: None,
            updated_at: Utc::now(),
        },
    };
    write(tx, workspace, by, &ExternalLink { session: Some(session), ..link }).await.map(|(now, _)| (found, now))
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
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<Row> = sqlx::query_as(select!("WHERE l.workspace_id = $1 AND l.issue_id = $2 ORDER BY l.id"))
            .bind(workspace.0)
            .bind(issue.0)
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?;
        rows.into_iter().map(link).collect()
    }

    async fn upsert(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        link: &ExternalLink,
        (commits, closes): (Option<&LinkCommits>, Option<bool>),
    ) -> Result<(ExternalLink, Vec<AttachmentId>)> {
        let mut tx = self.tenant(workspace).await?;
        lock_open(&mut tx, workspace, link.issue).await?;
        let before = one(&mut tx, link.issue, &link.url).await?;
        let written = write(&mut tx, workspace, by, link).await?;
        if let Some(commits) = commits {
            write_commits(&mut tx, workspace, link, commits).await?;
        }
        if let Some(closes) = closes {
            pull_requests::follow(&mut tx, workspace, by, (before.as_ref(), &written.0), closes).await?;
        }
        tx.commit().await.map_err(error)?;
        Ok(written)
    }

    async fn ask_merge(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        (issue, url, head): (IssueId, &str, &str),
        (message, via): (&str, Option<&str>),
    ) -> Result<ExternalLink> {
        let refused = |why: &str| Err(StoreError::Invalid(why.into()));
        let mut tx = self.tenant(workspace).await?;
        // Reviews and links are written while it is held: what is checked here is still so once it is asked.
        lock_open(&mut tx, workspace, issue).await?;
        let Some(link) = one(&mut tx, issue, url).await?.filter(|link| link.kind == LinkKind::MergeRequest) else {
            return refused("link");
        };
        if link.state != Some(LinkState::Open) {
            return refused("closed");
        }
        if link.head.as_deref() != Some(head) {
            return refused("head");
        }
        if link.mergeable != Some(true) {
            return refused("mergeable");
        }
        let said: Option<(String, Option<Uuid>)> = sqlx::query_as(
            // A rule's approval is good for that rule only, which `bento-git` checks again: a person who merges approves.
            "SELECT verdict, attachment_id FROM reviews WHERE issue_id = $1 AND url = $2 AND head = $3 AND author_id IS NOT NULL
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(issue.0)
        .bind(url)
        .bind(head)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let Some((_, read)) = said.filter(|(verdict, _)| verdict == Verdict::Approved.as_str()) else {
            return refused("review");
        };
        // Another diff than the one approved: whoever wrote it, nobody said yes to it.
        if read != link.attachment.map(|a| a.0) {
            return refused("diff");
        }
        // No CI yet is not no CI: another merge request of the repository tells whether it has one.
        let passed = match link.ci_status {
            CiStatus::Success => true,
            CiStatus::None => sqlx::query_scalar(
                "SELECT NOT EXISTS (SELECT 1 FROM external_links
                                    WHERE workspace_id = $1 AND kind = 'merge_request' AND ci_status <> 'none'
                                      AND regexp_replace(url, '[^/]*$', '') = regexp_replace($2, '[^/]*$', ''))",
            )
            .bind(workspace.0)
            .bind(url)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?,
            _ => false,
        };
        if !passed {
            return refused("ci");
        }
        if link.merge.as_ref().is_some_and(|merge| merge.state == MergeState::Asked && merge.by.is_some()) {
            return Ok(link);
        }
        sqlx::query(
            "UPDATE external_links SET merge_head = $3, merge_by = $4, merge_at = now(), merge_message = $5,
                                       merge_state = 'asked', merge_refusal = NULL, merge_via = $6,
                                       merge_rule_id = NULL, merge_rule = NULL, merge_rule_by = NULL, merge_diff = NULL
             WHERE issue_id = $1 AND url = $2",
        )
        .bind(issue.0)
        .bind(url)
        .bind(head)
        .bind(by.0)
        .bind(message)
        .bind(via)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "url": url, "head": head, "via": via });
        merge_told(&mut tx, workspace, by, issue, ("merge.asked", &payload)).await?;
        let now = one(&mut tx, issue, url).await?.ok_or(StoreError::NotFound)?;
        tx.commit().await.map_err(error)?;
        Ok(now)
    }

    async fn refuse_merge(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        (issue, url, head): (IssueId, &str, &str),
        why: &str,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        lock_open(&mut tx, workspace, issue).await?;
        let link = one(&mut tx, issue, url).await?.ok_or(StoreError::NotFound)?;
        let Some(merge) = link.merge.filter(|merge| merge.state == MergeState::Asked && merge.head == head) else {
            return Ok(());
        };
        sqlx::query(
            "UPDATE external_links SET merge_state = 'refused', merge_refusal = $3 WHERE issue_id = $1 AND url = $2",
        )
        .bind(issue.0)
        .bind(url)
        .bind(why)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "url": url, "head": head, "reason": why });
        merge_told(&mut tx, workspace, by, issue, ("merge.refused", &payload)).await?;
        let what = NewNotification::about_issue(Kind::MergeRefused, issue);
        // Whoever wrote the rule that asked, for it reads nothing.
        let asked: Vec<MemberId> = merge.by.or(merge.rule.map(|rule| rule.author)).into_iter().collect();
        inbox::notify(&mut tx, workspace, Some(by), &asked, &what).await?;
        tx.commit().await.map_err(error)
    }

    async fn links_of_commit(&self, workspace: WorkspaceId, sha: &str) -> Result<Vec<(ExternalLink, bool)>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<Row> = sqlx::query_as(select!(
            "JOIN link_commits c ON c.link_id = l.id WHERE c.workspace_id = $1 AND c.sha = $2 ORDER BY l.id"
        ))
        .bind(workspace.0)
        .bind(sha)
        .fetch_all(&mut *tx)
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
        let mut tx = self.tenant(workspace).await?;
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
        let mut tx = self.tenant(workspace).await?;
        let row: Option<(String, String, i64)> = sqlx::query_as(
            "SELECT provider, repository, number FROM issue_external_refs WHERE workspace_id = $1 AND issue_id = $2",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .fetch_optional(&mut *tx)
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
        let mut tx = self.tenant(workspace).await?;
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
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_scalar(
            "SELECT issue_id FROM issue_external_refs
             WHERE workspace_id = $1 AND provider = $2 AND repository = $3 AND number = $4",
        )
        .bind(workspace.0)
        .bind(external_ref.provider.as_str())
        .bind(&external_ref.repository)
        .bind(external_ref.number)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?
        .map(IssueId)
        .ok_or(StoreError::NotFound)
    }

    async fn forges(&self, workspace: WorkspaceId) -> Result<Vec<Forge>> {
        forges(&mut *self.tenant(workspace).await?, workspace).await
    }

    async fn pull_request_states(&self, workspace: WorkspaceId, team: TeamId) -> Result<PullRequestStates> {
        pull_requests::states(&mut *self.tenant(workspace).await?, workspace, team).await
    }

    async fn set_pull_request_states(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        states: &PullRequestStates,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        pull_requests::set_states(&mut tx, workspace, by, team, states).await?;
        tx.commit().await.map_err(error)
    }

    async fn set_forges(&self, workspace: WorkspaceId, by: MemberId, list: &[Forge]) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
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

#[cfg(test)]
mod tests {
    use bento_domain::ports::{
        AgentStore, AttachmentStore, IssueStore, MemberStore, MergeRuleStore, ReviewStore, TeamStore,
    };
    use bento_domain::{AgentDetails, Attachment, LaunchMode, MergeRuling, NewAgent, NewApiKey, NewIssue, NewReview};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    const URL: &str = "https://g.example/o/r/pulls/1";

    #[sqlx::test]
    async fn only_the_commit_approved_is_merged_and_what_moves_calls_it_off(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let admin = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
        let new = NewIssue { title: "T".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&pg, ws, admin, team, &new).await.unwrap();
        let link = ExternalLink {
            issue,
            session: None,
            kind: LinkKind::MergeRequest,
            provider: LinkProvider::Forgejo,
            url: URL.into(),
            title: None,
            state: Some(LinkState::Open),
            head: Some("aaa".into()),
            ci_status: CiStatus::None,
            ci_url: None,
            attachment: None,
            attachment_at: None,
            mergeable: None,
            undone: None,
            merge: None,
            updated_at: Utc::now(),
        };
        let put = async |link: ExternalLink| pg.upsert(ws, admin, &link, (None, None)).await.unwrap().0;
        let review = async |head: &str, verdict| {
            let said = NewReview {
                issue,
                url: URL.into(),
                head: head.into(),
                verdict,
                text: "Read.".into(),
                notes: vec![],
                via: None,
            };
            pg.review(ws, admin, &said).await.unwrap();
        };
        let ask = async |head: &str| match pg.ask_merge(ws, admin, (issue, URL, head), ("By Ann", Some("Cli"))).await {
            Ok(link) => link.merge.unwrap().state.as_str().to_owned(),
            Err(StoreError::Invalid(why)) => why,
            Err(e) => panic!("{e}"),
        };
        let now = async || LinkStore::list(&pg, ws, issue).await.unwrap().remove(0);
        let state = async || now().await.merge.unwrap().state;

        assert_eq!(ask("aaa").await, "link");
        put(link.clone()).await;
        assert_eq!(ask("aaa").await, "mergeable");
        put(ExternalLink { mergeable: Some(true), ..link.clone() }).await;
        assert_eq!(put(link.clone()).await.mergeable, Some(true), "who does not say leaves it");
        assert_eq!(ask("aaa").await, "review");
        review("aaa", Verdict::Approved).await;
        assert_eq!(ask("bbb").await, "head");
        for (ci, answer) in [(CiStatus::Failure, "ci"), (CiStatus::Running, "ci"), (CiStatus::Success, "asked")] {
            put(ExternalLink { ci_status: ci, ..link.clone() }).await;
            assert_eq!(ask("aaa").await, answer);
        }
        let asked = now().await.merge.unwrap();
        assert_eq!((asked.head.as_str(), asked.by, asked.message.as_str()), ("aaa", Some(admin), "By Ann"));
        assert_eq!(asked.via.as_deref(), Some("Cli"));
        put(link.clone()).await;
        assert_eq!(state().await, MergeState::Asked, "the same commit read again");

        // Refused, then asked again.
        pg.refuse_merge(ws, admin, (issue, URL, "zzz"), "Not this one.").await.unwrap();
        assert_eq!(state().await, MergeState::Asked);
        pg.refuse_merge(ws, admin, (issue, URL, "aaa"), "Conflict.").await.unwrap();
        assert_eq!(now().await.merge.unwrap().refusal.as_deref(), Some("Conflict."));
        assert_eq!(ask("aaa").await, "asked", "no other of the repository has a CI");
        assert_eq!(now().await.merge.unwrap().refusal, None);

        // A push, a word against it, and closing call it off.
        put(ExternalLink { head: Some("bbb".into()), ..link.clone() }).await;
        assert_eq!(state().await, MergeState::Outdated);
        put(link.clone()).await;
        assert_eq!(state().await, MergeState::Outdated, "even back at the commit");
        assert_eq!(ask("aaa").await, "asked");
        review("aaa", Verdict::ChangesRequested).await;
        assert_eq!((state().await, ask("aaa").await.as_str()), (MergeState::Outdated, "review"));
        review("aaa", Verdict::Approved).await;
        assert_eq!(ask("aaa").await, "asked");
        put(ExternalLink { state: Some(LinkState::Closed), ..link.clone() }).await;
        assert_eq!((state().await, ask("aaa").await.as_str()), (MergeState::Outdated, "closed"));
        put(link.clone()).await;

        // Another diff is not the one approved, even at the same commit and even put back.
        let agent = NewAgent {
            details: AgentDetails {
                name: "Git".into(),
                mode: LaunchMode::Headless,
                settings: Default::default(),
                on_owner_leave: Default::default(),
            },
            key: NewApiKey { name: "Git".into(), writes: true, token_hash: "git".into(), expires_at: None },
        };
        let forge = pg.add_agent(ws, admin, &agent).await.unwrap();
        let attach = async |by: MemberId| {
            let diff = Attachment {
                id: AttachmentId::new(),
                issue,
                comment: None,
                file_name: "diff-aaa.diff".into(),
                content_type: "text/plain".into(),
                size: 1,
                uploaded_by: by,
                created_at: Utc::now(),
            };
            AttachmentStore::create(&pg, ws, by, &diff).await.unwrap();
            ExternalLink { attachment: Some(diff.id), ..link.clone() }
        };
        assert_eq!(ask("aaa").await, "asked");
        let real = attach(forge).await;
        put(real.clone()).await;
        assert_eq!((state().await, ask("aaa").await.as_str()), (MergeState::Outdated, "diff"));
        review("aaa", Verdict::Approved).await;
        assert_eq!(ask("aaa").await, "asked");
        put(attach(admin).await).await;
        assert_eq!((state().await, ask("aaa").await.as_str()), (MergeState::Outdated, "diff"));
        review("aaa", Verdict::Approved).await;
        put(real.clone()).await;
        assert_eq!(ask("aaa").await, "diff", "the forged one was approved");
        review("aaa", Verdict::Approved).await;

        // Once an admin named who writes for the forge, nobody else gives a diff.
        let ruling = MergeRuling { forge: Some(forge), ..MergeRuling::default() };
        pg.set_merge_ruling(ws, admin, &ruling).await.unwrap();
        let forged = attach(admin).await;
        assert!(
            matches!(pg.upsert(ws, admin, &forged, (None, None)).await, Err(StoreError::Invalid(what)) if what == "diff")
        );
        put(attach(forge).await).await;
        review("aaa", Verdict::Approved).await;

        // Its CI has not started: another of the same repository says there is one.
        let other = |repo: &str| format!("https://g.example/o/{repo}/pulls/2");
        put(ExternalLink { url: other("other"), ci_status: CiStatus::Success, ..link.clone() }).await;
        assert_eq!(ask("aaa").await, "asked");
        put(ExternalLink { url: other("r"), ci_status: CiStatus::Success, ..link.clone() }).await;
        assert_eq!(ask("aaa").await, "ci");
        let events = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM events WHERE name = 'merge.refused'");
        assert_eq!(events.fetch_one(&pg.0).await.unwrap(), 1);
    }
}
