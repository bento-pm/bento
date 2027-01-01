use chrono::{DateTime, Utc};

use crate::links::named;
use crate::{GitHubSyncId, MemberId, ProjectId, StateCategory, TeamId, WorkspaceId};

/// The GitHub App a workspace reads its repositories with (ADR-0049). It has no `Debug`, so that no log shows its keys.
#[derive(Clone, PartialEq, Eq)]
pub struct GitHubApp {
    /// Its number on GitHub.
    pub app_id: i64,
    /// In its addresses on GitHub.
    pub slug: String,
    pub name: String,
    /// The PEM of its private key, sealed with the instance key.
    pub sealed_key: Vec<u8>,
    /// What GitHub signs its webhooks with, sealed the same way. `None`: it was made without a webhook.
    pub sealed_secret: Option<Vec<u8>>,
    /// Set by the store.
    pub created_at: DateTime<Utc>,
}

/// How the reading of a repository goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubSyncStatus {
    Waiting,
    Running,
    Done,
    Failed,
}
named!(GitHubSyncStatus { Waiting => "waiting", Running => "running", Done => "done", Failed => "failed" });

/// Why a repository could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubSyncProblem {
    /// The app does not see the repository, or may not read its issues.
    NoAccess,
    /// GitHub did not answer, or refused: it is asked again later.
    Unreachable,
    /// The project left the team its issues go to.
    Team,
    /// Bento could not do its part. The log of the server says why.
    Failed,
}
named!(GitHubSyncProblem {
    NoAccess => "no_access", Unreachable => "unreachable", Team => "team", Failed => "failed",
});

/// A repository whose issues come into a project, once or for good.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubSync {
    pub id: GitHubSyncId,
    pub workspace: WorkspaceId,
    pub project: ProjectId,
    /// Its new issues go there.
    pub team: TeamId,
    /// `owner/name`, as GitHub writes it.
    pub repository: String,
    /// Who asked.
    pub by: MemberId,
    /// It goes on after the first reading.
    pub follow: bool,
    pub status: GitHubSyncStatus,
    pub problem: Option<GitHubSyncProblem>,
    /// How many issues GitHub has, when it said so.
    pub total: Option<i32>,
    /// How many of them are in Bento.
    pub issues: i64,
    /// Issues and comments that Bento could not keep.
    pub skipped: i32,
    /// `None`: everything is to be read.
    pub read_since: Option<DateTime<Utc>>,
    /// When it was last read to the end.
    pub read_at: Option<DateTime<Utc>>,
}

/// What people ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewGitHubSync {
    pub project: ProjectId,
    pub team: TeamId,
    pub repository: String,
    pub follow: bool,
}

/// An issue as GitHub has it, within the limits of one of Bento.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubIssue {
    pub number: i64,
    pub url: String,
    pub title: String,
    /// Markdown.
    pub description: String,
    /// `Unstarted`, `Completed` or `Canceled`.
    pub state: StateCategory,
    /// Their names and colors.
    pub labels: Vec<(String, String)>,
    pub created_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
}

/// A comment as GitHub has it, already written as it is kept: with who wrote it, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubComment {
    /// Its number on GitHub.
    pub id: i64,
    /// The number of its issue.
    pub issue: i64,
    pub url: String,
    /// Markdown.
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
