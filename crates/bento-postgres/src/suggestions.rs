//! AI suggestions about issues (#67): asked of an agent's session or of a model the server calls, answered once, then
//! applied or dismissed by a person (ADR-0017).

use async_trait::async_trait;
use bento_domain::ports::{Result, StoreError, SuggestionStore};
use bento_domain::{
    AgentSessionId, AiMode, ChangeOp, DueSuggestion, Issue, IssueId, LabelId, MemberId, SessionStatus, Suggestion,
    SuggestionAnswer, SuggestionStatus, TeamId, WorkspaceAi, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::issues::{check_assignee, check_labels, priority, priority_of};
use crate::{Postgres, agent_sessions, error, log};

/// The longest error kept.
const ERROR_MAX: usize = 300;

/// `Invalid("agent")`: not an agent of the workspace in use.
pub(crate) async fn check_agent(tx: &mut PgConnection, workspace: WorkspaceId, agent: MemberId) -> Result<()> {
    let found: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM agents a JOIN workspace_members m ON m.id = a.member_id
                        WHERE a.workspace_id = $1 AND a.member_id = $2 AND m.deactivated_at IS NULL)",
    )
    .bind(workspace.0)
    .bind(agent.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    if found { Ok(()) } else { Err(StoreError::Invalid("agent".into())) }
}

/// How a team makes suggestions: its own choice, or the workspace's. `None`: off, or what it needs is not set.
async fn way(tx: &mut PgConnection, workspace: WorkspaceId, team: TeamId) -> Result<Option<(AiMode, Option<Uuid>)>> {
    let (mode, agent, llm): (Option<String>, Option<Uuid>, bool) = sqlx::query_as(
        "SELECT coalesce(t.ai_mode, w.mode), coalesce(t.ai_agent_id, w.agent_id),
                coalesce(w.llm_url <> '' AND w.llm_model <> '', FALSE)
         FROM teams t LEFT JOIN workspace_ai w ON w.workspace_id = t.workspace_id
         WHERE t.workspace_id = $1 AND t.id = $2",
    )
    .bind(workspace.0)
    .bind(team.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    Ok(match mode.as_deref().and_then(AiMode::parse) {
        Some(AiMode::Agent) if agent.is_some() => Some((AiMode::Agent, agent)),
        Some(AiMode::Llm) if llm => Some((AiMode::Llm, None)),
        _ => None,
    })
}

/// Tells the clients who see the issue's team that its suggestion changed.
async fn changed(tx: &mut PgConnection, workspace: WorkspaceId, issue: IssueId) -> Result<()> {
    let team: Uuid = sqlx::query_scalar("SELECT team_id FROM issues WHERE id = $1")
        .bind(issue.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    log::change(tx, workspace, ("suggestion", issue.0), ChangeOp::Upsert, &json!({ "team": team })).await
}

/// Asks in the caller's transaction. `Invalid("off")`: nothing to ask. `Conflict`: the agent is busy on the issue.
async fn ask(tx: &mut PgConnection, workspace: WorkspaceId, by: Option<MemberId>, issue: IssueId) -> Result<()> {
    let team: Uuid = sqlx::query_scalar(
        "SELECT team_id FROM issues WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(workspace.0)
    .bind(issue.0)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    let Some((via, agent)) = way(tx, workspace, TeamId(team)).await? else {
        return Err(StoreError::Invalid("off".into()));
    };
    let session = match agent {
        Some(agent) => Some(
            agent_sessions::open_suggestion(tx, workspace, by, issue, MemberId(agent))
                .await?
                .ok_or_else(|| StoreError::Conflict("agent_sessions_open".into()))?,
        ),
        None => None,
    };
    sqlx::query(
        "INSERT INTO issue_suggestions (issue_id, workspace_id, via, session_id, asked_by) VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (issue_id) DO UPDATE SET via = excluded.via, session_id = excluded.session_id,
             asked_by = excluded.asked_by, asked_at = now(), answered_at = NULL, summary = NULL, duplicates = '{}',
             priority = NULL, labels = '{}', assignee_id = NULL, criteria = '{}', error = NULL, lease_until = NULL, tries = 0",
    )
    .bind(issue.0)
    .bind(workspace.0)
    .bind(via.as_str())
    .bind(session.map(|session: AgentSessionId| session.0))
    .bind(by.map(|member| member.0))
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    let payload = json!({ "via": via.as_str(), "session": session.map(|session| session.0) });
    log::event(tx, workspace, by, "issue.suggestion_asked", ("issue", issue.0), &payload).await?;
    changed(tx, workspace, issue).await
}

/// An issue that came in triage: asks for a suggestion as the server, if the team has AI, in its transaction.
pub(crate) async fn arrived(tx: &mut PgConnection, workspace: WorkspaceId, issue: &Issue) -> Result<()> {
    match ask(tx, workspace, None, issue.id).await {
        Err(StoreError::Invalid(why) | StoreError::Conflict(why))
            if ["off", "agent_sessions_open", "budget", "unpriced"].contains(&why.as_str()) =>
        {
            Ok(())
        }
        done => done,
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    issue_id: Uuid,
    via: String,
    session_id: Option<Uuid>,
    asked_by: Option<Uuid>,
    asked_at: DateTime<Utc>,
    answered_at: Option<DateTime<Utc>>,
    summary: Option<String>,
    duplicates: Vec<Uuid>,
    priority: Option<i16>,
    labels: Vec<Uuid>,
    assignee_id: Option<Uuid>,
    criteria: Vec<String>,
    error: Option<String>,
    session_status: Option<String>,
}

fn suggestion(row: Row) -> Result<Suggestion> {
    let via = AiMode::parse(&row.via).ok_or_else(|| StoreError::backend(format!("unknown via {}", row.via)))?;
    let session_open = row.session_status.as_deref().and_then(SessionStatus::parse).is_some_and(SessionStatus::is_open);
    let status = if row.answered_at.is_some() {
        SuggestionStatus::Ready
    } else if row.error.is_some() || (via == AiMode::Agent && !session_open) {
        SuggestionStatus::Failed
    } else {
        SuggestionStatus::Pending
    };
    Ok(Suggestion {
        issue: IssueId(row.issue_id),
        status,
        via,
        session: row.session_id.map(AgentSessionId),
        asked_by: row.asked_by.map(MemberId),
        asked_at: row.asked_at,
        answer: SuggestionAnswer {
            summary: row.summary,
            duplicates: row.duplicates.into_iter().map(IssueId).collect(),
            priority: row.priority.map(priority_of).transpose()?,
            labels: row.labels.into_iter().map(LabelId).collect(),
            assignee: row.assignee_id.map(MemberId),
            criteria: row.criteria,
        },
        error: row.error,
    })
}

#[async_trait]
impl SuggestionStore for Postgres {
    async fn ai(&self, workspace: WorkspaceId) -> Result<WorkspaceAi> {
        let mut tx = self.tenant(workspace).await?;
        let row: Option<(String, Option<Uuid>, Option<String>, Option<String>, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT mode, agent_id, llm_url, llm_model, llm_key FROM workspace_ai WHERE workspace_id = $1",
        )
        .bind(workspace.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let Some((mode, agent, llm_url, llm_model, llm_key)) = row else { return Ok(WorkspaceAi::default()) };
        let mode = AiMode::parse(&mode).ok_or_else(|| StoreError::backend(format!("unknown AI mode {mode}")))?;
        Ok(WorkspaceAi { mode, agent: agent.map(MemberId), llm_url, llm_model, llm_key })
    }

    async fn set_ai(&self, workspace: WorkspaceId, by: MemberId, ai: &WorkspaceAi) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        if let Some(agent) = ai.agent {
            check_agent(&mut tx, workspace, agent).await?;
        }
        sqlx::query(
            "INSERT INTO workspace_ai (workspace_id, mode, agent_id, llm_url, llm_model, llm_key)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (workspace_id) DO UPDATE SET mode = excluded.mode, agent_id = excluded.agent_id,
                 llm_url = excluded.llm_url, llm_model = excluded.llm_model,
                 llm_key = coalesce(excluded.llm_key, workspace_ai.llm_key)",
        )
        .bind(workspace.0)
        .bind(ai.mode.as_str())
        .bind(ai.agent.map(|agent| agent.0))
        .bind(&ai.llm_url)
        .bind(&ai.llm_model)
        .bind(&ai.llm_key)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        // Never the key.
        let payload = json!({
            "mode": ai.mode.as_str(),
            "agent": ai.agent,
            "llm_url": ai.llm_url,
            "llm_model": ai.llm_model,
            "llm_key_changed": ai.llm_key.is_some(),
        });
        log::event(&mut tx, workspace, by, "workspace.ai_changed", ("workspace", workspace.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn suggestion(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Option<Suggestion>> {
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_as::<_, Row>(
            "SELECT g.*, s.status AS session_status FROM issue_suggestions g
             LEFT JOIN agent_sessions s ON s.id = g.session_id
             WHERE g.workspace_id = $1 AND g.issue_id = $2",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?
        .map(suggestion)
        .transpose()
    }

    async fn ask_suggestion(&self, workspace: WorkspaceId, by: Option<MemberId>, issue: IssueId) -> Result<Suggestion> {
        let mut tx = self.tenant(workspace).await?;
        self::ask(&mut tx, workspace, by, issue).await?;
        tx.commit().await.map_err(error)?;
        self.suggestion(workspace, issue).await?.ok_or(StoreError::NotFound)
    }

    async fn answer_suggestion(
        &self,
        workspace: WorkspaceId,
        by: Option<MemberId>,
        issue: IssueId,
        answer: std::result::Result<&SuggestionAnswer, &str>,
    ) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let team: Uuid = sqlx::query_scalar(
            "SELECT i.team_id FROM issue_suggestions g JOIN issues i ON i.id = g.issue_id
             WHERE g.workspace_id = $1 AND g.issue_id = $2 AND g.answered_at IS NULL AND g.error IS NULL
             FOR UPDATE OF g",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let name = match answer {
            Ok(answer) => {
                check_labels(&mut tx, workspace, TeamId(team), &answer.labels).await?;
                check_assignee(&mut tx, TeamId(team), answer.assignee).await?;
                let duplicates: Vec<Uuid> = answer.duplicates.iter().map(|issue| issue.0).collect();
                let found: bool = sqlx::query_scalar(
                    "SELECT count(*) = cardinality($2::uuid[]) FROM issues
                     WHERE workspace_id = $1 AND id = ANY($2) AND id <> $3 AND deleted_at IS NULL",
                )
                .bind(workspace.0)
                .bind(&duplicates)
                .bind(issue.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
                if !found {
                    return Err(StoreError::Invalid("duplicates".into()));
                }
                sqlx::query(
                    "UPDATE issue_suggestions SET answered_at = now(), summary = $2, duplicates = $3, priority = $4,
                         labels = $5, assignee_id = $6, criteria = $7, lease_until = NULL
                     WHERE issue_id = $1",
                )
                .bind(issue.0)
                .bind(&answer.summary)
                .bind(&duplicates)
                .bind(answer.priority.map(priority))
                .bind(answer.labels.iter().map(|label| label.0).collect::<Vec<_>>())
                .bind(answer.assignee.map(|member| member.0))
                .bind(&answer.criteria)
                .execute(&mut *tx)
                .await
                .map_err(error)?;
                "issue.suggestion_answered"
            }
            Err(why) => {
                sqlx::query("UPDATE issue_suggestions SET error = $2, lease_until = NULL WHERE issue_id = $1")
                    .bind(issue.0)
                    .bind(why.chars().take(ERROR_MAX).collect::<String>())
                    .execute(&mut *tx)
                    .await
                    .map_err(error)?;
                "issue.suggestion_failed"
            }
        };
        log::event(&mut tx, workspace, by, name, ("issue", issue.0), &json!({})).await?;
        changed(&mut tx, workspace, issue).await?;
        tx.commit().await.map_err(error)
    }

    async fn dismiss_suggestion(&self, workspace: WorkspaceId, by: MemberId, issue: IssueId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let gone = sqlx::query("DELETE FROM issue_suggestions WHERE workspace_id = $1 AND issue_id = $2")
            .bind(workspace.0)
            .bind(issue.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        if gone.rows_affected() > 0 {
            log::event(&mut tx, workspace, by, "issue.suggestion_dismissed", ("issue", issue.0), &json!({})).await?;
            changed(&mut tx, workspace, issue).await?;
        }
        tx.commit().await.map_err(error)
    }

    async fn take_due_suggestions(&self, limit: u16, lease: u16) -> Result<Vec<DueSuggestion>> {
        type DueRow = (Uuid, Uuid, Option<String>, Option<String>, Option<Vec<u8>>, i16);
        let rows: Vec<DueRow> = sqlx::query_as(
            "UPDATE issue_suggestions g SET lease_until = now() + make_interval(secs => $2)
             FROM workspace_ai w
             WHERE w.workspace_id = g.workspace_id AND g.issue_id IN (
                 SELECT issue_id FROM issue_suggestions
                 WHERE via = 'llm' AND answered_at IS NULL AND error IS NULL
                   AND (lease_until IS NULL OR lease_until < now())
                 ORDER BY asked_at LIMIT $1 FOR UPDATE SKIP LOCKED)
             RETURNING g.workspace_id, g.issue_id, w.llm_url, w.llm_model, w.llm_key, g.tries",
        )
        .bind(i64::from(limit))
        .bind(f64::from(lease))
        .fetch_all(self.everywhere())
        .await
        .map_err(error)?;
        Ok(rows
            .into_iter()
            .map(|(workspace, issue, url, model, sealed_key, tries)| DueSuggestion {
                workspace: WorkspaceId(workspace),
                issue: IssueId(issue),
                url: url.unwrap_or_default(),
                model: model.unwrap_or_default(),
                sealed_key,
                tries,
            })
            .collect())
    }

    async fn retry_suggestion(&self, workspace: WorkspaceId, issue: IssueId, why: &str, tries: i16) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let given_up: Option<bool> = sqlx::query_scalar(
            "UPDATE issue_suggestions SET tries = tries + 1,
                 error = CASE WHEN tries + 1 >= $3 THEN $4 END,
                 lease_until = CASE WHEN tries + 1 < $3 THEN now() + make_interval(secs => 60 * (tries + 1)) END
             WHERE workspace_id = $1 AND issue_id = $2 AND answered_at IS NULL AND error IS NULL
             RETURNING error IS NOT NULL",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .bind(tries)
        .bind(why.chars().take(ERROR_MAX).collect::<String>())
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        if given_up == Some(true) {
            log::event(&mut tx, workspace, None, "issue.suggestion_failed", ("issue", issue.0), &json!({})).await?;
            changed(&mut tx, workspace, issue).await?;
        }
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{AgentSessionStore, AgentStore, IssueStore, TeamStore};
    use bento_domain::{AgentDetails, LaunchMode, NewAgent, NewApiKey, NewIssue, Priority, SuggestionAnswer, TeamFlow};
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;
    use crate::teams::tests::{admin, new_member};

    #[sqlx::test]
    async fn a_suggestion_is_asked_of_the_agent_or_the_model_the_team_uses(pool: PgPool) {
        let pg = Postgres(pool);
        let ws = first_workspace(&pg).await;
        let root = admin(&pg, ws).await;
        let ann = new_member(&pg, ws, "ann@b.c").await;
        let team = TeamStore::list(&pg, ws, root).await.unwrap().remove(0).id;
        let new = |title: &str| NewIssue { title: title.into(), ..NewIssue::default() };
        let first = IssueStore::create(&pg, ws, root, team, &new("First")).await.unwrap();
        // Off by default.
        assert!(
            matches!(pg.ask_suggestion(ws, Some(root), first).await, Err(StoreError::Invalid(off)) if off == "off")
        );

        let key = NewApiKey { name: "Agent".into(), writes: true, token_hash: "s1".into(), expires_at: None };
        let details = AgentDetails {
            name: "Sorter".into(),
            mode: LaunchMode::Headless,
            settings: Default::default(),
            on_owner_leave: Default::default(),
        };
        let agent = pg.add_agent(ws, root, &NewAgent { details, key }).await.unwrap();
        let ai = WorkspaceAi { mode: AiMode::Agent, agent: Some(agent), ..WorkspaceAi::default() };
        pg.set_ai(ws, root, &ai).await.unwrap();
        assert!(matches!(pg.set_ai(ws, root, &WorkspaceAi { agent: Some(ann), ..ai.clone() }).await,
            Err(StoreError::Invalid(what)) if what == "agent"));

        // Naming an agent for a team lets everyone ask it: it takes the grant, unless it is named already.
        let named = TeamFlow { ai: Some(AiMode::Agent), ai_agent: Some(agent), ..TeamFlow::default() };
        assert!(matches!(pg.set_flow(ws, ann, team, &named).await,
            Err(StoreError::Invalid(what)) if what == "granted"));
        pg.set_flow(ws, root, team, &named).await.unwrap();
        pg.set_flow(ws, ann, team, &TeamFlow { triage: true, ..named }).await.unwrap();

        // Ann is outside the team: her issue comes in triage, and the agent is asked at once.
        pg.set_flow(ws, root, team, &TeamFlow { triage: true, ..TeamFlow::default() }).await.unwrap();
        let asked = IssueStore::create(&pg, ws, ann, team, &new("Crash on save")).await.unwrap();
        let pending = pg.suggestion(ws, asked).await.unwrap().unwrap();
        assert_eq!((pending.status, pending.via, pending.asked_by), (SuggestionStatus::Pending, AiMode::Agent, None));
        let sessions = pg.sessions(ws, asked).await.unwrap();
        assert!(sessions[0].suggest && Some(sessions[0].id) == pending.session);

        let answer = SuggestionAnswer {
            summary: Some("Saving crashes".into()),
            duplicates: vec![first],
            priority: Some(Priority::High),
            criteria: vec!["Saving works.".into()],
            ..SuggestionAnswer::default()
        };
        let bad = SuggestionAnswer { duplicates: vec![asked], ..answer.clone() };
        assert!(matches!(pg.answer_suggestion(ws, Some(agent), asked, Ok(&bad)).await,
            Err(StoreError::Invalid(what)) if what == "duplicates"));
        pg.answer_suggestion(ws, Some(agent), asked, Ok(&answer)).await.unwrap();
        let ready = pg.suggestion(ws, asked).await.unwrap().unwrap();
        assert_eq!((ready.status, &ready.answer), (SuggestionStatus::Ready, &answer));
        assert!(
            matches!(pg.answer_suggestion(ws, Some(agent), asked, Ok(&answer)).await, Err(StoreError::NotFound)),
            "answered once"
        );

        // A team's own choice: the model, which a server takes, and gives up on after its tries.
        let llm = WorkspaceAi {
            llm_url: Some("https://llm.example/v1/chat/completions".into()),
            llm_model: Some("small".into()),
            llm_key: Some(vec![1, 2, 3]),
            ..ai
        };
        pg.set_ai(ws, root, &llm).await.unwrap();
        pg.set_ai(ws, root, &WorkspaceAi { llm_key: None, ..llm.clone() }).await.unwrap();
        assert_eq!(pg.ai(ws).await.unwrap().llm_key, Some(vec![1, 2, 3]), "kept");
        pg.set_flow(ws, root, team, &TeamFlow { triage: true, ai: Some(AiMode::Llm), ..TeamFlow::default() })
            .await
            .unwrap();
        let by_model = pg.ask_suggestion(ws, Some(root), first).await.unwrap();
        assert_eq!((by_model.via, by_model.status), (AiMode::Llm, SuggestionStatus::Pending));
        let due = pg.take_due_suggestions(10, 60).await.unwrap();
        assert_eq!(due.iter().map(|due| (due.issue, due.model.as_str())).collect::<Vec<_>>(), [(first, "small")]);
        assert!(pg.take_due_suggestions(10, 60).await.unwrap().is_empty(), "leased");
        pg.retry_suggestion(ws, first, "timeout", 2).await.unwrap();
        assert_eq!(pg.suggestion(ws, first).await.unwrap().unwrap().status, SuggestionStatus::Pending);
        pg.retry_suggestion(ws, first, "timeout again", 2).await.unwrap();
        let failed = pg.suggestion(ws, first).await.unwrap().unwrap();
        assert_eq!((failed.status, failed.error.as_deref()), (SuggestionStatus::Failed, Some("timeout again")));

        pg.dismiss_suggestion(ws, root, first).await.unwrap();
        assert_eq!(pg.suggestion(ws, first).await.unwrap(), None);
    }
}
