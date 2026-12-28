//! Forgejo, and Gitea which it comes from: REST under `/api/v1`, webhooks signed in `X-Forgejo-Signature` (or
//! `X-Gitea-Signature`), the CI as the combined status of a commit (Forgejo Actions writes one per job).

use actix_web::http::header::HeaderMap;
use async_trait::async_trait;
use bento_sdk::types::{CiStatus, LinkProvider, LinkState};
use serde::Deserialize;

use crate::config::Method;
use crate::forge::{
    COMMITS_MAX, Ci, Commits, Field, Forge, ForgeComment, ForgeError, ForgeIssue, IssueEdit, Issues, MergeRequest,
    RepoCommit, Rights, Target, Told, landed, let_in, merged, signed,
};

pub struct Forgejo {
    http: reqwest::Client,
    /// `https://git.example.org/api/v1`.
    base: String,
    /// `https://git.example.org/api/v1/repos/owner/name`.
    api: String,
    token: String,
    secret: String,
}

impl Forgejo {
    pub fn new(http: reqwest::Client, url: &str, repository: &str, token: &str, secret: &str) -> Self {
        let base = format!("{}/api/v1", url.trim_end_matches('/'));
        let api = format!("{base}/repos/{repository}");
        Self { http, base, api, token: token.to_owned(), secret: secret.to_owned() }
    }

    /// A request to the repository's API, at `path` under it.
    fn to(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.api))
            .header("Authorization", format!("token {}", self.token))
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
        for page in 1..=20 {
            let page = page.to_string();
            let query = [query, &[("limit", "50"), ("page", &page)]].concat();
            let items: Vec<T> = self.get(path, &query).await?;
            let last = items.len() < 50;
            all.extend(items);
            if last || all.len() >= wanted {
                break;
            }
        }
        Ok(all)
    }

    /// The ids of these labels of the repository, made when missing.
    async fn label_ids(&self, names: &[String]) -> Result<Vec<i64>, ForgeError> {
        let mut known: Vec<RepoLabel> = self.all("/labels", &[]).await?;
        let mut ids = Vec::new();
        for name in names {
            let id = match known.iter().find(|label| label.name.eq_ignore_ascii_case(name)) {
                Some(label) => label.id,
                None => {
                    let made = serde_json::json!({ "name": name, "color": "#6b7280" });
                    let label: RepoLabel =
                        Self::sent(self.to(reqwest::Method::POST, "/labels").json(&made)).await?.json().await?;
                    known.push(RepoLabel { id: label.id, name: label.name });
                    label.id
                }
            };
            ids.push(id);
        }
        Ok(ids)
    }
}

#[derive(Deserialize)]
struct RepoLabel {
    id: i64,
    name: String,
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
    labels: Option<Vec<Named>>,
    #[serde(default)]
    assignees: Option<Vec<Login>>,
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
            labels: issue.labels.unwrap_or_default().into_iter().map(|label| label.name).collect(),
            assignees: issue.assignees.unwrap_or_default().into_iter().map(|user| user.login).collect(),
            author: issue.user.login,
            updated_at: issue.updated_at,
        }
    }
}

#[derive(Deserialize)]
struct RepoComment {
    id: i64,
    html_url: String,
    user: Login,
    #[serde(default)]
    body: String,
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
    merged: bool,
    #[serde(default)]
    draft: bool,
    head: Head,
}

#[derive(Deserialize)]
struct GitRef {
    object: RefObject,
}

#[derive(Deserialize)]
struct RefObject {
    sha: String,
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
        // Older versions have no `draft`: a title that starts with WIP says it.
        let wip = ["wip:", "[wip]", "draft:"].iter().any(|prefix| pull.title.to_lowercase().starts_with(prefix));
        let state = match (pull.state.as_str(), pull.merged) {
            (_, true) => LinkState::Merged,
            ("closed", false) => LinkState::Closed,
            _ if pull.draft || wip => LinkState::Draft,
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

/// Without any status yet, Forgejo sends `null` lists and empty states.
#[derive(Deserialize)]
struct Combined {
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    statuses: Option<Vec<Status>>,
}

#[derive(Deserialize)]
struct Status {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    target_url: Option<String>,
}

fn ci_of(combined: Combined) -> Ci {
    let statuses = combined.statuses.unwrap_or_default();
    let status = match combined.state.as_deref().unwrap_or_default() {
        _ if statuses.is_empty() => CiStatus::None,
        "success" | "warning" => CiStatus::Success,
        "failure" | "error" => CiStatus::Failure,
        "pending" => CiStatus::Running,
        _ => CiStatus::Pending,
    };
    // The run to look at: the first that failed, else the first.
    let failed = statuses.iter().find(|s| matches!(s.status.as_deref(), Some("failure" | "error")));
    let url = failed.or(statuses.first()).and_then(|s| s.target_url.clone()).filter(|url| !url.is_empty());
    let sure = status == CiStatus::Success && statuses.iter().any(|s| s.status.as_deref() == Some("success"));
    Ci { status, sure, url }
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
    #[serde(default)]
    sha: Option<String>,
}

#[derive(Deserialize)]
struct HookRepository {
    full_name: String,
}

fn header<'a>(headers: &'a HeaderMap, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|name| headers.get(*name)?.to_str().ok())
}

#[async_trait]
impl Forge for Forgejo {
    fn provider(&self) -> LinkProvider {
        LinkProvider::Forgejo
    }

    fn sent_by(&self, headers: &HeaderMap) -> bool {
        header(headers, &["X-Forgejo-Event", "X-Gitea-Event"]).is_some()
    }

    fn verify(&self, headers: &HeaderMap, body: &[u8]) -> bool {
        header(headers, &["X-Forgejo-Signature", "X-Gitea-Signature"])
            .is_some_and(|signature| signed(&self.secret, body, signature))
    }

    fn read(&self, headers: &HeaderMap, body: &[u8]) -> Option<(String, Told)> {
        let event = header(headers, &["X-Forgejo-Event", "X-Gitea-Event"])?;
        let hook: Hook = serde_json::from_slice(body).ok()?;
        let by = hook.sender.map(|sender| sender.login).unwrap_or_default();
        let issue = hook.issue.filter(|issue| issue.pull_request.is_none()).map(|issue| issue.number);
        let told = match (event, hook.pull_request, hook.sha, issue) {
            ("pull_request", Some(pull), ..) => Told::MergeRequest(pull.into()),
            ("status", _, Some(sha), _) => Told::Ci { sha },
            ("issue_comment", .., Some(number)) if matches!(hook.action.as_str(), "created" | "edited" | "deleted") => {
                Told::Comment { number, by }
            }
            ("issues" | "issue_assign" | "issue_label", .., Some(number)) => {
                let fields = match hook.action.as_str() {
                    "opened" => Field::ALL.to_vec(),
                    "edited" => crate::forge::edited(hook.changes.as_ref()),
                    "closed" | "reopened" => vec![Field::State],
                    "label_updated" | "label_cleared" => vec![Field::Labels],
                    "assigned" | "unassigned" => vec![Field::Assignee],
                    _ => Vec::new(),
                };
                if fields.is_empty() { Told::Other } else { Told::Issue { number, by, fields } }
            }
            _ => Told::Other,
        };
        Some((hook.repository.full_name, told))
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
        let pulls: Vec<Pull> = self.get("/pulls", &[("state", "closed"), ("limit", "50"), ("page", &page)]).await?;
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
        let history: Vec<RepoCommit> = self
            .first(
                "/commits",
                &[("sha", merged.as_str()), ("stat", "false"), ("verification", "false"), ("files", "false")],
                as_many,
            )
            .await?;
        Ok(landed(&branch, &history))
    }

    async fn ci(&self, sha: &str) -> Result<Ci, ForgeError> {
        Ok(ci_of(self.get(&format!("/commits/{sha}/status"), &[]).await?))
    }

    async fn diff(&self, mr: &MergeRequest) -> Result<String, ForgeError> {
        // Just after a push, it says the new commit and still gives the diff of the one before: that follows this ref.
        let is_at = async || {
            let refs: Vec<GitRef> = self.get(&format!("/git/refs/pull/{}/head", mr.number), &[]).await?;
            Ok::<_, ForgeError>(refs.iter().any(|at| at.object.sha == mr.sha))
        };
        for wait in [0, 1, 2, 2] {
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            if is_at().await? {
                let request = self.to(reqwest::Method::GET, &format!("/pulls/{}.diff", mr.number));
                let diff = Self::sent(request).await?.text().await?;
                if is_at().await? {
                    return Ok(diff);
                }
            }
        }
        Err(ForgeError::NotYet(mr.sha.clone()))
    }

    async fn lands(&self, mr: &MergeRequest) -> Result<Option<String>, ForgeError> {
        #[derive(Deserialize)]
        struct Happened {
            #[serde(rename = "type")]
            what: String,
        }
        // It has no diff of two commits to give. This one is of the default branch if it goes there now, and its history,
        // read last, says it never went elsewhere. `all` stops at 1000: past that, it cannot tell.
        let diff = self.diff(mr).await?;
        let target: Target = self.get(&format!("/pulls/{}", mr.number), &[]).await?;
        let history: Vec<Happened> = self.all(&format!("/issues/{}/timeline", mr.number), &[]).await?;
        let moved = history.len() >= 1000 || history.iter().any(|event| event.what == "change_target_branch");
        Ok((target.default().is_some() && !moved).then_some(diff))
    }

    async fn may_merge(&self) -> Result<bool, ForgeError> {
        // The repository tells what the account may do, not what its token may.
        let probe = self.to(reqwest::Method::POST, "/pulls/0/merge").json(&serde_json::json!({ "Do": "merge" }));
        Ok(self.get::<Rights>("", &[]).await?.push() && let_in(probe).await?)
    }

    async fn merge(&self, number: i64, sha: &str, method: Method, message: &str) -> Result<(), ForgeError> {
        let how = serde_json::json!({ "Do": method.as_str(), "head_commit_id": sha, "MergeMessageField": message });
        let ask = || merged(self.to(reqwest::Method::POST, &format!("/pulls/{number}/merge")).json(&how));
        // It works out whether it can merge after each push, and until then asks to come back.
        for _ in 0..5 {
            match ask().await {
                Err(ForgeError::Refused(why)) if why.to_lowercase().contains("try again later") => {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
                answer => return answer,
            }
        }
        ask().await
    }
}

#[async_trait]
impl Issues for Forgejo {
    async fn me(&self) -> Result<String, ForgeError> {
        let request =
            self.http.get(format!("{}/user", self.base)).header("Authorization", format!("token {}", self.token));
        Ok(Self::sent(request).await?.json::<Login>().await?.login)
    }

    async fn issues(&self, since: Option<&str>, closed: bool) -> Result<Vec<ForgeIssue>, ForgeError> {
        let mut query = vec![("type", "issues"), ("state", if closed { "all" } else { "open" })];
        query.extend(since.map(|since| ("since", since)));
        let issues: Vec<RepoIssue> = self.all("/issues", &query).await?;
        Ok(issues.into_iter().filter(|issue| issue.pull_request.is_none()).map(ForgeIssue::from).collect())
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
            let labels = serde_json::json!({ "labels": self.label_ids(labels).await? });
            Self::sent(self.to(reqwest::Method::PUT, &format!("/issues/{number}/labels")).json(&labels)).await?;
        }
        Ok(())
    }

    async fn comments(&self, number: i64) -> Result<Vec<ForgeComment>, ForgeError> {
        let comments: Vec<RepoComment> = self.get(&format!("/issues/{number}/comments"), &[]).await?;
        Ok(comments
            .into_iter()
            .map(|c| ForgeComment { id: c.id, url: c.html_url, author: c.user.login, body: c.body })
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

    const PULL: &str = r#"{"number":3,"html_url":"https://git.example.org/acme/billing/pulls/3","title":"ENG-12 tax table",
        "body":"Closes ENG-12","state":"open","merged":false,"draft":false,"head":{"ref":"eng-12-tax","sha":"abc"}}"#;

    #[test]
    fn a_pull_request_reads_as_a_merge_request() {
        let mr: MergeRequest = serde_json::from_str::<Pull>(PULL).unwrap().into();
        assert_eq!(
            (mr.number, mr.branch.as_str(), mr.sha.as_str(), mr.state),
            (3, "eng-12-tax", "abc", LinkState::Open)
        );
        let merged = PULL.replace(r#""state":"open","merged":false"#, r#""state":"closed","merged":true"#);
        assert_eq!(MergeRequest::from(serde_json::from_str::<Pull>(&merged).unwrap()).state, LinkState::Merged);
        let wip = PULL.replace("ENG-12 tax table", "WIP: tax table");
        assert_eq!(MergeRequest::from(serde_json::from_str::<Pull>(&wip).unwrap()).state, LinkState::Draft);
    }

    #[test]
    fn the_combined_status_is_the_ci() {
        let read = |json: &str| ci_of(serde_json::from_str(json).unwrap());
        assert_eq!(read(r#"{"state":"","statuses":[]}"#), Ci::default());
        assert_eq!(read(r#"{"state":null,"statuses":null}"#), Ci::default(), "a commit without any status yet");
        let failed = read(
            r#"{"state":"failure","statuses":[{"status":"success","target_url":"https://ci/1"},
            {"status":"failure","target_url":"https://ci/2"}]}"#,
        );
        assert_eq!(failed, Ci { status: CiStatus::Failure, sure: false, url: Some("https://ci/2".into()) });
        assert_eq!(read(r#"{"state":"pending","statuses":[{"status":"pending"}]}"#).status, CiStatus::Running);
    }

    #[test]
    fn webhooks_are_signed_and_read() {
        let forge = Forgejo::new(reqwest::Client::new(), "https://git.example.org/", "acme/billing", "t", "secret");
        assert_eq!(forge.api, "https://git.example.org/api/v1/repos/acme/billing");
        let body = format!(
            r#"{{"action":"opened","number":3,"pull_request":{PULL},"repository":{{"full_name":"acme/billing"}}}}"#
        );
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, b"secret");
        let signature = hex::encode(aws_lc_rs::hmac::sign(&key, body.as_bytes()).as_ref());
        let mut headers = HeaderMap::new();
        headers.insert(HeaderName::from_static("x-forgejo-event"), HeaderValue::from_static("pull_request"));
        assert!(forge.sent_by(&headers) && !forge.verify(&headers, body.as_bytes()));
        headers.insert(HeaderName::from_static("x-forgejo-signature"), HeaderValue::from_str(&signature).unwrap());
        assert!(forge.verify(&headers, body.as_bytes()));
        let (repository, told) = forge.read(&headers, body.as_bytes()).unwrap();
        assert_eq!(repository, "acme/billing");
        assert!(matches!(told, Told::MergeRequest(mr) if mr.number == 3));
        headers.insert(HeaderName::from_static("x-forgejo-event"), HeaderValue::from_static("status"));
        let status = r#"{"sha":"abc","state":"success","repository":{"full_name":"acme/billing"}}"#;
        assert_eq!(forge.read(&headers, status.as_bytes()).unwrap().1, Told::Ci { sha: "abc".into() });
        headers.insert(HeaderName::from_static("x-forgejo-event"), HeaderValue::from_static("push"));
        assert_eq!(forge.read(&headers, status.as_bytes()).unwrap().1, Told::Other);
        let mut issue = |event: &'static str, action: &str, pull: &str| {
            headers.insert(HeaderName::from_static("x-forgejo-event"), HeaderValue::from_static(event));
            let body = format!(
                r#"{{"action":"{action}","sender":{{"login":"ann"}},"repository":{{"full_name":"acme/billing"}},
                "issue":{{"number":7,"html_url":"u","title":"t","state":"open","user":{{"login":"bob"}},
                "updated_at":"2026-12-25T10:00:00+01:00","pull_request":{pull}}}}}"#
            );
            forge.read(&headers, body.as_bytes()).unwrap().1
        };
        let closed = Told::Issue { number: 7, by: "ann".into(), fields: vec![Field::State] };
        assert_eq!(issue("issues", "closed", "null"), closed);
        assert_eq!(
            issue("issue_label", "label_updated", "null"),
            Told::Issue { number: 7, by: "ann".into(), fields: vec![Field::Labels] }
        );
        assert_eq!(issue("issue_comment", "created", "null"), Told::Comment { number: 7, by: "ann".into() });
        assert_eq!(issue("issue_comment", "edited", "null"), Told::Comment { number: 7, by: "ann".into() });
        assert_eq!(issue("issue_comment", "deleted", "null"), Told::Comment { number: 7, by: "ann".into() });
        assert_eq!(issue("issue_comment", "created", "{}"), Told::Other, "a comment on a pull request");
        assert_eq!(issue("issues", "milestoned", "null"), Told::Other);
    }
}
