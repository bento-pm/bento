use async_trait::async_trait;
use bento_domain::ports::{ApiKeyStore, Result, StoreError};
use bento_domain::{
    ApiKey, ApiKeyId, ERROR_LABEL, EmailNotifications, ErrorTarget, IssueId, KeyBearer, MemberId, NewApiKey, NewIssue,
    ProjectId, ReportedError, Scopes, TeamId, User, UserId, WorkspaceId, error_title,
};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, error, issues, labels, log};

/// The one scope a key has. `write` reads too.
fn scope(writes: bool) -> &'static str {
    if writes { "write" } else { "read" }
}

type KeyRow = (
    Uuid,
    String,
    Uuid,
    String,
    bool,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    Option<Uuid>,
    Option<Uuid>,
);
pub(crate) type BearerRow = (
    Uuid,
    String,
    Option<Uuid>,
    Option<String>,
    Option<Uuid>,
    Option<bool>,
    Option<String>,
    Option<String>,
    Option<String>,
    Uuid,
    Vec<String>,
    Option<String>,
);

/// A key of `member`, made by `by`.
pub(crate) async fn insert(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    member: MemberId,
    key: &NewApiKey,
    errors: Option<ErrorTarget>,
) -> Result<ApiKeyId> {
    let id = ApiKeyId::new();
    let scope = if errors.is_some() { "errors" } else { scope(key.writes) };
    sqlx::query(
        "INSERT INTO api_keys (id, workspace_id, member_id, name, token_hash, scopes, expires_at, team_id, project_id)
         VALUES ($1, $2, $3, $4, $5, ARRAY[$6], $7, $8, $9)",
    )
    .bind(id.0)
    .bind(workspace.0)
    .bind(member.0)
    .bind(&key.name)
    .bind(&key.token_hash)
    .bind(scope)
    .bind(key.expires_at)
    .bind(errors.map(|to| to.team.0))
    .bind(errors.map(|to| to.project.0))
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    let payload = json!({ "name": key.name, "scope": scope, "expires_at": key.expires_at, "member": member });
    log::event(tx, workspace, by, "api_key.created", ("api_key", id.0), &payload).await?;
    Ok(id)
}

#[async_trait]
impl ApiKeyStore for Postgres {
    async fn keys(&self, workspace: WorkspaceId, of: Option<MemberId>) -> Result<Vec<ApiKey>> {
        let mut tx = self.tenant(workspace).await?;
        let rows: Vec<KeyRow> = sqlx::query_as(
            "SELECT k.id, k.name, m.id, COALESCE(u.name, m.name), 'write' = ANY(k.scopes), k.created_at, k.expires_at,
                    k.last_used_at, k.team_id, k.project_id
             FROM api_keys k JOIN workspace_members m ON m.id = k.member_id LEFT JOIN users u ON u.id = m.user_id
             WHERE k.workspace_id = $1 AND k.revoked_at IS NULL AND ($2::uuid IS NULL OR k.member_id = $2)
             ORDER BY k.id DESC",
        )
        .bind(workspace.0)
        .bind(of.map(|member| member.0))
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let key =
            |(id, name, member, owner, writes, created_at, expires_at, last_used_at, team, project): KeyRow| ApiKey {
                id: ApiKeyId(id),
                name,
                member: MemberId(member),
                owner,
                writes,
                errors: team
                    .zip(project)
                    .map(|(team, project)| ErrorTarget { team: TeamId(team), project: ProjectId(project) }),
                created_at,
                expires_at,
                last_used_at,
            };
        Ok(rows.into_iter().map(key).collect())
    }

    async fn add_key(&self, workspace: WorkspaceId, by: MemberId, key: &NewApiKey) -> Result<ApiKeyId> {
        let mut tx = self.tenant(workspace).await?;
        let id = insert(&mut tx, workspace, by, by, key, None).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn revoke_key(&self, workspace: WorkspaceId, by: MemberId, key: ApiKeyId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let (name, member): (String, Uuid) = sqlx::query_as(
            "UPDATE api_keys SET revoked_at = now() WHERE workspace_id = $1 AND id = $2 AND revoked_at IS NULL
             RETURNING name, member_id",
        )
        .bind(workspace.0)
        .bind(key.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({ "name": name, "member": member });
        log::event(&mut tx, workspace, by, "api_key.revoked", ("api_key", key.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn key_bearer(&self, token_hash: &str) -> Result<Option<KeyBearer>> {
        // Once a minute at most, so that reading does not write each time.
        let row: Option<BearerRow> = sqlx::query_as(
            "WITH k AS (
                 SELECT k.id, k.workspace_id, k.scopes, m.id AS member_id, m.user_id, m.name
                 FROM api_keys k JOIN workspace_members m ON m.id = k.member_id
                 WHERE k.token_hash = $1 AND k.revoked_at IS NULL AND (k.expires_at IS NULL OR k.expires_at > now())
                   AND m.deactivated_at IS NULL AND NOT 'errors' = ANY(k.scopes)),
             used AS (
                 UPDATE api_keys a SET last_used_at = now() FROM k
                 WHERE a.id = k.id AND (a.last_used_at IS NULL OR a.last_used_at < now() - interval '1 minute'))
             SELECT k.member_id, coalesce(u.name, k.name), u.id, u.email, u.current_workspace_id, u.is_admin,
                    u.avatar_key, u.email_notifications, u.language, k.workspace_id, k.scopes, NULL
             FROM k LEFT JOIN users u ON u.id = k.user_id",
        )
        .bind(token_hash)
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        // Whatever its row says: a key lives in files for months, and only reads or writes (ADR-0009).
        Ok(row.map(bearer).map(|key| KeyBearer { scopes: Scopes::key(key.scopes.write), ..key }))
    }

    async fn add_error_key(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        key: &NewApiKey,
        to: ErrorTarget,
    ) -> Result<ApiKeyId> {
        let mut tx = self.tenant(workspace).await?;
        let id = insert(&mut tx, workspace, by, by, key, Some(to)).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn error_key(&self, token_hash: &str) -> Result<Option<ApiKeyId>> {
        let id: Option<Uuid> = sqlx::query_scalar(
            "SELECT k.id FROM api_keys k JOIN workspace_members m ON m.id = k.member_id
             JOIN team_members x ON x.team_id = k.team_id AND x.member_id = k.member_id
             WHERE k.token_hash = $1 AND 'errors' = ANY(k.scopes) AND k.revoked_at IS NULL
               AND (k.expires_at IS NULL OR k.expires_at > now()) AND m.deactivated_at IS NULL",
        )
        .bind(token_hash)
        .fetch_optional(self.everywhere())
        .await
        .map_err(error)?;
        Ok(id.map(ApiKeyId))
    }

    async fn report_error(&self, key: ApiKeyId, title: &str, description: &str) -> Result<ReportedError> {
        let mut tx = self.everywhere().begin().await.map_err(error)?;
        // It holds the key until the end: an error sent twice at once makes one issue.
        let (workspace, member, team, project, name): (Uuid, Uuid, Uuid, Uuid, String) = sqlx::query_as(
            "UPDATE api_keys SET last_used_at = now() WHERE id = $1 AND 'errors' = ANY(scopes) AND revoked_at IS NULL
             RETURNING workspace_id, member_id, team_id, project_id, name",
        )
        .bind(key.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let (workspace, member) = (WorkspaceId(workspace), MemberId(member));
        let title = error_title(&name, title).ok_or_else(|| StoreError::Invalid("title".into()))?;
        // ponytail: the same error is the same title, so one with an id in it is always new, and a renamed issue is
        // forgotten. A fingerprint the program sends, on the issue, if that is too coarse.
        let open: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM issues WHERE workspace_id = $1 AND project_id = $2 AND title = $3
               AND deleted_at IS NULL AND completed_at IS NULL AND canceled_at IS NULL
             ORDER BY id LIMIT 1",
        )
        .bind(workspace.0)
        .bind(project)
        .bind(&title)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let issue = match open {
            Some(id) => IssueId(id),
            None => {
                let new = NewIssue {
                    title,
                    description: description.to_owned(),
                    labels: vec![labels::shared(&mut tx, workspace, member, ERROR_LABEL, "#eb5757").await?],
                    project: Some(ProjectId(project)),
                    ..NewIssue::default()
                };
                issues::insert(&mut tx, workspace, Some(member), TeamId(team), &new).await?
            }
        };
        let identifier = issues::identifier(&mut tx, issue).await?;
        tx.commit().await.map_err(error)?;
        Ok(ReportedError { issue, identifier, created: open.is_none() })
    }
}

/// The member a key or a token acts as, with their account when they have one.
pub(crate) fn bearer(
    (member, name, user, email, current, is_admin, avatar_key, choice, language, workspace, scopes, client): BearerRow,
) -> KeyBearer {
    KeyBearer {
        members: vec![(WorkspaceId(workspace), MemberId(member))],
        user: user.zip(email).map(|(id, email)| User {
            id: UserId(id),
            email,
            name: name.clone(),
            current_workspace_id: current.map(WorkspaceId),
            is_admin: is_admin.unwrap_or(false),
            avatar_key,
            email_notifications: choice.as_deref().and_then(EmailNotifications::parse).unwrap_or_default(),
            language,
        }),
        name,
        scopes: Scopes::of(&scopes),
        client,
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{IssueStore, MemberStore, ProjectStore, TeamStore};
    use bento_domain::{IssueRef, ProjectDetails};
    use sqlx::PgPool;

    use super::*;
    use crate::members::enter;
    use crate::schema_tests::{first_workspace, new_user};

    fn new(token_hash: &str, writes: bool) -> NewApiKey {
        NewApiKey { name: "CI".into(), writes, token_hash: token_hash.into(), expires_at: None }
    }

    #[sqlx::test]
    async fn a_key_works_until_it_is_revoked_or_expires(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let ann = pg.members(workspace).await.unwrap().remove(0);
        let id = pg.add_key(workspace, ann.id, &new("one", true)).await.unwrap();
        pg.add_key(workspace, ann.id, &new("two", false)).await.unwrap();
        assert!(matches!(pg.add_key(workspace, ann.id, &new("two", false)).await, Err(StoreError::Conflict(_))));

        let found = pg.key_bearer("one").await.unwrap().unwrap();
        assert_eq!(
            (found.user.map(|u| u.id), found.members, found.scopes.write),
            (Some(ann.user), vec![(workspace, ann.id)], true)
        );
        assert!(!pg.key_bearer("two").await.unwrap().unwrap().scopes.write);
        assert!(pg.key_bearer("three").await.unwrap().is_none());
        let used = async || pg.keys(workspace, None).await.unwrap()[1].last_used_at;
        let first = used().await.unwrap();
        pg.key_bearer("one").await.unwrap();
        assert_eq!(used().await, Some(first), "written once a minute at most");

        pg.revoke_key(workspace, ann.id, id).await.unwrap();
        assert!(pg.key_bearer("one").await.unwrap().is_none());
        assert!(matches!(pg.revoke_key(workspace, ann.id, id).await, Err(StoreError::NotFound)));
        sqlx::query("UPDATE api_keys SET expires_at = now()").execute(&pg.0).await.unwrap();
        assert!(pg.key_bearer("two").await.unwrap().is_none());
        assert_eq!(pg.keys(workspace, Some(ann.id)).await.unwrap().len(), 1, "expired, still listed");
        let names: Vec<String> =
            sqlx::query_scalar("SELECT name FROM events WHERE subject_kind = 'api_key' ORDER BY id")
                .fetch_all(&pg.0)
                .await
                .unwrap();
        assert_eq!(names, ["api_key.created", "api_key.created", "api_key.revoked"]);
    }

    #[sqlx::test]
    async fn the_keys_of_someone_who_leaves_do_not_come_back_with_them(pool: PgPool) {
        let pg = Postgres(pool);
        let workspace = first_workspace(&pg).await;
        let (ann, bob) = (pg.members(workspace).await.unwrap().remove(0), new_user(&pg, "bob@b.c").await);
        let come = async || {
            let mut tx = pg.0.begin().await.unwrap();
            enter(&mut tx, workspace, bob, "member", &[], json!({})).await.unwrap();
            tx.commit().await.unwrap();
            pg.members(workspace).await.unwrap().into_iter().find(|m| m.user == bob).unwrap().id
        };
        let member = come().await;
        pg.add_key(workspace, member, &new("bob", true)).await.unwrap();
        assert!(pg.keys(workspace, Some(ann.id)).await.unwrap().is_empty());
        assert_eq!(pg.keys(workspace, None).await.unwrap()[0].member, member);
        pg.remove(workspace, ann.id, member).await.unwrap();
        assert!(pg.key_bearer("bob").await.unwrap().is_none());
        assert_eq!(come().await, member);
        assert!(pg.key_bearer("bob").await.unwrap().is_none());
    }

    #[sqlx::test]
    async fn an_error_is_one_open_issue_with_a_key_that_does_nothing_else(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let ann = pg.members(ws).await.unwrap().remove(0).id;
        let team = TeamStore::list(&pg, ws, ann).await.unwrap().remove(0).id;
        let details =
            ProjectDetails { name: "Ops".into(), color: "#5e6ad2".into(), teams: vec![team], ..Default::default() };
        let project = pg.create_project(ws, ann, &details, "").await.unwrap();
        let to = ErrorTarget { team, project };
        let id = pg.add_error_key(ws, ann, &new("e", true), to).await.unwrap();
        assert!(pg.key_bearer("e").await.unwrap().is_none(), "it neither reads nor writes");
        assert_eq!(pg.keys(ws, None).await.unwrap()[0].errors, Some(to));
        pg.add_key(ws, ann, &new("w", true)).await.unwrap();
        assert!(pg.error_key("w").await.unwrap().is_none());
        assert_eq!(pg.error_key("e").await.unwrap(), Some(id));

        let report = async |title: &str| pg.report_error(id, title, "At `run`.").await;
        let (one, two) = tokio::join!(report("Timeout"), report("Timeout"));
        let (one, two) = (one.unwrap(), two.unwrap());
        assert_eq!((one.issue, one.created != two.created), (two.issue, true), "sent twice at once");
        let (issue, text) = pg.read(ws, &IssueRef::Id(one.issue)).await.unwrap();
        assert_eq!((issue.title.as_str(), text.text.as_str()), ("[CI] Timeout", "At `run`."));
        assert_eq!((issue.project, issue.team, issue.creator), (Some(project), team, Some(ann)));
        assert_eq!((issue.identifier(), issue.labels.len()), (one.identifier, 1));
        let other = report("Out of memory").await.unwrap();
        assert!(other.created);
        assert_eq!(pg.read(ws, &IssueRef::Id(other.issue)).await.unwrap().0.labels, issue.labels, "the same label");
        assert!(matches!(report(" ").await, Err(StoreError::Invalid(what)) if what == "title"));

        pg.trash(ws, ann, one.issue).await.unwrap();
        assert!(report("Timeout").await.unwrap().created, "the first one is no longer open");
        sqlx::query("DELETE FROM team_members").execute(&pg.0).await.unwrap();
        assert!(pg.error_key("e").await.unwrap().is_none(), "its member left the team");
        pg.revoke_key(ws, ann, id).await.unwrap();
        assert!(matches!(report("Timeout").await, Err(StoreError::NotFound)));
    }
}
