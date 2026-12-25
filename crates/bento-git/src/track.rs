//! Ties a merge request to the Bento issues it names (#189): a link with its state and CI on each, the run of an agent
//! that pushed its branch, and the issue completed once a merge says it closes it.

use async_trait::async_trait;
use bento_sdk::types::{
    AgentSession, Issue, IssueChange, LinkKind, LinkState, LinkUpsert, StateCategory, WorkflowState,
};

use crate::forge::{Forge, ForgeError, MergeRequest, closed_keys, issue_keys};

#[derive(Debug, thiserror::Error)]
pub enum TrackError {
    #[error("Bento: {0}")]
    Bento(#[from] bento_sdk::Error),
    #[error("forge: {0}")]
    Forge(#[from] ForgeError),
}

/// What tracking needs of Bento, in one workspace.
#[async_trait]
pub trait Bento: Send + Sync {
    /// `None` when there is no such issue, or the key may not see it.
    async fn issue(&self, key: &str) -> Result<Option<Issue>, bento_sdk::Error>;
    async fn sessions(&self, issue: &str) -> Result<Vec<AgentSession>, bento_sdk::Error>;
    async fn link(&self, issue: &str, link: &LinkUpsert) -> Result<(), bento_sdk::Error>;
    async fn states(&self, team: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error>;
    async fn move_to(&self, issue: &str, state: &str) -> Result<(), bento_sdk::Error>;
}

/// The SDK, in the workspace of its key.
#[derive(Clone)]
pub struct Sdk {
    pub client: bento_sdk::Client,
    pub workspace: String,
}

#[async_trait]
impl Bento for Sdk {
    async fn issue(&self, key: &str) -> Result<Option<Issue>, bento_sdk::Error> {
        match self.client.read_issue(&self.workspace, key).await {
            Ok(issue) => Ok(Some(issue)),
            Err(bento_sdk::Error::Api { status, .. }) if status.as_u16() == 404 => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn sessions(&self, issue: &str) -> Result<Vec<AgentSession>, bento_sdk::Error> {
        self.client.read_agent_sessions(&self.workspace, issue).await
    }

    async fn link(&self, issue: &str, link: &LinkUpsert) -> Result<(), bento_sdk::Error> {
        self.client.upsert_external_link(&self.workspace, issue, link).await.map(drop)
    }

    async fn states(&self, team: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error> {
        self.client.read_states(&self.workspace, team).await
    }

    async fn move_to(&self, issue: &str, state: &str) -> Result<(), bento_sdk::Error> {
        let change = IssueChange { state: Some(state.to_owned()), ..IssueChange::default() };
        self.client.change_issue(&self.workspace, issue, &change).await.map(drop)
    }
}

/// Links the merge request to every issue it names, in its branch, title or description. Returns how many.
pub async fn track(bento: &dyn Bento, forge: &dyn Forge, mr: &MergeRequest) -> Result<usize, TrackError> {
    let keys = issue_keys(&format!("{} {} {}", mr.branch, mr.title, mr.body));
    if keys.is_empty() {
        return Ok(0);
    }
    let ci = forge.ci(&mr.sha).await?;
    let closes =
        if mr.state == LinkState::Merged { closed_keys(&format!("{}\n{}", mr.title, mr.body)) } else { Vec::new() };
    let mut linked = 0usize;
    for key in keys {
        let Some(issue) = bento.issue(&key).await? else { continue };
        let sessions = bento.sessions(&issue.id).await?;
        let session = sessions.into_iter().find(|s| s.branch.as_deref() == Some(mr.branch.as_str())).map(|s| s.id);
        let link = LinkUpsert {
            url: mr.url.clone(),
            kind: LinkKind::MergeRequest,
            provider: Some(forge.provider()),
            title: Some(mr.title.clone()),
            state: Some(mr.state),
            ci_status: ci.status,
            ci_url: ci.url.clone(),
            session,
            attachment: None,
        };
        bento.link(&issue.id, &link).await?;
        linked = linked.saturating_add(1);
        if closes.contains(&key) {
            complete(bento, &issue).await?;
        }
    }
    Ok(linked)
}

/// Moves the issue to its team's first completed state, unless it is over already.
async fn complete(bento: &dyn Bento, issue: &Issue) -> Result<(), TrackError> {
    let states = bento.states(&issue.team).await?;
    let over = |state: &WorkflowState| matches!(state.category, StateCategory::Completed | StateCategory::Canceled);
    if states.iter().any(|state| state.id == issue.state && over(state)) {
        return Ok(());
    }
    if let Some(done) = states.iter().find(|state| state.category == StateCategory::Completed) {
        bento.move_to(&issue.id, &done.id).await?;
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use std::sync::{Arc, Mutex};

    use actix_web::http::header::HeaderMap;
    use bento_sdk::types::{CiStatus, LinkProvider};

    use super::*;
    use crate::forge::{Ci, Told};

    /// Bento with issues ENG-1 (open) and ENG-2 (done), and what was asked of it.
    /// Clones share what was asked.
    #[derive(Clone, Default)]
    pub struct FakeBento {
        pub links: Arc<Mutex<Vec<(String, LinkUpsert)>>>,
        pub moved: Arc<Mutex<Vec<(String, String)>>>,
    }

    fn issue(id: &str, state: &str) -> Issue {
        serde_json::from_value(serde_json::json!({
            "id": id, "identifier": id, "team": "eng", "title": "t", "description": null, "description_version": null,
            "state": state, "priority": "none", "estimate": null, "due_date": null, "creator": null, "assignee": null,
            "created_at": "2026-12-25T10:00:00Z", "updated_at": "2026-12-25T10:00:00Z", "started_at": null,
            "completed_at": null, "canceled_at": null, "trashed_at": null, "labels": [], "parent": null, "project": null,
            "milestone": null, "cycle": null, "recurring_task": null
        }))
        .unwrap()
    }

    #[async_trait]
    impl Bento for FakeBento {
        async fn issue(&self, key: &str) -> Result<Option<Issue>, bento_sdk::Error> {
            Ok(match key {
                "ENG-1" => Some(issue("ENG-1", "todo")),
                "ENG-2" => Some(issue("ENG-2", "done")),
                _ => None,
            })
        }

        async fn sessions(&self, issue: &str) -> Result<Vec<AgentSession>, bento_sdk::Error> {
            if issue != "ENG-1" {
                return Ok(Vec::new());
            }
            let session = serde_json::json!({
                "id": "s1", "issue": "ENG-1", "agent": "a", "started_by": null, "owner": null, "invited": [],
                "status": "running", "runs_on": [], "runner": null, "external_url": null, "input_tokens": 0,
                "output_tokens": 0, "cost_micros": 0, "summary": null, "branch": "eng-1-fix", "pull_request": null,
                "waiting_for": null, "lease_until": null, "created_at": "2026-12-25T10:00:00Z",
                "updated_at": "2026-12-25T10:00:00Z", "ended_at": null
            });
            Ok(vec![serde_json::from_value(session).unwrap()])
        }

        async fn link(&self, issue: &str, link: &LinkUpsert) -> Result<(), bento_sdk::Error> {
            self.links.lock().unwrap().push((issue.to_owned(), link.clone()));
            Ok(())
        }

        async fn states(&self, _: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error> {
            let state = |id: &str, category: &str| {
                serde_json::from_value(
                    serde_json::json!({ "id": id, "name": id, "category": category, "color": "#000", "position": 0 }),
                )
                .unwrap()
            };
            Ok(vec![state("todo", "unstarted"), state("done", "completed")])
        }

        async fn move_to(&self, issue: &str, state: &str) -> Result<(), bento_sdk::Error> {
            self.moved.lock().unwrap().push((issue.to_owned(), state.to_owned()));
            Ok(())
        }
    }

    /// A forge whose every commit failed its CI.
    pub struct FakeForge;

    #[async_trait]
    impl Forge for FakeForge {
        fn provider(&self) -> LinkProvider {
            LinkProvider::Forgejo
        }
        fn sent_by(&self, _: &HeaderMap) -> bool {
            true
        }
        fn verify(&self, _: &HeaderMap, _: &[u8]) -> bool {
            true
        }
        fn read(&self, _: &HeaderMap, _: &[u8]) -> Option<(String, Told)> {
            None
        }
        async fn merge_request(&self, _: i64) -> Result<MergeRequest, ForgeError> {
            Err(ForgeError::Status(404))
        }
        async fn open_merge_requests(&self) -> Result<Vec<MergeRequest>, ForgeError> {
            Ok(Vec::new())
        }
        async fn ci(&self, _: &str) -> Result<Ci, ForgeError> {
            Ok(Ci { status: CiStatus::Failure, url: Some("https://ci/1".into()) })
        }
    }

    pub fn mr(state: LinkState, body: &str) -> MergeRequest {
        MergeRequest {
            number: 3,
            url: "https://git.example.org/acme/r/pulls/3".into(),
            title: "Fix the login".into(),
            body: body.into(),
            branch: "eng-1-fix".into(),
            sha: "abc".into(),
            state,
        }
    }

    #[tokio::test]
    async fn a_merge_request_is_linked_to_the_issues_it_names_with_its_run_and_ci() {
        let bento = FakeBento::default();
        let linked = track(&bento, &FakeForge, &mr(LinkState::Open, "Also ENG-2, and ENG-404")).await.unwrap();
        assert_eq!(linked, 2, "the unknown key is skipped");
        let links = bento.links.lock().unwrap();
        let (issue, link) = &links[0];
        assert_eq!((issue.as_str(), link.kind, link.state), ("ENG-1", LinkKind::MergeRequest, Some(LinkState::Open)));
        assert_eq!((link.ci_status, link.ci_url.as_deref()), (CiStatus::Failure, Some("https://ci/1")));
        assert_eq!(link.session.as_deref(), Some("s1"), "the run that pushed the branch");
        assert_eq!(links[1].1.session, None);
        assert!(bento.moved.lock().unwrap().is_empty(), "open: nothing is closed");
    }

    #[tokio::test]
    async fn a_merge_that_closes_an_issue_completes_it_once() {
        let bento = FakeBento::default();
        track(&bento, &FakeForge, &mr(LinkState::Merged, "Closes ENG-1, fixes ENG-2")).await.unwrap();
        assert_eq!(*bento.moved.lock().unwrap(), [("ENG-1".to_owned(), "done".to_owned())], "ENG-2 is done already");
        let bento = FakeBento::default();
        track(&bento, &FakeForge, &mr(LinkState::Closed, "Closes ENG-1")).await.unwrap();
        assert!(bento.moved.lock().unwrap().is_empty(), "closed without merging closes nothing");
        let none = MergeRequest { branch: "main".into(), title: "Typo".into(), ..mr(LinkState::Open, "") };
        assert_eq!(track(&bento, &FakeForge, &none).await.unwrap(), 0);
    }
}
