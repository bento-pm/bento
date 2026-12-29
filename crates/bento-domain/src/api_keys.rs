use chrono::{DateTime, Utc};

use crate::{ApiKeyId, IssueId, MemberId, ProjectId, Scopes, TeamId, User, WorkspaceId};

/// Lets a program act as a member, in one workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiKey {
    pub id: ApiKeyId,
    pub name: String,
    /// Who it acts as, and their name.
    pub member: MemberId,
    pub owner: String,
    /// Otherwise it only reads.
    pub writes: bool,
    /// It only reports errors, there: it neither reads nor writes.
    pub errors: Option<ErrorTarget>,
    pub created_at: DateTime<Utc>,
    /// `None`: until it is revoked.
    pub expires_at: Option<DateTime<Utc>>,
    /// To the minute.
    pub last_used_at: Option<DateTime<Utc>>,
}

/// Where a key that only reports errors makes its issues.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorTarget {
    pub team: TeamId,
    pub project: ProjectId,
}

/// The issue of an error a program reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportedError {
    pub issue: IssueId,
    /// Such as `ENG-12`.
    pub identifier: String,
    /// Otherwise it was open already.
    pub created: bool,
}

/// The label of the issues programs report.
pub const ERROR_LABEL: &str = "external-error";

/// The title of the issue of an error, `[my-worker] D1 timed out`: on one line, and no longer than a title may be.
/// `None`: it says nothing.
pub fn error_title(key: &str, said: &str) -> Option<String> {
    let line = |text: &str| {
        let words = text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|word| !word.is_empty());
        words.collect::<Vec<_>>().join(" ")
    };
    let said = line(said);
    (!said.is_empty()).then(|| format!("[{}] {said}", line(key)).chars().take(255).collect())
}

/// What is sent to create a key. Only the hash of its token is kept.
pub struct NewApiKey {
    pub name: String,
    pub writes: bool,
    pub token_hash: String,
    pub expires_at: Option<DateTime<Utc>>,
}

/// What a request with a key may do: what its member may, in their workspace only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBearer {
    /// The workspaces it works in, each with who it acts as there: one for a key, one or several for an OAuth grant, all
    /// of the same person (ADR-0042).
    pub members: Vec<(WorkspaceId, MemberId)>,
    pub name: String,
    /// `None` for an agent.
    pub user: Option<User>,
    pub scopes: Scopes,
    /// The name of the application, for an OAuth grant.
    pub client: Option<String>,
}

impl KeyBearer {
    /// Who it acts as in this workspace. `None`: it does not work there.
    pub fn member(&self, workspace: WorkspaceId) -> Option<MemberId> {
        self.members.iter().find(|(id, _)| *id == workspace).map(|(_, member)| *member)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_of_an_error_is_one_line_that_fits() {
        let title = |said: &str| error_title("sync", said);
        assert_eq!(title(" TypeError: x\n\tat run\0 ").as_deref(), Some("[sync] TypeError: x at run"));
        assert_eq!(title(&"é".repeat(300)).unwrap().chars().count(), 255);
        assert_eq!(title(" \n\0"), None);
    }
}
