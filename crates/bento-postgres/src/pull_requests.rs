//! Issues that move along with their merge requests, as their team chose (#406, ADR-0054).

use bento_domain::ports::Result;
use bento_domain::{
    ExternalLink, IssueChange, IssueId, LinkKind, LinkState, MemberId, MovedBy, PullRequestStates, TeamId,
    WorkflowStateId, WorkspaceId,
};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{error, issues, log};

#[derive(sqlx::FromRow)]
struct Row {
    pr_draft_state: Option<Uuid>,
    pr_open_state: Option<Uuid>,
    pr_merged_state: Option<Uuid>,
    pr_merged_completes: bool,
}

impl From<Row> for PullRequestStates {
    fn from(row: Row) -> Self {
        Self {
            draft: row.pr_draft_state.map(WorkflowStateId),
            open: row.pr_open_state.map(WorkflowStateId),
            merged: row.pr_merged_state.map(WorkflowStateId),
            merged_completes: row.pr_merged_completes,
        }
    }
}

pub(crate) async fn states(tx: &mut PgConnection, workspace: WorkspaceId, team: TeamId) -> Result<PullRequestStates> {
    let row: Row = sqlx::query_as(
        "SELECT pr_draft_state, pr_open_state, pr_merged_state, pr_merged_completes FROM teams
         WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL",
    )
    .bind(workspace.0)
    .bind(team.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    Ok(row.into())
}

pub(crate) async fn set_states(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    team: TeamId,
    states: &PullRequestStates,
) -> Result<()> {
    sqlx::query(
        "UPDATE teams SET pr_draft_state = $3, pr_open_state = $4, pr_merged_state = $5, pr_merged_completes = $6
         WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL RETURNING id",
    )
    .bind(workspace.0)
    .bind(team.0)
    .bind(states.draft.map(|state| state.0))
    .bind(states.open.map(|state| state.0))
    .bind(states.merged.map(|state| state.0))
    .bind(states.merged_completes)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    let payload = json!({
        "draft": states.draft, "open": states.open, "merged": states.merged,
        "merged_completes": states.merged_completes,
    });
    log::event(tx, workspace, by, "team.pull_requests_changed", ("team", team.0), &payload).await
}

/// Moves the issue of a merge request that was just written, in the caller's transaction, which holds the issue.
/// `closes`: it says that it closes the issue.
pub(crate) async fn follow(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    (before, now): (Option<&ExternalLink>, &ExternalLink),
    closes: bool,
) -> Result<()> {
    let Some(state) = now.state.filter(|_| now.kind == LinkKind::MergeRequest) else { return Ok(()) };
    let team: Uuid = sqlx::query_scalar("SELECT team_id FROM issues WHERE id = $1")
        .bind(now.issue.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    let chosen = states(tx, workspace, TeamId(team)).await?;
    if state == LinkState::Merged && closes && chosen.merged_completes {
        // As often as it is told, for its text may say so only later.
        let done: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM workflow_states WHERE team_id = $1 AND category = 'completed'
             ORDER BY (role = 'done') IS TRUE DESC, position, id LIMIT 1",
        )
        .bind(team)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        return forward(tx, workspace, by, now.issue, (done.map(WorkflowStateId), now)).await;
    }
    // Read again in the same state, it moves nothing: someone may have moved the issue since.
    if before.is_some_and(|before| before.kind == now.kind && before.state == now.state) {
        return Ok(());
    }
    match state {
        LinkState::Draft => forward(tx, workspace, by, now.issue, (chosen.draft, now)).await,
        LinkState::Open => forward(tx, workspace, by, now.issue, (chosen.open, now)).await,
        LinkState::Merged | LinkState::Closed => {
            let Some(cause) = all_over(tx, now).await? else { return Ok(()) };
            forward(tx, workspace, by, now.issue, (chosen.merged, &cause)).await
        }
    }
}

/// Once every merge request of the issue is over: the merged one that moves it, `now` or one that waited for it.
async fn all_over(tx: &mut PgConnection, now: &ExternalLink) -> Result<Option<ExternalLink>> {
    let merged = now.state == Some(LinkState::Merged) && now.undone != Some(true);
    let others: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM external_links
                        WHERE issue_id = $1 AND kind = 'merge_request' AND state IN ('draft', 'open'))",
    )
    .bind(now.issue.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    if others {
        sqlx::query("UPDATE external_links SET merge_waits = $3 WHERE issue_id = $1 AND url = $2")
            .bind(now.issue.0)
            .bind(&now.url)
            .bind(merged)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        return Ok(None);
    }
    let waited: Vec<(String, Option<String>, bool)> = sqlx::query_as(
        "UPDATE external_links SET merge_waits = FALSE WHERE issue_id = $1 AND merge_waits
         RETURNING url, title, state = 'merged' AND NOT undone",
    )
    .bind(now.issue.0)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    if merged {
        return Ok(Some(now.clone()));
    }
    let waited = waited.into_iter().find(|(.., counts)| *counts);
    Ok(waited.map(|(url, title, _)| ExternalLink { url, title, state: Some(LinkState::Merged), ..now.clone() }))
}

/// Moves the issue to this state, unless it is there or further, completed or canceled.
async fn forward(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    by: MemberId,
    issue: IssueId,
    (to, cause): (Option<WorkflowStateId>, &ExternalLink),
) -> Result<()> {
    let Some(to) = to else { return Ok(()) };
    // Held, so that it is not deleted before the issue is in it.
    let ahead: Option<Uuid> = sqlx::query_scalar(
        "SELECT d.id FROM issues i JOIN workflow_states s ON s.id = i.state_id
         JOIN workflow_states d ON d.id = $2 AND d.team_id = i.team_id
         CROSS JOIN (VALUES (ARRAY['backlog', 'unstarted', 'started', 'completed', 'canceled'])) AS o(categories)
         WHERE i.id = $1 AND s.category NOT IN ('completed', 'canceled')
           AND (array_position(o.categories, d.category), d.position, d.id)
             > (array_position(o.categories, s.category), s.position, s.id)
         FOR KEY SHARE OF d",
    )
    .bind(issue.0)
    .bind(to.0)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    let (Some(_), Some(state)) = (ahead, cause.state) else { return Ok(()) };
    let change = IssueChange {
        state: Some(to),
        moved_by: Some(MovedBy { url: cause.url.clone(), title: cause.title.clone(), state }),
        ..IssueChange::default()
    };
    issues::change(tx, workspace, by, (issue, &change), &[]).await.map(drop)
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{EventStore, IssueStore, LinkStore, MemberStore, StoreError, TeamStore};
    use bento_domain::{
        CiStatus, Event, IssueRef, LinkProvider, NewIssue, NewState, StateCategory, StateChange, StateRole,
        TeamDetails, WorkflowState,
    };
    use chrono::Utc;
    use sqlx::PgPool;

    use super::*;
    use crate::Postgres;
    use crate::schema_tests::first_workspace;

    struct World {
        pg: Postgres,
        ws: WorkspaceId,
        me: MemberId,
        team: TeamId,
        states: Vec<WorkflowState>,
    }

    impl World {
        async fn new(pool: PgPool) -> Self {
            let pg = Postgres(pool);
            let ws = first_workspace(&pg).await;
            let me = pg.members(ws).await.unwrap().remove(0).id;
            let team = TeamStore::list(&pg, ws, me).await.unwrap().remove(0).id;
            let states = TeamStore::states(&pg, ws, team).await.unwrap();
            Self { pg, ws, me, team, states }
        }

        fn state(&self, name: &str) -> WorkflowStateId {
            self.states.iter().find(|state| state.name == name).unwrap().id
        }

        /// `merged`: none for what happens by default, empty for nothing.
        async fn choose(&self, draft: &str, open: &str, merged: Option<&str>) {
            let named = |name: &str| Some(name).filter(|name| !name.is_empty()).map(|name| self.state(name));
            let chosen = PullRequestStates {
                draft: named(draft),
                open: named(open),
                merged: merged.and_then(named),
                merged_completes: merged.is_none(),
            };
            self.pg.set_pull_request_states(self.ws, self.me, self.team, &chosen).await.unwrap();
            assert_eq!(self.pg.pull_request_states(self.ws, self.team).await.unwrap(), chosen);
        }

        async fn issue(&self, state: &str) -> IssueId {
            let new = NewIssue { title: "T".into(), state: Some(self.state(state)), ..NewIssue::default() };
            IssueStore::create(&self.pg, self.ws, self.me, self.team, &new).await.unwrap()
        }

        /// What the forge says of pull request `number`, and where the issue is then.
        async fn told(&self, issue: IssueId, number: u8, state: LinkState, closes: Option<bool>) -> String {
            let link = ExternalLink {
                issue,
                session: None,
                kind: LinkKind::MergeRequest,
                provider: LinkProvider::Github,
                url: format!("https://github.com/o/r/pull/{number}"),
                title: Some(format!("Part {number}")),
                state: Some(state),
                head: None,
                ci_status: CiStatus::None,
                ci_url: None,
                attachment: None,
                attachment_at: None,
                mergeable: None,
                undone: None,
                merge: None,
                updated_at: Utc::now(),
            };
            self.pg.upsert(self.ws, self.me, &link, (None, closes)).await.unwrap();
            self.at(issue).await
        }

        async fn at(&self, issue: IssueId) -> String {
            let state = IssueStore::read(&self.pg, self.ws, &IssueRef::Id(issue)).await.unwrap().0.state;
            self.states.iter().find(|known| known.id == state).unwrap().name.clone()
        }

        async fn put(&self, issue: IssueId, state: &str) {
            let change = IssueChange { state: Some(self.state(state)), ..IssueChange::default() };
            IssueStore::change(&self.pg, self.ws, self.me, issue, &change).await.unwrap();
        }

        async fn moves(&self, issue: IssueId) -> Vec<Event> {
            let events = self.pg.about(self.ws, issue.0, None, 100).await.unwrap();
            events.into_iter().filter(|event| event.name == "issue.updated").collect()
        }
    }

    const LIVE: Option<bool> = Some(false);
    const CLOSES: Option<bool> = Some(true);

    #[sqlx::test]
    async fn a_team_that_chose_nothing_sees_a_merge_that_closes_complete_the_issue_and_nothing_else(pool: PgPool) {
        let w = World::new(pool).await;
        assert_eq!(w.pg.pull_request_states(w.ws, w.team).await.unwrap(), PullRequestStates::default());
        let issue = w.issue("Todo").await;
        for state in [LinkState::Draft, LinkState::Open, LinkState::Closed, LinkState::Open] {
            assert_eq!(w.told(issue, 1, state, CLOSES).await, "Todo", "{state:?}");
        }
        assert_eq!(w.told(issue, 2, LinkState::Merged, LIVE).await, "Todo", "it only names it");
        assert!(w.moves(issue).await.is_empty());
        assert_eq!(w.told(issue, 2, LinkState::Merged, CLOSES).await, "Done", "once it says so, with another one open");
        let canceled = w.issue("Canceled").await;
        assert_eq!(w.told(canceled, 1, LinkState::Merged, CLOSES).await, "Canceled");
    }

    #[sqlx::test]
    async fn an_issue_goes_along_with_its_pull_request_and_its_activity_says_so(pool: PgPool) {
        let w = World::new(pool).await;
        w.choose("In Progress", "In Review", Some("Done")).await;
        let issue = w.issue("Backlog").await;
        assert_eq!(w.told(issue, 1, LinkState::Draft, LIVE).await, "In Progress");
        assert_eq!(w.told(issue, 1, LinkState::Open, LIVE).await, "In Review");
        assert_eq!(w.told(issue, 1, LinkState::Merged, LIVE).await, "Done", "a chosen state asks for no word");
        let said: Vec<_> = w.moves(issue).await.iter().map(|event| event.payload["pull_request"].clone()).collect();
        let by = |state: &str| json!({ "url": "https://github.com/o/r/pull/1", "title": "Part 1", "state": state });
        assert_eq!(said, [by("draft"), by("open"), by("merged")]);

        // What a person changes says nothing of one.
        w.put(issue, "Todo").await;
        assert_eq!(w.moves(issue).await.last().unwrap().payload.get("pull_request"), None);

        // Read again as it was, it does not fight the person; what was merged long ago moves nothing.
        assert_eq!(w.told(issue, 1, LinkState::Merged, CLOSES).await, "Todo");
        let old = w.issue("Todo").await;
        assert_eq!(w.told(old, 1, LinkState::Merged, None).await, "Todo");
        assert_eq!(w.told(old, 2, LinkState::Open, None).await, "Todo");
    }

    #[sqlx::test]
    async fn an_issue_never_goes_back_nor_moves_once_over(pool: PgPool) {
        let w = World::new(pool).await;
        w.choose("Todo", "In Progress", Some("In Review")).await;
        for (number, (from, state)) in (1..).zip([
            ("In Review", LinkState::Open),
            ("In Progress", LinkState::Draft),
            ("Done", LinkState::Open),
            ("Done", LinkState::Merged),
            ("Canceled", LinkState::Draft),
            ("Canceled", LinkState::Merged),
        ]) {
            let issue = w.issue(from).await;
            assert_eq!(w.told(issue, number, state, CLOSES).await, from, "{state:?}");
            assert!(w.moves(issue).await.is_empty());
        }
        let issue = w.issue("Todo").await;
        assert_eq!(w.told(issue, 1, LinkState::Open, LIVE).await, "In Progress");
        assert_eq!(w.told(issue, 1, LinkState::Draft, LIVE).await, "In Progress", "a draft again");

        // Each step may do nothing, a merge too.
        w.choose("", "In Progress", Some("")).await;
        let issue = w.issue("Backlog").await;
        assert_eq!(w.told(issue, 1, LinkState::Draft, LIVE).await, "Backlog");
        assert_eq!(w.told(issue, 1, LinkState::Merged, CLOSES).await, "Backlog");
    }

    #[sqlx::test]
    async fn a_merge_waits_for_the_other_pull_requests_of_the_issue(pool: PgPool) {
        let w = World::new(pool).await;
        w.choose("", "", Some("In Review")).await;
        let of_two = async |last: LinkState| {
            let issue = w.issue("Todo").await;
            w.told(issue, 1, LinkState::Open, LIVE).await;
            w.told(issue, 2, LinkState::Draft, LIVE).await;
            assert_eq!(w.told(issue, 1, LinkState::Merged, LIVE).await, "Todo", "the other is not over");
            (w.told(issue, 2, last, LIVE).await, issue)
        };
        assert_eq!(of_two(LinkState::Merged).await.0, "In Review");
        let (at, issue) = of_two(LinkState::Closed).await;
        assert_eq!(at, "In Review", "the one merged counts once the other is given up");
        assert_eq!(w.moves(issue).await[0].payload["pull_request"]["title"], "Part 1", "and is the one that moved it");

        // Sent back after that, one that is given up does not count the old merge again.
        w.put(issue, "Todo").await;
        w.told(issue, 3, LinkState::Open, LIVE).await;
        assert_eq!(w.told(issue, 3, LinkState::Closed, LIVE).await, "Todo");

        let issue = w.issue("Todo").await;
        w.told(issue, 1, LinkState::Open, LIVE).await;
        assert_eq!(w.told(issue, 1, LinkState::Closed, LIVE).await, "Todo", "none was merged");
    }

    #[sqlx::test]
    async fn a_deleted_state_leaves_nothing_to_do(pool: PgPool) {
        let w = World::new(pool).await;
        w.choose("In Progress", "In Review", Some("In Review")).await;
        let (gone, heir) = (w.state("In Review"), w.state("In Progress"));
        TeamStore::delete_state(&w.pg, w.ws, w.me, w.team, gone, heir).await.unwrap();
        let left = PullRequestStates {
            draft: Some(w.state("In Progress")),
            open: None,
            merged: None,
            merged_completes: false,
        };
        assert_eq!(w.pg.pull_request_states(w.ws, w.team).await.unwrap(), left);
        let issue = w.issue("Todo").await;
        assert_eq!(w.told(issue, 1, LinkState::Open, CLOSES).await, "Todo");
        assert_eq!(w.told(issue, 1, LinkState::Merged, CLOSES).await, "Todo");
    }

    #[sqlx::test]
    async fn a_merge_that_closes_goes_to_the_state_marked_for_it_whatever_the_order(pool: PgPool) {
        let mut w = World::new(pool).await;
        let new = NewState { name: "Shipped".into(), category: StateCategory::Completed, color: "#5e6ad2".into() };
        TeamStore::add_state(&w.pg, w.ws, w.me, w.team, &new).await.unwrap();
        w.states = TeamStore::states(&w.pg, w.ws, w.team).await.unwrap();
        let change = async |change: StateChange| {
            TeamStore::change_state(&w.pg, w.ws, w.me, w.team, w.state("Shipped"), &change).await.unwrap();
        };
        change(StateChange { place: Some(0), ..StateChange::default() }).await;
        assert_eq!(w.told(w.issue("Todo").await, 1, LinkState::Merged, CLOSES).await, "Done", "not the first");
        change(StateChange { role: Some(StateRole::Done), ..StateChange::default() }).await;
        assert_eq!(w.told(w.issue("Todo").await, 2, LinkState::Merged, CLOSES).await, "Shipped");
    }

    #[sqlx::test]
    async fn a_team_chooses_among_its_own_states(pool: PgPool) {
        let w = World::new(pool).await;
        let details = TeamDetails {
            key: bento_domain::TeamKey::try_from("OPS".to_owned()).unwrap(),
            name: "Ops".into(),
            private: false,
        };
        let ops = TeamStore::create(&w.pg, w.ws, w.me, &details).await.unwrap();
        let theirs = PullRequestStates { open: Some(w.state("In Review")), ..PullRequestStates::default() };
        let refused = w.pg.set_pull_request_states(w.ws, w.me, ops, &theirs).await;
        assert!(matches!(refused, Err(StoreError::Invalid(_))), "{refused:?}");
        let gone = w.pg.set_pull_request_states(w.ws, w.me, TeamId::new(), &PullRequestStates::default()).await;
        assert!(matches!(gone, Err(StoreError::NotFound)), "{gone:?}");
        let other = w.pg.pull_request_states(WorkspaceId::new(), w.team).await;
        assert!(matches!(other, Err(StoreError::NotFound)), "{other:?}");
    }
}
