//! GitHub, and GitHub Enterprise Server: REST at `api.github.com` (or `/api/v3`), webhooks signed in
//! `X-Hub-Signature-256`. The CI is both the commit's statuses and its check runs, which GitHub Actions writes.

use actix_web::http::header::HeaderMap;
use async_trait::async_trait;
use bento_sdk::types::{CiStatus, LinkProvider, LinkState};
use serde::Deserialize;

use crate::config::Method;
use crate::forge::{
    COMMITS_MAX, Ci, Commits, Field, Forge, ForgeComment, ForgeError, ForgeIssue, IssueEdit, Issues, MergeRequest,
    RepoCommit, Rights, Target, Told, landed, let_in, merged, signed,
};

pub struct Github {
    http: reqwest::Client,
    /// `https://api.github.com`, or `https://github.example.org/api/v3`.
    base: String,
    /// `{base}/repos/owner/name`.
    api: String,
    token: String,
    secret: String,
}

impl Github {
    pub fn new(http: reqwest::Client, url: &str, repository: &str, token: &str, secret: &str) -> Self {
        let url = url.trim_end_matches('/');
        let base = if url == "https://github.com" || url == "https://api.github.com" {
            "https://api.github.com".to_owned()
        } else {
            format!("{url}/api/v3")
        };
        let api = format!("{base}/repos/{repository}");
        Self { http, base, api, token: token.to_owned(), secret: secret.to_owned() }
    }

    /// A request to `url`, as the token.
    fn at(&self, method: reqwest::Method, url: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, url)
            .bearer_auth(&self.token)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
    }

    /// A request to the repository's API, at `path` under it.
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

    /// Every page of a list, up to 1000 items.
    async fn all<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Vec<T>, ForgeError> {
        self.first(path, query, 1000).await
    }

    /// The first pages of a list, until they hold this many items.
    async fn first<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        wanted: usize,
    ) -> Result<Vec<T>, ForgeError> {
        let mut all = Vec::new();
        for page in 1..=10 {
            let page = page.to_string();
            let query = [query, &[("per_page", "100"), ("page", &page)]].concat();
            let items: Vec<T> = self.get(path, &query).await?;
            let last = items.len() < 100;
            all.extend(items);
            if last || all.len() >= wanted {
                break;
            }
        }
        Ok(all)
    }
}

#[derive(Deserialize)]
struct Login {
    login: String,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct RepoIssue {
    number: i64,
    html_url: String,
    title: String,
    #[serde(default)]
    body: Option<String>,
    state: String,
    #[serde(default)]
    labels: Vec<Named>,
    #[serde(default)]
    assignees: Vec<Login>,
    user: Login,
    updated_at: String,
    /// Set on the issue a pull request is.
    #[serde(default)]
    pull_request: Option<serde_json::Value>,
}

impl From<RepoIssue> for ForgeIssue {
    fn from(issue: RepoIssue) -> Self {
        Self {
            number: issue.number,
            url: issue.html_url,
            title: issue.title,
            body: issue.body.unwrap_or_default(),
            open: issue.state != "closed",
            labels: issue.labels.into_iter().map(|label| label.name).collect(),
            assignees: issue.assignees.into_iter().map(|user| user.login).collect(),
            author: issue.user.login,
            updated_at: issue.updated_at,
        }
    }
}

/// The issues of a list, without the pull requests GitHub lists with them.
fn issues_of(issues: Vec<RepoIssue>) -> Vec<ForgeIssue> {
    issues.into_iter().filter(|issue| issue.pull_request.is_none()).map(ForgeIssue::from).collect()
}

#[derive(Deserialize)]
struct RepoComment {
    id: i64,
    html_url: String,
    user: Login,
    #[serde(default)]
    body: Option<String>,
}

#[derive(Deserialize)]
struct Pull {
    number: i64,
    html_url: String,
    title: String,
    #[serde(default)]
    body: Option<String>,
    state: String,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    draft: bool,
    head: Head,
}

/// What a pull request says once merged.
#[derive(Deserialize)]
struct Merged {
    /// The merge or squashed commit, or the last of those rebased.
    merge_commit_sha: Option<String>,
    /// How many its branch has: the list stops at 250 on GitHub.
    #[serde(default)]
    commits: usize,
}

#[derive(Deserialize)]
struct Head {
    #[serde(rename = "ref")]
    branch: String,
    sha: String,
}

impl From<Pull> for MergeRequest {
    fn from(pull: Pull) -> Self {
        let state = match (pull.state.as_str(), pull.merged_at.is_some()) {
            (_, true) => LinkState::Merged,
            ("closed", false) => LinkState::Closed,
            _ if pull.draft => LinkState::Draft,
            _ => LinkState::Open,
        };
        Self {
            number: pull.number,
            url: pull.html_url,
            title: pull.title,
            body: pull.body.unwrap_or_default(),
            branch: pull.head.branch,
            sha: pull.head.sha,
            state,
        }
    }
}

#[derive(Default, Deserialize)]
struct Combined {
    #[serde(default)]
    total_count: usize,
    #[serde(default)]
    statuses: Vec<Status>,
}

#[derive(Deserialize)]
struct Status {
    state: String,
    #[serde(default)]
    target_url: Option<String>,
}

#[derive(Default, Deserialize)]
struct Checks {
    #[serde(default)]
    total_count: usize,
    #[serde(default)]
    check_runs: Vec<CheckRun>,
}

#[derive(Deserialize)]
struct CheckRun {
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
}

/// How bad a status is: the worst of a commit's is its CI.
fn rank(status: CiStatus) -> u8 {
    match status {
        CiStatus::Failure => 5,
        CiStatus::Canceled => 4,
        CiStatus::Running => 3,
        CiStatus::Pending => 2,
        CiStatus::Success => 1,
        _ => 0,
    }
}

fn ci_of(combined: Combined, checks: Checks) -> Ci {
    let read = combined.statuses.len() >= combined.total_count && checks.check_runs.len() >= checks.total_count;
    let sure = read
        && (combined.statuses.iter().any(|status| status.state == "success")
            || checks.check_runs.iter().any(|run| run.conclusion.as_deref() == Some("success")));
    let statuses = combined.statuses.into_iter().map(|s| {
        let status = match s.state.as_str() {
            "success" => CiStatus::Success,
            "failure" | "error" => CiStatus::Failure,
            _ => CiStatus::Pending,
        };
        (status, s.target_url)
    });
    let runs = checks.check_runs.into_iter().map(|run| {
        let status = match (run.status.as_str(), run.conclusion.as_deref()) {
            ("completed", Some("failure" | "timed_out" | "action_required" | "startup_failure")) => CiStatus::Failure,
            ("completed", Some("cancelled")) => CiStatus::Canceled,
            ("completed", _) => CiStatus::Success,
            _ => CiStatus::Running,
        };
        (status, run.html_url)
    });
    let all: Vec<(CiStatus, Option<String>)> = statuses.chain(runs).collect();
    let status = all.iter().map(|(status, _)| *status).max_by_key(|status| rank(*status)).unwrap_or(CiStatus::None);
    // The run to look at: the first that failed, else the first.
    let failed = all.iter().find(|(status, _)| *status == CiStatus::Failure);
    let url = failed.or(all.first()).and_then(|(_, url)| url.clone()).filter(|url| !url.is_empty());
    Ci { status, sure: sure && status == CiStatus::Success, url }
}

#[derive(Deserialize)]
struct HeadSha {
    head_sha: String,
}

#[derive(Deserialize)]
struct Hook {
    #[serde(default)]
    action: String,
    #[serde(default)]
    changes: Option<serde_json::Value>,
    #[serde(default)]
    issue: Option<RepoIssue>,
    #[serde(default)]
    sender: Option<Login>,
    repository: HookRepository,
    #[serde(default)]
    pull_request: Option<Pull>,
    /// Of a `status` event.
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    check_suite: Option<HeadSha>,
    #[serde(default)]
    check_run: Option<HeadSha>,
}

#[derive(Deserialize)]
struct HookRepository {
    full_name: String,
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn told(event: &str, hook: Hook) -> Told {
    let by = hook.sender.map(|sender| sender.login).unwrap_or_default();
    let issue = hook.issue.filter(|issue| issue.pull_request.is_none()).map(|issue| issue.number);
    let action = hook.action.as_str();
    match (event, hook.pull_request, issue) {
        ("pull_request", Some(pull), _)
            if matches!(
                action,
                "opened" | "edited" | "reopened" | "synchronize" | "closed" | "ready_for_review" | "converted_to_draft"
            ) =>
        {
            Told::MergeRequest(pull.into())
        }
        ("status", ..) => hook.sha.map_or(Told::Other, |sha| Told::Ci { sha }),
        ("check_suite" | "check_run", ..) => {
            hook.check_suite.or(hook.check_run).map_or(Told::Other, |head| Told::Ci { sha: head.head_sha })
        }
        ("issue_comment", _, Some(number)) if matches!(action, "created" | "edited" | "deleted") => {
            Told::Comment { number, by }
        }
        ("issues", _, Some(number)) => {
            let fields = match action {
                "opened" => Field::ALL.to_vec(),
                "edited" => crate::forge::edited(hook.changes.as_ref()),
                "closed" | "reopened" => vec![Field::State],
                "labeled" | "unlabeled" => vec![Field::Labels],
                "assigned" | "unassigned" => vec![Field::Assignee],
                _ => Vec::new(),
            };
            if fields.is_empty() { Told::Other } else { Told::Issue { number, by, fields } }
        }
        _ => Told::Other,
    }
}

#[async_trait]
impl Forge for Github {
    fn provider(&self) -> LinkProvider {
        LinkProvider::Github
    }

    fn sent_by(&self, headers: &HeaderMap) -> bool {
        header(headers, "X-GitHub-Event").is_some()
    }

    fn verify(&self, headers: &HeaderMap, body: &[u8]) -> bool {
        header(headers, "X-Hub-Signature-256")
            .and_then(|signature| signature.strip_prefix("sha256="))
            .is_some_and(|signature| signed(&self.secret, body, signature))
    }

    fn read(&self, headers: &HeaderMap, body: &[u8]) -> Option<(String, Told)> {
        let event = header(headers, "X-GitHub-Event")?;
        let hook: Hook = serde_json::from_slice(body).ok()?;
        let repository = hook.repository.full_name.clone();
        Some((repository, told(event, hook)))
    }

    async fn merge_request(&self, number: i64) -> Result<MergeRequest, ForgeError> {
        Ok(self.get::<Pull>(&format!("/pulls/{number}"), &[]).await?.into())
    }

    async fn open_merge_requests(&self) -> Result<Vec<MergeRequest>, ForgeError> {
        let pulls: Vec<Pull> = self.all("/pulls", &[("state", "open")]).await?;
        Ok(pulls.into_iter().map(MergeRequest::from).collect())
    }

    async fn merged(&self, page: usize) -> Result<Option<Vec<MergeRequest>>, ForgeError> {
        let page = page.to_string();
        let pulls: Vec<Pull> = self.get("/pulls", &[("state", "closed"), ("per_page", "100"), ("page", &page)]).await?;
        let merged = |mr: &MergeRequest| mr.state == LinkState::Merged;
        Ok((!pulls.is_empty()).then(|| pulls.into_iter().map(MergeRequest::from).filter(merged).collect()))
    }

    async fn merged_commits(&self, number: i64) -> Result<Commits, ForgeError> {
        let pull: Merged = self.get(&format!("/pulls/{number}"), &[]).await?;
        let path = format!("/pulls/{number}/commits");
        let branch: Vec<RepoCommit> = self.first(&path, &[], COMMITS_MAX.saturating_add(1)).await?;
        let Some(merged) = pull.merge_commit_sha else { return Ok(landed(&branch, &[])) };
        if pull.commits.max(branch.len()) > COMMITS_MAX {
            return Ok(Commits { shas: vec![merged], partial: true });
        }
        let as_many = branch.len().saturating_add(1);
        let history: Vec<RepoCommit> = self.first("/commits", &[("sha", &merged)], as_many).await?;
        Ok(landed(&branch, &history))
    }

    async fn ci(&self, sha: &str) -> Result<Ci, ForgeError> {
        let combined = self.get(&format!("/commits/{sha}/status"), &[("per_page", "100")]).await?;
        let checks = self.get(&format!("/commits/{sha}/check-runs"), &[("per_page", "100")]).await?;
        Ok(ci_of(combined, checks))
    }

    async fn diff(&self, mr: &MergeRequest) -> Result<String, ForgeError> {
        let request = self
            .to(reqwest::Method::GET, &format!("/pulls/{}", mr.number))
            .header("Accept", "application/vnd.github.diff");
        Ok(Self::sent(request).await?.text().await?)
    }

    async fn lands(&self, mr: &MergeRequest) -> Result<Option<String>, ForgeError> {
        let target: Target = self.get(&format!("/pulls/{}", mr.number), &[]).await?;
        let Some(branch) = target.default() else { return Ok(None) };
        let request = self
            .to(reqwest::Method::GET, &format!("/compare/{branch}...{}", mr.sha))
            .header("Accept", "application/vnd.github.diff");
        Ok(Some(Self::sent(request).await?.text().await?))
    }

    async fn may_merge(&self) -> Result<bool, ForgeError> {
        // The repository tells what the account may do, not what its token may.
        let probe = self.to(reqwest::Method::PUT, "/pulls/0/merge").json(&serde_json::json!({}));
        Ok(self.get::<Rights>("", &[]).await?.push() && let_in(probe).await?)
    }

    async fn merge(&self, number: i64, sha: &str, method: Method, message: &str) -> Result<(), ForgeError> {
        // A rebase has no commit of its own to say it.
        let how = match method {
            Method::Rebase => serde_json::json!({ "sha": sha, "merge_method": method.as_str() }),
            _ => serde_json::json!({ "sha": sha, "merge_method": method.as_str(), "commit_message": message }),
        };
        merged(self.to(reqwest::Method::PUT, &format!("/pulls/{number}/merge")).json(&how)).await
    }
}

#[async_trait]
impl Issues for Github {
    async fn me(&self) -> Result<String, ForgeError> {
        let request = self.at(reqwest::Method::GET, &format!("{}/user", self.base));
        Ok(Self::sent(request).await?.json::<Login>().await?.login)
    }

    async fn issues(&self, since: Option<&str>, closed: bool) -> Result<Vec<ForgeIssue>, ForgeError> {
        let mut query = vec![("state", if closed { "all" } else { "open" })];
        query.extend(since.map(|since| ("since", since)));
        Ok(issues_of(self.all("/issues", &query).await?))
    }

    async fn issue(&self, number: i64) -> Result<ForgeIssue, ForgeError> {
        Ok(self.get::<RepoIssue>(&format!("/issues/{number}"), &[]).await?.into())
    }

    async fn create_issue(&self, title: &str, body: &str) -> Result<ForgeIssue, ForgeError> {
        let request =
            self.to(reqwest::Method::POST, "/issues").json(&serde_json::json!({ "title": title, "body": body }));
        Ok(Self::sent(request).await?.json::<RepoIssue>().await?.into())
    }

    async fn edit_issue(&self, number: i64, edit: &IssueEdit) -> Result<(), ForgeError> {
        let mut fields = serde_json::Map::new();
        fields.extend(edit.title.as_ref().map(|title| ("title".into(), title.as_str().into())));
        fields.extend(edit.body.as_ref().map(|body| ("body".into(), body.as_str().into())));
        fields.extend(edit.open.map(|open| ("state".into(), if open { "open" } else { "closed" }.into())));
        if let Some(assignee) = &edit.assignee {
            fields.insert("assignees".into(), assignee.iter().cloned().collect::<Vec<_>>().into());
        }
        if !fields.is_empty() {
            Self::sent(self.to(reqwest::Method::PATCH, &format!("/issues/{number}")).json(&fields)).await?;
        }
        if let Some(labels) = &edit.labels {
            // GitHub makes the labels it does not have yet.
            let labels = serde_json::json!({ "labels": labels });
            Self::sent(self.to(reqwest::Method::PUT, &format!("/issues/{number}/labels")).json(&labels)).await?;
        }
        Ok(())
    }

    async fn comments(&self, number: i64) -> Result<Vec<ForgeComment>, ForgeError> {
        let comments: Vec<RepoComment> = self.all(&format!("/issues/{number}/comments"), &[]).await?;
        Ok(comments
            .into_iter()
            .map(|c| ForgeComment { id: c.id, url: c.html_url, author: c.user.login, body: c.body.unwrap_or_default() })
            .collect())
    }

    async fn comment(&self, number: i64, body: &str) -> Result<(), ForgeError> {
        let request = self
            .to(reqwest::Method::POST, &format!("/issues/{number}/comments"))
            .json(&serde_json::json!({ "body": body }));
        Self::sent(request).await.map(drop)
    }

    async fn edit_comment(&self, _: i64, id: i64, body: &str) -> Result<(), ForgeError> {
        let request = self
            .to(reqwest::Method::PATCH, &format!("/issues/comments/{id}"))
            .json(&serde_json::json!({ "body": body }));
        Self::sent(request).await.map(drop)
    }

    async fn delete_comment(&self, _: i64, id: i64) -> Result<(), ForgeError> {
        Self::sent(self.to(reqwest::Method::DELETE, &format!("/issues/comments/{id}"))).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use actix_web::http::header::{HeaderName, HeaderValue};

    use super::*;

    const PULL: &str = include_str!("../tests/fixtures/github/pull.json");

    fn pull(json: &str) -> MergeRequest {
        serde_json::from_str::<Pull>(json).unwrap().into()
    }

    #[test]
    fn the_api_is_github_s_or_the_enterprise_server_s() {
        let at = |url: &str| Github::new(reqwest::Client::new(), url, "acme/billing", "t", "s").api;
        assert_eq!(at("https://github.com/"), "https://api.github.com/repos/acme/billing");
        assert_eq!(at("https://github.example.org"), "https://github.example.org/api/v3/repos/acme/billing");
    }

    #[test]
    fn a_pull_request_reads_as_a_merge_request() {
        let mr = pull(PULL);
        assert_eq!((mr.number, mr.branch.as_str(), mr.state), (7, "eng-12-tax", LinkState::Open));
        assert_eq!((mr.sha.as_str(), mr.body.as_str()), ("6dcb09b5b57875f334f61aebed695e2e4193db5e", "Closes ENG-12"));
        assert_eq!(pull(&PULL.replace(r#""draft": false"#, r#""draft": true"#)).state, LinkState::Draft);
        let closed = PULL.replace(r#""state": "open""#, r#""state": "closed""#);
        assert_eq!(pull(&closed).state, LinkState::Closed);
        let merged = closed.replace(r#""merged_at": null"#, r#""merged_at": "2026-12-25T11:00:00Z""#);
        assert_eq!(pull(&merged).state, LinkState::Merged);
    }

    #[test]
    fn a_merged_one_says_which_commits_landed() {
        let merged: Merged = serde_json::from_str(PULL).unwrap();
        let sha = merged.merge_commit_sha.unwrap();
        assert_eq!((sha.as_str(), merged.commits), ("e5bd3914e2e596debea16f433f57875b5b90bcd6", 2));
        let read = |json: &str| serde_json::from_str::<Vec<RepoCommit>>(json).unwrap();
        let json = include_str!("../tests/fixtures/github/pull_commits.json");
        let branch = read(json);
        // The target's history once rebased: other ids, the latest first.
        let mut target = read(&json.replace("6dcb09b5", "e5bd3914").replace("7638417d", "aaaaaaaa"));
        target.reverse();
        let shas = landed(&branch, &target).shas;
        assert_eq!(shas.iter().map(|sha| &sha[..8]).collect::<Vec<_>>(), ["e5bd3914", "aaaaaaaa"]);
    }

    #[test]
    fn the_ci_is_the_worst_of_statuses_and_check_runs() {
        let combined = || serde_json::from_str(include_str!("../tests/fixtures/github/status.json")).unwrap();
        let checks = || serde_json::from_str(include_str!("../tests/fixtures/github/check_runs.json")).unwrap();
        assert_eq!(ci_of(combined(), Checks::default()).status, CiStatus::Success, "the statuses pass");
        let ci = ci_of(combined(), checks());
        assert_eq!(ci.status, CiStatus::Failure, "a check run of Actions fails");
        assert_eq!(ci.url.as_deref(), Some("https://github.com/acme/billing/runs/2"));
        assert_eq!(ci_of(Combined::default(), Checks::default()), Ci::default());
        let running = r#"{"check_runs":[{"status":"in_progress","conclusion":null,"html_url":"u"}]}"#;
        assert_eq!(ci_of(combined(), serde_json::from_str(running).unwrap()).status, CiStatus::Running);
        let canceled = r#"{"check_runs":[{"status":"completed","conclusion":"cancelled"}]}"#;
        assert_eq!(ci_of(Combined::default(), serde_json::from_str(canceled).unwrap()).status, CiStatus::Canceled);
    }

    #[test]
    fn issue_lists_leave_pull_requests_out() {
        let issues = issues_of(serde_json::from_str(include_str!("../tests/fixtures/github/issues.json")).unwrap());
        assert_eq!(issues.len(), 1, "the second is a pull request");
        let issue = &issues[0];
        assert_eq!((issue.number, issue.open, issue.author.as_str()), (5, true, "ann-octo"));
        assert_eq!(
            (issue.labels.as_slice(), issue.assignees.as_slice()),
            (&["bug".to_owned()][..], &["cy-octo".to_owned()][..])
        );
    }

    #[test]
    fn webhooks_are_signed_and_read() {
        let forge = Github::new(reqwest::Client::new(), "https://github.com", "acme/billing", "t", "secret");
        let body = include_str!("../tests/fixtures/github/hook_pull_request.json");
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, b"secret");
        let signature = format!("sha256={}", hex::encode(aws_lc_rs::hmac::sign(&key, body.as_bytes()).as_ref()));
        let mut headers = HeaderMap::new();
        headers.insert(HeaderName::from_static("x-github-event"), HeaderValue::from_static("pull_request"));
        assert!(forge.sent_by(&headers) && !forge.verify(&headers, body.as_bytes()));
        headers.insert(HeaderName::from_static("x-hub-signature-256"), HeaderValue::from_str(&signature).unwrap());
        assert!(forge.verify(&headers, body.as_bytes()));
        let bare = signature.trim_start_matches("sha256=").to_owned();
        headers.insert(HeaderName::from_static("x-hub-signature-256"), HeaderValue::from_str(&bare).unwrap());
        assert!(!forge.verify(&headers, body.as_bytes()), "the prefix is part of it");

        let mut read = |event: &'static str, body: &str| {
            headers.insert(HeaderName::from_static("x-github-event"), HeaderValue::from_static(event));
            forge.read(&headers, body.as_bytes()).unwrap()
        };
        let (repository, told) = read("pull_request", body);
        assert_eq!(repository, "acme/billing");
        assert!(matches!(told, Told::MergeRequest(mr) if mr.number == 7 && mr.state == LinkState::Open));
        let labeled = body.replace(r#""action": "synchronize""#, r#""action": "labeled""#);
        assert_eq!(read("pull_request", &labeled).1, Told::Other);
        let sha = "6dcb09b5b57875f334f61aebed695e2e4193db5e";
        let status = format!(r#"{{"sha":"{sha}","state":"failure","repository":{{"full_name":"acme/billing"}}}}"#);
        assert_eq!(read("status", &status).1, Told::Ci { sha: sha.into() });
        let run = include_str!("../tests/fixtures/github/hook_check_run.json");
        assert_eq!(read("check_run", run).1, Told::Ci { sha: sha.into() });

        let issues = include_str!("../tests/fixtures/github/hook_issues.json");
        let issue = |action: &str| issues.replace(r#""action": "opened""#, &format!(r#""action": "{action}""#));
        let opened = Told::Issue { number: 5, by: "ann-octo".into(), fields: Field::ALL.to_vec() };
        assert_eq!(read("issues", issues).1, opened);
        let fields = |told: Told| match told {
            Told::Issue { fields, .. } => fields,
            _ => Vec::new(),
        };
        assert_eq!(fields(read("issues", &issue("edited")).1), [Field::Title, Field::Body]);
        assert_eq!(fields(read("issues", &issue("reopened")).1), [Field::State]);
        assert_eq!(fields(read("issues", &issue("unlabeled")).1), [Field::Labels]);
        assert_eq!(fields(read("issues", &issue("assigned")).1), [Field::Assignee]);
        assert_eq!(read("issues", &issue("pinned")).1, Told::Other);

        let comment = include_str!("../tests/fixtures/github/hook_issue_comment.json");
        assert_eq!(read("issue_comment", comment).1, Told::Comment { number: 5, by: "cy-octo".into() });
        let on_pull = comment.replace(r#""pull_request": null"#, r#""pull_request": {"url": "u"}"#);
        assert_eq!(read("issue_comment", &on_pull).1, Told::Other, "a comment on a pull request");
        assert_eq!(read("push", &status).1, Told::Other);
    }
}
