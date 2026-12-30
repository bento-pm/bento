//! Cycles of teams. A team with a row in `team_cycles` has them: the job plans them ahead and ends them, each team
//! in a transaction that also marks the cycles it ended, so an ending happens once (#34).

use async_trait::async_trait;
use bento_domain::ports::{CycleStore, Result, StoreError};
use bento_domain::{ChangeOp, Cycle, CycleId, CycleSettings, IssueId, MemberId, TeamId, WorkspaceId};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Postgres, error, issues, log, projects};

type Row = (Uuid, Uuid, i32, Option<String>, DateTime<Utc>, DateTime<Utc>, Option<DateTime<Utc>>, i32, String);

fn cycle((id, team, number, name, starts_at, ends_at, closed_at, moved, counts): Row) -> Result<Cycle> {
    Ok(Cycle {
        id: CycleId(id),
        team: TeamId(team),
        number: u32::try_from(number).map_err(StoreError::backend)?,
        name,
        starts_at,
        ends_at,
        closed_at,
        moved: u32::try_from(moved).map_err(StoreError::backend)?,
        progress: projects::progress(&counts)?,
    })
}

fn settings((weeks, cooldown, start_day, upcoming): (i16, i16, i16, i16)) -> Result<CycleSettings> {
    let small = |n: i16| u8::try_from(n).map_err(StoreError::backend);
    Ok(CycleSettings {
        weeks: small(weeks)?,
        cooldown: small(cooldown)?,
        start_day: small(start_day)?,
        upcoming: small(upcoming)?,
    })
}

async fn read_settings(tx: &mut PgConnection, team: TeamId, lock: bool) -> Result<Option<CycleSettings>> {
    let sql = if lock {
        "SELECT weeks, cooldown, start_day, upcoming FROM team_cycles WHERE team_id = $1 FOR UPDATE SKIP LOCKED"
    } else {
        "SELECT weeks, cooldown, start_day, upcoming FROM team_cycles WHERE team_id = $1"
    };
    let row = sqlx::query_as(sql).bind(team.0).fetch_optional(tx).await.map_err(error)?;
    row.map(settings).transpose()
}

/// Tells the clients of the team that its cycles changed.
async fn told(tx: &mut PgConnection, workspace: WorkspaceId, team: TeamId) -> Result<()> {
    log::change(tx, workspace, ("cycles", team.0), ChangeOp::Upsert, &json!({ "team": team })).await
}

/// Moves the cycles to come where the settings put them, and adds or takes away some. Returns whether it changed
/// anything. Issues of a cycle taken away leave it.
async fn schedule(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    team: TeamId,
    settings: &CycleSettings,
    now: DateTime<Utc>,
) -> Result<bool> {
    let last: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT ends_at FROM cycles WHERE team_id = $1 AND starts_at <= $2 ORDER BY starts_at DESC LIMIT 1",
    )
    .bind(team.0)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    let plan = settings.plan(now, last.map(|end| (end, end > now)));
    let ahead: Vec<(Uuid, DateTime<Utc>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT id, starts_at, ends_at FROM cycles WHERE team_id = $1 AND starts_at > $2 ORDER BY starts_at",
    )
    .bind(team.0)
    .bind(now)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    let same = ahead.len() == plan.len() && ahead.iter().zip(&plan).all(|(a, p)| (a.1, a.2) == *p);
    if same {
        return Ok(false);
    }
    // Out of the way first, so that no two overlap on the way.
    sqlx::query(
        "UPDATE cycles SET starts_at = starts_at + interval '1000 years', ends_at = ends_at + interval '1000 years'
         WHERE team_id = $1 AND starts_at > $2",
    )
    .bind(team.0)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    for (at, (starts_at, ends_at)) in plan.iter().enumerate() {
        match ahead.get(at) {
            Some((id, ..)) => {
                sqlx::query("UPDATE cycles SET starts_at = $2, ends_at = $3 WHERE id = $1")
                    .bind(id)
                    .bind(starts_at)
                    .bind(ends_at)
                    .execute(&mut *tx)
                    .await
                    .map_err(error)?;
            }
            None => {
                sqlx::query(
                    "INSERT INTO cycles (id, workspace_id, team_id, number, starts_at, ends_at)
                     SELECT $1, $2, $3, coalesce(max(number), 0) + 1, $4, $5 FROM cycles WHERE team_id = $3",
                )
                .bind(CycleId::new().0)
                .bind(workspace.0)
                .bind(team.0)
                .bind(starts_at)
                .bind(ends_at)
                .execute(&mut *tx)
                .await
                .map_err(error)?;
            }
        }
    }
    let extra: Vec<Uuid> = ahead.iter().skip(plan.len()).map(|(id, ..)| *id).collect();
    sqlx::query("DELETE FROM cycles WHERE id = ANY($1)").bind(&extra).execute(&mut *tx).await.map_err(error)?;
    Ok(true)
}

/// Ends a cycle that is over: its unfinished issues go to the next one, each telling it in its activity.
async fn close(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    team: TeamId,
    (id, ends_at): (Uuid, DateTime<Utc>),
) -> Result<()> {
    let next: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM cycles WHERE team_id = $1 AND starts_at >= $2 ORDER BY starts_at LIMIT 1")
            .bind(team.0)
            .bind(ends_at)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?;
    let unfinished: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM issues WHERE cycle_id = $1 AND completed_at IS NULL AND canceled_at IS NULL
                                 AND deleted_at IS NULL ORDER BY id FOR UPDATE",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    sqlx::query("UPDATE issues SET cycle_id = $2 WHERE id = ANY($1)")
        .bind(&unfinished)
        .bind(next)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    for issue in &unfinished {
        let event = json!({ "before": { "cycle": id }, "after": { "cycle": next } });
        log::event(tx, workspace, None, "issue.updated", ("issue", *issue), &event).await?;
        issues::retold(tx, workspace, IssueId(*issue)).await?;
    }
    let moved = i32::try_from(unfinished.len()).map_err(StoreError::backend)?;
    sqlx::query("UPDATE cycles SET closed_at = clock_timestamp(), moved = $2 WHERE id = $1")
        .bind(id)
        .bind(moved)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
    log::event(tx, workspace, None, "cycle.closed", ("cycle", id), &json!({ "moved": moved, "to": next })).await
}

/// A team of the workspace, locked so that two changes of its cycles come one after the other.
async fn lock_team(tx: &mut PgConnection, workspace: WorkspaceId, team: TeamId) -> Result<()> {
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM teams WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(workspace.0)
    .bind(team.0)
    .fetch_optional(tx)
    .await
    .map_err(error)?;
    found.map(|_| ()).ok_or(StoreError::NotFound)
}

#[async_trait]
impl CycleStore for Postgres {
    async fn cycles(&self, workspace: WorkspaceId, team: TeamId) -> Result<(Option<CycleSettings>, Vec<Cycle>)> {
        let mut tx = self.tenant(workspace).await?;
        let settings = read_settings(&mut tx, team, false).await?;
        let list = sqlx::query_as::<_, Row>(
            "SELECT c.id, c.team_id, c.number, c.name, c.starts_at, c.ends_at, c.closed_at, c.moved,
                    (SELECT count(*) FILTER (WHERE i.canceled_at IS NULL)
                            ||'/'|| count(*) FILTER (WHERE i.started_at IS NOT NULL AND i.completed_at IS NULL
                                                       AND i.canceled_at IS NULL)
                            ||'/'|| count(*) FILTER (WHERE i.completed_at IS NOT NULL)
                     FROM issues i WHERE i.deleted_at IS NULL AND i.cycle_id = c.id)
             FROM cycles c WHERE c.workspace_id = $1 AND c.team_id = $2 ORDER BY c.starts_at",
        )
        .bind(workspace.0)
        .bind(team.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?
        .into_iter()
        .map(cycle)
        .collect::<Result<Vec<_>>>()?;
        Ok((settings, list))
    }

    async fn set_cycles(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        team: TeamId,
        settings: Option<&CycleSettings>,
        now: DateTime<Utc>,
    ) -> Result<()> {
        if settings.is_some_and(|settings| !settings.valid()) {
            return Err(StoreError::Invalid("settings".into()));
        }
        let mut tx = self.tenant(workspace).await?;
        lock_team(&mut tx, workspace, team).await?;
        let before = read_settings(&mut tx, team, false).await?;
        if before.as_ref() == settings {
            return Ok(());
        }
        match settings {
            Some(settings) => {
                sqlx::query(
                    "INSERT INTO team_cycles (team_id, workspace_id, weeks, cooldown, start_day, upcoming)
                     VALUES ($1, $2, $3, $4, $5, $6)
                     ON CONFLICT (team_id) DO UPDATE SET weeks = $3, cooldown = $4, start_day = $5, upcoming = $6",
                )
                .bind(team.0)
                .bind(workspace.0)
                .bind(i16::from(settings.weeks))
                .bind(i16::from(settings.cooldown))
                .bind(i16::from(settings.start_day))
                .bind(i16::from(settings.upcoming))
                .execute(&mut *tx)
                .await
                .map_err(error)?;
                schedule(&mut tx, workspace, team, settings, now).await?;
            }
            None => {
                sqlx::query("DELETE FROM team_cycles WHERE team_id = $1")
                    .bind(team.0)
                    .execute(&mut *tx)
                    .await
                    .map_err(error)?;
            }
        }
        let shown = |s: Option<&CycleSettings>| {
            s.map(|s| json!({ "weeks": s.weeks, "cooldown": s.cooldown, "start_day": s.start_day, "upcoming": s.upcoming }))
        };
        let payload = json!({ "before": shown(before.as_ref()), "after": shown(settings) });
        log::event(&mut tx, workspace, by, "team.cycles", ("team", team.0), &payload).await?;
        told(&mut tx, workspace, team).await?;
        tx.commit().await.map_err(error)
    }

    async fn rename_cycle(&self, workspace: WorkspaceId, by: MemberId, id: CycleId, name: Option<&str>) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let team: Uuid =
            sqlx::query_scalar("UPDATE cycles SET name = $3 WHERE workspace_id = $1 AND id = $2 RETURNING team_id")
                .bind(workspace.0)
                .bind(id.0)
                .bind(name)
                .fetch_optional(&mut *tx)
                .await
                .map_err(error)?
                .ok_or(StoreError::NotFound)?;
        log::event(&mut tx, workspace, by, "cycle.renamed", ("cycle", id.0), &json!({ "name": name })).await?;
        told(&mut tx, workspace, TeamId(team)).await?;
        tx.commit().await.map_err(error)
    }

    async fn team_of(&self, workspace: WorkspaceId, id: CycleId) -> Result<TeamId> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_scalar("SELECT team_id FROM cycles WHERE workspace_id = $1 AND id = $2")
            .bind(workspace.0)
            .bind(id.0)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?
            .map(TeamId)
            .ok_or(StoreError::NotFound)
    }

    async fn roll(&self, now: DateTime<Utc>) -> Result<u64> {
        let teams: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT t.workspace_id, t.id FROM team_cycles x JOIN teams t ON t.id = x.team_id
             WHERE t.deleted_at IS NULL ORDER BY t.id",
        )
        .fetch_all(self.everywhere())
        .await
        .map_err(error)?;
        let mut ended = 0u64;
        for (workspace, team) in teams {
            let (workspace, team) = (WorkspaceId(workspace), TeamId(team));
            let mut tx = self.everywhere().begin().await.map_err(error)?;
            // Another server on it: it does this team.
            let Some(settings) = read_settings(&mut tx, team, true).await? else { continue };
            let over: Vec<(Uuid, DateTime<Utc>)> = sqlx::query_as(
                "SELECT id, ends_at FROM cycles WHERE team_id = $1 AND closed_at IS NULL AND ends_at <= $2
                 ORDER BY ends_at",
            )
            .bind(team.0)
            .bind(now)
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?;
            let planned = schedule(&mut tx, workspace, team, &settings, now).await?;
            for cycle in &over {
                close(&mut tx, workspace, team, *cycle).await?;
            }
            if planned || !over.is_empty() {
                told(&mut tx, workspace, team).await?;
            }
            tx.commit().await.map_err(error)?;
            ended = ended.saturating_add(u64::try_from(over.len()).unwrap_or(u64::MAX));
        }
        Ok(ended)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{EventStore, IssueStore, TeamStore};
    use bento_domain::{History, IssueChange, IssueRef, NewIssue, StateCategory, Tally, Within};
    use chrono::TimeDelta;
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;
    use crate::teams::tests::admin;

    #[sqlx::test]
    async fn a_cycle_that_ends_hands_its_unfinished_issues_to_the_next_once(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let ann = admin(&pg, ws).await;
        let team = TeamStore::list(&pg, ws, ann).await.unwrap()[0].id;
        let now = Utc::now();
        let two_weeks = CycleSettings::default();
        assert!(matches!(
            pg.set_cycles(ws, ann, team, Some(&CycleSettings { weeks: 0, ..two_weeks }), now).await,
            Err(StoreError::Invalid(_))
        ));
        pg.set_cycles(ws, ann, team, Some(&two_weeks), now).await.unwrap();
        let (settings, cycles) = pg.cycles(ws, team).await.unwrap();
        assert_eq!((settings, cycles.len()), (Some(two_weeks), 3), "the current one and two ahead");
        assert_eq!(cycles.iter().map(|c| c.number).collect::<Vec<_>>(), [1, 2, 3]);
        let (current, next) = (cycles[0].id, cycles[1].id);
        assert!(cycles[0].starts_at <= now && now < cycles[0].ends_at);

        // One done, one under way: only the second goes on.
        let new = |title: &str| NewIssue { title: title.into(), cycle: Some(current), ..NewIssue::default() };
        let done = IssueStore::create(&pg, ws, ann, team, &new("Done")).await.unwrap();
        let open = IssueStore::create(&pg, ws, ann, team, &new("Open")).await.unwrap();
        let states = pg.states(ws, team).await.unwrap();
        let completed = states.iter().find(|s| s.category == StateCategory::Completed).unwrap().id;
        IssueStore::change(&pg, ws, ann, done, &IssueChange { state: Some(completed), ..IssueChange::default() })
            .await
            .unwrap();
        assert_eq!(pg.cycles(ws, team).await.unwrap().1[0].progress.completed, 1);

        // Fewer ahead: the last goes. Then the job, twice, as if the server started again.
        let one_ahead = CycleSettings { upcoming: 1, ..two_weeks };
        pg.set_cycles(ws, ann, team, Some(&one_ahead), now).await.unwrap();
        assert_eq!(pg.cycles(ws, team).await.unwrap().1.len(), 2);
        let later = cycles[0].ends_at.checked_add_signed(TimeDelta::hours(1)).unwrap();
        assert_eq!(pg.roll(later).await.unwrap(), 1);
        assert_eq!(pg.roll(later).await.unwrap(), 0, "ended once");
        let (_, cycles) = pg.cycles(ws, team).await.unwrap();
        assert_eq!((cycles[0].closed_at.is_some(), cycles[0].moved), (true, 1));
        assert_eq!(cycles.len(), 3, "one more planned ahead");
        let open_cycle = IssueStore::read(&pg, ws, &IssueRef::Id(open)).await.unwrap().0.cycle;
        let done_cycle = IssueStore::read(&pg, ws, &IssueRef::Id(done)).await.unwrap().0.cycle;
        assert_eq!(open_cycle, Some(next));
        assert_eq!(done_cycle, Some(current), "what is done stays where it was done");

        // Its history: both issues, though one left it.
        let events = pg.issue_history(ws, Within::Cycle(current), None).await.unwrap();
        let mut subjects: Vec<_> = events.iter().map(|e| e.subject.id).collect();
        subjects.sort();
        subjects.dedup();
        assert_eq!(subjects.len(), 2, "{subjects:?}");
        let history = History::new(&events, &states);
        let then = Utc::now().checked_add_signed(TimeDelta::seconds(1)).unwrap();
        assert_eq!(history.cycle(current, then), Tally { issues: 1, points: 0, done: 1, done_points: 0 });
        let team_events = pg.issue_history(ws, Within::Team(team), Some(now)).await.unwrap();
        assert_eq!(team_events.len(), events.len());
        assert!(pg.issue_history(ws, Within::Team(team), Some(then)).await.unwrap().is_empty(), "none since");

        // A cycle of another team, or one that is over, is refused.
        let back = IssueChange { cycle: Some(Some(current)), ..IssueChange::default() };
        assert!(matches!(IssueStore::change(&pg, ws, ann, open, &back).await, Err(StoreError::Invalid(_))));
        pg.set_cycles(ws, ann, team, None, now).await.unwrap();
        assert_eq!(pg.cycles(ws, team).await.unwrap().0, None);
    }
}
