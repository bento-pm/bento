//! Brings the issues of GitHub into the projects that ask for them (ADR-0049), once or every few minutes.

use std::time::Duration;

use actix_web::web::Data;
use bento_api::rules;
use bento_domain::ports::StoreError;
use bento_domain::{GitHubComment, GitHubIssue, GitHubSync, GitHubSyncProblem, StateCategory};
use chrono::{DateTime, TimeDelta, Utc};
use serde::Deserialize;

use crate::Stores;
use crate::github::{GitHub, Problem};
use crate::webhooks::Seal;

/// Seconds a page of GitHub may take, before another server reads the repository instead.
const LEASE_SECONDS: u32 = 600;
/// Seconds between two readings of a repository that is followed.
const EVERY_SECONDS: u32 = 300;
/// A page of GitHub.
const PAGE: usize = 100;
const COMMENT_MAX: usize = 10_000;

#[derive(Deserialize)]
struct Issue {
    number: i64,
    html_url: String,
    title: String,
    body: Option<String>,
    state: String,
    state_reason: Option<String>,
    labels: Vec<Label>,
    created_at: DateTime<Utc>,
    closed_at: Option<DateTime<Utc>>,
    /// GitHub lists pull requests as issues.
    pull_request: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct Label {
    name: String,
    color: String,
}

#[derive(Deserialize)]
struct Comment {
    id: i64,
    html_url: String,
    issue_url: String,
    body: Option<String>,
    user: Option<User>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct User {
    login: String,
}

#[derive(Deserialize)]
struct Found {
    total_count: i32,
}

/// Why a reading ends early.
enum Stop {
    /// Someone stopped it, or its project is gone.
    Gone,
    Problem(GitHubSyncProblem),
}

impl From<Problem> for Stop {
    fn from(problem: Problem) -> Self {
        Self::Problem(match problem {
            Problem::Unknown => GitHubSyncProblem::NoAccess,
            Problem::Refused(_) | Problem::Silent => GitHubSyncProblem::Unreachable,
        })
    }
}

impl From<StoreError> for Stop {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::NotFound => Self::Gone,
            e => {
                tracing::error!(error = ?e, "cannot keep what comes from GitHub");
                Self::Problem(GitHubSyncProblem::Failed)
            }
        }
    }
}

/// Reads the repositories that are due, one after the other.
// ponytail: one at a time, a large one makes the others wait. Several of these loops can run at once, if it matters.
pub async fn run(stores: Data<Stores>, seal: Data<Option<Seal>>, github: Data<GitHub>) {
    loop {
        match read_next(&stores, seal.as_ref().as_ref(), &github).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => tracing::error!(error = ?e, "cannot read the repositories to sync, next try in a minute"),
        }
        tokio::select! {
            () = github.due.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(60)) => {}
        }
    }
}

/// Whether there was one.
pub async fn read_next(stores: &Stores, seal: Option<&Seal>, github: &GitHub) -> Result<bool, StoreError> {
    let Some(sync) = stores.github.take_github_sync(LEASE_SECONDS).await? else { return Ok(false) };
    // GitHub's clock may be behind: what is read twice changes nothing.
    let started = Utc::now().checked_sub_signed(TimeDelta::minutes(5)).unwrap_or_default();
    let mut skipped = 0;
    let outcome = match read(stores, seal, github, &sync, &mut skipped).await {
        Ok(()) => Ok(started),
        Err(Stop::Problem(problem)) => {
            tracing::warn!(repository = sync.repository, problem = problem.as_str(), "cannot read a repository");
            Err(problem)
        }
        Err(Stop::Gone) => return Ok(true),
    };
    stores.github.finish_github_sync(&sync, outcome, skipped, EVERY_SECONDS).await?;
    Ok(true)
}

async fn read(
    stores: &Stores,
    seal: Option<&Seal>,
    github: &GitHub,
    sync: &GitHubSync,
    skipped: &mut i32,
) -> Result<(), Stop> {
    let project = match stores.projects.project(sync.workspace, sync.project).await {
        Ok((project, ..)) => Some(project).filter(|p| p.details.repositories.iter().any(|a| is(a, &sync.repository))),
        Err(StoreError::NotFound) => None,
        Err(e) => return Err(e.into()),
    };
    // The repository was taken off the project, or the project deleted.
    let Some(project) = project else {
        stores.github.stop_github_sync(sync.workspace, sync.by, sync.project, &sync.repository).await?;
        return Err(Stop::Gone);
    };
    if !project.details.teams.contains(&sync.team) {
        return Err(Stop::Problem(GitHubSyncProblem::Team));
    }
    let app = stores.github.github_app(sync.workspace).await?.ok_or(Stop::Gone)?;
    let seal = seal.ok_or(Stop::Problem(GitHubSyncProblem::NoAccess))?;
    let repository = &sync.repository;
    let mut token = github.token(seal, &app, repository).await?;
    if sync.read_since.is_none() {
        // Only to show how far it is: GitHub may refuse to count.
        let count = format!("/search/issues?per_page=1&q=repo:{repository}+is:issue");
        let total = github.read::<Found>(&count, &token).await.ok().map(|found| found.total_count);
        stores.github.keep_github_sync(sync, total).await?;
    }
    let since = sync.read_since.map_or_else(String::new, |at| format!("&since={}", at.format("%Y-%m-%dT%H:%M:%SZ")));

    // The oldest first: they take their numbers in order, and nothing that comes meanwhile moves the pages.
    for page in 1u32.. {
        let at = format!(
            "/repos/{repository}/issues?state=all&sort=created&direction=asc&per_page={PAGE}&page={page}{since}"
        );
        let all: Vec<Issue> = github.read(&at, &token).await?;
        let last = all.len() < PAGE;
        for issue in all.into_iter().filter(|issue| issue.pull_request.is_none()) {
            let number = issue.number;
            let kept = stores.github.take_github_issue(sync, &within(issue)).await;
            count(kept, skipped, repository, number)?;
        }
        stores.github.keep_github_sync(sync, None).await?;
        if last {
            break;
        }
    }
    // A token is good for an hour, which a large repository takes.
    token = github.token(seal, &app, repository).await?;
    for page in 1u32.. {
        let at = format!(
            "/repos/{repository}/issues/comments?sort=created&direction=asc&per_page={PAGE}&page={page}{since}"
        );
        let all: Vec<Comment> = github.read(&at, &token).await?;
        let last = all.len() < PAGE;
        for comment in all {
            let id = comment.id;
            let Some(comment) = written(comment) else { continue };
            let kept = stores.github.take_github_comment(sync, &comment).await;
            count(kept, skipped, repository, id)?;
        }
        stores.github.keep_github_sync(sync, None).await?;
        if last {
            break;
        }
    }
    Ok(())
}

/// One that Bento cannot keep does not stop the others.
fn count(kept: Result<(), StoreError>, skipped: &mut i32, repository: &str, number: i64) -> Result<(), Stop> {
    match kept {
        Err(StoreError::Invalid(why) | StoreError::Conflict(why)) => {
            tracing::warn!(repository, number, why, "left something of GitHub that Bento cannot keep");
            *skipped = skipped.saturating_add(1);
            Ok(())
        }
        kept => Ok(kept?),
    }
}

/// `owner/name` of an address on github.com.
pub fn name(address: &str) -> Option<String> {
    rules::repository(address).ok().filter(|one| one.host == "github.com").map(|one| one.path)
}

fn is(address: &str, repository: &str) -> bool {
    name(address).is_some_and(|name| name.eq_ignore_ascii_case(repository))
}

/// At most `max` characters, without those Bento does not keep.
fn line(text: &str, max: usize) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    clean.trim().chars().take(max).collect::<String>().trim_end().to_owned()
}

/// Within the limits of an issue of Bento.
fn within(issue: Issue) -> GitHubIssue {
    let title = Some(line(&issue.title, 255)).filter(|title| !title.is_empty());
    let labels =
        issue.labels.into_iter().map(|label| (line(&label.name, 64), label.color)).filter_map(|(name, color)| {
            let valid = color.len() == 6 && color.bytes().all(|b| b.is_ascii_hexdigit());
            let color = if valid { format!("#{}", color.to_ascii_lowercase()) } else { "#6b7280".to_owned() };
            (!name.is_empty()).then_some((name, color))
        });
    GitHubIssue {
        number: issue.number,
        title: title.unwrap_or_else(|| format!("#{}", issue.number)),
        url: issue.html_url,
        description: issue.body.unwrap_or_default().replace("\r\n", "\n").replace('\0', ""),
        state: match (issue.state.as_str(), issue.state_reason.as_deref()) {
            ("open", _) => StateCategory::Unstarted,
            (_, Some("not_planned" | "duplicate")) => StateCategory::Canceled,
            _ => StateCategory::Completed,
        },
        labels: labels.collect(),
        created_at: issue.created_at,
        closed_at: issue.closed_at,
    }
}

/// As `bento-git` and `bento-import` write one: the text, then who wrote it where. `None`: one of a pull request.
fn written(comment: Comment) -> Option<GitHubComment> {
    if comment.html_url.contains("/pull/") {
        return None;
    }
    let who = comment.user.map_or_else(|| "someone".to_owned(), |user| user.login);
    let end = format!("\n\n— **{who}** on GitHub: {}", comment.html_url);
    let text = comment.body.unwrap_or_default().replace("\r\n", "\n").replace('\0', "");
    let room = COMMENT_MAX.saturating_sub(end.chars().count());
    // The address at its end leads to the rest.
    let text = if text.chars().count() > room {
        format!("{}…", text.chars().take(room.saturating_sub(1)).collect::<String>())
    } else {
        text
    };
    Some(GitHubComment {
        id: comment.id,
        issue: comment.issue_url.rsplit('/').next()?.parse().ok()?,
        body: format!("{text}{end}"),
        url: comment.html_url,
        created_at: comment.created_at,
        updated_at: comment.updated_at,
    })
}
