//! What issues are planned with: projects and their milestones, initiatives, labels and relations.

use bento_api::{
    Health, Initiative, InitiativeChange, MilestoneChange, NewInitiative, NewLabel, NewMilestone, NewProject,
    NewProjectUpdate, NewRelation, Project, ProjectChange, ProjectUpdate, ProjectUpdateChange, RelationKind,
};
use bento_domain::{InitiativeId, MilestoneId, ProjectId, ProjectUpdateId};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::work::{DAY, ISSUE, args, done, lines, listed, me, related, required, take, team, text_of};
use super::{Ctx, Done, Tool};
use crate::api::{Refusal, initiatives, issues, labels, project_updates, projects};

const PROJECT: &str = "Id of the project, from list_projects.";
const INITIATIVE: &str = "Id of an initiative, from list_initiatives.";
const MEMBER: &str = "Id of a member, or `me`.";
const COLOR: &str = "Such as #5e6ad2.";
const REPOSITORIES: &str = "Addresses of its git repositories, by HTTPS (https://github.com/owner/name) or SSH \
                            (git@github.com:owner/name.git), without a password or a token.";
const ALL_REPOSITORIES: &str = "Addresses of all its git repositories, by HTTPS or SSH: the list replaces the one it \
                                has. To add one, send those of get_project too; [] takes them all off.";
const ONE_OF: &str = "Give `project` to add a milestone to it, or `milestone` to change that one: not both.";

const ONE_UPDATE: &str = "Give `project` to post an update on it, or `update` to change that one: not both.";

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "get_project",
            description: "Read a project: its health, its description in Markdown, its git repositories, and its \
                          milestones, in order, with their ids. list_project_updates says how it goes.",
            writes: false,
            input: || required(json!({ "project": { "type": "string", "description": PROJECT } }), &["project"]),
            run: |ctx, args| Box::pin(get_project(ctx, args)),
        },
        Tool {
            name: "create_project",
            description: "Create a project: work with an end, shared by one team or several. Look in list_projects \
                          first: it may be there. Then add its steps with save_milestone. Not for guests.",
            writes: true,
            input: || {
                required(
                    json!({
                        "name": { "type": "string" },
                        "teams": { "type": "array", "items": { "type": "string" }, "minItems": 1,
                            "description": "Keys (ENG) or ids of its teams." },
                        "summary": { "type": "string", "description": "What it is, on one line." },
                        "description": { "type": "string", "description": "Markdown." },
                        "status": { "enum": ["backlog", "planned", "started", "paused", "completed", "canceled"],
                            "description": "Left out: backlog." },
                        "lead": { "type": "string", "description": MEMBER },
                        "initiative": { "type": "string", "description": INITIATIVE },
                        "repositories": { "type": "array", "items": { "type": "string" },
                            "description": REPOSITORIES },
                        "start_date": { "type": "string", "description": DAY },
                        "target_date": { "type": "string", "description": DAY },
                        "color": { "type": "string", "description": COLOR },
                    }),
                    &["name", "teams"],
                )
            },
            run: |ctx, args| Box::pin(create_project(ctx, args)),
        },
        Tool {
            name: "update_project",
            description: "Change a project. Fields left out keep their value; `null` empties those that take it. Its \
                          description changes with edit_document.",
            writes: true,
            input: || {
                required(
                    json!({
                        "project": { "type": "string", "description": PROJECT },
                        "name": { "type": "string" },
                        "teams": { "type": "array", "items": { "type": "string" }, "minItems": 1,
                            "description": "All its teams, by key (ENG) or id. One with issues in the project stays." },
                        "summary": { "type": "string", "description": "What it is, on one line." },
                        "status": { "enum": ["backlog", "planned", "started", "paused", "completed", "canceled"] },
                        "lead": { "type": ["string", "null"], "description": MEMBER },
                        "initiative": { "type": ["string", "null"], "description": INITIATIVE },
                        "repositories": { "type": "array", "items": { "type": "string" },
                            "description": ALL_REPOSITORIES },
                        "start_date": { "type": ["string", "null"], "description": DAY },
                        "target_date": { "type": ["string", "null"], "description": DAY },
                        "color": { "type": "string", "description": COLOR },
                    }),
                    &["project"],
                )
            },
            run: |ctx, args| Box::pin(update_project(ctx, args)),
        },
        Tool {
            name: "save_milestone",
            description: "Add a milestone, a step of a project, after the others: give `project` and `name`. Or change \
                          one: give `milestone` and what changes. Issues join it with update_issue.",
            writes: true,
            input: || {
                super::work::object(json!({
                    "project": { "type": "string", "description": "To add one: id of the project." },
                    "milestone": { "type": "string", "description": "To change one: its id, from get_project." },
                    "name": { "type": "string" },
                    "target_date": { "type": ["string", "null"], "description": DAY },
                    "position": { "type": "integer", "minimum": 0,
                        "description": "Only to change one: where it goes, from 0." },
                }))
            },
            run: |ctx, args| Box::pin(save_milestone(ctx, args)),
        },
        Tool {
            name: "list_project_updates",
            description: "What people said of how a project goes, the latest first: a health and a text in Markdown.",
            writes: false,
            input: || required(json!({ "project": { "type": "string", "description": PROJECT } }), &["project"]),
            run: |ctx, args| Box::pin(list_updates(ctx, args)),
        },
        Tool {
            name: "save_project_update",
            description: "Post an update on a project, in this member's name: give `project`, `health` and `body`. \
                          Everyone who sees the project reads it, so show it to the person first. Or change one they \
                          posted: give `update` and what changes. For the lead, and who may change the project.",
            writes: true,
            input: || {
                super::work::object(json!({
                    "project": { "type": "string", "description": "To post one: id of the project." },
                    "update": { "type": "string",
                        "description": "To change one: its id, from list_project_updates." },
                    "health": { "enum": Health::ALL },
                    "body": { "type": "string", "description": "Markdown." },
                }))
            },
            run: |ctx, args| Box::pin(save_update(ctx, args)),
        },
        Tool {
            name: "create_initiative",
            description: "Create an initiative: a goal of the workspace that groups projects. Look in list_initiatives \
                          first: it may be there. Projects join it with update_project. Not for guests.",
            writes: true,
            input: || {
                required(
                    json!({
                        "name": { "type": "string" },
                        "description": { "type": "string", "description": "Markdown." },
                        "status": { "enum": ["planned", "active", "completed", "canceled"],
                            "description": "Left out: planned." },
                        "owner": { "type": "string", "description": MEMBER },
                        "target_date": { "type": "string", "description": DAY },
                    }),
                    &["name"],
                )
            },
            run: |ctx, args| Box::pin(create_initiative(ctx, args)),
        },
        Tool {
            name: "update_initiative",
            description: "Change an initiative. Fields left out keep their value; `null` empties those that take it. \
                          Its description changes with edit_document.",
            writes: true,
            input: || {
                required(
                    json!({
                        "initiative": { "type": "string", "description": INITIATIVE },
                        "name": { "type": "string" },
                        "status": { "enum": ["planned", "active", "completed", "canceled"] },
                        "owner": { "type": ["string", "null"], "description": MEMBER },
                        "target_date": { "type": ["string", "null"], "description": DAY },
                    }),
                    &["initiative"],
                )
            },
            run: |ctx, args| Box::pin(update_initiative(ctx, args)),
        },
        Tool {
            name: "create_label",
            description: "Create a label for the issues of a team this member is in. Look in list_labels first: it may \
                          be there. Only admins create one without a team, shared by the whole workspace.",
            writes: true,
            input: || {
                required(
                    json!({
                        "name": { "type": "string" },
                        "color": { "type": "string", "description": COLOR },
                        "team": { "type": "string", "description": "Key (ENG) or id. Left out: a shared label." },
                        "group": { "type": "string", "description": "Id of a group of labels of the same team, from \
                            list_labels. An issue holds one label of a group at most." },
                    }),
                    &["name", "color"],
                )
            },
            run: |ctx, args| Box::pin(create_label(ctx, args)),
        },
        Tool {
            name: "relate_issues",
            description: "Say how an issue stands to another, such as ENG-1 `blocks` ENG-2, or take that back with \
                          `remove`. The answer lists its relations. For a sub-issue, set `parent` with update_issue.",
            writes: true,
            input: || {
                required(
                    json!({
                        "issue": { "type": "string", "description": ISSUE },
                        "kind": { "enum": RelationKind::ALL, "description": "Read as: `issue` kind `other`." },
                        "other": { "type": "string", "description": ISSUE },
                        "remove": { "type": "boolean", "description": "Take this relation off." },
                    }),
                    &["issue", "kind", "other"],
                )
            },
            run: |ctx, args| Box::pin(relate_issues(ctx, args)),
        },
    ]
}

/// What the tool changes, taken out of what the REST body holds.
fn id<T: DeserializeOwned>(given: &mut Value, name: &str, missing: &str) -> Result<T, Refusal> {
    args(take(given, name).ok_or_else(|| Refusal::invalid(missing))?)
}

/// Teams by key, where the REST body takes ids. It refuses the ones left as they are.
async fn team_ids(ctx: &Ctx, given: &mut Value) -> Result<(), Refusal> {
    let Some(slots) = given.get_mut("teams").and_then(Value::as_array_mut) else { return Ok(()) };
    let (stores, workspace) = (&ctx.stores, &ctx.workspace);
    let teams = stores.teams.list(workspace.id, workspace.member).await.map_err(|e| Refusal::failed(&e))?;
    for slot in slots {
        let key = slot.as_str().unwrap_or_default();
        if let Some(team) = teams.iter().find(|t| t.details.key.to_string().eq_ignore_ascii_case(key)) {
            *slot = team.id.to_string().into();
        }
    }
    Ok(())
}

fn target(day: Option<&str>) -> String {
    day.map(|day| format!(", target {day}")).unwrap_or_default()
}

fn project_done(verb: &str, project: Project) -> Result<Done, Refusal> {
    let head = format!(
        "{verb}{}, {}{}{}, {}% done (id {}).",
        project.name,
        project.status.name(),
        project.health.map(|health| format!(", {}", health.name().to_lowercase())).unwrap_or_default(),
        target(project.target_date.as_deref()),
        project.progress.percent(),
        project.id
    );
    let description = project.description.iter().filter(|text| !text.is_empty()).map(|text| format!("\n{text}"));
    let repositories = project.repositories.iter().map(|r| format!("Repository: {}", r.address));
    let milestones = project.milestones.as_deref().unwrap_or_default();
    let title = (!milestones.is_empty()).then(|| "\nMilestones:".to_owned());
    let rows = milestones.iter().map(|m| {
        format!("- {}{}, {}% done (id {})", m.name, target(m.target_date.as_deref()), m.progress.percent(), m.id)
    });
    done(lines(head, repositories.chain(description).chain(title).chain(rows)), project)
}

fn initiative_done(verb: &str, initiative: Initiative) -> Result<Done, Refusal> {
    let target = target(initiative.target_date.as_deref());
    done(
        format!("{verb} {}, {}{target} (id {}).", initiative.name, initiative.status.name(), initiative.id),
        initiative,
    )
}

async fn get_project(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    let project: ProjectId = id(&mut given, "project", PROJECT)?;
    project_done("", projects::answer(&ctx.stores, &ctx.workspace, project).await?.0)
}

async fn create_project(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    team_ids(ctx, &mut given).await?;
    me(ctx, &mut given, "lead");
    let new: NewProject = args(given)?;
    project_done("Created ", projects::create(&ctx.stores, &ctx.workspace, new).await?.0)
}

async fn update_project(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    let project: ProjectId = id(&mut given, "project", PROJECT)?;
    team_ids(ctx, &mut given).await?;
    me(ctx, &mut given, "lead");
    let change: ProjectChange = args(given)?;
    project_done("Saved ", projects::change(&ctx.stores, &ctx.workspace, project, change).await?.0)
}

async fn save_milestone(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    let (stores, workspace) = (&ctx.stores, &ctx.workspace);
    let project = match (take(&mut given, "project"), take(&mut given, "milestone")) {
        (Some(project), None) => {
            let new: NewMilestone = args(given)?;
            projects::add_milestone(stores, workspace, args(project)?, new).await?.0
        }
        (None, Some(milestone)) => {
            let milestone: MilestoneId = args(milestone)?;
            let change: MilestoneChange = args(given)?;
            projects::change_a_milestone(stores, workspace, milestone, change).await?.0
        }
        _ => return Err(Refusal::invalid(ONE_OF)),
    };
    project_done("Saved a milestone of ", project)
}

fn said(update: &ProjectUpdate) -> String {
    format!("{} by {} at {}, {}: {}", update.id, update.author, update.created_at, update.health.name(), update.body)
}

async fn list_updates(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    let project: ProjectId = id(&mut given, "project", PROJECT)?;
    let list = project_updates::list(&ctx.stores, &ctx.workspace, project).await?.0;
    let text = lines(format!("{} updates.", list.len()), list.iter().map(said));
    listed("updates", list, text)
}

async fn save_update(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    let (stores, workspace) = (&ctx.stores, &ctx.workspace);
    let update = match (take(&mut given, "project"), take(&mut given, "update")) {
        (Some(project), None) => {
            let new: NewProjectUpdate = args(given)?;
            project_updates::create(stores, workspace, args(project)?, &new).await?.0
        }
        (None, Some(update)) => {
            let update: ProjectUpdateId = args(update)?;
            let change: ProjectUpdateChange = args(given)?;
            project_updates::change_one(stores, workspace, update, &change).await?.0
        }
        _ => return Err(Refusal::invalid(ONE_UPDATE)),
    };
    done(format!("Saved the update {}", said(&update)), update)
}

async fn create_initiative(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    me(ctx, &mut given, "owner");
    let new: NewInitiative = args(given)?;
    initiative_done("Created", initiatives::create_one(&ctx.stores, &ctx.workspace, new).await?.0)
}

async fn update_initiative(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    let initiative: InitiativeId = id(&mut given, "initiative", INITIATIVE)?;
    me(ctx, &mut given, "owner");
    let change: InitiativeChange = args(given)?;
    initiative_done("Saved", initiatives::change_one(&ctx.stores, &ctx.workspace, initiative, change).await?.0)
}

async fn create_label(ctx: &Ctx, mut given: Value) -> Result<Done, Refusal> {
    if let Some(key) = text_of(given.get("team").cloned()) {
        let team = team(ctx, &key).await?.id;
        if let Some(slot) = given.get_mut("team") {
            *slot = team.to_string().into();
        }
    }
    let new: NewLabel = args(given)?;
    let label = labels::create(&ctx.stores, &ctx.workspace, new).await?.0;
    done(format!("Created {} (id {}).", label.name, label.id), label)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Related {
    issue: String,
    kind: RelationKind,
    other: String,
    #[serde(default)]
    remove: bool,
}

async fn relate_issues(ctx: &Ctx, given: Value) -> Result<Done, Refusal> {
    let Related { issue, kind, other, remove } = args(given)?;
    let (stores, workspace) = (&ctx.stores, &ctx.workspace);
    let links = if remove {
        let (other, ..) = issues::find(stores, workspace, &other).await?;
        issues::unrelate_from(stores, workspace, &issue, (kind, other.id)).await?.0
    } else {
        issues::relate_to(stores, workspace, &issue, NewRelation { kind, issue: other }).await?.0
    };
    done(lines(format!("{issue} has {} relations.", links.relations.len()), related(&links)), links)
}
