//! Issues, teams, projects, cycles, labels, members and the inbox: the REST routes' own functions, as tools.

use std::collections::BTreeMap;
use std::iter::once;

use actix_web::http::StatusCode;
use bento_api::{Criterion, CriterionDraft, Issue, IssueChange, IssueLinks, IssuePage, NewComment, NewIssue};
use bento_domain::{CiStatus, CycleId, IssueFilter, IssueId, LabelId, MemberId, ProjectId, TeamId, WorkflowStateId};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Ctx, Done, Tool};
use crate::api::agent_sessions::body as session_body;
use crate::api::teams::{not_found, seen};
use crate::api::{
    Refusal, agents, comments, cycles, inbox, initiatives, issues, labels, members, projects, search, teams,
};

const TEAM_MISSING: &str = "Give the team: its key, such as ENG, or its id.";
const STATE_INVALID: &str = "This state is not one of the team's.";
const STATE_NEEDS_TEAM: &str = "A state by name goes with its team.";

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "search_issues",
            description: "Find issues in the teams this member sees, the last created first, 100 at a time.",
            writes: false,
            input: || {
                object(json!({
                    "text": { "type": "string", "description": "Words, in any order, of the title, the description or the comments, or an identifier." },
                    "team": { "type": "string", "description": "Key (ENG) or id of a team." },
                    "state": { "type": "string", "description": "Id of a state, or its name with `team`." },
                    "assignee": { "type": "string", "description": "Id of a member, or `me`." },
                    "label": { "type": "string", "description": "Id of a label." },
                    "project": { "type": "string", "description": "Id of a project." },
                    "cycle": { "type": "string", "description": "Id of a cycle." },
                    "before": { "type": "string", "description": "The `next` of the page before." },
                }))
            },
            run: |ctx, args| Box::pin(search_issues(ctx, args)),
        },
        Tool {
            name: "get_issue",
            description: "Read an issue, with its description in Markdown, its criteria: what must be true for it to be done, \
                          its parent, its sub-issues and its relations to others.",
            writes: false,
            input: || required(json!({ "issue": { "type": "string", "description": ISSUE } }), &["issue"]),
            run: |ctx, args| Box::pin(get_issue(ctx, args)),
        },
        Tool {
            name: "create_issue",
            description: "Create an issue in a team this member is in.",
            writes: true,
            input: || {
                required(
                    json!({
                        "team": { "type": "string", "description": "Key (ENG) or id of the team." },
                        "title": { "type": "string" },
                        "description": { "type": "string", "description": "Markdown." },
                        "state": { "type": "string", "description": "Id or name of one of the team's states." },
                        "priority": { "enum": ["none", "urgent", "high", "medium", "low"] },
                        "estimate": { "type": "integer", "minimum": 0, "maximum": 255 },
                        "due_date": { "type": "string", "description": DAY },
                        "assignee": { "type": "string", "description": "Id of a member of the team, or `me`." },
                        "labels": { "type": "array", "items": { "type": "string" }, "description": "Ids of labels." },
                        "parent": { "type": "string", "description": "The issue it is a sub-issue of: ENG-42 or id." },
                        "project": { "type": "string", "description": "Id of a project." },
                        "milestone": { "type": "string", "description": "Id of a milestone of that project, from get_project." },
                        "cycle": { "type": "string", "description": "Id of a cycle of the team, not over." },
                        "criteria": { "type": "array", "items": { "type": "string" }, "maxItems": 20,
                            "description": "What must be true for it to be done, each one checkable, on one line." },
                    }),
                    &["team", "title"],
                )
            },
            run: |ctx, args| Box::pin(create_issue(ctx, args)),
        },
        Tool {
            name: "update_issue",
            description: "Change an issue. Fields left out keep their value; `null` empties those that take it.",
            writes: true,
            input: || {
                required(
                    json!({
                        "issue": { "type": "string", "description": ISSUE },
                        "title": { "type": "string" },
                        "team": { "type": "string",
                            "description": "Key (ENG) or id of a team this member is in. Moves the issue there: it gets a \
                                            new identifier, and the old one still works. It leaves its cycle and loses \
                                            the labels of the old team. Without `state`, it takes the closest one. \
                                            Refused when its assignee is not in the new team: give another `assignee`, \
                                            or null, in the same call." },
                        "state": { "type": "string",
                            "description": "Id or name of one of the team's states: the new team's, with `team`." },
                        "priority": { "enum": ["none", "urgent", "high", "medium", "low"] },
                        "estimate": { "type": ["integer", "null"], "minimum": 0, "maximum": 255 },
                        "due_date": { "type": ["string", "null"], "description": DAY },
                        "assignee": { "type": ["string", "null"], "description": "Id of a member of the team, or `me`." },
                        "labels": { "type": "array", "items": { "type": "string" }, "description": "All its labels: ids." },
                        "parent": { "type": ["string", "null"],
                            "description": "The issue it is a sub-issue of: ENG-42 or id." },
                        "project": { "type": ["string", "null"],
                            "description": "Id of a project. Another one takes the issue out of its milestone." },
                        "milestone": { "type": ["string", "null"],
                            "description": "Id of a milestone of the project it has then, from get_project." },
                        "cycle": { "type": ["string", "null"], "description": "Id of a cycle of the team, not over." },
                        "criteria": {
                            "type": "array",
                            "items": { "type": "object", "required": ["text"], "properties": {
                                "id": { "type": "string", "description": "Of a criterion that stays. Left out: a new one." },
                                "text": { "type": "string" },
                            }},
                            "description": "All its criteria, in order: those left out are removed. Not for agents.",
                        },
                    }),
                    &["issue"],
                )
            },
            run: |ctx, args| Box::pin(update_issue(ctx, args)),
        },
        Tool {
            name: "list_comments",
            description: "Read the comments of an issue, oldest first, in Markdown.",
            writes: false,
            input: || required(json!({ "issue": { "type": "string", "description": ISSUE } }), &["issue"]),
            run: |ctx, args| Box::pin(list_comments(ctx, args)),
        },
        Tool {
            name: "comment_issue",
            description: "Comment an issue, or answer a comment.",
            writes: true,
            input: || {
                required(
                    json!({
                        "issue": { "type": "string", "description": ISSUE },
                        "body": { "type": "string", "description": "Markdown." },
                        "parent": { "type": "string", "description": "Id of the comment it answers." },
                    }),
                    &["issue", "body"],
                )
            },
            run: |ctx, args| Box::pin(comment_issue(ctx, args)),
        },
        Tool {
            name: "list_teams",
            description: "The teams this member sees.",
            writes: false,
            input: || object(json!({})),
            run: |ctx, _| Box::pin(list_teams(ctx)),
        },
        Tool {
            name: "list_projects",
            description: "The projects of the teams this member sees, with their git repositories. get_project gives the \
                          milestones of one.",
            writes: false,
            input: || object(json!({})),
            run: |ctx, _| Box::pin(list_projects(ctx)),
        },
        Tool {
            name: "list_initiatives",
            description: "The initiatives of the workspace: goals that group projects, with the progress of those \
                          this member sees.",
            writes: false,
            input: || object(json!({})),
            run: |ctx, _| Box::pin(list_initiatives(ctx)),
        },
        Tool {
            name: "list_docs",
            description: "The docs this member sees, the last changed first, without their text: read one with \
                          get_document.",
            writes: false,
            input: || object(json!({})),
            run: |ctx, _| Box::pin(list_docs(ctx)),
        },
        Tool {
            name: "list_cycles",
            description: "The cycles of a team, first first.",
            writes: false,
            input: || required(json!({ "team": { "type": "string", "description": "Key (ENG) or id." } }), &["team"]),
            run: |ctx, args| Box::pin(list_cycles(ctx, args)),
        },
        Tool {
            name: "list_labels",
            description: "The shared labels and those of the teams this member sees.",
            writes: false,
            input: || object(json!({})),
            run: |ctx, _| Box::pin(list_labels(ctx)),
        },
        Tool {
            name: "list_members",
            description: "The people of the workspace. Not for guests.",
            writes: false,
            input: || object(json!({})),
            run: |ctx, _| Box::pin(list_members(ctx)),
        },
        Tool {
            name: "list_agents",
            description: "The agents this member may start: assign them an issue to start a session.",
            writes: false,
            input: || object(json!({})),
            run: |ctx, _| Box::pin(list_agents(ctx)),
        },
        Tool {
            name: "read_inbox",
            description: "What this member is told about, the last first.",
            writes: false,
            input: || object(json!({})),
            run: |ctx, _| Box::pin(read_inbox(ctx)),
        },
    ]
}

pub(super) const ISSUE: &str = "Identifier, such as ENG-42, or id of the issue.";
pub(super) const DAY: &str = "Such as 2026-12-31.";

pub(super) fn object(properties: Value) -> Value {
    json!({ "type": "object", "properties": properties })
}

pub(super) fn required(properties: Value, names: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": names })
}

pub(super) fn args<T: DeserializeOwned>(args: Value) -> Result<T, Refusal> {
    serde_json::from_value(args).map_err(|e| Refusal::invalid(e.to_string()))
}

pub(super) fn done(text: String, data: impl Serialize) -> Result<Done, Refusal> {
    let data = serde_json::to_value(data)
        .map_err(|_| Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong."))?;
    Ok(Done { text, data })
}

/// A list, under its name: structured content is an object.
pub(super) fn listed<T: Serialize>(name: &'static str, list: Vec<T>, text: String) -> Result<Done, Refusal> {
    done(text, BTreeMap::from([(name, list)]))
}

pub(super) fn lines(head: String, rows: impl Iterator<Item = String>) -> String {
    once(head).chain(rows).collect::<Vec<_>>().join("\n")
}

pub(super) fn take(args: &mut Value, name: &str) -> Option<Value> {
    args.as_object_mut()?.remove(name)
}

pub(super) fn text_of(value: Option<Value>) -> Option<String> {
    value.as_ref().and_then(Value::as_str).map(str::to_owned)
}

/// A team they see, by key or id.
pub(super) async fn team(ctx: &Ctx, given: &str) -> Result<bento_domain::Team, Refusal> {
    let (stores, workspace) = (&ctx.stores, &ctx.workspace);
    if let Ok(id) = Uuid::try_parse(given) {
        return seen(stores, workspace, TeamId(id)).await;
    }
    let list = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| Refusal::failed(&e))?;
    list.into_iter().find(|t| t.details.key.to_string().eq_ignore_ascii_case(given)).ok_or_else(not_found)
}

/// The id of a state of the team, by id or name.
async fn state(ctx: &Ctx, team: TeamId, given: &str) -> Result<WorkflowStateId, Refusal> {
    let states = ctx.stores.teams.states(ctx.workspace.id, team).await.map_err(|e| Refusal::failed(&e))?;
    let found = states.into_iter().find(|s| s.id.to_string() == given || s.name.eq_ignore_ascii_case(given));
    found.map(|s| s.id).ok_or_else(|| Refusal::invalid(STATE_INVALID))
}

fn member(ctx: &Ctx, given: &str) -> Result<MemberId, Refusal> {
    if given == "me" {
        return Ok(ctx.workspace.member);
    }
    Uuid::try_parse(given).map(MemberId).map_err(|_| Refusal::invalid("The assignee is not a member of this team."))
}

/// `me`, where the REST body takes the id of a member.
pub(super) fn me(ctx: &Ctx, args: &mut Value, field: &str) {
    if let Some(slot) = args.get_mut(field)
        && slot.as_str() == Some("me")
    {
        *slot = ctx.workspace.member.to_string().into();
    }
}

/// Names the REST body takes as ids, given by key, name or `me`.
async fn resolve(ctx: &Ctx, args: &mut Value, team: TeamId) -> Result<(), Refusal> {
    if let Some(slot) = args.get_mut("state")
        && let Some(given) = slot.as_str()
    {
        *slot = state(ctx, team, given).await?.to_string().into();
    }
    me(ctx, args, "assignee");
    Ok(())
}

fn line(issue: &Issue) -> String {
    format!("{} {}", issue.identifier, issue.title)
}

/// Its criteria, under its text and in its data. Nothing more without any.
pub(super) fn with_criteria(mut done: Done, criteria: &[Criterion]) -> Done {
    if criteria.is_empty() {
        return done;
    }
    let rows = criteria.iter().map(|c| format!("- {} (id {})", c.text, c.id));
    done.text = lines(format!("{}\nDone when:", done.text), rows);
    if let Some(data) = done.data.as_object_mut() {
        data.insert("criteria".into(), json!(criteria));
    }
    done
}

/// The issues around it, under its text and in its data. Nothing more without any.
fn with_related(mut done: Done, around: &IssueLinks) -> Done {
    if let Some(parent) = &around.parent {
        done.text = format!("{}\nSub-issue of {}", done.text, line(parent));
    }
    if !around.children.is_empty() {
        let rows = around.children.iter().map(|child| format!("- {}", line(child)));
        done.text = lines(format!("{}\nSub-issues:", done.text), rows);
        if let Some(data) = done.data.as_object_mut() {
            data.insert("children".into(), json!(around.children));
        }
    }
    if !around.relations.is_empty() {
        done.text = lines(format!("{}\nRelations:", done.text), related(around));
        if let Some(data) = done.data.as_object_mut() {
            data.insert("relations".into(), json!(around.relations));
        }
    }
    done
}

pub(super) fn related(around: &IssueLinks) -> impl Iterator<Item = String> {
    around.relations.iter().map(|r| format!("- {} {}", r.kind.name(), line(&r.issue)))
}

fn issue_done(verb: &str, issue: Issue) -> Result<Done, Refusal> {
    let head = format!("{verb} {} (id {}).", line(&issue), issue.id);
    let description = issue.description.as_deref().filter(|d| !d.is_empty()).map(|d| format!("\n{d}"));
    done(lines(head, description.into_iter()), issue)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    text: Option<String>,
    team: Option<String>,
    state: Option<String>,
    assignee: Option<String>,
    label: Option<LabelId>,
    project: Option<ProjectId>,
    cycle: Option<CycleId>,
    before: Option<IssueId>,
}

async fn search_issues(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let given: Search = args(given)?;
    let (stores, workspace) = (&ctx.stores, &ctx.workspace);
    let one = match given.team.as_deref() {
        Some(key) => Some(team(ctx, key).await?.id),
        None => None,
    };
    let teams = match one {
        Some(id) => vec![id],
        None => {
            let list = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| Refusal::failed(&e))?;
            list.into_iter().map(|t| t.id).collect()
        }
    };
    let state = match (given.state.as_deref(), one) {
        (Some(given), Some(team)) => Some(state(ctx, team, given).await?),
        (Some(given), None) => {
            Some(Uuid::try_parse(given).map(WorkflowStateId).map_err(|_| Refusal::invalid(STATE_NEEDS_TEAM))?)
        }
        (None, _) => None,
    };
    let among = match given.text.as_deref() {
        Some(text) => Some(search::issues_with(stores, workspace, &teams, text).await?),
        None => None,
    };
    let filter = IssueFilter {
        teams,
        among,
        state,
        assignee: given.assignee.as_deref().map(|m| member(ctx, m)).transpose()?,
        label: given.label,
        project: given.project,
        cycle: given.cycle,
        ..IssueFilter::default()
    };
    let IssuePage { issues, next } = issues::page(stores, workspace, &filter, given.before).await?.0;
    let rows = issues.iter().map(|issue| format!("{} (id {})", line(issue), issue.id));
    let more = next.as_ref().map(|next| format!("More: search again with before {next}."));
    let text = lines(format!("{} issues.", issues.len()), rows.chain(more));
    done(text, IssuePage { issues, next })
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    issue: String,
}

async fn issue_criteria(ctx: &Ctx, id: &str) -> Result<Vec<Criterion>, Refusal> {
    let id = Uuid::try_parse(id).map(IssueId).map_err(|_| not_found())?;
    Ok(issues::criteria_of(&ctx.stores, &ctx.workspace, id).await?.0)
}

async fn get_issue(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Named { issue } = args(given)?;
    let (issue, description, _) = issues::find(&ctx.stores, &ctx.workspace, &issue).await?;
    let issue_id = issue.id;
    let links = ctx.stores.links.list(ctx.workspace.id, issue.id).await.map_err(|e| Refusal::failed(&e))?;
    let criteria = issues::criteria_of(&ctx.stores, &ctx.workspace, issue.id).await?.0;
    let around = issues::links(&ctx.stores, &ctx.workspace, &issue).await?.0;
    let mut done = with_criteria(issue_done("", issues::full(issue, description))?, &criteria);
    done = with_related(done, &around);
    let sessions = ctx.stores.sessions.sessions(ctx.workspace.id, issue_id).await.map_err(|e| Refusal::failed(&e))?;
    if let Some(run) = sessions.into_iter().map(session_body).find(|run| !run.evidence.is_empty()) {
        let rows = run.evidence.iter().map(|e| {
            let old = if e.reworded { ", for an earlier wording" } else { "" };
            let late = if e.outdated { ", on an earlier commit" } else { "" };
            let result = json!(e.result);
            format!("- {}: {}{old}{late}. {}", e.wording, result.as_str().unwrap_or_default(), e.text)
        });
        done.text = lines(format!("{}\nThe last run says, not checked by anyone:", done.text), rows);
        if let Some(data) = done.data.as_object_mut() {
            data.insert("evidence".into(), json!({ "session": run.id, "agent": run.agent, "proofs": run.evidence }));
        }
    }
    let rows = links.iter().map(|l| {
        let title = l.title.as_deref().map(|t| format!(" {t}")).unwrap_or_default();
        let state =
            [l.state.map(|s| s.as_str()), Some(l.ci_status).filter(|c| *c != CiStatus::None).map(|c| c.as_str())];
        let state = state.into_iter().flatten().collect::<Vec<_>>().join(", ");
        let state = if state.is_empty() { state } else { format!(" ({state})") };
        format!("- {} {}{title}{state}: {}", l.provider.as_str(), l.kind.as_str(), l.url)
    });
    if !links.is_empty() {
        done.text = lines(format!("{}\nLinks:", done.text), rows);
    }
    Ok(done)
}

async fn create_issue(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    let key = text_of(take(&mut given, "team")).ok_or_else(|| Refusal::invalid(TEAM_MISSING))?;
    let team = team(ctx, &key).await?.id;
    resolve(ctx, &mut given, team).await?;
    let new: NewIssue = args(given)?;
    let issue = issues::create(&ctx.stores, &ctx.workspace, team, (new, false)).await?.0;
    let criteria = issue_criteria(ctx, &issue.id).await?;
    Ok(with_criteria(issue_done("Created", issue)?, &criteria))
}

async fn update_issue(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    let name = text_of(take(&mut given, "issue")).ok_or_else(|| Refusal::invalid(ISSUE))?;
    let (issue, ..) = issues::find(&ctx.stores, &ctx.workspace, &name).await?;
    let team = match given.get_mut("team") {
        Some(slot) => {
            let moved = team(ctx, slot.as_str().unwrap_or_default()).await?.id;
            *slot = moved.to_string().into();
            moved
        }
        None => issue.team,
    };
    resolve(ctx, &mut given, team).await?;
    let criteria = take(&mut given, "criteria").map(args::<Vec<CriterionDraft>>).transpose()?;
    let change: IssueChange = args(given)?;
    if let Some(criteria) = criteria {
        issues::write_criteria(&ctx.stores, &ctx.workspace, &name, (criteria, false)).await?;
    }
    let issue = issues::change(&ctx.stores, &ctx.workspace, &name, (change, false)).await?.0;
    let criteria = issue_criteria(ctx, &issue.id).await?;
    Ok(with_criteria(issue_done("Saved", issue)?, &criteria))
}

async fn list_comments(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Named { issue } = args(given)?;
    let list = comments::list(&ctx.stores, &ctx.workspace, &issue).await?.0;
    let text = lines(
        format!("{} comments on {issue}.", list.len()),
        list.iter().map(|c| format!("{} by {} at {}: {}", c.id, c.author, c.created_at, c.body)),
    );
    listed("comments", list, text)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Commented {
    issue: String,
    #[serde(flatten)]
    comment: NewComment,
}

async fn comment_issue(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Commented { issue, comment } = args(given)?;
    let comment = comments::create(&ctx.stores, &ctx.workspace, &issue, &comment).await?.0;
    done(format!("Commented on {issue} (comment {}).", comment.id), comment)
}

async fn list_teams(ctx: &Ctx) -> Result<Done, Refusal> {
    let list = teams::list(&ctx.stores, &ctx.workspace).await?.0;
    let text =
        lines(format!("{} teams.", list.len()), list.iter().map(|t| format!("{} {} (id {})", t.key, t.name, t.id)));
    listed("teams", list, text)
}

async fn list_projects(ctx: &Ctx) -> Result<Done, Refusal> {
    let list = projects::list(&ctx.stores, &ctx.workspace).await?.0;
    let text = lines(
        format!("{} projects.", list.len()),
        list.iter().map(|p| {
            let repositories = p.repositories.iter().map(|r| format!(", {}", r.address)).collect::<String>();
            format!("{} (id {}){repositories}", p.name, p.id)
        }),
    );
    listed("projects", list, text)
}

async fn list_initiatives(ctx: &Ctx) -> Result<Done, Refusal> {
    let list = initiatives::list_initiatives(&ctx.stores, &ctx.workspace).await?.0;
    let rows = list.iter().map(|i| {
        let target = i.target_date.as_deref().map(|day| format!(", target {day}")).unwrap_or_default();
        format!(
            "{}, {}{target}, {} projects, {}% done (id {})",
            i.name,
            i.status.name(),
            i.projects.len(),
            i.progress.percent(),
            i.id
        )
    });
    let text = lines(format!("{} initiatives.", list.len()), rows);
    listed("initiatives", list, text)
}

async fn list_docs(ctx: &Ctx) -> Result<Done, Refusal> {
    let list = initiatives::list_docs(&ctx.stores, &ctx.workspace).await?.0;
    let rows = list.iter().map(|d| {
        let of = match (&d.project, &d.initiative) {
            (Some(project), _) => format!(", of project {project}"),
            (None, Some(initiative)) => format!(", of initiative {initiative}"),
            (None, None) => String::new(),
        };
        format!("{}{of} (document doc:{})", d.title, d.id)
    });
    let text = lines(format!("{} docs.", list.len()), rows);
    listed("docs", list, text)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct OfTeam {
    team: String,
}

async fn list_cycles(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let OfTeam { team: key } = args(given)?;
    let team = team(ctx, &key).await?;
    let cycles = cycles::answer(&ctx.stores, &ctx.workspace, team.id).await?.0;
    let rows = cycles.cycles.iter().map(|c| {
        let name = c.name.as_deref().map(|name| format!(" {name}")).unwrap_or_default();
        format!("Cycle {}{name}, {} to {}, {:?} (id {})", c.number, c.starts_on, c.ends_on, c.state, c.id)
    });
    let text = lines(format!("{} cycles.", cycles.cycles.len()), rows);
    done(text, cycles)
}

async fn list_labels(ctx: &Ctx) -> Result<Done, Refusal> {
    let all = labels::all(&ctx.stores, &ctx.workspace).await?.0;
    let text =
        lines(format!("{} labels.", all.labels.len()), all.labels.iter().map(|l| format!("{} (id {})", l.name, l.id)));
    done(text, all)
}

async fn list_members(ctx: &Ctx) -> Result<Done, Refusal> {
    members::not_guest(&ctx.workspace)?;
    let list = members::members(&ctx.stores, ctx.workspace.id).await?.0;
    let rows = list.iter().map(|m| format!("{} <{}>, {:?} (id {})", m.name, m.email, m.role, m.id));
    let text = lines(format!("{} members.", list.len()), rows);
    listed("members", list, text)
}

async fn list_agents(ctx: &Ctx) -> Result<Done, Refusal> {
    let mut list = agents::list(&ctx.stores, &ctx.workspace).await?.0;
    list.retain(|agent| agent.may_start);
    let rows = list.iter().map(|a| format!("{}, {:?} (id {})", a.name, a.mode, a.id));
    let text = lines(format!("{} agents.", list.len()), rows);
    listed("agents", list, text)
}

async fn read_inbox(ctx: &Ctx) -> Result<Done, Refusal> {
    let list = inbox::list(&ctx.stores, &ctx.workspace).await?.0;
    let unread = list.iter().filter(|n| n.read_at.is_none()).count();
    let rows = list.iter().map(|n| {
        let about = n.issue.as_ref().map(|i| format!("{} {}", i.identifier, i.title)).unwrap_or_default();
        let new = if n.read_at.is_none() { " (unread)" } else { "" };
        format!("{:?}: {about}{new}", n.kind)
    });
    let text = lines(format!("{} notifications, {unread} unread.", list.len()), rows);
    listed("notifications", list, text)
}
