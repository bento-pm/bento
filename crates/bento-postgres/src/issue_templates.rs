use async_trait::async_trait;
use bento_domain::ports::{IssueTemplateStore, Result, StoreError};
use bento_domain::{IssueTemplate, IssueTemplateId, LabelId, MemberId, NamedTemplate, TeamId, WorkspaceId};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::issues::{check_assignee, check_labels, priority, priority_of, sorted};
use crate::{Postgres, error, log};

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    team_id: Option<Uuid>,
    name: String,
    title: String,
    description: String,
    priority: i16,
    assignee_id: Option<Uuid>,
    criteria: Vec<String>,
    labels: Vec<Uuid>,
    default_for: Vec<Uuid>,
}

impl TryFrom<Row> for NamedTemplate {
    type Error = StoreError;

    fn try_from(row: Row) -> Result<Self> {
        Ok(Self {
            id: IssueTemplateId(row.id),
            team: row.team_id.map(TeamId),
            name: row.name,
            template: IssueTemplate {
                title: row.title,
                description: row.description,
                labels: row.labels.into_iter().map(LabelId).collect(),
                priority: priority_of(row.priority)?,
                assignee: row.assignee_id.map(MemberId),
                criteria: row.criteria,
            },
            default_for: row.default_for.into_iter().map(TeamId).collect(),
        })
    }
}

/// `Invalid`: `assignee` is not in the team, or the workspace; `labels` are not shared, nor of the team.
async fn check(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    team: Option<TeamId>,
    template: &IssueTemplate,
) -> Result<()> {
    check_labels(tx, workspace, team, &sorted(&template.labels)).await?;
    if let Some(team) = team {
        return check_assignee(tx, team, template.assignee).await;
    }
    let Some(assignee) = template.assignee else { return Ok(()) };
    let here: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND id = $2 AND deactivated_at IS NULL)",
    )
    .bind(workspace.0)
    .bind(assignee.0)
    .fetch_one(tx)
    .await
    .map_err(error)?;
    if here { Ok(()) } else { Err(StoreError::Invalid("assignee".into())) }
}

async fn set_labels(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    id: IssueTemplateId,
    labels: &[LabelId],
) -> Result<()> {
    sqlx::query("DELETE FROM issue_template_labels WHERE template_id = $1")
        .bind(id.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    let labels: Vec<Uuid> = sorted(labels).iter().map(|label| label.0).collect();
    sqlx::query(
        "INSERT INTO issue_template_labels (workspace_id, template_id, label_id) SELECT $1, $2, unnest($3::uuid[])",
    )
    .bind(workspace.0)
    .bind(id.0)
    .bind(&labels)
    .execute(tx)
    .await
    .map_err(error)?;
    Ok(())
}

#[async_trait]
impl IssueTemplateStore for Postgres {
    async fn issue_templates(&self, workspace: WorkspaceId, teams: &[TeamId]) -> Result<Vec<NamedTemplate>> {
        let teams: Vec<Uuid> = teams.iter().map(|team| team.0).collect();
        let mut tx = self.tenant(workspace).await?;
        // Two of its labels may have been put in one group since: an issue takes only one of them.
        sqlx::query_as::<_, Row>(
            "SELECT x.id, x.team_id, x.name, x.title, x.description, x.priority, x.criteria,
                    (SELECT m.id FROM workspace_members m
                     WHERE m.id = x.assignee_id AND m.deactivated_at IS NULL
                       AND (x.team_id IS NULL OR EXISTS (SELECT 1 FROM team_members j
                                                         WHERE j.team_id = x.team_id AND j.member_id = m.id))
                    ) AS assignee_id,
                    ARRAY(SELECT DISTINCT ON (COALESCE(l.group_id, l.id)) l.id
                          FROM issue_template_labels h JOIN labels l ON l.id = h.label_id WHERE h.template_id = x.id
                          ORDER BY COALESCE(l.group_id, l.id), l.id) AS labels,
                    ARRAY(SELECT t.id FROM teams t WHERE t.default_template_id = x.id AND t.id = ANY($2)
                          ORDER BY t.id) AS default_for
             FROM issue_templates x WHERE x.workspace_id = $1 AND (x.team_id IS NULL OR x.team_id = ANY($2))
             ORDER BY lower(x.name), x.id",
        )
        .bind(workspace.0)
        .bind(&teams)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?
        .into_iter()
        .map(NamedTemplate::try_from)
        .collect()
    }

    async fn create_issue_template(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: Option<TeamId>,
        name: &str,
        template: &IssueTemplate,
    ) -> Result<IssueTemplateId> {
        let mut tx = self.tenant(workspace).await?;
        check(&mut tx, workspace, team, template).await?;
        let id = IssueTemplateId::new();
        sqlx::query(
            "INSERT INTO issue_templates (id, workspace_id, team_id, name, title, description, priority, assignee_id,
                                          criteria)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(team.map(|team| team.0))
        .bind(name)
        .bind(&template.title)
        .bind(&template.description)
        .bind(priority(template.priority))
        .bind(template.assignee.map(|member| member.0))
        .bind(&template.criteria)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        set_labels(&mut tx, workspace, id, &template.labels).await?;
        let (subject, payload) = (("issue_template", id.0), json!({ "team": team, "name": name }));
        log::event(&mut tx, workspace, by, "issue_template.created", subject, &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(id)
    }

    async fn change_issue_template(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: IssueTemplateId,
        name: &str,
        template: &IssueTemplate,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let team: Option<Uuid> =
            sqlx::query_scalar("SELECT team_id FROM issue_templates WHERE workspace_id = $1 AND id = $2 FOR UPDATE")
                .bind(workspace.0)
                .bind(id.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        check(&mut tx, workspace, team.map(TeamId), template).await?;
        sqlx::query(
            "UPDATE issue_templates SET name = $2, title = $3, description = $4, priority = $5, assignee_id = $6,
                    criteria = $7
             WHERE id = $1",
        )
        .bind(id.0)
        .bind(name)
        .bind(&template.title)
        .bind(&template.description)
        .bind(priority(template.priority))
        .bind(template.assignee.map(|member| member.0))
        .bind(&template.criteria)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        set_labels(&mut tx, workspace, id, &template.labels).await?;
        let (subject, payload) = (("issue_template", id.0), json!({ "team": team, "name": name }));
        log::event(&mut tx, workspace, by, "issue_template.updated", subject, &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_issue_template(&self, workspace: WorkspaceId, by: MemberId, id: IssueTemplateId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let (team, name): (Option<Uuid>, String) =
            sqlx::query_as("DELETE FROM issue_templates WHERE workspace_id = $1 AND id = $2 RETURNING team_id, name")
                .bind(workspace.0)
                .bind(id.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
        let (subject, payload) = (("issue_template", id.0), json!({ "team": team, "name": name }));
        log::event(&mut tx, workspace, by, "issue_template.deleted", subject, &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn set_default_template(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        template: Option<IssueTemplateId>,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let set = sqlx::query(
            "UPDATE teams SET default_template_id = $3 WHERE workspace_id = $1 AND id = $2
               AND ($3::uuid IS NULL OR EXISTS (SELECT 1 FROM issue_templates x WHERE x.workspace_id = $1 AND x.id = $3
                                                AND (x.team_id IS NULL OR x.team_id = $2)))",
        )
        .bind(workspace.0)
        .bind(team.0)
        .bind(template.map(|template| template.0))
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        if set.rows_affected() == 0 {
            return Err(StoreError::Invalid("template".into()));
        }
        let payload = json!({ "template": template });
        log::event(&mut tx, workspace, by, "team.default_template_changed", ("team", team.0), &payload).await?;
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{
        EventStore, ExportStore, IssueStore, LabelStore, MemberStore, TeamStore, WorkspaceStore,
    };
    use bento_domain::{LabelDetails, LabelGroupId, Priority, TeamDetails, TeamKey};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::{first_workspace, other_tenant};
    use crate::teams::tests::{admin, new_member};

    struct Fixture {
        pg: Postgres,
        ws: WorkspaceId,
        root: MemberId,
        team: TeamId,
        ops: TeamId,
    }

    impl Fixture {
        async fn new(pool: PgPool) -> Self {
            let pg = Postgres(pool);
            let ws = first_workspace(&pg).await;
            let root = admin(&pg, ws).await;
            let team = TeamStore::list(&pg, ws, root).await.unwrap().remove(0).id;
            let ops =
                TeamDetails { key: TeamKey::try_from("OPS".to_owned()).unwrap(), name: "Ops".into(), private: false };
            let ops = TeamStore::create(&pg, ws, root, &ops).await.unwrap();
            Self { pg, ws, root, team, ops }
        }

        async fn create(&self, team: Option<TeamId>, template: &IssueTemplate) -> Result<IssueTemplateId> {
            self.pg.create_issue_template(self.ws, self.root, team, "Bug", template).await
        }

        async fn all(&self) -> Vec<NamedTemplate> {
            self.pg.issue_templates(self.ws, &[self.team, self.ops]).await.unwrap()
        }

        async fn get(&self, id: IssueTemplateId) -> NamedTemplate {
            self.all().await.into_iter().find(|saved| saved.id == id).unwrap()
        }

        async fn label(&self, name: &str, team: Option<TeamId>, group: Option<LabelGroupId>) -> LabelId {
            let details = LabelDetails { name: name.into(), color: "#eb5757".into(), group };
            self.pg.create_label(self.ws, self.root, team, &details).await.unwrap()
        }
    }

    fn template() -> IssueTemplate {
        IssueTemplate {
            title: "Bug: ".into(),
            description: "## Steps".into(),
            priority: Priority::High,
            criteria: vec!["It is fixed".into()],
            ..IssueTemplate::default()
        }
    }

    fn invalid<T>(result: Result<T>, what: &str) -> bool {
        matches!(result, Err(StoreError::Invalid(said)) if said == what)
    }

    #[sqlx::test]
    async fn a_template_is_created_changed_and_deleted(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let labels = vec![f.label("Crash", Some(f.team), None).await];
        let sent = IssueTemplate { labels, assignee: Some(f.root), ..template() };
        let id = f.create(Some(f.team), &sent).await.unwrap();
        let shared = f.create(None, &template()).await.unwrap();
        let saved = f.get(id).await;
        assert_eq!((saved.team, saved.name.as_str(), &saved.template), (Some(f.team), "Bug", &sent));
        assert_eq!(f.get(shared).await.team, None);
        let ids = |list: Vec<NamedTemplate>| list.into_iter().map(|saved| saved.id).collect::<Vec<_>>();
        assert_eq!(ids(f.pg.issue_templates(f.ws, &[f.ops]).await.unwrap()), [shared], "not those of another team");

        let less = IssueTemplate { title: "Crash".into(), ..IssueTemplate::default() };
        f.pg.change_issue_template(f.ws, f.root, id, "Crash", &less).await.unwrap();
        let saved = f.get(id).await;
        assert_eq!((saved.name.as_str(), saved.template), ("Crash", less.clone()));

        f.pg.delete_issue_template(f.ws, f.root, id).await.unwrap();
        assert_eq!(ids(f.all().await), [shared]);
        let gone = f.pg.change_issue_template(f.ws, f.root, id, "Crash", &less).await;
        assert!(matches!(gone, Err(StoreError::NotFound)));
        assert!(matches!(f.pg.delete_issue_template(f.ws, f.root, id).await, Err(StoreError::NotFound)));
        let names: Vec<String> = f.pg.about(f.ws, id.0, None, 10).await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["issue_template.created", "issue_template.updated", "issue_template.deleted"]);
    }

    #[sqlx::test]
    async fn a_template_holds_what_its_team_may_use_and_a_shared_one_what_all_may(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let (ours, shared) = (f.label("Crash", Some(f.team), None).await, f.label("Shared", None, None).await);
        let outsider = new_member(&f.pg, f.ws, "out@b.c").await;
        f.pg.leave(f.ws, f.root, f.team, outsider).await.unwrap();
        let labels = |labels: &[LabelId]| IssueTemplate { labels: labels.to_vec(), ..template() };
        let assigned = |to: MemberId| IssueTemplate { assignee: Some(to), ..template() };

        f.create(Some(f.team), &labels(&[ours, shared])).await.unwrap();
        let id = f.create(None, &labels(&[shared])).await.unwrap();
        for team in [None, Some(f.ops)] {
            assert!(invalid(f.create(team, &labels(&[ours])).await, "labels"), "{team:?}");
        }
        assert!(invalid(f.create(None, &labels(&[LabelId::new()])).await, "labels"));
        let kind = f.pg.create_group(f.ws, f.root, None, "Kind").await.unwrap();
        let two = [f.label("Bug", None, Some(kind)).await, f.label("Feature", None, Some(kind)).await];
        assert!(invalid(f.create(None, &labels(&two)).await, "labels"), "two of a group");

        assert!(invalid(f.create(Some(f.team), &assigned(outsider)).await, "assignee"));
        assert!(invalid(f.create(None, &assigned(MemberId::new())).await, "assignee"));
        let (other, _, _, stranger) = other_tenant(&f.pg.0).await;
        assert!(invalid(f.create(None, &assigned(MemberId(stranger))).await, "assignee"), "of another workspace");
        f.create(None, &assigned(outsider)).await.unwrap();
        assert!(invalid(f.pg.change_issue_template(f.ws, f.root, id, "Bug", &labels(&[ours])).await, "labels"));
        assert_eq!(f.get(id).await.template, labels(&[shared]), "a refused change changes nothing");

        // Another workspace neither sees nor touches them.
        let other = WorkspaceId(other);
        assert!(f.pg.issue_templates(other, &[f.team]).await.unwrap().is_empty());
        let stranger = MemberId(stranger);
        assert!(matches!(f.pg.delete_issue_template(other, stranger, id).await, Err(StoreError::NotFound)));
    }

    #[sqlx::test]
    async fn what_is_gone_leaves_the_template_working(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let bob = new_member(&f.pg, f.ws, "bob@b.c").await;
        f.pg.join(f.ws, f.root, f.team, bob).await.unwrap();
        let [one, two, three] =
            [f.label("One", None, None).await, f.label("Two", None, None).await, f.label("Three", None, None).await];
        let mut labels = vec![one, two, three];
        labels.sort_by_key(|label| label.0);
        let sent = IssueTemplate { labels, assignee: Some(bob), ..template() };
        let id = f.create(Some(f.team), &sent).await.unwrap();
        let shared = f.create(None, &sent).await.unwrap();
        assert_eq!(f.get(id).await.template, sent);

        f.pg.delete_label(f.ws, f.root, one).await.unwrap();
        let left = f.get(id).await.template.labels;
        assert!(left.len() == 2 && !left.contains(&one), "{left:?}");
        // Put in one group since: an issue takes only one of the two.
        let kind = f.pg.create_group(f.ws, f.root, None, "Kind").await.unwrap();
        for (label, name) in [(two, "Two"), (three, "Three")] {
            let details = LabelDetails { name: name.into(), color: "#eb5757".into(), group: Some(kind) };
            f.pg.change_label(f.ws, f.root, label, &details).await.unwrap();
        }
        assert_eq!(f.get(id).await.template.labels.len(), 1);

        // Out of the team, then of the workspace.
        f.pg.leave(f.ws, f.root, f.team, bob).await.unwrap();
        assert_eq!(f.get(id).await.template.assignee, None);
        assert_eq!(f.get(shared).await.template.assignee, Some(bob));
        MemberStore::remove(&f.pg, f.ws, f.root, bob).await.unwrap();
        let template = f.get(shared).await.template;
        assert_eq!(template.assignee, None);

        // What is read can be saved as it is, and makes an issue.
        f.pg.change_issue_template(f.ws, f.root, shared, "Bug", &template).await.unwrap();
        let new = bento_domain::NewIssue {
            title: template.title,
            labels: template.labels,
            criteria: template.criteria,
            ..bento_domain::NewIssue::default()
        };
        IssueStore::create(&f.pg, f.ws, f.root, f.team, &new).await.unwrap();
    }

    #[sqlx::test]
    async fn a_team_starts_from_its_own_or_a_shared_template(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let (own, shared) =
            (f.create(Some(f.team), &template()).await.unwrap(), f.create(None, &template()).await.unwrap());
        let set = async |team, id| f.pg.set_default_template(f.ws, f.root, team, id).await;
        assert!(invalid(set(f.ops, Some(own)).await, "template"), "of another team");
        assert!(invalid(set(f.ops, Some(IssueTemplateId::new())).await, "template"));
        set(f.team, Some(own)).await.unwrap();
        set(f.ops, Some(shared)).await.unwrap();
        assert_eq!((f.get(own).await.default_for, f.get(shared).await.default_for), (vec![f.team], vec![f.ops]));
        let seen = f.pg.issue_templates(f.ws, &[f.team]).await.unwrap();
        assert!(seen.iter().all(|saved| !saved.default_for.contains(&f.ops)), "a team they do not see is not named");
        set(f.ops, None).await.unwrap();
        assert!(f.get(shared).await.default_for.is_empty());

        set(f.team, Some(shared)).await.unwrap();
        let teams = f.pg.dump(f.ws, "teams").await.unwrap().to_string();
        assert!(teams.contains(&format!(r#""default_template":"{shared}""#)), "{teams}");
        let saved = f.pg.dump(f.ws, "issue_templates").await.unwrap();
        assert_eq!((saved.as_array().unwrap().len(), &saved[0]["priority"]), (2, &json!("high")));
        assert_eq!((&saved[0]["team"], &saved[1]["team"]), (&json!(f.team), &json!(null)));

        // Deleted: the team stays, and starts from nothing.
        f.pg.delete_issue_template(f.ws, f.root, shared).await.unwrap();
        assert_eq!(TeamStore::list(&f.pg, f.ws, f.root).await.unwrap().len(), 2);
        assert!(f.all().await.iter().all(|saved| saved.default_for.is_empty()));

        set(f.team, Some(own)).await.unwrap();
        let label = f.label("Crash", None, None).await;
        f.create(None, &IssueTemplate { labels: vec![label], assignee: Some(f.root), ..template() }).await.unwrap();
        WorkspaceStore::delete(&f.pg, f.ws).await.unwrap();
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM issue_templates").fetch_one(&f.pg.0).await.unwrap();
        assert_eq!(left, 0, "deleted with the workspace");
    }
}
