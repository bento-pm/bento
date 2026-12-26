use async_trait::async_trait;
use bento_domain::ports::{Result, StoreError, WorkspaceStore};
use bento_domain::{MemberId, Role, StoredImage, TeamDetails, UserId, Workspace, WorkspaceDetails, WorkspaceId};
use uuid::Uuid;

use crate::{Postgres, error, teams};

type WorkspaceRow = (Uuid, String, String, String, bool, i64, Uuid, String, bool, i64, i64, Vec<String>);

/// A workspace as one of its members sees it: join `workspace_members m` after it.
macro_rules! workspaces {
    () => {
        "SELECT w.id, w.name, w.url_key, w.color, w.icon_key IS NOT NULL,
        extract(epoch FROM w.updated_at)::bigint, m.id, m.role, m.create_agents,
        (SELECT count(*) FROM workspace_members x
         WHERE x.workspace_id = w.id AND x.kind = 'user' AND x.deactivated_at IS NULL),
        w.change_seq, w.join_domains
    FROM workspaces w"
    };
}

fn workspace(
    (id, name, url_key, color, has_icon, version, member, role, create_agents, members, last_change, join_domains): WorkspaceRow,
) -> Result<Workspace> {
    let role = Role::parse(&role).ok_or_else(|| StoreError::backend(format!("unknown role {role}")))?;
    let (id, member) = (WorkspaceId(id), MemberId(member));
    Ok(Workspace {
        id,
        name,
        url_key,
        color,
        has_icon,
        version,
        member,
        role,
        create_agents,
        members,
        last_change,
        join_domains,
    })
}

#[async_trait]
impl WorkspaceStore for Postgres {
    async fn of(&self, user: UserId) -> Result<Vec<Workspace>> {
        let sql = concat!(
            workspaces!(),
            " JOIN workspace_members m ON m.workspace_id = w.id AND m.user_id = $1
             AND m.deactivated_at IS NULL ORDER BY lower(w.name)"
        );
        let rows: Vec<WorkspaceRow> = sqlx::query_as(sql).bind(user.0).fetch_all(&self.0).await.map_err(error)?;
        rows.into_iter().map(workspace).collect()
    }

    async fn of_member(&self, member: MemberId) -> Result<Option<Workspace>> {
        let sql = concat!(
            workspaces!(),
            " JOIN workspace_members m ON m.workspace_id = w.id AND m.id = $1
             AND m.deactivated_at IS NULL"
        );
        let row: Option<WorkspaceRow> =
            sqlx::query_as(sql).bind(member.0).fetch_optional(&self.0).await.map_err(error)?;
        row.map(workspace).transpose()
    }

    async fn create(&self, details: &WorkspaceDetails, team: &TeamDetails, admin: UserId) -> Result<WorkspaceId> {
        let mut tx = self.0.begin().await.map_err(error)?;
        let id = WorkspaceId::new();
        let member = sqlx::query_scalar(
            "WITH w AS (INSERT INTO workspaces (id, name, url_key, color, join_domains) VALUES ($1, $2, $3, $4, $6)
                        RETURNING id),
                  u AS (UPDATE users SET current_workspace_id = (SELECT id FROM w) WHERE id = $5)
             INSERT INTO workspace_members (workspace_id, user_id, role) SELECT id, $5, 'owner' FROM w RETURNING id",
        )
        .bind(id.0)
        .bind(&details.name)
        .bind(&details.url_key)
        .bind(&details.color)
        .bind(admin.0)
        .bind(&details.join_domains)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        teams::insert(&mut tx, id, MemberId(member), team).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn update(&self, id: WorkspaceId, details: &WorkspaceDetails) -> Result<()> {
        sqlx::query(
            "UPDATE workspaces SET name = $1, url_key = $2, color = $3, join_domains = $5, updated_at = now()
             WHERE id = $4",
        )
        .bind(&details.name)
        .bind(&details.url_key)
        .bind(&details.color)
        .bind(id.0)
        .bind(&details.join_domains)
        .execute(&self.0)
        .await
        .map_err(error)?;
        Ok(())
    }

    async fn delete(&self, id: WorkspaceId) -> Result<Vec<String>> {
        let mut tx = self.0.begin().await.map_err(error)?;
        // Kept from new ones until the commit, so that none is left behind.
        let mut keys: Vec<String> = sqlx::query_scalar(
            "SELECT concat('workspaces/', a.workspace_id, '/attachments/', a.id) FROM attachments a
             JOIN workspaces w ON w.id = a.workspace_id WHERE a.workspace_id = $1 FOR UPDATE OF w",
        )
        .bind(id.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        let exports: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM workspace_exports WHERE workspace_id = $1 AND status = 'done'")
                .bind(id.0)
                .fetch_all(&mut *tx)
                .await
                .map_err(error)?;
        keys.extend(exports.into_iter().map(|export| bento_domain::export_key(id, bento_domain::ExportId(export))));
        let icon: Option<String> = sqlx::query_scalar("DELETE FROM workspaces WHERE id = $1 RETURNING icon_key")
            .bind(id.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
        tx.commit().await.map_err(error)?;
        keys.extend(icon);
        Ok(keys)
    }

    async fn switch(&self, user: UserId, to: WorkspaceId) -> Result<()> {
        sqlx::query(
            "UPDATE users SET current_workspace_id = $1
             WHERE id = $2 AND EXISTS (
                 SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL
             )",
        )
        .bind(to.0)
        .bind(user.0)
        .execute(&self.0)
        .await
        .map_err(error)?;
        Ok(())
    }

    async fn set_icon(&self, id: WorkspaceId, image: Option<&StoredImage>) -> Result<Option<String>> {
        sqlx::query_scalar(
            "WITH old AS (SELECT icon_key FROM workspaces WHERE id = $3 FOR UPDATE)
             UPDATE workspaces SET icon_key = $1, icon_type = $2, updated_at = now() FROM old
             WHERE workspaces.id = $3 RETURNING old.icon_key",
        )
        .bind(image.map(|i| &i.key))
        .bind(image.map(|i| &i.content_type))
        .bind(id.0)
        .fetch_one(&self.0)
        .await
        .map_err(error)
    }

    async fn icon(&self, id: WorkspaceId, viewer: UserId) -> Result<Option<StoredImage>> {
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT w.icon_key, w.icon_type FROM workspaces w
             JOIN workspace_members m ON m.workspace_id = w.id AND m.user_id = $2 AND m.deactivated_at IS NULL
             WHERE w.id = $1 AND w.icon_key IS NOT NULL",
        )
        .bind(id.0)
        .bind(viewer.0)
        .fetch_optional(&self.0)
        .await
        .map_err(error)?;
        Ok(row.map(|(key, content_type)| StoredImage { key, content_type }))
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{AccountStore, InstanceStore, TeamStore};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::{first_team, new_user};

    fn details(url_key: &str) -> WorkspaceDetails {
        WorkspaceDetails {
            name: url_key.to_uppercase(),
            url_key: url_key.into(),
            color: "teal".into(),
            join_domains: Vec::new(),
        }
    }

    #[sqlx::test]
    async fn a_workspace_belongs_to_its_members(pool: PgPool) {
        let pg = Postgres(pool);
        let [ann, bob] = [new_user(&pg, "ann@b.c").await, new_user(&pg, "bob@b.c").await];
        let a = WorkspaceStore::create(&pg, &details("aa"), &first_team(), ann).await.unwrap();
        let b = WorkspaceStore::create(&pg, &details("bb"), &first_team(), bob).await.unwrap();

        let list = pg.of(ann).await.unwrap();
        assert_eq!((list.len(), list[0].id, list[0].members, list[0].is_admin()), (1, a, 1, true));
        let taken = WorkspaceStore::create(&pg, &details("aa"), &first_team(), bob).await;
        assert!(matches!(taken, Err(StoreError::Conflict(_))));
        assert!(matches!(pg.update(b, &details("aa")).await, Err(StoreError::Conflict(_))));

        let teams = TeamStore::list(&pg, a, list[0].member).await.unwrap();
        assert_eq!((teams.len(), &teams[0].details, teams[0].joined), (1, &first_team(), true));

        let logo = StoredImage { key: "k".into(), content_type: "image/png".into() };
        assert_eq!(pg.set_icon(a, Some(&logo)).await.unwrap(), None);
        assert_eq!(pg.icon(a, ann).await.unwrap(), Some(logo));
        assert_eq!(pg.icon(a, bob).await.unwrap(), None);
        assert_eq!(pg.files().await.unwrap(), ["k"]);

        pg.open_session("s", ann, "2100-01-01T00:00:00Z".parse().unwrap()).await.unwrap();
        pg.switch(ann, b).await.unwrap();
        assert_eq!(pg.session_user("s").await.unwrap().unwrap().current_workspace_id, Some(a), "not a member of b");

        assert_eq!(pg.delete(a).await.unwrap(), ["k"]);
        assert!(matches!(pg.delete(a).await, Err(StoreError::NotFound)));
        assert!(pg.of(ann).await.unwrap().is_empty());
    }
}
