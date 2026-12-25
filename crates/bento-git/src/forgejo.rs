//! Forgejo, and Gitea which it comes from: REST under `/api/v1`, webhooks signed in `X-Forgejo-Signature` (or
//! `X-Gitea-Signature`), the CI as the combined status of a commit (Forgejo Actions writes one per job).

use actix_web::http::header::HeaderMap;
use async_trait::async_trait;
use bento_sdk::types::{CiStatus, LinkProvider, LinkState};
use serde::Deserialize;

use crate::forge::{Ci, Forge, ForgeError, MergeRequest, Told, signed};

pub struct Forgejo {
    http: reqwest::Client,
    /// `https://git.example.org/api/v1/repos/owner/name`.
    api: String,
    token: String,
    secret: String,
}

impl Forgejo {
    pub fn new(http: reqwest::Client, url: &str, repository: &str, token: &str, secret: &str) -> Self {
        let api = format!("{}/api/v1/repos/{repository}", url.trim_end_matches('/'));
        Self { http, api, token: token.to_owned(), secret: secret.to_owned() }
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T, ForgeError> {
        let answer = self
            .http
            .get(format!("{}{path}", self.api))
            .header("Authorization", format!("token {}", self.token))
            .query(query)
            .send()
            .await?;
        if !answer.status().is_success() {
            return Err(ForgeError::Status(answer.status().as_u16()));
        }
        Ok(answer.json().await?)
    }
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
    Ci { status, url }
}

#[derive(Deserialize)]
struct Hook {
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
        let told = match (event, hook.pull_request, hook.sha) {
            ("pull_request", Some(pull), _) => Told::MergeRequest(pull.into()),
            ("status", _, Some(sha)) => Told::Ci { sha },
            _ => Told::Other,
        };
        Some((hook.repository.full_name, told))
    }

    async fn merge_request(&self, number: i64) -> Result<MergeRequest, ForgeError> {
        Ok(self.get::<Pull>(&format!("/pulls/{number}"), &[]).await?.into())
    }

    async fn open_merge_requests(&self) -> Result<Vec<MergeRequest>, ForgeError> {
        let mut all = Vec::new();
        for page in 1..=20 {
            let page = page.to_string();
            let pulls: Vec<Pull> = self.get("/pulls", &[("state", "open"), ("limit", "50"), ("page", &page)]).await?;
            let last = pulls.len() < 50;
            all.extend(pulls.into_iter().map(MergeRequest::from));
            if last {
                break;
            }
        }
        Ok(all)
    }

    async fn ci(&self, sha: &str) -> Result<Ci, ForgeError> {
        Ok(ci_of(self.get(&format!("/commits/{sha}/status"), &[]).await?))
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
        assert_eq!(failed, Ci { status: CiStatus::Failure, url: Some("https://ci/2".into()) });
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
    }
}
