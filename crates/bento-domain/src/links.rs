use chrono::{DateTime, Utc};

use crate::{AgentSessionId, AttachmentId, IssueId, MemberId, RuleSignature, WorkflowStateId};

/// The text a value is kept and sent as, and back.
macro_rules! named {
    ($name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        impl $name {
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            pub fn parse(s: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|value| value.as_str() == s)
            }
        }
    };
}
pub(crate) use named;

/// What a link points to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    MergeRequest,
    Issue,
    Pipeline,
    /// A page, such as one published on Vitrine. It has no state.
    Page,
}
named!(LinkKind { MergeRequest => "merge_request", Issue => "issue", Pipeline => "pipeline", Page => "page" });

/// Where it is. Nothing in the core depends on which (#169).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkProvider {
    Github,
    Gitlab,
    /// Codeberg is one.
    Forgejo,
    Gitea,
    Bitbucket,
    Vitrine,
    Other,
}
named!(LinkProvider {
    Github => "github", Gitlab => "gitlab", Forgejo => "forgejo", Gitea => "gitea", Bitbucket => "bitbucket",
    Vitrine => "vitrine", Other => "other",
});

impl LinkProvider {
    /// What its URL tells, with the forges the workspace named. Another domain is `Other`: whoever writes the link
    /// knows better.
    pub fn guess(url: &str, forges: &[Forge]) -> Self {
        let host = host(url);
        if let Some(forge) = forges.iter().find(|forge| forge.host == host) {
            return forge.provider;
        }
        match host.as_str() {
            "github.com" => Self::Github,
            "gitlab.com" => Self::Gitlab,
            "codeberg.org" => Self::Forgejo,
            "gitea.com" => Self::Gitea,
            "bitbucket.org" => Self::Bitbucket,
            host => Self::self_hosted(host).unwrap_or(Self::Other),
        }
    }

    /// A forge on a domain that names it first, such as `gitlab.example.com`. Not `gitlab.com.example.net`, which
    /// passes for another.
    fn self_hosted(host: &str) -> Option<Self> {
        let (name, domain) = host.split_once('.')?;
        let forge = Self::parse(name).filter(|forge| !matches!(forge, Self::Vitrine | Self::Other))?;
        (domain.contains('.') && !domain.starts_with("com.") && !domain.starts_with("org.")).then_some(forge)
    }
}

/// The host of a URL, lowercase, without its port.
pub fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    authority.split(':').next().unwrap_or_default().to_ascii_lowercase()
}

/// A forge or a page host on a domain of its own, as an admin of the workspace names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forge {
    /// Lowercase, without a port.
    pub host: String,
    /// Not `Other`.
    pub provider: LinkProvider,
}

/// Where an issue is on a forge: the number of an issue of a repository. Unique in a workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalRef {
    pub provider: LinkProvider,
    /// Such as `owner/name`.
    pub repository: String,
    pub number: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    Open,
    Draft,
    Merged,
    Closed,
}
named!(LinkState { Open => "open", Draft => "draft", Merged => "merged", Closed => "closed" });

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CiStatus {
    #[default]
    None,
    Pending,
    Running,
    Success,
    Failure,
    Canceled,
}
named!(CiStatus {
    None => "none", Pending => "pending", Running => "running", Success => "success", Failure => "failure",
    Canceled => "canceled",
});

/// Where a merge someone asked for is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeState {
    /// Whoever writes the link is to do it.
    Asked,
    /// Called off: the merge request moved or closed before it was done, or changes were asked for.
    Outdated,
    /// The forge said no. It is not tried again until someone asks again.
    Refused,
}
named!(MergeState { Asked => "asked", Outdated => "outdated", Refused => "refused" });

/// The last merge someone asked for, of the commit that was approved (#309).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkMerge {
    pub head: String,
    /// `None`: a rule did, and `rule` says which.
    pub by: Option<MemberId>,
    pub rule: Option<RuleSignature>,
    /// The SHA-256 of the diff the rule read, in hex: it must still be the one when it merges.
    pub diff: Option<String>,
    pub at: DateTime<Utc>,
    /// What the merge commit says.
    pub message: String,
    pub state: MergeState,
    /// The forge's words.
    pub refusal: Option<String>,
    /// The application it was asked through. `None`: Bento itself.
    pub via: Option<String>,
}

/// Something outside Bento attached to an issue, and maybe to one of its sessions. Its URL is unique on the issue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalLink {
    pub issue: IssueId,
    pub session: Option<AgentSessionId>,
    pub kind: LinkKind,
    pub provider: LinkProvider,
    pub url: String,
    pub title: Option<String>,
    /// None for a `Page`.
    pub state: Option<LinkState>,
    /// The commit a merge request is at: its CI and its diff are of this one.
    pub head: Option<String>,
    pub ci_status: CiStatus,
    /// The run of the CI.
    pub ci_url: Option<String>,
    /// One of the issue's attachments: the diff of a merge request, the capture of a page.
    pub attachment: Option<AttachmentId>,
    /// When its attachment was uploaded. Read only: the store fills it.
    pub attachment_at: Option<DateTime<Utc>>,
    /// Whoever writes it can merge it. None when it did not say.
    pub mergeable: Option<bool>,
    /// Once merged, another merge request reverted it. None when it did not say.
    pub undone: Option<bool>,
    /// Read only: `LinkStore::ask_merge` writes it.
    pub merge: Option<LinkMerge>,
    pub updated_at: DateTime<Utc>,
}

/// The commits a merge request brought to its target branch, once merged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkCommits {
    pub shas: Vec<String>,
    /// There were too many: only the one it was merged as is there.
    pub partial: bool,
}

/// The states the issues of a team go to along with their merge requests. None: they stay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestStates {
    pub draft: Option<WorkflowStateId>,
    pub open: Option<WorkflowStateId>,
    /// Once all those of the issue are over.
    pub merged: Option<WorkflowStateId>,
    /// In place of `merged`: a merge that closes the issue moves it to the first completed state.
    pub merged_completes: bool,
}

/// What a team that chose nothing has.
impl Default for PullRequestStates {
    fn default() -> Self {
        Self { draft: None, open: None, merged: None, merged_completes: true }
    }
}

/// The merge request that moved an issue, as it was then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedBy {
    pub url: String,
    pub title: Option<String>,
    pub state: LinkState,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_back_and_forges_are_guessed() {
        for kind in LinkKind::ALL {
            assert_eq!(LinkKind::parse(kind.as_str()), Some(*kind));
        }
        assert_eq!(CiStatus::parse("failure"), Some(CiStatus::Failure));
        assert_eq!(LinkState::parse("Merged"), None);
        assert_eq!(LinkProvider::guess("https://GitHub.com/o/r/pull/1", &[]), LinkProvider::Github);
        assert_eq!(LinkProvider::guess("https://gitlab.com/g/r/-/merge_requests/2", &[]), LinkProvider::Gitlab);
        let self_hosted = "https://me@Git.example:3000/o/r/pulls/3";
        assert_eq!(LinkProvider::guess(self_hosted, &[]), LinkProvider::Other);
        let forges = [Forge { host: "git.example".into(), provider: LinkProvider::Forgejo }];
        assert_eq!(LinkProvider::guess(self_hosted, &forges), LinkProvider::Forgejo);
        assert_eq!(host("git.example"), "git.example");
        for (url, forge) in [
            ("git@github.com:o/r.git", LinkProvider::Github),
            ("ssh://git@codeberg.org/o/r", LinkProvider::Forgejo),
            ("https://gitea.com/o/r", LinkProvider::Gitea),
            ("https://bitbucket.org/o/r", LinkProvider::Bitbucket),
            ("https://gitlab.example.com/o/r", LinkProvider::Gitlab),
            ("https://github.acme.co.uk/o/r", LinkProvider::Github),
            ("https://forgejo.example.com:3000/o/r", LinkProvider::Forgejo),
            ("https://github.com.evil.example/o/r", LinkProvider::Other),
            ("https://gitlab.com.evil.example/o/r", LinkProvider::Other),
            ("https://bitbucket.org.evil.example/o/r", LinkProvider::Other),
            ("https://evil-github.com/o/r", LinkProvider::Other),
            ("https://mygitlab.example.com/o/r", LinkProvider::Other),
            ("https://github.evil/o/r", LinkProvider::Other),
            ("https://github.com@evil.example/o/r", LinkProvider::Other),
            ("https://vitrine.example.com/p", LinkProvider::Other),
            ("https://git.example.com/github.com/r", LinkProvider::Other),
        ] {
            assert_eq!(LinkProvider::guess(url, &[]), forge, "{url}");
        }
    }
}
