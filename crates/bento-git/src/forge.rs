//! What `bento-git` asks of a forge, whichever it is: its merge requests, their CI, its issues, and its webhooks.

use actix_web::http::header::HeaderMap;
use async_trait::async_trait;
pub use bento_sdk::types::rules::issue_keys;
use bento_sdk::types::{CiStatus, LinkProvider, LinkState};

use crate::config::Method;

#[derive(Debug, thiserror::Error)]
pub enum ForgeError {
    #[error("the forge answered {0}")]
    Status(u16),
    /// It will not merge, in its words.
    #[error("the forge refused: {0}")]
    Refused(String),
    #[error("the forge does not have the diff of {0} yet")]
    NotYet(String),
    #[error(transparent)]
    Http(#[from] reqwest::Error),
}

/// A merge request (a pull request on GitHub and Forgejo), as Bento links it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeRequest {
    pub number: i64,
    pub url: String,
    pub title: String,
    pub body: String,
    /// The branch it merges.
    pub branch: String,
    /// The commit at its head, whose CI it shows.
    pub sha: String,
    pub state: LinkState,
}

/// The CI of a commit: its status, and where its run is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ci {
    pub status: CiStatus,
    /// Something did succeed, and all of it was read: a run that was skipped is no failure, nor a proof.
    pub sure: bool,
    pub url: Option<String>,
}

/// Past this many on its branch, only the commit a merge request was merged as is kept (#304).
pub const COMMITS_MAX: usize = 250;

/// The commits a merge request brought to its target branch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commits {
    pub shas: Vec<String>,
    /// There were too many.
    pub partial: bool,
}

/// A commit as GitHub and Forgejo write it.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct RepoCommit {
    pub sha: String,
    commit: Written,
    #[serde(default)]
    parents: Vec<Parent>,
}

/// What a rebase keeps of a commit.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
struct Written {
    message: String,
    author: Author,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
struct Author {
    date: String,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct Parent {
    sha: String,
}

/// The commits that landed, from those of the branch and the target's history from the commit it was merged as: those
/// of the branch and that one, or after a rebase, which gives them other ids, the ones of the target.
pub fn landed(branch: &[RepoCommit], history: &[RepoCommit]) -> Commits {
    let ours = |sha: &str| branch.iter().any(|c| c.sha == sha);
    let merged = history.first();
    let as_is = merged.is_some_and(|m| ours(&m.sha) || m.parents.iter().any(|p| ours(&p.sha)));
    let copies: Vec<&RepoCommit> =
        history.iter().filter(|c| !as_is && branch.iter().any(|b| b.commit == c.commit)).collect();
    let landed = if copies.is_empty() { branch.iter().collect() } else { copies };
    let mut shas: Vec<String> = landed.into_iter().map(|c| c.sha.clone()).collect();
    shas.extend(merged.map(|m| m.sha.clone()).filter(|sha| !shas.contains(sha)));
    Commits { shas, partial: false }
}

/// Where a pull request goes, as GitHub and Forgejo write it.
#[derive(Debug, serde::Deserialize)]
pub struct Target {
    base: Base,
}

#[derive(Debug, serde::Deserialize)]
struct Base {
    #[serde(rename = "ref")]
    branch: String,
    repo: BaseRepository,
}

#[derive(Debug, serde::Deserialize)]
struct BaseRepository {
    default_branch: String,
}

impl Target {
    /// The default branch, when it goes there.
    pub fn default(self) -> Option<String> {
        Some(self.base.branch).filter(|branch| *branch == self.base.repo.default_branch)
    }
}

/// What a webhook tells.
#[derive(Debug, PartialEq, Eq)]
pub enum Told {
    /// A merge request was opened, changed, pushed to, merged or closed.
    MergeRequest(MergeRequest),
    /// The CI of this commit moved.
    Ci { sha: String },
    /// Someone (`by`, their login) opened or changed an issue: these fields of it.
    Issue { number: i64, by: String, fields: Vec<Field> },
    /// Someone commented on an issue.
    Comment { number: i64, by: String },
    /// Nothing `bento-git` follows.
    Other,
}

/// What two-way sync carries of an issue (#190).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum Field {
    Title,
    Body,
    State,
    Labels,
    Assignee,
}

impl Field {
    pub const ALL: [Self; 5] = [Self::Title, Self::Body, Self::State, Self::Labels, Self::Assignee];
}

/// What an `edited` webhook of GitHub or Forgejo changed, by the keys of its `changes`: both when it does not say.
pub fn edited(changes: Option<&serde_json::Value>) -> Vec<Field> {
    let changed = |key: &str| changes.and_then(|changes| changes.get(key)).is_some();
    let fields: Vec<Field> = [("title", Field::Title), ("body", Field::Body)]
        .into_iter()
        .filter(|(key, _)| changed(key))
        .map(|(_, f)| f)
        .collect();
    if fields.is_empty() { vec![Field::Title, Field::Body] } else { fields }
}

/// An issue of the repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeIssue {
    pub number: i64,
    pub url: String,
    pub title: String,
    pub body: String,
    pub open: bool,
    /// Names.
    pub labels: Vec<String>,
    /// Logins.
    pub assignees: Vec<String>,
    pub author: String,
    /// RFC 3339.
    pub updated_at: String,
}

/// What changes on an issue: each field given is written, the others are left as they are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueEdit {
    pub title: Option<String>,
    pub body: Option<String>,
    pub open: Option<bool>,
    pub labels: Option<Vec<String>>,
    /// `Some(None)`: nobody.
    pub assignee: Option<Option<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeComment {
    pub id: i64,
    pub url: String,
    pub author: String,
    pub body: String,
}

/// The issues of a repository, for two-way sync (#190).
#[async_trait]
pub trait Issues: Send + Sync {
    /// The login the token writes as: what it wrote is not read back.
    async fn me(&self) -> Result<String, ForgeError>;

    /// Issues (not merge requests) changed since then, or all of them; closed ones too when asked.
    async fn issues(&self, since: Option<&str>, closed: bool) -> Result<Vec<ForgeIssue>, ForgeError>;

    async fn issue(&self, number: i64) -> Result<ForgeIssue, ForgeError>;

    async fn create_issue(&self, title: &str, body: &str) -> Result<ForgeIssue, ForgeError>;

    /// Labels missing from the repository are made.
    async fn edit_issue(&self, number: i64, edit: &IssueEdit) -> Result<(), ForgeError>;

    async fn comments(&self, number: i64) -> Result<Vec<ForgeComment>, ForgeError>;

    async fn comment(&self, number: i64, body: &str) -> Result<(), ForgeError>;

    async fn edit_comment(&self, number: i64, id: i64, body: &str) -> Result<(), ForgeError>;

    async fn delete_comment(&self, number: i64, id: i64) -> Result<(), ForgeError>;
}

#[async_trait]
pub trait Forge: Send + Sync {
    fn provider(&self) -> LinkProvider;

    /// Whether these headers say a webhook of this kind of forge.
    fn sent_by(&self, headers: &HeaderMap) -> bool;

    /// Whether the body is signed with the repository's webhook secret.
    fn verify(&self, headers: &HeaderMap, body: &[u8]) -> bool;

    /// The repository a webhook is about, `owner/name`, and what it tells.
    fn read(&self, headers: &HeaderMap, body: &[u8]) -> Option<(String, Told)>;

    async fn merge_request(&self, number: i64) -> Result<MergeRequest, ForgeError>;

    async fn open_merge_requests(&self) -> Result<Vec<MergeRequest>, ForgeError>;

    /// A page, from 1, of those that are merged, the latest first. None past the last.
    async fn merged(&self, page: usize) -> Result<Option<Vec<MergeRequest>>, ForgeError>;

    /// The commits a merged one brought to its target branch.
    async fn merged_commits(&self, number: i64) -> Result<Commits, ForgeError>;

    async fn ci(&self, sha: &str) -> Result<Ci, ForgeError>;

    /// The unified diff (git format) of the merge request at `mr.sha`, never at another commit: people approve on it.
    async fn diff(&self, mr: &MergeRequest) -> Result<String, ForgeError>;

    /// The diff `mr.sha` brings to the default branch, whatever happens to the merge request meanwhile. None when it goes
    /// to another branch. Who made it can retarget it at any time: `diff` may be of a branch of theirs (ADR-0040).
    async fn lands(&self, mr: &MergeRequest) -> Result<Option<String>, ForgeError>;

    /// Whether the token may merge in the repository, as far as the forge tells.
    async fn may_merge(&self) -> Result<bool, ForgeError>;

    /// Merges it at this commit only. `Refused` when the forge will not; another error may pass.
    async fn merge(&self, number: i64, sha: &str, method: Method, message: &str) -> Result<(), ForgeError>;
}

/// Sends a request to merge: an answer of the forge about it is a refusal, one about the moment is not.
pub async fn merged(request: reqwest::RequestBuilder) -> Result<(), ForgeError> {
    let answer = request.send().await?;
    let status = answer.status().as_u16();
    if answer.status().is_success() {
        return Ok(());
    }
    let said = answer.text().await?;
    if status == 408 || status == 429 || status >= 500 || said.contains("rate limit") {
        return Err(ForgeError::Status(status));
    }
    // GitLab may say several things, or name fields.
    let said = serde_json::from_str::<serde_json::Value>(&said).ok().and_then(|said| {
        let message = said.get("message").or_else(|| said.get("error"))?;
        Some(message.as_str().map_or_else(|| message.to_string(), str::to_owned))
    });
    let said = said.filter(|said| !said.trim().is_empty()).unwrap_or_else(|| format!("It answered {status}."));
    Err(ForgeError::Refused(said))
}

/// The answer to a merge of a request that cannot exist: whether the token was let that far.
pub async fn let_in(request: reqwest::RequestBuilder) -> Result<bool, ForgeError> {
    match request.send().await?.status().as_u16() {
        401 | 403 => Ok(false),
        status if status >= 500 => Err(ForgeError::Status(status)),
        _ => Ok(true),
    }
}

/// What the repository says the token's account may do there, on GitHub and Forgejo.
#[derive(serde::Deserialize)]
pub struct Rights {
    #[serde(default)]
    pub permissions: Option<Push>,
}

#[derive(serde::Deserialize)]
pub struct Push {
    #[serde(default)]
    push: bool,
}

impl Rights {
    pub fn push(&self) -> bool {
        self.permissions.as_ref().is_none_or(|may| may.push)
    }
}

/// Past this, a diff is kept as the list of its files (#187).
pub const DIFF_BYTES: usize = 1024 * 1024;
pub const DIFF_FILES: usize = 300;
/// The first line of a diff cut down to its files.
pub const TOO_LARGE: &str = "bento: too large, only its files are listed";

/// What is kept of a diff: all of it, or past the limits only the line that names each file and whether it is binary.
pub fn snapshot(diff: &str) -> String {
    let files = diff.lines().filter(|line| line.starts_with("diff --git ")).count();
    if diff.len() <= DIFF_BYTES && files <= DIFF_FILES {
        return diff.to_owned();
    }
    let kept = diff.lines().filter(|line| line.starts_with("diff --git ") || line.starts_with("Binary files "));
    std::iter::once(TOO_LARGE).chain(kept).collect::<Vec<_>>().join("\n") + "\n"
}

/// The keys a merge request says it closes once merged: "Closes ENG-12", "fixes eng-3", "Resolved: ENG-4".
pub fn closed_keys(text: &str) -> Vec<String> {
    const VERBS: [&str; 9] = ["close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved"];
    let words: Vec<&str> =
        text.split(|c: char| c.is_whitespace() || c == ':' || c == ',').filter(|w| !w.is_empty()).collect();
    let mut keys = Vec::new();
    for pair in words.windows(2) {
        if let [verb, key] = pair
            && VERBS.contains(&verb.to_ascii_lowercase().as_str())
        {
            keys.extend(issue_keys(key).into_iter().filter(|key| !keys.contains(key)).collect::<Vec<_>>());
        }
    }
    keys
}

/// HMAC-SHA256 of the body with the secret, as lowercase hex, the way GitHub and Forgejo sign.
pub fn signed(secret: &str, body: &[u8], hex_signature: &str) -> bool {
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret.as_bytes());
    hex::decode(hex_signature.trim()).is_ok_and(|tag| aws_lc_rs::hmac::verify(&key, body, &tag).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_names_what_it_changed() {
        let body = serde_json::json!({ "body": { "from": "old" } });
        assert_eq!(edited(Some(&body)), [Field::Body], "a title changed on the other side is kept");
        assert_eq!(edited(None), [Field::Title, Field::Body]);
    }

    #[test]
    fn a_merge_a_squash_and_a_rebase_say_which_commits_landed() {
        let commit = |sha: &str, message: &str, date: &str, parents: &[&str]| RepoCommit {
            sha: sha.into(),
            commit: Written { message: message.into(), author: Author { date: date.into() } },
            parents: parents.iter().map(|sha| Parent { sha: (*sha).into() }).collect(),
        };
        let branch = [commit("b1", "One", "1", &["m0"]), commit("b2", "Two", "2", &["b1"])];
        let base = || commit("m1", "Before", "1", &["m0"]);
        let shas = |history: &[RepoCommit]| landed(&branch, history).shas;
        let merge = commit("m2", "Merge", "9", &["m1", "b2"]);
        assert_eq!(shas(&[merge, commit("b2", "Two", "2", &["b1"]), base()]), ["b1", "b2", "m2"]);
        assert_eq!(shas(&[commit("s", "One and two", "9", &["m1"]), base()]), ["b1", "b2", "s"]);
        let rebased = [commit("r2", "Two", "2", &["r1"]), commit("r1", "One", "1", &["m1"]), base()];
        assert_eq!(shas(&rebased), ["r2", "r1"]);
        let merged = [&[commit("m2", "Merge", "9", &["m1", "r2"])], &rebased[..]].concat();
        assert_eq!(shas(&merged), ["r2", "r1", "m2"], "rebased, then merged");
        assert_eq!(shas(&[commit("b2", "Two", "2", &["b1"])]), ["b1", "b2"], "fast-forward");
    }

    #[test]
    fn a_large_diff_keeps_its_files_only() {
        let file = |n: usize| format!("diff --git a/f{n} b/f{n}\n--- a/f{n}\n+++ b/f{n}\n@@ -1 +1 @@\n-a\n+b\n");
        let small: String = (0..3).map(file).collect();
        assert_eq!(snapshot(&small), small);
        let many: String = (0..301).map(file).collect();
        let kept = snapshot(&many);
        assert_eq!(kept.lines().next(), Some(TOO_LARGE));
        assert_eq!(kept.lines().count(), 302);
        assert!(!kept.contains("+b"));
        let big = format!("{}Binary files a/x.png and b/x.png differ\n{}", file(0), "+".repeat(DIFF_BYTES));
        assert_eq!(
            snapshot(&big),
            format!("{TOO_LARGE}\ndiff --git a/f0 b/f0\nBinary files a/x.png and b/x.png differ\n")
        );
    }

    #[test]
    fn keys_are_found_in_branches_titles_and_texts() {
        assert_eq!(issue_keys("eng-12-fix-login"), ["ENG-12"]);
        assert_eq!(issue_keys("feature/ENG-12 and OPS-3, ENG-12 again"), ["ENG-12", "OPS-3"]);
        assert_eq!(issue_keys("Fix ENG-7: the login"), ["ENG-7"]);
        assert!(issue_keys("v1-2 is 3-4 no 12-ENG nor ENG- nor -12").iter().all(|key| key == "V1-2"));
        assert!(issue_keys("TOOLONGTEAMKEY-1").is_empty());
        // A word that looks like a key, such as utf-8, is asked for and not found: no harm.
    }

    #[test]
    fn closing_words_say_which_keys_a_merge_closes() {
        assert_eq!(closed_keys("Closes ENG-12\n\nAlso fixes: eng-3, see OPS-1"), ["ENG-12", "ENG-3"]);
        assert!(closed_keys("Part of ENG-12").is_empty());
    }

    #[test]
    fn a_signature_is_checked_against_the_secret() {
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, b"secret");
        let real = hex::encode(aws_lc_rs::hmac::sign(&key, b"{}").as_ref());
        assert!(signed("secret", b"{}", &real));
        assert!(!signed("other", b"{}", &real));
        assert!(!signed("secret", b"{ }", &real));
        assert!(!signed("secret", b"{}", "not hex"));
    }
}
