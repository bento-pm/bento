//! What may merge without a person (#319, ADR-0040). Only an admin signed in to Bento writes the rules: never an API
//! key, an application nor an agent. Whoever sees an issue reads what they say of it.

use actix_web::http::StatusCode;
use actix_web::web::{Data, Json, Path};
use actix_web::{HttpRequest, HttpResponse, delete, get, patch, post, put};
use bento_api::{MergeRule, MergeRuleDetails, MergeRuleSaid, MergeRules, MergeRuling, Problem, SwitchMergeRule, rules};
use bento_domain::ports::StoreError;
use bento_domain::{
    AgentSessionId, Doubt, Doubted, ExternalLink, LinkState, MERGE_RULE_TRIALS, MergeCandidate, MergeRuleId, Workspace,
    WorkspaceId, attachment_key, touched, valid_merge_path,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::issues::find;
use super::links::to_api;
use super::members::admin;
use super::teams::own_workspace;
use super::{Answer, Refusal};
use crate::Stores;
use crate::storage::Storage;

/// What `bento-git` keeps of a diff is under 1 MiB.
const DIFF_BYTES: i64 = 2 * 1024 * 1024;

fn refusal(e: &StoreError) -> Refusal {
    match e {
        StoreError::NotFound => Refusal::new(StatusCode::NOT_FOUND, "No such rule."),
        StoreError::Invalid(what) if what == "tried" => Refusal::new(
            StatusCode::CONFLICT,
            format!("A rule is turned on once it was compared to {MERGE_RULE_TRIALS} reviews by people."),
        ),
        StoreError::Invalid(what) if what == "forge" => {
            Refusal::invalid("Choose an agent of this workspace that no rule names.")
        }
        StoreError::Invalid(what) if what == "agents" => {
            Refusal::invalid("Choose agents of this workspace, and not the one bento-git writes as.")
        }
        StoreError::Invalid(what) if what == "labels" => Refusal::invalid("One of these labels is gone."),
        e => Refusal::failed(e),
    }
}

/// Lets the rules look at a merge request whose link was just written, and gives the link as it is then. Without effect
/// but for the account they believe. Anyone else is not told of a merge a rule asked for: nobody looked at it again.
pub(super) async fn judged(
    (stores, files): (&Stores, &Storage),
    workspace: &Workspace,
    identifier: &str,
    mut link: ExternalLink,
    session: Option<AgentSessionId>,
) -> Result<ExternalLink, Refusal> {
    let ruling = stores.merge_rules.merge_ruling(workspace.id).await.map_err(|e| Refusal::failed(&e))?;
    if ruling.forge != Some(workspace.member) {
        link.merge.take_if(|merge| merge.rule.is_some());
        return Ok(link);
    }
    // A draft is judged too: it calls off what was asked before it became one.
    if matches!(link.state, Some(LinkState::Merged | LinkState::Closed)) {
        return Ok(link);
    }
    let (diff, read) = match read_diff(stores, files, workspace, &link).await {
        Some(bytes) => {
            let read = std::str::from_utf8(&bytes).map_err(|_| Doubted::from(Doubt::Unreadable)).and_then(touched);
            (hex::encode(Sha256::digest(&bytes)), read)
        }
        None => (String::new(), Err(Doubt::NoDiff.into())),
    };
    let (issue, url) = (link.issue, link.url.clone());
    let base = crate::workspace::public_url();
    let candidate = MergeCandidate {
        by: workspace.member,
        link,
        session,
        touched: read,
        diff,
        place: format!("{}/{}/issue/{identifier}", base.trim_end_matches('/'), workspace.url_key),
    };
    stores.merge_rules.judge(workspace.id, &candidate).await.map_err(|e| Refusal::failed(&e))?;
    let links = stores.links.list(workspace.id, issue).await.map_err(|e| Refusal::failed(&e))?;
    links.into_iter().find(|link| link.url == url).ok_or_else(super::teams::not_found)
}

pub(super) async fn read_diff(
    stores: &Stores,
    files: &Storage,
    workspace: &Workspace,
    link: &ExternalLink,
) -> Option<Vec<u8>> {
    let attachment = stores.attachments.read(workspace.id, link.attachment?).await.ok()?;
    if attachment.size > DIFF_BYTES {
        return None;
    }
    Some(files.get(&attachment_key(workspace.id, attachment.id)).await?.to_vec())
}

fn ids<T>(sent: &[String], of: fn(Uuid) -> T) -> Result<Vec<T>, Refusal> {
    let mut read: Vec<Uuid> = sent
        .iter()
        .map(|id| id.parse())
        .collect::<Result<_, _>>()
        .map_err(|_| Refusal::invalid(rules::MERGE_RULE_INVALID))?;
    read.sort_unstable();
    read.dedup();
    Ok(read.into_iter().map(of).collect())
}

fn paths(sent: Vec<String>) -> Result<Vec<String>, Refusal> {
    let read: Vec<String> = sent.iter().map(|path| path.trim().to_owned()).collect();
    if read.len() > rules::MERGE_PATHS_MAX || !read.iter().all(|path| valid_merge_path(path)) {
        return Err(Refusal::invalid(rules::MERGE_PATH_INVALID));
    }
    Ok(read)
}

fn valid(sent: MergeRuleDetails) -> Result<bento_domain::MergeRuleDetails, Refusal> {
    let name = sent.name.trim();
    // It is signed with it, in the merge commit too.
    let named = !name.is_empty() && name.chars().count() <= 100 && !name.chars().any(char::is_control);
    let all = !sent.agents.is_empty() && !sent.labels.is_empty() && !sent.paths.is_empty();
    let few = sent.agents.len() <= rules::MERGE_PATHS_MAX && sent.labels.len() <= rules::MERGE_PATHS_MAX;
    if !named || !all || !few || !(1..=rules::MERGE_LINES_MAX).contains(&sent.max_lines) {
        return Err(Refusal::invalid(rules::MERGE_RULE_INVALID));
    }
    Ok(bento_domain::MergeRuleDetails {
        name: name.to_owned(),
        agents: ids(&sent.agents, bento_domain::MemberId)?,
        labels: ids(&sent.labels, bento_domain::LabelId)?,
        paths: paths(sent.paths)?,
        max_lines: sent.max_lines,
        lock_files: sent.lock_files,
    })
}

fn body(rule: bento_domain::MergeRule) -> MergeRule {
    let details = rule.details;
    MergeRule {
        id: rule.id.to_string(),
        details: MergeRuleDetails {
            name: details.name,
            agents: details.agents.iter().map(ToString::to_string).collect(),
            labels: details.labels.iter().map(ToString::to_string).collect(),
            paths: details.paths,
            max_lines: details.max_lines,
            lock_files: details.lock_files,
        },
        on: rule.on,
        author: rule.author.to_string(),
        tried: rule.tried,
        agreed: rule.agreed,
    }
}

async fn answer(stores: &Stores, workspace: WorkspaceId) -> Answer<MergeRules> {
    let ruling = stores.merge_rules.merge_ruling(workspace).await.map_err(|e| Refusal::failed(&e))?;
    let list = stores.merge_rules.merge_rules(workspace).await.map_err(|e| Refusal::failed(&e))?;
    Ok(Json(MergeRules {
        ruling: MergeRuling {
            stopped: ruling.stopped,
            forge: ruling.forge.map(|forge| forge.to_string()),
            person_paths: ruling.person_paths,
        },
        rules: list.into_iter().map(body).collect(),
        trials: MERGE_RULE_TRIALS,
    }))
}

/// Read what may merge without a person
///
/// For the admins of the workspace.
#[utoipa::path(tag = "merge-rules", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "The rules, and how often each agreed with people", body = MergeRules),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
), security(("session" = [])))]
#[get("/api/v1/workspaces/{id}/merge-rules")]
pub async fn read_merge_rules(req: HttpRequest, stores: Data<Stores>, id: Path<WorkspaceId>) -> Answer<MergeRules> {
    let workspace = admin(&req, &stores, *id).await?;
    answer(&stores, workspace.id).await
}

/// Set what holds for all the rules
///
/// Stops them all, says which agent `bento-git` writes as, and which paths always need a person. It counts at once: the
/// merges that rules asked for and that are not done yet are called off, then judged again.
#[utoipa::path(tag = "merge-rules", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Saved", body = MergeRules),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "A path is not valid, or not an agent, or one that a rule names", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/workspaces/{id}/merge-rules")]
pub async fn set_merge_ruling(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    sent: Json<MergeRuling>,
) -> Answer<MergeRules> {
    let workspace = admin(&req, &stores, *id).await?;
    let sent = sent.into_inner();
    let forge = ids(sent.forge.as_slice(), bento_domain::MemberId)?.pop();
    let new = bento_domain::MergeRuling { stopped: sent.stopped, forge, person_paths: paths(sent.person_paths)? };
    let set = stores.merge_rules.set_merge_ruling(workspace.id, workspace.member, &new).await;
    set.map_err(|e| refusal(&e))?;
    answer(&stores, workspace.id).await
}

/// Write a rule
///
/// It starts in dry run: on each merge request it only says what it would have done.
#[utoipa::path(tag = "merge-rules", params(("id" = String, Path, description = "Id of the workspace")), responses(
    (status = 200, description = "Saved, in dry run", body = MergeRules),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "Not a member of this workspace", body = Problem),
    (status = 422, description = "A part is missing or not valid, or there are 50 already", body = Problem),
), security(("session" = [])))]
#[post("/api/v1/workspaces/{id}/merge-rules")]
pub async fn create_merge_rule(
    req: HttpRequest,
    stores: Data<Stores>,
    id: Path<WorkspaceId>,
    sent: Json<MergeRuleDetails>,
) -> Answer<MergeRules> {
    let workspace = admin(&req, &stores, *id).await?;
    let details = valid(sent.into_inner())?;
    let there = stores.merge_rules.merge_rules(workspace.id).await.map_err(|e| Refusal::failed(&e))?;
    if there.len() >= rules::MERGE_RULES_MAX {
        return Err(Refusal::invalid("There are 50 rules already."));
    }
    let saved = stores.merge_rules.write_merge_rule(workspace.id, workspace.member, None, &details).await;
    saved.map_err(|e| refusal(&e))?;
    answer(&stores, workspace.id).await
}

/// Rewrite a rule
///
/// It is another rule then: back in dry run, compared to nobody yet.
#[utoipa::path(tag = "merge-rules", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("rule" = String, Path, description = "Id of the rule"),
), responses(
    (status = 200, description = "Saved, in dry run", body = MergeRules),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such rule", body = Problem),
    (status = 422, description = "A part is missing or not valid", body = Problem),
), security(("session" = [])))]
#[put("/api/v1/workspaces/{id}/merge-rules/{rule}")]
pub async fn change_merge_rule(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, Uuid)>,
    sent: Json<MergeRuleDetails>,
) -> Answer<MergeRules> {
    let (id, rule) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    let details = valid(sent.into_inner())?;
    let rule = Some(MergeRuleId(rule));
    let saved = stores.merge_rules.write_merge_rule(workspace.id, workspace.member, rule, &details).await;
    saved.map_err(|e| refusal(&e))?;
    answer(&stores, workspace.id).await
}

/// Turn a rule on or off
///
/// On, it approves and merges by itself. Only once people decided on 20 commits it would have approved. Off counts at
/// once: it goes back to dry run, and a merge it asked for that is not done yet is called off.
#[utoipa::path(tag = "merge-rules", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("rule" = String, Path, description = "Id of the rule"),
), responses(
    (status = 200, description = "Saved", body = MergeRules),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such rule", body = Problem),
    (status = 409, description = "It was not compared to enough reviews yet", body = Problem),
), security(("session" = [])))]
#[patch("/api/v1/workspaces/{id}/merge-rules/{rule}")]
pub async fn switch_merge_rule(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, Uuid)>,
    sent: Json<SwitchMergeRule>,
) -> Answer<MergeRules> {
    let (id, rule) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    let turned = stores.merge_rules.turn_merge_rule(workspace.id, workspace.member, MergeRuleId(rule), sent.on).await;
    turned.map_err(|e| refusal(&e))?;
    answer(&stores, workspace.id).await
}

/// Delete a rule
///
/// What it approved stays, signed with its name.
#[utoipa::path(tag = "merge-rules", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("rule" = String, Path, description = "Id of the rule"),
), responses(
    (status = 204, description = "Deleted"),
    (status = 403, description = "Not an admin of this workspace", body = Problem),
    (status = 404, description = "No such rule", body = Problem),
), security(("session" = [])))]
#[delete("/api/v1/workspaces/{id}/merge-rules/{rule}")]
pub async fn delete_merge_rule(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, Uuid)>,
) -> Result<HttpResponse, Refusal> {
    let (id, rule) = path.into_inner();
    let workspace = admin(&req, &stores, id).await?;
    let gone = stores.merge_rules.delete_merge_rule(workspace.id, workspace.member, MergeRuleId(rule)).await;
    gone.map_err(|e| refusal(&e))?;
    Ok(HttpResponse::NoContent().finish())
}

/// Read what the rules say of the merge requests of an issue
///
/// Those whose agents and labels are the ones of the issue, at each commit they looked at.
#[utoipa::path(tag = "merge-rules", params(
    ("id" = String, Path, description = "Id of the workspace"),
    ("issue" = String, Path, description = "Id or identifier of the issue, such as `ENG-123`"),
), responses(
    (status = 200, description = "Empty when no rule is about it", body = Vec<MergeRuleSaid>),
    (status = 404, description = "No such issue", body = Problem),
), security(("session" = []), ("api_key" = [])))]
#[get("/api/v1/workspaces/{id}/issues/{issue}/merge-rules")]
pub async fn read_merge_rules_say(
    req: HttpRequest,
    stores: Data<Stores>,
    path: Path<(WorkspaceId, String)>,
) -> Answer<Vec<MergeRuleSaid>> {
    let (id, name) = path.into_inner();
    let (issue, ..) = find(&stores, &own_workspace(&req, &stores, id).await?, &name).await?;
    let said = stores.merge_rules.merge_rules_say(id, issue.id).await.map_err(|e| Refusal::failed(&e))?;
    let said = said.into_iter().map(|said| {
        Ok(MergeRuleSaid {
            rule: said.rule.to_string(),
            name: said.name,
            url: said.url,
            head: said.head,
            doubt: said.doubt.as_ref().map(|doubted| to_api(doubted.why.as_str())).transpose()?,
            about: said.doubt.and_then(|doubted| doubted.about),
        })
    });
    Ok(Json(said.collect::<Result<_, Refusal>>()?))
}
