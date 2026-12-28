//! GitLab, on gitlab.com or self-managed: REST under `/api/v4/projects/<owner%2Fname>`, webhooks that carry their
//! secret as is in `X-Gitlab-Token`, the CI as the last pipeline of a commit.

use actix_web::http::header::HeaderMap;
use async_trait::async_trait;
use bento_sdk::types::{CiStatus, LinkProvider, LinkState};
use serde::Deserialize;

use crate::config::Method;
use crate::forge::{
    COMMITS_MAX, Ci, Commits, Field, Forge, ForgeComment, ForgeError, ForgeIssue, IssueEdit, Issues, MergeRequest,
    Told, merged,
};

pub struct Gitlab {
    http: reqwest::Client,
    /// `https://gitlab.example.org/api/v4`.
    base: String,
    /// `{base}/projects/owner%2Fname`.
    api: String,
    token: String,
    secret: String,
}

impl Gitlab {
    pub fn new(http: reqwest::Client, url: &str, repository: &str, token: &str, secret: &str) -> Self {
        let base = format!("{}/api/v4", url.trim_end_matches('/'));
        let api = format!("{base}/projects/{}", repository.replace('/', "%2F"));
        Self { http, base, api, token: token.to_owned(), secret: secret.to_owned() }
    }

    fn at(&self, method: reqwest::Method, url: &str) -> reqwest::RequestBuilder {
        self.http.request(method, url).header("PRIVATE-TOKEN", &self.token)
    }

    /// A request to the project's API, at `path` under it.
    fn to(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.at(method, &format!("{}{path}", self.api))
    }

    async fn sent(request: reqwest::RequestBuilder) -> Result<reqwest::Response, ForgeError> {
        let answer = request.send().await?;
        if !answer.status().is_success() {
            return Err(ForgeError::Status(answer.status().as_u16()));
        }
        Ok(answer)
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T, ForgeError> {
        Ok(Self::sent(self.to(reqwest::Method::GET, path).query(query)).await?.json().await?)
    }

    /// Every page of a list, up to 2000 items.
    async fn all<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Vec<T>, ForgeError> {
        let mut all = Vec::new();
        for page in 1..=20 {
            let page = page.to_string();
            let query = [query, &[("per_page", "100"), ("page", &page)]].concat();
            let items: Vec<T> = self.get(path, &query).await?;
            let last = items.len() < 100;
            all.extend(items);
            if last {
                break;
            }
        }
        Ok(all)
    }

    /// The id of a login: GitLab assigns by id.
    async fn user_id(&self, login: &str) -> Result<Option<i64>, ForgeError> {
        let request = self.at(reqwest::Method::GET, &format!("{}/users", self.base)).query(&[("username", login)]);
        let users: Vec<UserId> = Self::sent(request).await?.json().await?;
        Ok(users.first().map(|user| user.id))
    }
}

#[derive(Deserialize)]
struct UserId {
    id: i64,
}

#[derive(Deserialize)]
struct Username {
    username: String,
}

#[derive(Deserialize)]
struct ProjectIssue {
    iid: i64,
    web_url: String,
    title: String,
    #[serde(default)]
    description: Option<String>,
    state: String,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    assignees: Vec<Username>,
    author: Username,
    updated_at: String,
}

impl From<ProjectIssue> for ForgeIssue {
    fn from(issue: ProjectIssue) -> Self {
        Self {
            number: issue.iid,
            url: issue.web_url,
            title: issue.title,
            body: issue.description.unwrap_or_default(),
            open: issue.state != "closed",
            labels: issue.labels,
            assignees: issue.assignees.into_iter().map(|user| user.username).collect(),
            author: issue.author.username,
            updated_at: issue.updated_at,
        }
    }
}

#[derive(Deserialize)]
struct Note {
    id: i64,
    #[serde(default)]
    body: String,
    author: Username,
    #[serde(default)]
    system: bool,
}

/// What people wrote on an issue, without the notes GitLab writes itself ("changed the label").
fn comments_of(issue_url: &str, notes: Vec<Note>) -> Vec<ForgeComment> {
    notes
        .into_iter()
        .filter(|note| !note.system)
        .map(|note| ForgeComment {
            id: note.id,
            url: format!("{issue_url}#note_{}", note.id),
            author: note.author.username,
            body: note.body,
        })
        .collect()
}

#[derive(Deserialize)]
struct LastCommit {
    id: String,
}

/// A merge request, from the API or from a webhook, which names a few fields otherwise.
#[derive(Deserialize)]
struct Mr {
    iid: i64,
    #[serde(alias = "url")]
    web_url: String,
    title: String,
    #[serde(default)]
    description: Option<String>,
    state: String,
    source_branch: String,
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    last_commit: Option<LastCommit>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    work_in_progress: bool,
}

impl From<Mr> for MergeRequest {
    fn from(mr: Mr) -> Self {
        let state = match mr.state.as_str() {
            "merged" => LinkState::Merged,
            "closed" => LinkState::Closed,
            _ if mr.draft || mr.work_in_progress => LinkState::Draft,
            // `locked`: being merged.
            _ => LinkState::Open,
        };
        Self {
            number: mr.iid,
            url: mr.web_url,
            title: mr.title,
            body: mr.description.unwrap_or_default(),
            branch: mr.source_branch,
            sha: mr.sha.or(mr.last_commit.map(|commit| commit.id)).unwrap_or_default(),
            state,
        }
    }
}

/// What a merge request says once merged.
#[derive(Deserialize)]
struct Merged {
    sha: Option<String>,
    merge_commit_sha: Option<String>,
    #[serde(default)]
    squash_commit_sha: Option<String>,
}

/// GitLab rebases on the source branch, before it merges: its commits are always the ones that landed.
fn landed(mr: Merged, branch: Vec<LastCommit>) -> Commits {
    let merged = [mr.squash_commit_sha, mr.merge_commit_sha].into_iter().flatten();
    if branch.len() > COMMITS_MAX {
        let shas: Vec<String> = merged.collect();
        return Commits { shas: if shas.is_empty() { mr.sha.into_iter().collect() } else { shas }, partial: true };
    }
    Commits { shas: branch.into_iter().map(|commit| commit.id).chain(merged).collect(), partial: false }
}

#[derive(Deserialize)]
struct Commit {
    #[serde(default)]
    last_pipeline: Option<Pipeline>,
}

#[derive(Deserialize)]
struct Pipeline {
    status: String,
    #[serde(default)]
    web_url: Option<String>,
}

fn ci_of(commit: Commit) -> Ci {
    let Some(pipeline) = commit.last_pipeline else { return Ci::default() };
    let status = match pipeline.status.as_str() {
        "success" | "skipped" => CiStatus::Success,
        "failed" => CiStatus::Failure,
        "canceled" => CiStatus::Canceled,
        "running" => CiStatus::Running,
        _ => CiStatus::Pending,
    };
    Ci { status, sure: pipeline.status == "success", url: pipeline.web_url.filter(|url| !url.is_empty()) }
}

#[derive(Deserialize)]
struct FileDiff {
    old_path: String,
    new_path: String,
    #[serde(default)]
    a_mode: String,
    #[serde(default)]
    b_mode: String,
    #[serde(default)]
    diff: String,
    #[serde(default)]
    new_file: bool,
    #[serde(default)]
    deleted_file: bool,
}

/// A name as git writes it: one that would end the line, or a quote, comes between quotes.
fn quoted(name: String) -> String {
    if name.contains(|c: char| c.is_control() || matches!(c, '"' | '\\')) { format!("{name:?}") } else { name }
}

/// The files of `/diffs` as one diff in git's format. Their modes tell a symbolic link from a file.
fn git_diff(files: &[FileDiff]) -> String {
    let mut text = String::new();
    for file in files {
        let old = if file.new_file { "/dev/null".to_owned() } else { format!("a/{}", file.old_path) };
        let new = if file.deleted_file { "/dev/null".to_owned() } else { format!("b/{}", file.new_path) };
        let names = [format!("a/{}", file.old_path), format!("b/{}", file.new_path)].map(quoted);
        let (old, new) = (quoted(old), quoted(new));
        let modes = match (file.a_mode.as_str(), file.b_mode.as_str()) {
            ("", _) | (_, "") => String::new(),
            (_, mode) if file.new_file => format!("new file mode {mode}\n"),
            (mode, _) if file.deleted_file => format!("deleted file mode {mode}\n"),
            (was, is) => format!("old mode {was}\nnew mode {is}\n"),
        };
        text.push_str(&format!("diff --git {}\n{modes}--- {old}\n+++ {new}\n", names.join(" ")));
        text.push_str(&file.diff);
        if !file.diff.ends_with('\n') && !file.diff.is_empty() {
            text.push('\n');
        }
    }
    text
}

#[derive(Deserialize)]
struct HookProject {
    path_with_namespace: String,
}

#[derive(Deserialize)]
struct HookIssue {
    iid: i64,
}

#[derive(Deserialize)]
struct Hook {
    #[serde(default)]
    user: Option<Username>,
    project: HookProject,
    #[serde(default)]
    object_attributes: serde_json::Value,
    #[serde(default)]
    changes: serde_json::Map<String, serde_json::Value>,
    /// The issue a note is on.
    #[serde(default)]
    issue: Option<HookIssue>,
}

fn told(event: &str, hook: Hook) -> Told {
    let by = hook.user.map(|user| user.username).unwrap_or_default();
    let attributes = hook.object_attributes;
    let text = |key: &str| attributes.get(key).and_then(serde_json::Value::as_str).unwrap_or_default().to_owned();
    match event {
        "Merge Request Hook" => {
            serde_json::from_value::<Mr>(attributes).map_or(Told::Other, |mr| Told::MergeRequest(mr.into()))
        }
        "Pipeline Hook" => {
            let sha = text("sha");
            if sha.is_empty() { Told::Other } else { Told::Ci { sha } }
        }
        "Issue Hook" | "Confidential Issue Hook" => {
            let Some(number) = attributes.get("iid").and_then(serde_json::Value::as_i64) else { return Told::Other };
            let fields = match text("action").as_str() {
                "open" => Field::ALL.to_vec(),
                "close" | "reopen" => vec![Field::State],
                "update" => {
                    let names = [
                        ("title", Field::Title),
                        ("description", Field::Body),
                        ("state_id", Field::State),
                        ("closed_at", Field::State),
                        ("labels", Field::Labels),
                        ("assignees", Field::Assignee),
                    ];
                    let mut fields: Vec<Field> =
                        names.into_iter().filter(|(key, _)| hook.changes.contains_key(*key)).map(|(_, f)| f).collect();
                    fields.dedup();
                    fields
                }
                _ => Vec::new(),
            };
            if fields.is_empty() { Told::Other } else { Told::Issue { number, by, fields } }
        }
        "Note Hook" | "Confidential Note Hook" if text("noteable_type") == "Issue" => {
            hook.issue.map_or(Told::Other, |issue| Told::Comment { number: issue.iid, by })
        }
        _ => Told::Other,
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

#[async_trait]
impl Forge for Gitlab {
    fn provider(&self) -> LinkProvider {
        LinkProvider::Gitlab
    }

    fn sent_by(&self, headers: &HeaderMap) -> bool {
        header(headers, "X-Gitlab-Event").is_some()
    }

    fn verify(&self, headers: &HeaderMap, _: &[u8]) -> bool {
        header(headers, "X-Gitlab-Token").is_some_and(|token| {
            aws_lc_rs::constant_time::verify_slices_are_equal(token.as_bytes(), self.secret.as_bytes()).is_ok()
        })
    }

    fn read(&self, headers: &HeaderMap, body: &[u8]) -> Option<(String, Told)> {
        let event = header(headers, "X-Gitlab-Event")?;
        let hook: Hook = serde_json::from_slice(body).ok()?;
        let repository = hook.project.path_with_namespace.clone();
        Some((repository, told(event, hook)))
    }

    async fn merge_request(&self, number: i64) -> Result<MergeRequest, ForgeError> {
        Ok(self.get::<Mr>(&format!("/merge_requests/{number}"), &[]).await?.into())
    }

    async fn open_merge_requests(&self) -> Result<Vec<MergeRequest>, ForgeError> {
        let mrs: Vec<Mr> = self.all("/merge_requests", &[("state", "opened")]).await?;
        Ok(mrs.into_iter().map(MergeRequest::from).collect())
    }

    async fn merged(&self, page: usize) -> Result<Option<Vec<MergeRequest>>, ForgeError> {
        let page = page.to_string();
        let mrs: Vec<Mr> =
            self.get("/merge_requests", &[("state", "merged"), ("per_page", "100"), ("page", &page)]).await?;
        Ok((!mrs.is_empty()).then(|| mrs.into_iter().map(MergeRequest::from).collect()))
    }

    async fn merged_commits(&self, number: i64) -> Result<Commits, ForgeError> {
        let mr = self.get(&format!("/merge_requests/{number}"), &[]).await?;
        Ok(landed(mr, self.all(&format!("/merge_requests/{number}/commits"), &[]).await?))
    }

    async fn ci(&self, sha: &str) -> Result<Ci, ForgeError> {
        Ok(ci_of(self.get(&format!("/repository/commits/{sha}"), &[]).await?))
    }

    async fn diff(&self, mr: &MergeRequest) -> Result<String, ForgeError> {
        let files: Vec<FileDiff> = self.all(&format!("/merge_requests/{}/diffs", mr.number), &[]).await?;
        Ok(git_diff(&files))
    }

    async fn lands(&self, mr: &MergeRequest) -> Result<Option<String>, ForgeError> {
        #[derive(Deserialize)]
        struct Goes {
            target_branch: String,
        }
        #[derive(Deserialize)]
        struct Project {
            default_branch: String,
        }
        #[derive(Deserialize)]
        struct Compared {
            diffs: Vec<FileDiff>,
        }
        let goes: Goes = self.get(&format!("/merge_requests/{}", mr.number), &[]).await?;
        let project: Project = self.get("", &[]).await?;
        if goes.target_branch != project.default_branch {
            return Ok(None);
        }
        let between = [("from", project.default_branch.as_str()), ("to", mr.sha.as_str())];
        let compared: Compared = self.get("/repository/compare", &between).await?;
        Ok(Some(git_diff(&compared.diffs)))
    }

    async fn may_merge(&self) -> Result<bool, ForgeError> {
        #[derive(Deserialize)]
        struct Token {
            scopes: Vec<String>,
        }
        #[derive(Deserialize)]
        struct Project {
            #[serde(default)]
            permissions: Option<Permissions>,
        }
        #[derive(Deserialize)]
        struct Permissions {
            project_access: Option<Access>,
            group_access: Option<Access>,
        }
        #[derive(Deserialize)]
        struct Access {
            access_level: u32,
        }
        let itself = self.at(reqwest::Method::GET, &format!("{}/personal_access_tokens/self", self.base));
        let token: Token = Self::sent(itself).await?.json().await?;
        let project: Project = self.get("", &[]).await?;
        let level = project.permissions.and_then(|may| {
            [may.project_access, may.group_access].into_iter().flatten().map(|access| access.access_level).max()
        });
        // 30: a developer. Whether they may merge in this branch is for the forge to say.
        Ok(token.scopes.iter().any(|scope| scope == "api") && level.is_none_or(|level| level >= 30))
    }

    async fn merge(&self, number: i64, sha: &str, method: Method, message: &str) -> Result<(), ForgeError> {
        let how = match method {
            Method::Squash => serde_json::json!({
                "sha": sha, "squash": true, "merge_commit_message": message, "squash_commit_message": message,
            }),
            // Whether it squashes then is the project's own setting.
            _ => serde_json::json!({ "sha": sha, "merge_commit_message": message }),
        };
        merged(self.to(reqwest::Method::PUT, &format!("/merge_requests/{number}/merge")).json(&how)).await
    }
}

#[async_trait]
impl Issues for Gitlab {
    async fn me(&self) -> Result<String, ForgeError> {
        let request = self.at(reqwest::Method::GET, &format!("{}/user", self.base));
        Ok(Self::sent(request).await?.json::<Username>().await?.username)
    }

    async fn issues(&self, since: Option<&str>, closed: bool) -> Result<Vec<ForgeIssue>, ForgeError> {
        let mut query = Vec::new();
        if !closed {
            query.push(("state", "opened"));
        }
        query.extend(since.map(|since| ("updated_after", since)));
        let issues: Vec<ProjectIssue> = self.all("/issues", &query).await?;
        Ok(issues.into_iter().map(ForgeIssue::from).collect())
    }

    async fn issue(&self, number: i64) -> Result<ForgeIssue, ForgeError> {
        Ok(self.get::<ProjectIssue>(&format!("/issues/{number}"), &[]).await?.into())
    }

    async fn create_issue(&self, title: &str, body: &str) -> Result<ForgeIssue, ForgeError> {
        let issue = serde_json::json!({ "title": title, "description": body });
        Ok(Self::sent(self.to(reqwest::Method::POST, "/issues").json(&issue))
            .await?
            .json::<ProjectIssue>()
            .await?
            .into())
    }

    async fn edit_issue(&self, number: i64, edit: &IssueEdit) -> Result<(), ForgeError> {
        let mut fields = serde_json::Map::new();
        fields.extend(edit.title.as_ref().map(|title| ("title".into(), title.as_str().into())));
        fields.extend(edit.body.as_ref().map(|body| ("description".into(), body.as_str().into())));
        fields.extend(edit.open.map(|open| ("state_event".into(), if open { "reopen" } else { "close" }.into())));
        // GitLab makes the labels it does not have yet.
        fields.extend(edit.labels.as_ref().map(|labels| ("labels".into(), labels.join(",").into())));
        if let Some(assignee) = &edit.assignee {
            let mut ids = Vec::new();
            if let Some(login) = assignee {
                ids.extend(self.user_id(login).await?);
            }
            fields.insert("assignee_ids".into(), ids.into());
        }
        if !fields.is_empty() {
            Self::sent(self.to(reqwest::Method::PUT, &format!("/issues/{number}")).json(&fields)).await?;
        }
        Ok(())
    }

    async fn comments(&self, number: i64) -> Result<Vec<ForgeComment>, ForgeError> {
        let issue: ProjectIssue = self.get(&format!("/issues/{number}"), &[]).await?;
        let notes: Vec<Note> = self.all(&format!("/issues/{number}/notes"), &[]).await?;
        Ok(comments_of(&issue.web_url, notes))
    }

    async fn comment(&self, number: i64, body: &str) -> Result<(), ForgeError> {
        let request = self
            .to(reqwest::Method::POST, &format!("/issues/{number}/notes"))
            .json(&serde_json::json!({ "body": body }));
        Self::sent(request).await.map(drop)
    }

    async fn edit_comment(&self, number: i64, id: i64, body: &str) -> Result<(), ForgeError> {
        let request = self
            .to(reqwest::Method::PUT, &format!("/issues/{number}/notes/{id}"))
            .json(&serde_json::json!({ "body": body }));
        Self::sent(request).await.map(drop)
    }

    async fn delete_comment(&self, number: i64, id: i64) -> Result<(), ForgeError> {
        Self::sent(self.to(reqwest::Method::DELETE, &format!("/issues/{number}/notes/{id}"))).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use actix_web::http::header::{HeaderName, HeaderValue};

    use super::*;

    const MR: &str = include_str!("../tests/fixtures/gitlab/merge_request.json");

    fn mr(json: &str) -> MergeRequest {
        serde_json::from_str::<Mr>(json).unwrap().into()
    }

    #[test]
    fn a_merge_request_reads_as_one() {
        let forge = Gitlab::new(reqwest::Client::new(), "https://gitlab.example.org/", "acme/billing", "t", "s");
        assert_eq!(forge.api, "https://gitlab.example.org/api/v4/projects/acme%2Fbilling");
        let open = mr(MR);
        assert_eq!((open.number, open.branch.as_str(), open.state), (4, "eng-12-tax", LinkState::Open));
        assert_eq!(
            (open.sha.as_str(), open.url.as_str()),
            ("8a1b2c3d", "https://gitlab.example.org/acme/billing/-/merge_requests/4")
        );
        assert_eq!(mr(&MR.replace(r#""draft": false"#, r#""draft": true"#)).state, LinkState::Draft);
        assert_eq!(mr(&MR.replace(r#""state": "opened""#, r#""state": "merged""#)).state, LinkState::Merged);
        assert_eq!(mr(&MR.replace(r#""state": "opened""#, r#""state": "closed""#)).state, LinkState::Closed);
    }

    #[test]
    fn the_last_pipeline_is_the_ci() {
        let commit = include_str!("../tests/fixtures/gitlab/commit.json");
        let read = |json: &str| ci_of(serde_json::from_str(json).unwrap());
        let failed = Ci {
            sure: false,
            status: CiStatus::Failure,
            url: Some("https://gitlab.example.org/acme/billing/-/pipelines/61".into()),
        };
        assert_eq!(read(commit), failed);
        assert_eq!(
            read(&commit.replace(r#""status": "failed""#, r#""status": "canceled""#)).status,
            CiStatus::Canceled
        );
        assert_eq!(read(&commit.replace(r#""status": "failed""#, r#""status": "manual""#)).status, CiStatus::Pending);
        assert_eq!(read(r#"{"id":"8a1b2c3d","last_pipeline":null}"#), Ci::default());
    }

    #[test]
    fn a_merged_one_says_which_commits_landed() {
        let mr = |fields: &str| serde_json::from_str::<Merged>(&format!(r#"{{"sha":"b2",{fields}}}"#)).unwrap();
        let commits = include_str!("../tests/fixtures/gitlab/merge_request_commits.json");
        let read = |fields: &str| landed(mr(fields), serde_json::from_str(commits).unwrap()).shas;
        let ours = ["ed899a2f4b50b4370feeea94676502b42383c746", "6104942438c14ec7bd21c6cd5bd995272b3faff6"];
        assert_eq!(read(r#""merge_commit_sha":"m","squash_commit_sha":null"#), [ours[0], ours[1], "m"]);
        assert_eq!(read(r#""merge_commit_sha":"m","squash_commit_sha":"s""#), [ours[0], ours[1], "s", "m"]);
        assert_eq!(read(r#""merge_commit_sha":null"#), ours, "rebased, then fast-forward");
        let many = || (0..251).map(|n| LastCommit { id: n.to_string() }).collect::<Vec<_>>();
        let only = |sha: &str| Commits { shas: vec![sha.into()], partial: true };
        assert_eq!(landed(mr(r#""merge_commit_sha":"m""#), many()), only("m"));
        assert_eq!(landed(mr(r#""merge_commit_sha":null"#), many()), only("b2"));
    }

    #[test]
    fn issues_and_their_notes_read() {
        let issues: Vec<ProjectIssue> =
            serde_json::from_str(include_str!("../tests/fixtures/gitlab/issues.json")).unwrap();
        let issue = ForgeIssue::from(issues.into_iter().next().unwrap());
        assert_eq!((issue.number, issue.open, issue.author.as_str()), (9, true, "ann-lab"));
        assert_eq!(
            (issue.labels.as_slice(), issue.assignees.as_slice()),
            (&["bug".to_owned()][..], &["cy-lab".to_owned()][..])
        );
        let notes = serde_json::from_str(include_str!("../tests/fixtures/gitlab/notes.json")).unwrap();
        let comments = comments_of(&issue.url, notes);
        assert_eq!(comments.len(), 1, "the system note is left out");
        assert_eq!(comments[0].url, "https://gitlab.example.org/acme/billing/-/issues/9#note_302");
        assert_eq!((comments[0].author.as_str(), comments[0].body.as_str()), ("cy-lab", "Seen it too."));
    }

    #[test]
    fn diffs_are_put_back_in_git_s_format() {
        let files: Vec<FileDiff> = serde_json::from_str(include_str!("../tests/fixtures/gitlab/diffs.json")).unwrap();
        let diff = git_diff(&files);
        assert!(diff.starts_with("diff --git a/tax.txt b/tax.txt\nold mode 100644\nnew mode 100644\n--- a/tax.txt\n+++ b/tax.txt\n@@ -1 +1 @@\n"));
        assert!(diff.contains("diff --git a/rates.csv b/rates.csv\nnew file mode 100644\n--- /dev/null\n+++ b/rates.csv\n@@ -0,0 +1,2 @@\n"));
        assert!(diff.ends_with("+CH,8.1\n"));
        let odd = FileDiff {
            old_path: "a\ndiff --git a/x b/x".into(),
            new_path: "a".into(),
            a_mode: "120000".into(),
            b_mode: "120000".into(),
            diff: String::new(),
            new_file: false,
            deleted_file: false,
        };
        let odd = git_diff(&[odd]);
        assert_eq!(
            odd.lines().filter(|line| line.starts_with("diff --git")).count(),
            1,
            "a name does not end its line"
        );
        assert!(odd.contains("\nold mode 120000\n"), "a symbolic link says it is one");
    }

    #[test]
    fn webhooks_carry_their_secret_and_are_read() {
        let forge = Gitlab::new(reqwest::Client::new(), "https://gitlab.example.org", "acme/billing", "t", "secret");
        let mut headers = HeaderMap::new();
        headers.insert(HeaderName::from_static("x-gitlab-event"), HeaderValue::from_static("Merge Request Hook"));
        assert!(forge.sent_by(&headers) && !forge.verify(&headers, b""));
        headers.insert(HeaderName::from_static("x-gitlab-token"), HeaderValue::from_static("secreT"));
        assert!(!forge.verify(&headers, b""));
        headers.insert(HeaderName::from_static("x-gitlab-token"), HeaderValue::from_static("secret"));
        assert!(forge.verify(&headers, b""));

        let mut read = |event: &'static str, body: &str| {
            headers.insert(HeaderName::from_static("x-gitlab-event"), HeaderValue::from_static(event));
            forge.read(&headers, body.as_bytes()).unwrap()
        };
        let (repository, told) =
            read("Merge Request Hook", include_str!("../tests/fixtures/gitlab/hook_merge_request.json"));
        assert_eq!(repository, "acme/billing");
        assert!(
            matches!(told, Told::MergeRequest(mr) if mr.number == 4 && mr.sha == "8a1b2c3d" && mr.state == LinkState::Draft)
        );
        let pipeline = include_str!("../tests/fixtures/gitlab/hook_pipeline.json");
        assert_eq!(read("Pipeline Hook", pipeline).1, Told::Ci { sha: "8a1b2c3d".into() });

        let issue = include_str!("../tests/fixtures/gitlab/hook_issue.json");
        let fields = |told: Told| match told {
            Told::Issue { number: 9, fields, .. } => fields,
            _ => Vec::new(),
        };
        assert_eq!(fields(read("Issue Hook", issue).1), [Field::Title, Field::Labels], "what `changes` names");
        let opened = issue.replace(r#""action": "update""#, r#""action": "open""#);
        assert_eq!(
            read("Issue Hook", &opened).1,
            Told::Issue { number: 9, by: "ann-lab".into(), fields: Field::ALL.to_vec() }
        );
        let closed = issue.replace(r#""action": "update""#, r#""action": "close""#);
        assert_eq!(fields(read("Issue Hook", &closed).1), [Field::State]);

        let note = include_str!("../tests/fixtures/gitlab/hook_note.json");
        assert_eq!(read("Note Hook", note).1, Told::Comment { number: 9, by: "cy-lab".into() });
        let on_mr = note.replace(r#""noteable_type": "Issue""#, r#""noteable_type": "MergeRequest""#);
        assert_eq!(read("Note Hook", &on_mr).1, Told::Other, "a comment on a merge request");
        assert_eq!(read("Push Hook", pipeline).1, Told::Other);
    }
}
