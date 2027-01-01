//! The states of a team, as its people edit them (ADR-0051).

use bento_domain::ports::{Result, StoreError};
use bento_domain::{
    ChangeOp, MemberId, NewState, StateCategory, StateChange, StateRole, TeamId, WorkflowState, WorkflowStateId,
    WorkspaceId,
};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{error, issues, log, views};

type StateRow = (Uuid, String, String, String, Option<String>);

fn state((id, name, category, color, role): StateRow) -> Result<WorkflowState> {
    let category = StateCategory::parse(&category)
        .ok_or_else(|| StoreError::backend(format!("unknown state category {category}")))?;
    let role = role
        .map(|role| StateRole::parse(&role).ok_or_else(|| StoreError::backend(format!("unknown state role {role}"))))
        .transpose()?;
    Ok(WorkflowState { id: WorkflowStateId(id), name, category, color, role })
}

/// In order.
pub(crate) async fn read(tx: &mut PgConnection, workspace: WorkspaceId, team: TeamId) -> Result<Vec<WorkflowState>> {
    let rows: Vec<StateRow> = sqlx::query_as(
        "SELECT id, name, category, color, role FROM workflow_states
         WHERE workspace_id = $1 AND team_id = $2 ORDER BY position, id",
    )
    .bind(workspace.0)
    .bind(team.0)
    .fetch_all(tx)
    .await
    .map_err(error)?;
    rows.into_iter().map(state).collect()
}

/// The states, which no one else changes until the end of the transaction, nor adds an issue to.
async fn held(tx: &mut PgConnection, workspace: WorkspaceId, team: TeamId) -> Result<Vec<WorkflowState>> {
    sqlx::query("SELECT 1 FROM teams WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE")
        .bind(workspace.0)
        .bind(team.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    read(tx, workspace, team).await
}

/// Writes this order, category by category: whoever reads by position finds the states of a category together.
async fn arrange(tx: &mut PgConnection, states: &mut [WorkflowState]) -> Result<()> {
    states.sort_by_key(|state| state.category);
    let ids: Vec<Uuid> = states.iter().map(|state| state.id.0).collect();
    sqlx::query(
        "UPDATE workflow_states s SET position = x.place - 1
         FROM unnest($1::uuid[]) WITH ORDINALITY AS x(id, place) WHERE s.id = x.id AND s.position <> x.place - 1",
    )
    .bind(ids)
    .execute(tx)
    .await
    .map_err(error)?;
    Ok(())
}

/// Gives `state` what Bento does with `role`, in place of the one that had it.
async fn give(tx: &mut PgConnection, team: TeamId, state: WorkflowStateId, role: StateRole) -> Result<()> {
    // Two statements: one alone could give it before it takes it, which the unique constraint refuses.
    for update in [
        "UPDATE workflow_states SET role = NULL WHERE team_id = $1 AND id <> $2 AND role = $3",
        "UPDATE workflow_states SET role = $3 WHERE team_id = $1 AND id = $2",
    ] {
        sqlx::query(update).bind(team.0).bind(state.0).bind(role.as_str()).execute(&mut *tx).await.map_err(error)?;
    }
    Ok(())
}

fn fields(state: &WorkflowState, place: usize) -> Value {
    json!({
        "name": state.name, "category": state.category.as_str(), "color": state.color,
        "role": state.role.map(StateRole::as_str), "place": place,
    })
}

/// Its place among those of its category.
fn place_of(states: &[WorkflowState], of: &WorkflowState) -> usize {
    states.iter().filter(|state| state.category == of.category).position(|state| state.id == of.id).unwrap_or(0)
}

pub(crate) async fn add(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    team: TeamId,
    new: &NewState,
) -> Result<()> {
    let mut states = held(tx, workspace, team).await?;
    let NewState { name, category, color } = new.clone();
    let new = WorkflowState { id: WorkflowStateId::new(), name, category, color, role: None };
    sqlx::query(
        "INSERT INTO workflow_states (id, workspace_id, team_id, name, category, color, position)
         VALUES ($1, $2, $3, $4, $5, $6, -1)",
    )
    .bind(new.id.0)
    .bind(workspace.0)
    .bind(team.0)
    .bind(&new.name)
    .bind(new.category.as_str())
    .bind(&new.color)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    states.push(new.clone());
    arrange(tx, &mut states).await?;
    let event = json!({ "team": team, "after": fields(&new, place_of(&states, &new)) });
    log::event(tx, workspace, by, "workflow_state.created", ("workflow_state", new.id.0), &event).await?;
    log::change(tx, workspace, ("workflow_state", new.id.0), ChangeOp::Upsert, &json!({ "team": team })).await
}

pub(crate) async fn change(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    (team, id): (TeamId, WorkflowStateId),
    change: &StateChange,
) -> Result<()> {
    let mut states = held(tx, workspace, team).await?;
    let old = states.iter().find(|state| state.id == id).cloned().ok_or(StoreError::NotFound)?;
    if change.role.is_some_and(|role| role.category() != old.category) {
        return Err(StoreError::Invalid("role".into()));
    }
    let new = WorkflowState {
        name: change.name.clone().unwrap_or_else(|| old.name.clone()),
        color: change.color.clone().unwrap_or_else(|| old.color.clone()),
        role: change.role.or(old.role),
        ..old.clone()
    };
    let was = place_of(&states, &old);
    let last = states.iter().filter(|state| state.category == old.category).count().saturating_sub(1);
    let place = change.place.map_or(was, |place| usize::try_from(place).unwrap_or(last).min(last));
    if (&new, place) == (&old, was) {
        return Ok(());
    }
    sqlx::query("UPDATE workflow_states SET name = $2, color = $3 WHERE id = $1")
        .bind(id.0)
        .bind(&new.name)
        .bind(&new.color)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    if let Some(role) = new.role.filter(|_| new.role != old.role) {
        give(tx, team, id, role).await?;
    }
    if place != was {
        states.retain(|state| state.id != id);
        let before = states.iter().filter(|state| state.category < old.category).count();
        states.insert(before.saturating_add(place).min(states.len()), new.clone());
        arrange(tx, &mut states).await?;
    }
    if new.name != old.name {
        views::follow_state(tx, workspace, by, team, (&old, &new)).await?;
    }
    let event = json!({ "team": team, "before": fields(&old, was), "after": fields(&new, place) });
    log::event(tx, workspace, by, "workflow_state.updated", ("workflow_state", id.0), &event).await?;
    log::change(tx, workspace, ("workflow_state", id.0), ChangeOp::Upsert, &json!({ "team": team })).await
}

pub(crate) async fn delete(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    team: TeamId,
    (id, to): (WorkflowStateId, WorkflowStateId),
) -> Result<()> {
    let states = held(tx, workspace, team).await?;
    let old = states.iter().find(|state| state.id == id).ok_or(StoreError::NotFound)?;
    let to = states.iter().find(|state| state.id == to && to != id).ok_or(StoreError::Invalid("to".into()))?;
    let left: Vec<_> = states.iter().filter(|state| state.category == old.category && state.id != id).collect();
    // The one that takes its issues, or else the one that had the role before teams could choose.
    let fallback = if old.role == Some(StateRole::Review) { left.last() } else { left.first() };
    let fallback = fallback.ok_or(StoreError::Invalid("last".into()))?;
    let heir = if to.category == old.category { to } else { fallback };

    // Waits for those who move an issue to it: theirs is moved on with the others.
    sqlx::query("SELECT 1 FROM workflow_states WHERE id = $1 FOR UPDATE")
        .bind(id.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    let moved = move_issues(tx, workspace, by, (id, to)).await?;
    views::follow_state(tx, workspace, by, team, (old, to)).await?;
    sqlx::query("DELETE FROM workflow_states WHERE id = $1").bind(id.0).execute(&mut *tx).await.map_err(error)?;
    if let Some(role) = old.role {
        give(tx, team, heir.id, role).await?;
    }
    // Its category stays there: charts read it, for as long as they read the events of the issues it had.
    let event = json!({
        "team": team, "name": old.name, "category": old.category.as_str(), "to": to.id, "issues": moved,
    });
    log::event(tx, workspace, by, "workflow_state.deleted", ("workflow_state", id.0), &event).await?;
    let change = json!({ "team": team, "moved": moved > 0 });
    log::change(tx, workspace, ("workflow_state", id.0), ChangeOp::Delete, &change).await
}

/// Every issue of a state goes to another, those of the trash too, which may come back. Each says so in its activity.
/// No one is told in their inbox, and the changes do not name them: `delete` has the clients read the issues again.
async fn move_issues(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    (from, to): (WorkflowStateId, &WorkflowState),
) -> Result<usize> {
    // The dates as `issues::change` sets them.
    let moved: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE issues SET state_id = $3, updated_at = clock_timestamp(),
             started_at = CASE WHEN $4 IN ('started', 'completed') THEN coalesce(started_at, now())
                               WHEN $4 = 'canceled' THEN started_at END,
             completed_at = CASE WHEN $4 = 'completed' THEN coalesce(completed_at, now()) END,
             canceled_at = CASE WHEN $4 = 'canceled' THEN coalesce(canceled_at, now()) END
         WHERE workspace_id = $1 AND state_id = $2 RETURNING id",
    )
    .bind(workspace.0)
    .bind(from.0)
    .bind(to.id.0)
    .bind(to.category.as_str())
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    issues::reckon_sla(tx, &moved).await?;
    let event = json!({ "before": { "state": from }, "after": { "state": to.id } });
    // shortcut: one query by issue, about a second for 5,000; in one statement once teams have more in a state.
    for issue in &moved {
        log::event(tx, workspace, by, "issue.updated", ("issue", *issue), &event).await?;
    }
    Ok(moved.len())
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{EventStore, IssueStore, LinkStore, SavedViewStore, TeamStore};
    use bento_domain::{Event, IssueId, IssueRef, NewIssue, SavedViewDetails};
    use sqlx::PgPool;

    use super::*;
    use crate::Postgres;
    use crate::schema_tests::{first_workspace, other_tenant};
    use crate::teams::tests::admin;

    struct Fixture {
        pg: Postgres,
        ws: WorkspaceId,
        root: MemberId,
        team: TeamId,
    }

    impl Fixture {
        async fn new(pool: PgPool) -> Self {
            let pg = Postgres(pool);
            let ws = first_workspace(&pg).await;
            let root = admin(&pg, ws).await;
            let team = TeamStore::list(&pg, ws, root).await.unwrap().remove(0).id;
            Self { pg, ws, root, team }
        }

        async fn names(&self) -> Vec<String> {
            self.pg.states(self.ws, self.team).await.unwrap().into_iter().map(|s| s.name).collect()
        }

        async fn named(&self, name: &str) -> WorkflowState {
            let states = self.pg.states(self.ws, self.team).await.unwrap();
            states.into_iter().find(|s| s.name == name).unwrap()
        }

        async fn with(&self, role: StateRole) -> Vec<String> {
            let states = self.pg.states(self.ws, self.team).await.unwrap();
            states.into_iter().filter(|s| s.role == Some(role)).map(|s| s.name).collect()
        }

        async fn add(&self, name: &str, category: StateCategory) -> Result<()> {
            let new = NewState { name: name.into(), category, color: "#26b5ce".into() };
            self.pg.add_state(self.ws, self.root, self.team, &new).await
        }

        async fn change(&self, name: &str, change: StateChange) -> Result<()> {
            self.pg.change_state(self.ws, self.root, self.team, self.named(name).await.id, &change).await
        }

        async fn delete(&self, name: &str, to: &str) -> Result<()> {
            let [id, to] = [self.named(name).await.id, self.named(to).await.id];
            self.pg.delete_state(self.ws, self.root, self.team, id, to).await
        }

        async fn issue(&self, state: &str) -> IssueId {
            let new = NewIssue { title: "T".into(), state: Some(self.named(state).await.id), ..NewIssue::default() };
            IssueStore::create(&self.pg, self.ws, self.root, self.team, &new).await.unwrap()
        }

        async fn state_of(&self, issue: IssueId) -> WorkflowStateId {
            self.pg.read(self.ws, &IssueRef::Id(issue)).await.unwrap().0.state
        }

        async fn events(&self, of: Uuid) -> Vec<Event> {
            self.pg.about(self.ws, of, None, 100).await.unwrap()
        }
    }

    fn place(place: u32) -> StateChange {
        StateChange { place: Some(place), ..StateChange::default() }
    }

    fn name(name: &str) -> StateChange {
        StateChange { name: Some(name.into()), ..StateChange::default() }
    }

    #[sqlx::test]
    async fn a_team_adds_renames_recolors_and_orders_its_states(pool: PgPool) {
        let f = Fixture::new(pool).await;
        f.add("QA", StateCategory::Started).await.unwrap();
        f.add("Icebox", StateCategory::Backlog).await.unwrap();
        let all = ["Backlog", "Icebox", "Todo", "In Progress", "In Review", "QA", "Done", "Canceled"];
        assert_eq!(f.names().await, all, "last of its category");
        for taken in ["QA", "qa", "done"] {
            let again = f.add(taken, StateCategory::Started).await;
            assert!(matches!(again, Err(StoreError::Conflict(_))), "{taken}: {again:?}");
        }

        f.change("QA", place(0)).await.unwrap();
        f.change("Backlog", place(99)).await.unwrap();
        let all = ["Icebox", "Backlog", "Todo", "QA", "In Progress", "In Review", "Done", "Canceled"];
        assert_eq!(f.names().await, all, "within its category, past the end is last");
        let positions: Vec<i32> =
            sqlx::query_scalar("SELECT position FROM workflow_states WHERE team_id = $1 ORDER BY position")
                .bind(f.team.0)
                .fetch_all(&f.pg.0)
                .await
                .unwrap();
        assert_eq!(positions, (0..8).collect::<Vec<i32>>());

        let both = StateChange { color: Some("#eb5757".into()), ..name("Testing") };
        f.change("QA", both).await.unwrap();
        let testing = f.named("Testing").await;
        assert_eq!((testing.color.as_str(), testing.category), ("#eb5757", StateCategory::Started));
        f.change("Testing", name("testing")).await.unwrap();
        assert!(matches!(f.change("testing", name("TODO")).await, Err(StoreError::Conflict(_))));
        let said = f.events(testing.id.0).await;
        f.change("testing", name("testing")).await.unwrap();
        assert_eq!(f.events(testing.id.0).await.len(), said.len(), "nothing changed, nothing to tell");
        let said: Vec<_> = said.iter().map(|e| (e.name.as_str(), e.actor)).collect();
        let (made, changed) = (("workflow_state.created", Some(f.root)), ("workflow_state.updated", Some(f.root)));
        assert_eq!(said, [made, changed, changed, changed]);
    }

    #[sqlx::test]
    async fn a_category_keeps_a_state_and_a_team_its_own(pool: PgPool) {
        let f = Fixture::new(pool).await;
        for only in ["Backlog", "Todo", "Done", "Canceled"] {
            let refused = f.delete(only, "In Progress").await;
            assert!(matches!(&refused, Err(StoreError::Invalid(what)) if what == "last"), "{only}: {refused:?}");
        }
        f.delete("In Review", "In Progress").await.unwrap();
        assert!(matches!(f.delete("In Progress", "Done").await, Err(StoreError::Invalid(what)) if what == "last"));
        assert!(matches!(f.delete("Done", "Done").await, Err(StoreError::Invalid(what)) if what == "to"));

        let (ws, team, state, member) = other_tenant(&f.pg.0).await;
        let theirs = WorkflowStateId(state);
        let todo = f.named("Todo").await.id;
        let change = f.pg.change_state(f.ws, f.root, f.team, theirs, &name("Mine")).await;
        assert!(matches!(change, Err(StoreError::NotFound)));
        let change = f.pg.change_state(f.ws, f.root, TeamId(team), theirs, &name("Mine")).await;
        assert!(matches!(change, Err(StoreError::NotFound)), "nor by its own team, from this workspace");
        let delete = f.pg.delete_state(f.ws, f.root, f.team, todo, theirs).await;
        assert!(matches!(delete, Err(StoreError::Invalid(what)) if what == "to"));
        assert_eq!(f.pg.states(WorkspaceId(ws), TeamId(team)).await.unwrap()[0].name, "Todo");
        let by = MemberId(member);
        f.pg.change_state(WorkspaceId(ws), by, TeamId(team), theirs, &name("Ready")).await.unwrap();
        assert_eq!(f.named("Todo").await.id, todo);
    }

    #[sqlx::test]
    async fn a_deleted_state_hands_over_its_issues(pool: PgPool) {
        let f = Fixture::new(pool).await;
        f.add("QA", StateCategory::Started).await.unwrap();
        let [one, trashed, other] = [f.issue("QA").await, f.issue("QA").await, f.issue("Todo").await];
        IssueStore::trash(&f.pg, f.ws, f.root, trashed).await.unwrap();
        let (qa, done) = (f.named("QA").await.id, f.named("Done").await.id);
        f.delete("QA", "Done").await.unwrap();

        assert_eq!([f.state_of(one).await, f.state_of(trashed).await], [done; 2], "the trash too");
        assert_eq!(f.state_of(other).await, f.named("Todo").await.id);
        let (read, _) = f.pg.read(f.ws, &IssueRef::Id(one)).await.unwrap();
        assert!(read.started_at.is_some() && read.completed_at.is_some(), "as when it is moved by hand");
        let last = f.events(one.0).await.into_iter().max_by_key(|e| e.id.0).unwrap();
        assert_eq!((last.name.as_str(), last.actor), ("issue.updated", Some(f.root)));
        assert_eq!(last.payload, json!({ "before": { "state": qa }, "after": { "state": done } }));
        let gone = f.events(qa.0).await.into_iter().max_by_key(|e| e.id.0).unwrap();
        assert_eq!((gone.name.as_str(), &gone.payload["issues"]), ("workflow_state.deleted", &json!(2)));

        // The charts of the team know what it meant.
        let states = f.pg.states(f.ws, f.team).await.unwrap();
        assert!(!states.iter().any(|s| s.id == qa));
        let told = f.pg.issue_history(f.ws, bento_domain::Within::Team(f.team), None).await.unwrap();
        assert!(told.iter().any(|e| e.name == "workflow_state.deleted" && e.payload["category"] == "started"));
    }

    /// Someone moves an issue to a state while another deletes it: the issue never points nowhere.
    #[sqlx::test]
    async fn an_issue_on_its_way_to_a_deleted_state_is_moved_on(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let issue = f.issue("Todo").await;
        let review = f.named("In Review").await.id;
        let mut tx = f.pg.0.begin().await.unwrap();
        sqlx::query("UPDATE issues SET state_id = $2 WHERE id = $1")
            .bind(issue.0)
            .bind(review.0)
            .execute(&mut *tx)
            .await
            .unwrap();
        let commit = async {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            tx.commit().await.unwrap();
        };
        let (deleted, ()) = tokio::join!(f.delete("In Review", "In Progress"), commit);
        deleted.unwrap();
        assert_eq!(f.state_of(issue).await, f.named("In Progress").await.id);
    }

    #[sqlx::test]
    async fn roles_stay_through_a_reorder_and_pass_on(pool: PgPool) {
        let f = Fixture::new(pool).await;
        f.add("QA", StateCategory::Started).await.unwrap();
        f.add("Shipped", StateCategory::Completed).await.unwrap();
        f.change("In Review", place(0)).await.unwrap();
        f.change("Shipped", place(0)).await.unwrap();
        assert_eq!(f.with(StateRole::Review).await, ["In Review"], "not the last any more");
        assert_eq!(f.with(StateRole::Done).await, ["Done"], "not the first any more");

        let review = StateChange { role: Some(StateRole::Review), ..StateChange::default() };
        assert!(matches!(f.change("Shipped", review.clone()).await, Err(StoreError::Invalid(what)) if what == "role"));
        f.change("QA", review.clone()).await.unwrap();
        assert_eq!(f.with(StateRole::Review).await, ["QA"], "one at a time");

        f.delete("QA", "Done").await.unwrap();
        assert_eq!(f.with(StateRole::Review).await, ["In Progress"], "the last started left: the issues left");
        f.change("In Review", review).await.unwrap();
        f.delete("In Review", "In Progress").await.unwrap();
        assert_eq!(f.with(StateRole::Review).await, ["In Progress"], "with its issues");
        f.delete("Done", "Shipped").await.unwrap();
        assert_eq!(f.with(StateRole::Done).await, ["Shipped"]);
    }

    #[sqlx::test]
    async fn saved_views_follow_a_renamed_and_a_deleted_state(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let key = bento_domain::TeamKey::try_from("OPS".to_owned()).unwrap();
        let ops = bento_domain::TeamDetails { key, name: "Ops".into(), private: false };
        let ops = TeamStore::create(&f.pg, f.ws, f.root, &ops).await.unwrap();
        let state = |category: &str, name: &str| json!({ "category": category, "name": name });
        // `In Review` is also a text to find, which stays, and a state of another category, which is not it.
        let filter = json!({
            "states": [state("started", "In Progress"), state("started", "In Review"), state("unstarted", "In Review")],
            "text": "In Review",
        });
        let view = async |team| {
            let details = SavedViewDetails { name: "V".into(), shared: false, filter: filter.clone() };
            f.pg.create_view(f.ws, f.root, team, &details).await.unwrap()
        };
        let [ours, theirs] = [view(f.team).await, view(ops).await];
        let read = async |view| f.pg.view(f.ws, view).await.unwrap().details.filter;

        f.change("In Review", name("Checking")).await.unwrap();
        let renamed = read(ours).await;
        assert_eq!(renamed["states"][1], state("started", "Checking"));
        assert_eq!((&renamed["states"][2], &renamed["text"]), (&filter["states"][2], &filter["text"]));
        assert_eq!(read(theirs).await, filter, "another team's states");
        f.delete("Checking", "In Progress").await.unwrap();
        assert_eq!(
            read(ours).await["states"],
            json!([state("started", "In Progress"), state("unstarted", "In Review")]),
            "once"
        );
    }

    /// Wherever a filter says it, as in groups within groups.
    #[test]
    fn a_state_is_replaced_at_any_depth() {
        let (old, new) = (json!({ "name": "A" }), json!({ "name": "B" }));
        let mut filter = json!({ "all": [{ "any": [old, { "not": old }] }, { "text": "A" }] });
        assert!(views::replace(&mut filter, &old, &new));
        assert_eq!(filter, json!({ "all": [{ "any": [new, { "not": new }] }, { "text": "A" }] }));
        assert!(!views::replace(&mut filter, &old, &new));
    }

    /// Runs the migration again on teams from before the roles, one of them without the states it looks for.
    #[sqlx::test]
    async fn older_teams_keep_where_their_issues_went(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let (ws, team, ..) = other_tenant(&f.pg.0).await;
        f.add("QA", StateCategory::Started).await.unwrap();
        f.add("Shipped", StateCategory::Completed).await.unwrap();
        sqlx::raw_sql("DROP INDEX workflow_states_team_id_lower_name; ALTER TABLE workflow_states DROP COLUMN role;")
            .execute(&f.pg.0)
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("../migrations/0064_state_roles.sql")).execute(&f.pg.0).await.unwrap();
        // The connections prepared their statements for the column that is gone.
        let pg = Postgres(PgPool::connect_with((*f.pg.0.connect_options()).clone()).await.unwrap());
        let f = Fixture { pg, ..f };
        assert_eq!(f.with(StateRole::Review).await, ["QA"], "the last started");
        assert_eq!(f.with(StateRole::Done).await, ["Done"], "the first completed");
        assert_eq!(f.pg.states(WorkspaceId(ws), TeamId(team)).await.unwrap()[0].role, None);
    }

    /// Agents and merges find their states by what they are for, wherever they are in the order.
    #[sqlx::test]
    async fn an_agent_still_finds_the_review_state_after_a_reorder(pool: PgPool) {
        use bento_domain::ports::{AgentSessionStore, AgentStore, ReviewStore};
        use bento_domain::{
            AgentDetails, ExternalLink, LaunchMode, LinkState, NewAgent, NewApiKey, NewReview, RunnerSign, SessionEnd,
            SessionStatus, Usage, Verdict,
        };
        const URL: &str = "https://github.com/o/r/pull/1";
        let f = Fixture::new(pool).await;
        f.add("QA", StateCategory::Started).await.unwrap();
        f.change("In Review", place(0)).await.unwrap();
        assert_eq!(f.names().await[2..5], ["In Review", "In Progress", "QA"]);
        let details = AgentDetails {
            name: "Coder".into(),
            mode: LaunchMode::Headless,
            settings: Default::default(),
            on_owner_leave: Default::default(),
        };
        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "h".into(), expires_at: None };
        let agent = f.pg.add_agent(f.ws, f.root, &NewAgent { details, key }).await.unwrap();
        let issue = f.issue("Todo").await;
        let session = f.pg.launch(f.ws, f.root, issue, agent, &[]).await.unwrap();
        let runner = RunnerSign { name: "r".into(), labels: vec![], person: false };
        let (_, token) = f.pg.claim(f.ws, agent, &runner, Some(session), 60).await.unwrap().unwrap();
        let end = SessionEnd {
            status: SessionStatus::Succeeded,
            summary: None,
            branch: None,
            pull_request: Some(URL.into()),
            usage: Usage::default(),
            decisions: vec![],
        };
        f.pg.finish(f.ws, agent, session, token, &end).await.unwrap();
        assert_eq!(f.state_of(issue).await, f.named("In Review").await.id, "not the last started");

        let mut link: ExternalLink = LinkStore::list(&f.pg, f.ws, issue).await.unwrap().remove(0);
        (link.head, link.state) = (Some("aaa".into()), Some(LinkState::Open));
        f.pg.upsert(f.ws, f.root, &link, (None, None)).await.unwrap();
        let review = NewReview {
            issue,
            url: URL.into(),
            head: "aaa".into(),
            verdict: Verdict::ChangesRequested,
            text: "Almost.".into(),
            notes: vec![],
            via: None,
        };
        f.pg.review(f.ws, f.root, &review).await.unwrap();
        assert_eq!(f.state_of(issue).await, f.named("In Progress").await.id, "back to work, not to the first started");
    }
}
