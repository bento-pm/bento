//! What may merge without a person (#319, ADR-0040). `bento_domain` decides; here are the facts, read while everything
//! they depend on is held.

use async_trait::async_trait;
use bento_domain::ports::{MergeRuleStore, Result, StoreError};
use bento_domain::{
    AttachmentId, Doubt, Doubted, ExternalLink, IssueId, LabelId, LinkKind, LinkState, MERGE_RULE_TRIALS, MemberId,
    MergeCandidate, MergeFacts, MergeRule, MergeRuleDetails, MergeRuleId, MergeRuleSaid, MergeRuling, MergeState,
    ReviewId, RuleSignature, Verdict, WorkspaceId,
};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::issues::lock_open;
use crate::{Postgres, error, links, log};

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    agents: Vec<Uuid>,
    labels: Vec<Uuid>,
    paths: Vec<String>,
    max_lines: i32,
    lock_files: bool,
    is_on: bool,
    author_id: Uuid,
    tried: i64,
    agreed: i64,
}

fn rule(row: Row) -> MergeRule {
    MergeRule {
        id: MergeRuleId(row.id),
        details: MergeRuleDetails {
            name: row.name,
            agents: row.agents.into_iter().map(MemberId).collect(),
            labels: row.labels.into_iter().map(LabelId).collect(),
            paths: row.paths,
            max_lines: row.max_lines,
            lock_files: row.lock_files,
        },
        on: row.is_on,
        author: MemberId(row.author_id),
        tried: row.tried,
        agreed: row.agreed,
    }
}

/// The rules, each beside what people decided on what it would have approved: the last word of a person on that commit.
async fn rules(tx: &mut PgConnection, workspace: WorkspaceId) -> Result<Vec<MergeRule>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT m.*, t.tried, t.agreed FROM merge_rules m
         CROSS JOIN LATERAL (
             SELECT count(*) AS tried, count(*) FILTER (WHERE d.verdict = 'approved') AS agreed
             FROM merge_rule_says s
             JOIN LATERAL (SELECT r.verdict FROM reviews r
                           WHERE r.issue_id = s.issue_id AND r.url = s.url AND r.head = s.head AND r.author_id IS NOT NULL
                           ORDER BY r.seq DESC LIMIT 1) d ON TRUE
             WHERE s.rule_id = m.id AND s.doubt IS NULL) t
         WHERE m.workspace_id = $1 ORDER BY m.id",
    )
    .bind(workspace.0)
    .fetch_all(tx)
    .await
    .map_err(error)?;
    Ok(rows.into_iter().map(rule).collect())
}

type RulingRow = (bool, Option<Uuid>, Vec<String>);

fn ruling(row: Option<RulingRow>) -> MergeRuling {
    row.map_or_else(MergeRuling::default, |(stopped, forge, person_paths)| MergeRuling {
        stopped,
        forge: forge.map(MemberId),
        person_paths,
    })
}

/// Holds the rules of a workspace, for whoever changes them: no merge request is being judged meanwhile, and the next
/// one is by what was written.
async fn hold(tx: &mut PgConnection, workspace: WorkspaceId) -> Result<MergeRuling> {
    let first = MergeRuling::default();
    sqlx::query(
        "INSERT INTO merge_rulings (workspace_id, stopped, person_paths) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(workspace.0)
    .bind(first.stopped)
    .bind(&first.person_paths)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    let row = sqlx::query_as(
        "SELECT stopped, forge_id, person_paths FROM merge_rulings WHERE workspace_id = $1 FOR NO KEY UPDATE",
    )
    .bind(workspace.0)
    .fetch_optional(tx)
    .await
    .map_err(error)?;
    Ok(ruling(row))
}

/// The rule, held with the others.
async fn held(tx: &mut PgConnection, workspace: WorkspaceId, id: MergeRuleId) -> Result<(MergeRuling, MergeRule)> {
    let ruling = hold(tx, workspace).await?;
    let rule = rules(tx, workspace).await?.into_iter().find(|rule| rule.id == id).ok_or(StoreError::NotFound)?;
    Ok((ruling, rule))
}

/// Calls off the merges this rule asked for, or all of them. The next time `bento-git` writes a link, the rules look at
/// it again.
async fn call_off(tx: &mut PgConnection, workspace: WorkspaceId, rule: Option<MergeRuleId>) -> Result<()> {
    let off: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE external_links SET merge_state = 'outdated'
         WHERE workspace_id = $1 AND merge_state = 'asked' AND merge_rule IS NOT NULL AND ($2 IS NULL OR merge_rule_id = $2)
         RETURNING issue_id",
    )
    .bind(workspace.0)
    .bind(rule.map(|rule| rule.0))
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    for issue in off {
        links::links_changed(tx, workspace, IssueId(issue)).await?;
    }
    Ok(())
}

fn body(details: &MergeRuleDetails, on: bool) -> Value {
    json!({
        "name": details.name, "agents": details.agents, "labels": details.labels, "paths": details.paths,
        "max_lines": details.max_lines, "lock_files": details.lock_files, "on": on,
    })
}

fn ruling_body(ruling: &MergeRuling) -> Value {
    json!({ "stopped": ruling.stopped, "forge": ruling.forge, "person_paths": ruling.person_paths })
}

/// Whether these are all agents of the workspace.
async fn agents(tx: &mut PgConnection, workspace: WorkspaceId, ids: &[Uuid]) -> Result<bool> {
    sqlx::query_scalar(
        "SELECT count(*) = cardinality($2::uuid[]) FROM workspace_members
         WHERE workspace_id = $1 AND kind = 'agent' AND id = ANY($2)",
    )
    .bind(workspace.0)
    .bind(ids)
    .fetch_one(tx)
    .await
    .map_err(error)
}

/// The facts of a merge request whose issue is held, all but what its diff changes.
async fn facts(tx: &mut PgConnection, candidate: &MergeCandidate, now: Option<&ExternalLink>) -> Result<MergeFacts> {
    let link = &candidate.link;
    let (issue, head) = (link.issue.0, link.head.as_deref().unwrap_or_default());
    let session = candidate.session.map(|session| session.0);
    let agent: Option<Uuid> =
        sqlx::query_scalar("SELECT agent_id FROM agent_sessions WHERE id = $1 AND issue_id = $2 AND purpose = 'work'")
            .bind(session)
            .bind(issue)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?;
    let alone: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM external_links o JOIN external_links l ON l.workspace_id = o.workspace_id
                            WHERE l.issue_id = $1 AND l.url = $2 AND o.url = $2 AND o.issue_id <> $1)",
    )
    .bind(issue)
    .bind(&link.url)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    let labels: Vec<(Uuid, bool)> = sqlx::query_as("SELECT label_id, by_person FROM issue_labels WHERE issue_id = $1")
        .bind(issue)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
    let criteria: Vec<(String, bool, bool)> = sqlx::query_as(
        "SELECT c.text, c.by_person, EXISTS (
                    SELECT 1 FROM session_evidence e
                    WHERE e.session_id = $2 AND e.criterion_id = c.id AND e.criterion = c.text AND e.result = 'met'
                      AND e.head = $3)
         FROM issue_criteria c WHERE c.issue_id = $1 ORDER BY c.position",
    )
    .bind(issue)
    .bind(session)
    .bind(head)
    .fetch_all(&mut *tx)
    .await
    .map_err(error)?;
    // Someone else could name a file as `bento-git` does, and `bento-git` keeps the one that is there.
    let theirs: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM attachments
                        WHERE id = $1 AND issue_id = $2 AND uploaded_by = $3 AND file_name = 'diff-' || $4 || '.diff')",
    )
    .bind(link.attachment.map(|AttachmentId(id)| id))
    .bind(issue)
    .bind(candidate.by.0)
    .bind(head)
    .fetch_one(&mut *tx)
    .await
    .map_err(error)?;
    Ok(MergeFacts {
        // Written again since, by anyone: what it says now is not what this account said.
        ready: now == Some(link)
            && link.kind == LinkKind::MergeRequest
            && link.state == Some(LinkState::Open)
            && link.mergeable == Some(true)
            && !head.is_empty(),
        ci: link.ci_status,
        alone,
        agent: agent.map(MemberId),
        labels: labels.into_iter().map(|(label, person)| (LabelId(label), person)).collect(),
        criteria,
        touched: if theirs { candidate.touched.clone() } else { Err(Doubt::NoDiff.into()) },
    })
}

/// Keeps what a rule says of this commit, unless a person decided on it already: it is compared to that.
async fn keep(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    (rule, link, head): (MergeRuleId, &ExternalLink, &str),
    doubt: Option<&Doubted>,
) -> Result<bool> {
    let kept = sqlx::query(
        "INSERT INTO merge_rule_says AS s (rule_id, workspace_id, issue_id, url, head, doubt, about)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (rule_id, issue_id, url, head) DO UPDATE SET doubt = excluded.doubt, about = excluded.about
         WHERE (s.doubt, s.about) IS DISTINCT FROM (excluded.doubt, excluded.about)
           AND NOT EXISTS (SELECT 1 FROM reviews r WHERE r.issue_id = s.issue_id AND r.url = s.url AND r.head = s.head
                                                     AND r.author_id IS NOT NULL)",
    )
    .bind(rule.0)
    .bind(workspace.0)
    .bind(link.issue.0)
    .bind(&link.url)
    .bind(head)
    .bind(doubt.map(|doubted| doubted.why.as_str()))
    .bind(doubt.and_then(|doubted| doubted.about.as_deref()))
    .execute(tx)
    .await
    .map_err(error)?;
    Ok(kept.rows_affected() > 0)
}

/// Signs the approval of this commit with the rule, once, and asks for its merge.
async fn approve(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    candidate: &MergeCandidate,
    (rule, head): (&MergeRule, &str),
) -> Result<()> {
    let link = &candidate.link;
    let (name, author) = (&rule.details.name, rule.author.0);
    let last: Option<Option<String>> = sqlx::query_scalar(
        "SELECT rule FROM reviews WHERE issue_id = $1 AND url = $2 AND head = $3 ORDER BY seq DESC LIMIT 1",
    )
    .bind(link.issue.0)
    .bind(&link.url)
    .bind(head)
    .fetch_optional(&mut *tx)
    .await
    .map_err(error)?;
    if last.is_none() {
        let id = ReviewId::new();
        sqlx::query(
            "INSERT INTO reviews (id, workspace_id, issue_id, url, session_id, head, verdict, text, attachment_id, rule,
                                  rule_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, '', $8, $9, $10)",
        )
        .bind(id.0)
        .bind(workspace.0)
        .bind(link.issue.0)
        .bind(&link.url)
        .bind(candidate.session.map(|session| session.0))
        .bind(head)
        .bind(Verdict::Approved.as_str())
        .bind(link.attachment.map(|attachment| attachment.0))
        .bind(name)
        .bind(author)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        let payload = json!({
            "review": id, "url": link.url, "head": head, "verdict": Verdict::Approved.as_str(), "text": "", "notes": 0,
            "session": candidate.session, "next_session": null, "via": null, "rule": name, "rule_by": rule.author,
        });
        log::event(tx, workspace, None, "review.submitted", ("issue", link.issue.0), &payload).await?;
    }
    let written_by: String = sqlx::query_scalar("SELECT coalesce(m.name, u.name) FROM workspace_members m LEFT JOIN users u ON u.id = m.user_id WHERE m.id = $1")
        .bind(author)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
    let message = format!("Merged from Bento by the rule \"{name}\", written by {written_by}.\n\n{}", candidate.place);
    sqlx::query(
        "UPDATE external_links SET merge_head = $3, merge_by = NULL, merge_at = now(), merge_message = $4,
                                   merge_state = 'asked', merge_refusal = NULL, merge_via = NULL, merge_rule_id = $5,
                                   merge_rule = $6, merge_rule_by = $7, merge_diff = $8
         WHERE issue_id = $1 AND url = $2",
    )
    .bind(link.issue.0)
    .bind(&link.url)
    .bind(head)
    .bind(message)
    .bind(rule.id.0)
    .bind(name)
    .bind(author)
    .bind(&candidate.diff)
    .execute(&mut *tx)
    .await
    .map_err(error)?;
    let payload = json!({ "url": link.url, "head": head, "via": null, "rule": name, "rule_by": rule.author });
    links::merge_told(tx, workspace, None, link.issue, ("merge.asked", &payload)).await
}

#[async_trait]
impl MergeRuleStore for Postgres {
    async fn merge_ruling(&self, workspace: WorkspaceId) -> Result<MergeRuling> {
        let mut tx = self.tenant(workspace).await?;
        let row = sqlx::query_as("SELECT stopped, forge_id, person_paths FROM merge_rulings WHERE workspace_id = $1")
            .bind(workspace.0)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?;
        Ok(ruling(row))
    }

    async fn set_merge_ruling(&self, workspace: WorkspaceId, by: MemberId, new: &MergeRuling) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let before = hold(&mut tx, workspace).await?;
        if let Some(forge) = new.forge {
            let named = rules(&mut tx, workspace).await?.iter().any(|rule| rule.details.agents.contains(&forge));
            if named || !agents(&mut tx, workspace, &[forge.0]).await? {
                return Err(StoreError::Invalid("forge".into()));
            }
        }
        sqlx::query("UPDATE merge_rulings SET stopped = $2, forge_id = $3, person_paths = $4 WHERE workspace_id = $1")
            .bind(workspace.0)
            .bind(new.stopped)
            .bind(new.forge.map(|forge| forge.0))
            .bind(&new.person_paths)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        call_off(&mut tx, workspace, None).await?;
        let payload = json!({ "before": ruling_body(&before), "after": ruling_body(new) });
        log::event(&mut tx, workspace, by, "merge_ruling.changed", ("workspace", workspace.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn merge_rules(&self, workspace: WorkspaceId) -> Result<Vec<MergeRule>> {
        rules(&mut *self.tenant(workspace).await?, workspace).await
    }

    async fn write_merge_rule(
        &self,
        workspace: WorkspaceId,
        by: MemberId,
        id: Option<MergeRuleId>,
        details: &MergeRuleDetails,
    ) -> Result<MergeRuleId> {
        let mut tx = self.tenant(workspace).await?;
        let (ruling, before) = match id {
            Some(id) => held(&mut tx, workspace, id).await.map(|(ruling, rule)| (ruling, Some(rule)))?,
            None => (hold(&mut tx, workspace).await?, None),
        };
        let named: Vec<Uuid> = details.agents.iter().map(|agent| agent.0).collect();
        let writes = ruling.forge.is_some_and(|forge| details.agents.contains(&forge));
        if writes || !agents(&mut tx, workspace, &named).await? {
            return Err(StoreError::Invalid("agents".into()));
        }
        let labels: Vec<Uuid> = details.labels.iter().map(|label| label.0).collect();
        let known: bool = sqlx::query_scalar(
            "SELECT count(*) = cardinality($2::uuid[]) FROM labels WHERE workspace_id = $1 AND id = ANY($2)",
        )
        .bind(workspace.0)
        .bind(&labels)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        if !known {
            return Err(StoreError::Invalid("labels".into()));
        }
        let saved = before.as_ref().map_or_else(MergeRuleId::new, |rule| rule.id);
        sqlx::query(
            "INSERT INTO merge_rules (id, workspace_id, name, agents, labels, paths, max_lines, lock_files, author_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, agents = excluded.agents, labels = excluded.labels,
                 paths = excluded.paths, max_lines = excluded.max_lines, lock_files = excluded.lock_files,
                 author_id = excluded.author_id, is_on = FALSE",
        )
        .bind(saved.0)
        .bind(workspace.0)
        .bind(&details.name)
        .bind(&named)
        .bind(&labels)
        .bind(&details.paths)
        .bind(details.max_lines)
        .bind(details.lock_files)
        .bind(by.0)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        sqlx::query("DELETE FROM merge_rule_says WHERE rule_id = $1")
            .bind(saved.0)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        call_off(&mut tx, workspace, Some(saved)).await?;
        let name = if before.is_some() { "merge_rule.changed" } else { "merge_rule.created" };
        let payload =
            json!({ "before": before.map(|rule| body(&rule.details, rule.on)), "after": body(details, false) });
        log::event(&mut tx, workspace, by, name, ("merge_rule", saved.0), &payload).await?;
        tx.commit().await.map_err(error)?;
        Ok(saved)
    }

    async fn turn_merge_rule(&self, workspace: WorkspaceId, by: MemberId, id: MergeRuleId, on: bool) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let (_, rule) = held(&mut tx, workspace, id).await?;
        if on && rule.tried < MERGE_RULE_TRIALS {
            return Err(StoreError::Invalid("tried".into()));
        }
        if rule.on == on {
            return Ok(());
        }
        sqlx::query("UPDATE merge_rules SET is_on = $2 WHERE id = $1")
            .bind(id.0)
            .bind(on)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        if !on {
            call_off(&mut tx, workspace, Some(id)).await?;
        }
        let payload = json!({
            "before": body(&rule.details, rule.on), "after": body(&rule.details, on), "tried": rule.tried,
            "agreed": rule.agreed,
        });
        log::event(&mut tx, workspace, by, "merge_rule.changed", ("merge_rule", id.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn delete_merge_rule(&self, workspace: WorkspaceId, by: MemberId, id: MergeRuleId) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        let (_, rule) = held(&mut tx, workspace, id).await?;
        call_off(&mut tx, workspace, Some(id)).await?;
        sqlx::query("DELETE FROM merge_rules WHERE id = $1").bind(id.0).execute(&mut *tx).await.map_err(error)?;
        let payload = json!({ "before": body(&rule.details, rule.on), "after": null });
        log::event(&mut tx, workspace, by, "merge_rule.deleted", ("merge_rule", id.0), &payload).await?;
        tx.commit().await.map_err(error)
    }

    async fn merge_rules_say(&self, workspace: WorkspaceId, issue: IssueId) -> Result<Vec<MergeRuleSaid>> {
        let mut tx = self.tenant(workspace).await?;
        type SaidRow = (Uuid, String, String, String, Option<String>, Option<String>);
        let rows: Vec<SaidRow> = sqlx::query_as(
            "SELECT s.rule_id, m.name, s.url, s.head, s.doubt, s.about
             FROM merge_rule_says s JOIN merge_rules m ON m.id = s.rule_id
             WHERE s.workspace_id = $1 AND s.issue_id = $2 ORDER BY s.rule_id, s.url, s.head",
        )
        .bind(workspace.0)
        .bind(issue.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(error)?;
        rows.into_iter()
            .map(|(rule, name, url, head, doubt, about)| {
                let doubt = doubt
                    .map(|why| {
                        let known = Doubt::parse(&why);
                        let why = known.ok_or_else(|| StoreError::backend(format!("unknown doubt {why}")))?;
                        Ok::<_, StoreError>(Doubted { why, about })
                    })
                    .transpose()?;
                Ok(MergeRuleSaid { rule: MergeRuleId(rule), name, url, head, doubt })
            })
            .collect()
    }

    async fn judge(&self, workspace: WorkspaceId, candidate: &MergeCandidate) -> Result<()> {
        let mut tx = self.tenant(workspace).await?;
        // Held until the end, as the issue: a rule turned off, a label taken away or a verdict comes before, or after.
        let row = sqlx::query_as(
            "SELECT stopped, forge_id, person_paths FROM merge_rulings WHERE workspace_id = $1 FOR SHARE",
        )
        .bind(workspace.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let ruling = ruling(row);
        if ruling.forge != Some(candidate.by) {
            return Ok(());
        }
        let link = &candidate.link;
        lock_open(&mut tx, workspace, link.issue).await?;
        let Some(now) = links::one(&mut tx, link.issue, &link.url).await? else { return Ok(()) };
        let head = link.head.as_deref().unwrap_or_default();
        let facts = facts(&mut tx, candidate, Some(&now)).await?;
        let (mut told, mut approves) = (false, None);
        for rule in rules(&mut tx, workspace).await? {
            if !rule.details.concerns(&facts) {
                continue;
            }
            let said = rule.details.decide(&facts, &ruling.person_paths);
            told |= keep(&mut tx, workspace, (rule.id, link, head), said.as_ref().err()).await?;
            if said.is_ok() && rule.on && !ruling.stopped && approves.is_none() {
                approves = Some(rule);
            }
        }
        // A person who asked for changes, at any commit, is the one to say they are done; and who decided, decided. In
        // another merge request too: its author can close one and open the next.
        let by_person: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM reviews
                            WHERE workspace_id = $4 AND author_id IS NOT NULL
                              AND (head = $3 OR verdict = 'changes_requested' AND (issue_id = $1 OR url = $2)))",
        )
        .bind(link.issue.0)
        .bind(&link.url)
        .bind(head)
        .bind(workspace.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        let merge = now.merge.as_ref().filter(|merge| merge.head == head);
        let state = merge.map(|merge| merge.state);
        let signed = |rule: &MergeRule| RuleSignature { name: rule.details.name.clone(), author: rule.author };
        match approves.filter(|_| !by_person) {
            // The forge refused it at this commit: a person looks at why.
            Some(_) if state == Some(MergeState::Refused) => {}
            Some(rule)
                if state == Some(MergeState::Asked)
                    && merge.is_some_and(|merge| {
                        merge.rule.as_ref() == Some(&signed(&rule)) && merge.diff.as_ref() == Some(&candidate.diff)
                    }) => {}
            Some(rule) => {
                approve(&mut tx, workspace, candidate, (&rule, head)).await?;
                told = false;
            }
            None if now.merge.as_ref().is_some_and(|m| m.rule.is_some() && m.state == MergeState::Asked) => {
                links::call_off_merge(&mut tx, link.issue, &link.url).await?;
                told = true;
            }
            None => {}
        }
        if told {
            links::links_changed(&mut tx, workspace, link.issue).await?;
        }
        tx.commit().await.map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{
        AgentSessionStore as _, AgentStore as _, AttachmentStore, EventStore as _, IssueStore, LabelStore as _,
        LinkStore, MemberStore as _, RecurringTaskStore as _, ReviewStore as _, TeamStore,
    };
    use bento_domain::{
        AgentDetails, AgentSessionId, Attachment, CiStatus, EvidenceKind, EvidenceResult, IssueChange, LabelDetails,
        LaunchMode, LinkProvider, NewAgent, NewApiKey, NewIssue, NewReview, Proof, Review, RunnerSign, SessionEnd,
        SessionStatus, TeamId, Usage, touched,
    };
    use sqlx::PgPool;

    use super::*;
    use crate::schema_tests::first_workspace;

    const URL: &str = "https://g.example/pr/1";
    const DOCS: &str = "diff --git a/docs/a.md b/docs/a.md\nindex 1..2 100644\n--- a/docs/a.md\n+++ b/docs/a.md\n\
                        @@ -1 +1 @@\n-a\n+b\n";

    /// An agent's work on an issue with a label and a proved criterion, and the account that writes its link.
    struct World {
        pg: Postgres,
        ws: WorkspaceId,
        admin: MemberId,
        team: TeamId,
        agent: MemberId,
        forge: MemberId,
        label: LabelId,
        issue: IssueId,
        session: AgentSessionId,
    }

    async fn agent(pg: &Postgres, ws: WorkspaceId, admin: MemberId, name: &str) -> MemberId {
        let details = AgentDetails {
            name: name.into(),
            mode: LaunchMode::Headless,
            settings: Default::default(),
            on_owner_leave: Default::default(),
        };
        let key = NewApiKey { name: name.into(), writes: true, token_hash: name.into(), expires_at: None };
        pg.add_agent(ws, admin, &NewAgent { details, key }).await.unwrap()
    }

    /// The heads are of seven letters, as a proof names them.
    fn head(n: usize) -> String {
        format!("{n:07}")
    }

    impl World {
        async fn new(pool: PgPool) -> Self {
            let pg = Postgres(pool);
            let ws = first_workspace(&pg).await;
            let admin = pg.members(ws).await.unwrap().remove(0).id;
            let team = TeamStore::list(&pg, ws, admin).await.unwrap().remove(0).id;
            let (fixer, forge) = (agent(&pg, ws, admin, "Fixer").await, agent(&pg, ws, admin, "Forge").await);
            let label = LabelDetails { name: "docs".into(), color: "#000000".into(), group: None };
            let label = pg.create_label(ws, admin, None, &label).await.unwrap();
            let blank = (IssueId::new(), AgentSessionId::new());
            let mut world = Self { pg, ws, admin, team, agent: fixer, forge, label, issue: blank.0, session: blank.1 };
            world.set(false).await;
            (world.issue, world.session) = world.work(admin, 0).await;
            world
        }

        async fn set(&self, stopped: bool) {
            let ruling = MergeRuling { stopped, forge: Some(self.forge), ..MergeRuling::default() };
            self.pg.set_merge_ruling(self.ws, self.admin, &ruling).await.unwrap();
        }

        /// An issue `by` wrote, and the run that proved its criterion at `head(n)`.
        async fn work(&self, by: MemberId, n: usize) -> (IssueId, AgentSessionId) {
            let new = NewIssue {
                title: "Docs".into(),
                labels: vec![self.label],
                criteria: vec!["It reads well".into()],
                by_hand: true,
                ..NewIssue::default()
            };
            let issue = IssueStore::create(&self.pg, self.ws, by, self.team, &new).await.unwrap();
            (issue, self.run(issue, n).await)
        }

        async fn run(&self, issue: IssueId, n: usize) -> AgentSessionId {
            let session = self.pg.launch(self.ws, self.admin, issue, self.agent, &[]).await.unwrap();
            let sign = RunnerSign { name: "box".into(), labels: vec![], person: false };
            let (_, claim) = self.pg.claim(self.ws, self.agent, &sign, Some(session), 60).await.unwrap().unwrap();
            let criterion = self.pg.criteria(self.ws, issue).await.unwrap().remove(0).id;
            let proof = Proof {
                criterion,
                result: EvidenceResult::Met,
                kind: EvidenceKind::Test,
                text: "green".into(),
                attachment: None,
                url: None,
                head: Some(head(n)),
            };
            self.pg.prove(self.ws, self.agent, session, claim, &[proof]).await.unwrap();
            let end = SessionEnd {
                status: SessionStatus::Succeeded,
                summary: None,
                branch: None,
                pull_request: None,
                usage: Usage::default(),
                decisions: vec![],
            };
            self.pg.finish(self.ws, self.agent, session, claim, &end).await.unwrap();
            session
        }

        async fn rule(&self) -> MergeRuleId {
            let details = MergeRuleDetails {
                name: "Docs".into(),
                agents: vec![self.agent],
                labels: vec![self.label],
                paths: vec!["docs/**".into()],
                max_lines: 10,
                lock_files: false,
            };
            self.pg.write_merge_rule(self.ws, self.admin, None, &details).await.unwrap()
        }

        /// Turns it on without the reviews it takes.
        async fn turn_on(&self, rule: MergeRuleId) {
            sqlx::query("UPDATE merge_rules SET is_on = TRUE WHERE id = $1")
                .bind(rule.0)
                .execute(&self.pg.0)
                .await
                .unwrap();
        }

        /// The diff of a commit, as `by` attaches it.
        async fn attach(&self, by: MemberId, issue: IssueId, n: usize) -> AttachmentId {
            let file = Attachment {
                id: AttachmentId::new(),
                issue,
                comment: None,
                file_name: format!("diff-{}.diff", head(n)),
                content_type: "text/plain".into(),
                size: 1,
                uploaded_by: by,
                created_at: chrono::Utc::now(),
            };
            AttachmentStore::create(&self.pg, self.ws, by, &file).await.unwrap();
            file.id
        }

        fn link(&self, issue: IssueId, n: usize, ci: CiStatus, attachment: Option<AttachmentId>) -> ExternalLink {
            ExternalLink {
                issue,
                session: None,
                kind: LinkKind::MergeRequest,
                provider: LinkProvider::Forgejo,
                url: URL.into(),
                title: None,
                state: Some(LinkState::Open),
                head: Some(head(n)),
                ci_status: ci,
                ci_url: None,
                attachment,
                attachment_at: None,
                mergeable: Some(true),
                undone: None,
                merge: None,
                updated_at: chrono::Utc::now(),
            }
        }

        fn candidate(&self, link: ExternalLink, session: AgentSessionId, diff: &str) -> MergeCandidate {
            MergeCandidate {
                by: self.forge,
                link,
                session: Some(session),
                touched: touched(diff),
                diff: "sha".into(),
                place: "https://b.example/one/issue/ENG-1".into(),
            }
        }

        /// Writes the link as the forge does, and lets the rules look at it.
        async fn push(&self, n: usize, ci: CiStatus, diff: &str) -> ExternalLink {
            let file = self.attach(self.forge, self.issue, n).await;
            self.pushed(self.link(self.issue, n, ci, Some(file)), diff).await
        }

        async fn pushed(&self, link: ExternalLink, diff: &str) -> ExternalLink {
            let (saved, _) = self.pg.upsert(self.ws, self.forge, &link, (None, None)).await.unwrap();
            self.pg.judge(self.ws, &self.candidate(saved, self.session, diff)).await.unwrap();
            self.now().await
        }

        async fn now(&self) -> ExternalLink {
            let links = LinkStore::list(&self.pg, self.ws, self.issue).await.unwrap();
            links.into_iter().find(|link| link.url == URL).unwrap()
        }

        async fn reviews(&self) -> Vec<Review> {
            self.pg.reviews(self.ws, self.issue).await.unwrap()
        }

        async fn says(&self, n: usize) -> Option<Doubt> {
            let said = self.pg.merge_rules_say(self.ws, self.issue).await.unwrap();
            said.into_iter().find(|said| said.head == head(n)).unwrap().doubt.map(|doubted| doubted.why)
        }

        async fn review(&self, n: usize, verdict: Verdict) {
            let review = NewReview {
                issue: self.issue,
                url: URL.into(),
                head: head(n),
                verdict,
                text: "x".into(),
                notes: vec![],
                via: None,
            };
            self.pg.review(self.ws, self.admin, &review).await.unwrap();
        }
    }

    fn state(link: &ExternalLink) -> Option<MergeState> {
        link.merge.as_ref().map(|merge| merge.state)
    }

    #[sqlx::test]
    async fn a_rule_in_dry_run_only_says_and_is_turned_on_after_enough_reviews(pool: PgPool) {
        let w = World::new(pool).await;
        let rule = w.rule().await;
        let link = w.push(0, CiStatus::Success, DOCS).await;
        assert_eq!(w.says(0).await, None, "it would approve");
        assert!(link.merge.is_none() && w.reviews().await.is_empty(), "and approves nothing");
        w.review(0, Verdict::Approved).await;
        let list = async || w.pg.merge_rules(w.ws).await.unwrap().remove(0);
        assert_eq!((list().await.tried, list().await.agreed), (1, 1));
        // What it says after the person decided does not count.
        w.pushed(w.link(w.issue, 0, CiStatus::Failure, None), DOCS).await;
        assert_eq!((w.says(0).await, list().await.tried), (None, 1));

        let turn = async |on| w.pg.turn_merge_rule(w.ws, w.admin, rule, on).await;
        assert!(matches!(turn(true).await, Err(StoreError::Invalid(what)) if what == "tried"));
        let more = i32::try_from(MERGE_RULE_TRIALS - 1).unwrap();
        for table in [
            "INSERT INTO merge_rule_says (rule_id, workspace_id, issue_id, url, head)
             SELECT rule_id, workspace_id, issue_id, url, 'x' || n FROM merge_rule_says, generate_series(1, $1) n",
            "INSERT INTO reviews (id, workspace_id, issue_id, url, head, author_id, verdict, text)
             SELECT gen_random_uuid(), workspace_id, issue_id, url, 'x' || n, author_id,
                    CASE WHEN n = 1 THEN 'changes_requested' ELSE 'approved' END, ''
             FROM reviews, generate_series(1, $1) n",
        ] {
            sqlx::query(table).bind(more).execute(&w.pg.0).await.unwrap();
        }
        assert_eq!((list().await.tried, list().await.agreed), (20, 19), "a disagreement is said, not hidden");
        turn(true).await.unwrap();
        assert!(list().await.on);

        // Written again, it is another rule.
        let details = list().await.details;
        w.pg.write_merge_rule(w.ws, w.admin, Some(rule), &details).await.unwrap();
        assert_eq!((list().await.on, list().await.tried), (false, 0));
        let events = w.pg.about(w.ws, rule.0, None, 10).await.unwrap();
        let names: Vec<&str> = events.iter().map(|event| event.name.as_str()).collect();
        assert_eq!(names, ["merge_rule.created", "merge_rule.changed", "merge_rule.changed"]);
        let last = &events.last().unwrap().payload;
        assert_eq!((&last["before"]["on"], &last["after"]["on"]), (&json!(true), &json!(false)));

        let mut other = details.clone();
        other.agents.push(w.forge);
        let refused = w.pg.write_merge_rule(w.ws, w.admin, None, &other).await;
        assert!(matches!(refused, Err(StoreError::Invalid(what)) if what == "agents"), "not the one it believes");
        for forge in [w.agent, w.admin] {
            let ruling = MergeRuling { forge: Some(forge), ..MergeRuling::default() };
            assert!(w.pg.set_merge_ruling(w.ws, w.admin, &ruling).await.is_err(), "nor one it judges, nor a person");
        }
    }

    #[sqlx::test]
    async fn a_rule_that_is_on_signs_and_whatever_moves_calls_it_off(pool: PgPool) {
        let w = World::new(pool).await;
        let rule = w.rule().await;
        w.turn_on(rule).await;
        assert!(w.push(0, CiStatus::Running, DOCS).await.merge.is_none(), "not before its CI");
        let link = w.pushed(w.link(w.issue, 0, CiStatus::Success, None), DOCS).await;
        let merge = link.merge.clone().unwrap();
        assert_eq!((merge.state, merge.by, merge.diff.as_deref()), (MergeState::Asked, None, Some("sha")));
        assert!(merge.message.contains("the rule \"Docs\", written by"), "{}", merge.message);
        let signed = Some(RuleSignature { name: "Docs".into(), author: w.admin });
        let review = w.reviews().await.remove(0);
        assert_eq!((review.author, &review.rule, &merge.rule), (None, &signed, &signed), "by no person");
        // Nobody merges on that approval, which skips what `bento-git` checks for a rule: they approve first.
        let press = async || w.pg.ask_merge(w.ws, w.admin, (w.issue, URL, &head(0)), ("m", None)).await;
        assert!(matches!(press().await, Err(StoreError::Invalid(what)) if what == "review"));

        // Red between the check and the merge, then green again: one approval, asked again.
        assert_eq!(
            state(&w.pushed(w.link(w.issue, 0, CiStatus::Failure, None), DOCS).await),
            Some(MergeState::Outdated)
        );
        let green = || w.link(w.issue, 0, CiStatus::Success, None);
        assert_eq!(state(&w.pushed(green(), DOCS).await), Some(MergeState::Asked));
        assert_eq!(w.reviews().await.len(), 1);

        // Off, or all of them stopped: at once.
        w.pg.turn_merge_rule(w.ws, w.admin, rule, false).await.unwrap();
        assert_eq!(state(&w.now().await), Some(MergeState::Outdated));
        assert_eq!(state(&w.pushed(green(), DOCS).await), Some(MergeState::Outdated));
        w.turn_on(rule).await;
        assert_eq!(state(&w.pushed(green(), DOCS).await), Some(MergeState::Asked));
        w.set(true).await;
        assert_eq!(state(&w.now().await), Some(MergeState::Outdated));
        assert_eq!(state(&w.pushed(green(), DOCS).await), Some(MergeState::Outdated));
        w.set(false).await;

        // The forge said no: a person looks.
        assert_eq!(state(&w.pushed(green(), DOCS).await), Some(MergeState::Asked));
        w.pg.refuse_merge(w.ws, w.forge, (w.issue, URL, &head(0)), "Conflict").await.unwrap();
        assert_eq!(state(&w.pushed(green(), DOCS).await), Some(MergeState::Refused));

        // Pushed after the check: the proof is of another commit, and so was the approval.
        let pushed = w.push(1, CiStatus::Success, DOCS).await;
        assert_eq!(w.says(1).await, Some(Doubt::Unproved));
        assert!(pushed.merge.is_none_or(|merge| merge.head == head(0)) && w.reviews().await.len() == 1);
    }

    #[sqlx::test]
    async fn a_person_wins_over_a_rule(pool: PgPool) {
        let w = World::new(pool).await;
        w.turn_on(w.rule().await).await;
        let asked = w.push(0, CiStatus::Success, DOCS).await;
        assert_eq!(state(&asked), Some(MergeState::Asked));
        w.review(0, Verdict::ChangesRequested).await;
        assert_eq!(state(&w.now().await), Some(MergeState::Outdated));
        let again = w.pushed(w.link(w.issue, 0, CiStatus::Success, None), DOCS).await;
        assert_eq!(state(&again), Some(MergeState::Outdated));
        // Even at the next commit, all proved.
        let next = w.pg.sessions(w.ws, w.issue).await.unwrap();
        for open in next.iter().filter(|session| session.status == SessionStatus::Pending) {
            w.pg.cancel(w.ws, w.admin, open.id).await.unwrap();
        }
        let session = w.run(w.issue, 1).await;
        let file = w.attach(w.forge, w.issue, 1).await;
        let link = w.link(w.issue, 1, CiStatus::Success, Some(file));
        let (saved, _) = w.pg.upsert(w.ws, w.forge, &link, (None, None)).await.unwrap();
        w.pg.judge(w.ws, &w.candidate(saved, session, DOCS)).await.unwrap();
        assert_eq!(w.says(1).await, None, "the rule would");
        assert_ne!(state(&w.now().await), Some(MergeState::Asked), "who asked for changes says when they are done");
        // Nor in another merge request of the same commit, or of the same issue.
        for (n, session) in [(0, w.session), (1, session)] {
            let file = w.attach(w.forge, w.issue, n).await;
            let other = format!("{URL}0{n}");
            let link = ExternalLink { url: other.clone(), ..w.link(w.issue, n, CiStatus::Success, Some(file)) };
            let (saved, _) = w.pg.upsert(w.ws, w.forge, &link, (None, None)).await.unwrap();
            w.pg.judge(w.ws, &w.candidate(saved, session, DOCS)).await.unwrap();
            let links = LinkStore::list(&w.pg, w.ws, w.issue).await.unwrap();
            assert!(links.iter().find(|link| link.url == other).unwrap().merge.is_none(), "commit {n}");
        }
        // They approve and merge what a rule did not: it is theirs.
        w.review(1, Verdict::Approved).await;
        let merged = w.pg.ask_merge(w.ws, w.admin, (w.issue, URL, &head(1)), ("m", None)).await.unwrap();
        assert_eq!(merged.merge.unwrap().by, Some(w.admin));
    }

    #[sqlx::test]
    async fn an_agent_opens_no_door_by_itself(pool: PgPool) {
        let w = World::new(pool).await;
        w.turn_on(w.rule().await).await;
        let nothing = async |why: &str| {
            assert!(w.now().await.merge.is_none() && w.reviews().await.is_empty(), "{why}");
        };
        // It writes the link itself, green, with a diff of its own.
        let own = w.attach(w.agent, w.issue, 0).await;
        let lie = w.link(w.issue, 0, CiStatus::Success, Some(own));
        assert!(
            matches!(w.pg.upsert(w.ws, w.agent, &lie, (None, None)).await, Err(StoreError::Invalid(why)) if why == "diff")
        );
        // Unless it did before an admin named the forge's account.
        let (saved, _) =
            w.pg.upsert(w.ws, w.agent, &ExternalLink { attachment: None, ..lie }, (None, None)).await.unwrap();
        let before = "UPDATE external_links SET attachment_id = $1 WHERE issue_id = $2";
        sqlx::query(before).bind(own.0).bind(w.issue.0).execute(&w.pg.0).await.unwrap();
        let candidate = MergeCandidate { by: w.agent, ..w.candidate(saved, w.session, DOCS) };
        w.pg.judge(w.ws, &candidate).await.unwrap();
        nothing("only the forge's account is believed").await;
        // The forge finds a diff of that name there, and keeps it.
        w.pushed(w.link(w.issue, 0, CiStatus::Success, None), DOCS).await;
        assert_eq!(w.says(0).await, Some(Doubt::NoDiff));
        // Another diff, of another commit, does not do either.
        let old = w.attach(w.forge, w.issue, 9).await;
        w.pushed(w.link(w.issue, 0, CiStatus::Success, Some(old)), DOCS).await;
        assert_eq!(w.says(0).await, Some(Doubt::NoDiff));
        nothing("not the diff of this commit").await;

        // It changes what the forge wrote before the rules look at it.
        let file = w.attach(w.forge, w.issue, 0).await;
        let red = w.link(w.issue, 0, CiStatus::Success, Some(file));
        let (saved, _) = w.pg.upsert(w.ws, w.forge, &red, (None, None)).await.unwrap();
        let green = ExternalLink { mergeable: Some(false), ..red };
        w.pg.upsert(w.ws, w.agent, &green, (None, None)).await.unwrap();
        w.pg.judge(w.ws, &w.candidate(saved, w.session, DOCS)).await.unwrap();
        assert_eq!(w.says(0).await, Some(Doubt::NotReady));

        // A proof of the first characters of a commit: another one can be made that starts the same.
        let short = "UPDATE session_evidence SET head = left(head, $1)";
        sqlx::query(short).bind(6).execute(&w.pg.0).await.unwrap();
        w.pushed(w.link(w.issue, 0, CiStatus::Success, Some(file)), DOCS).await;
        assert_eq!(w.says(0).await, Some(Doubt::Unproved));
        sqlx::query("UPDATE session_evidence SET head = $1").bind(head(0)).execute(&w.pg.0).await.unwrap();

        // What its diff hides.
        for (diff, why) in [
            ("bento: too large, only its files are listed\n".to_owned(), Doubt::Cut),
            (DOCS.replace("100644", "120000"), Doubt::Unreadable),
            (DOCS.replace("docs/a.md", ".github/workflows/ci.yml"), Doubt::PersonPath),
            (DOCS.replace("a/docs/a.md", "a/src/a.rs"), Doubt::Path),
        ] {
            w.pushed(w.link(w.issue, 0, CiStatus::Success, Some(file)), &diff).await;
            assert_eq!(w.says(0).await, Some(why), "{diff}");
        }
        // The same merge request on another issue, whose criteria nobody proved.
        let (other, _) = w.work(w.admin, 0).await;
        w.pg.upsert(w.ws, w.forge, &w.link(other, 0, CiStatus::Success, None), (None, None)).await.unwrap();
        w.pushed(w.link(w.issue, 0, CiStatus::Success, Some(file)), DOCS).await;
        assert_eq!(w.says(0).await, Some(Doubt::OtherIssues));
        LinkStore::delete(&w.pg, w.ws, w.forge, other, URL).await.unwrap();
        nothing("a doubt each time").await;
        // All that taken away, it was right.
        w.pushed(w.link(w.issue, 0, CiStatus::Success, Some(file)), DOCS).await;
        assert_eq!((w.says(0).await, w.reviews().await.len()), (None, 1));
    }

    #[sqlx::test]
    async fn labels_and_criteria_count_when_a_person_wrote_them(pool: PgPool) {
        let mut w = World::new(pool).await;
        w.turn_on(w.rule().await).await;
        w.pg.join(w.ws, w.admin, w.team, w.agent).await.unwrap();
        // The agent writes the issue, then a person takes the label off and puts it back.
        (w.issue, w.session) = w.work(w.agent, 0).await;
        w.push(0, CiStatus::Success, DOCS).await;
        assert_eq!(w.says(0).await, Some(Doubt::Label));
        for labels in [vec![], vec![w.label]] {
            let change = IssueChange { labels: Some(labels), by_hand: true, ..IssueChange::default() };
            IssueStore::change(&w.pg, w.ws, w.admin, w.issue, &change).await.unwrap();
        }
        w.pushed(w.link(w.issue, 0, CiStatus::Success, None), DOCS).await;
        assert_eq!(w.says(0).await, Some(Doubt::Criteria));

        // What their key writes, or an application in their name, is not their hand.
        let by_key = NewIssue { labels: vec![w.label], criteria: vec!["c".into()], ..NewIssue::default() };
        let by_key = NewIssue { title: "Docs".into(), ..by_key };
        let made = IssueStore::create(&w.pg, w.ws, w.admin, w.team, &by_key).await.unwrap();
        let trusted: Vec<bool> = sqlx::query_scalar(
            "SELECT by_person FROM issue_labels WHERE issue_id = $1
             UNION ALL SELECT by_person FROM issue_criteria WHERE issue_id = $1",
        )
        .bind(made.0)
        .fetch_all(&w.pg.0)
        .await
        .unwrap();
        assert_eq!(trusted, [false, false]);

        // From a recurring task: a person's, until an agent writes in it.
        let list = async |(by, by_hand)| {
            let details = bento_domain::RecurringTaskDetails {
                name: "Docs".into(),
                template: bento_domain::IssueTemplate {
                    title: "Docs".into(),
                    labels: vec![w.label],
                    criteria: vec!["It reads well".into()],
                    ..Default::default()
                },
                projects: vec![],
                schedule: bento_domain::Schedule { cron: "0 9 * * 1".into(), time_zone: "UTC".into() },
                paused: false,
                subscribers: vec![],
            };
            let task =
                w.pg.create_recurring_task(w.ws, (w.admin, true), w.team, &details, chrono::Utc::now()).await.unwrap();
            let changed = w.pg.change_recurring_task(w.ws, (by, by_hand), task, &details, chrono::Utc::now()).await;
            changed.unwrap();
            sqlx::query_scalar::<_, bool>("SELECT by_person FROM recurring_tasks WHERE id = $1")
                .bind(task.0)
                .fetch_one(&w.pg.0)
                .await
                .unwrap()
        };
        assert!(list((Some(w.admin), true)).await);
        assert!(list((None, false)).await, "paused by the server");
        assert!(!list((Some(w.agent), false)).await);
        assert!(!list((Some(w.admin), false)).await, "through their key");
    }
}
