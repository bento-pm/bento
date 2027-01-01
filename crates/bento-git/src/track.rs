//! Ties a merge request to the Bento issues it names (#189): a link with its state and CI on each, the run of an agent
//! that pushed its branch, the issue completed once a merge says it closes it, and its diff at its last push (#187).

use async_trait::async_trait;
use bento_sdk::types::{
    AgentSession, CiStatus, Issue, IssueChange, LinkKind, LinkMerge, LinkState, LinkUpsert, MergeState, RefuseMerge,
    StateCategory, StateRole, WorkflowState,
};

use crate::config::Method;
use crate::forge::{Commits, Forge, ForgeError, MergeRequest, closed_keys, issue_keys, snapshot};

#[derive(Debug, thiserror::Error)]
pub enum TrackError {
    #[error("Bento: {0}")]
    Bento(#[from] bento_sdk::Error),
    #[error("forge: {0}")]
    Forge(#[from] ForgeError),
    #[error(transparent)]
    Marks(#[from] crate::marks::MarksError),
}

/// What tracking needs of Bento, in one workspace.
#[async_trait]
pub trait Bento: Send + Sync {
    /// `None` when there is no such issue, or the key may not see it.
    async fn issue(&self, key: &str) -> Result<Option<Issue>, bento_sdk::Error>;
    async fn sessions(&self, issue: &str) -> Result<Vec<AgentSession>, bento_sdk::Error>;
    /// Returns the merge that someone asked for and that is still to do.
    async fn link(&self, issue: &str, link: &LinkUpsert) -> Result<Option<LinkMerge>, bento_sdk::Error>;
    async fn refuse(&self, issue: &str, refusal: &RefuseMerge) -> Result<(), bento_sdk::Error>;
    /// The URLs of the merge requests that brought a commit.
    async fn brought(&self, commit: &str) -> Result<Vec<String>, bento_sdk::Error>;
    async fn states(&self, team: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error>;
    async fn move_to(&self, issue: &str, state: &str) -> Result<(), bento_sdk::Error>;
    /// The name of the file the link at this URL holds, if `bento-git` attached it: anyone can name one as it does.
    async fn snapshot(&self, issue: &str, url: &str) -> Result<Option<String>, bento_sdk::Error>;
    /// Attaches a file to the issue: its id.
    async fn attach(&self, issue: &str, name: &str, body: Vec<u8>) -> Result<String, bento_sdk::Error>;
}

/// The SDK, in the workspace of its key.
#[derive(Clone)]
pub struct Sdk {
    pub client: bento_sdk::Client,
    pub workspace: String,
    /// The membership it acts as.
    pub me: String,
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

    async fn link(&self, issue: &str, link: &LinkUpsert) -> Result<Option<LinkMerge>, bento_sdk::Error> {
        let link = self.client.upsert_external_link(&self.workspace, issue, link).await?;
        Ok(link.merge.filter(|merge| merge.state == MergeState::Asked))
    }

    async fn refuse(&self, issue: &str, refusal: &RefuseMerge) -> Result<(), bento_sdk::Error> {
        self.client.refuse_merge(&self.workspace, issue, refusal).await
    }

    async fn brought(&self, commit: &str) -> Result<Vec<String>, bento_sdk::Error> {
        let links = self.client.find_commit_links(&self.workspace, commit).await?;
        Ok(links.into_iter().map(|found| found.link.url).collect())
    }

    async fn states(&self, team: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error> {
        self.client.read_states(&self.workspace, team).await
    }

    async fn move_to(&self, issue: &str, state: &str) -> Result<(), bento_sdk::Error> {
        let change = IssueChange { state: Some(state.to_owned()), ..IssueChange::default() };
        self.client.change_issue(&self.workspace, issue, &change).await.map(drop)
    }

    async fn snapshot(&self, issue: &str, url: &str) -> Result<Option<String>, bento_sdk::Error> {
        let links = self.client.read_external_links(&self.workspace, issue).await?;
        let Some(held) = links.into_iter().find(|link| link.url == url).and_then(|link| link.attachment) else {
            return Ok(None);
        };
        let files = self.client.read_attachments(&self.workspace, issue).await?;
        Ok(files.into_iter().find(|file| file.id == held && file.uploaded_by == self.me).map(|file| file.file_name))
    }

    async fn attach(&self, issue: &str, name: &str, body: Vec<u8>) -> Result<String, bento_sdk::Error> {
        Ok(self.client.create_attachment(&self.workspace, issue, name, None, body).await?.id)
    }
}

/// The file a diff at this commit is kept in: the app shows the commit from it.
pub fn diff_name(sha: &str) -> String {
    format!("diff-{sha}.diff")
}

/// An issue a merge request names.
pub struct Linked {
    key: String,
    issue: Issue,
    /// The merge someone asked for from it.
    asked: Option<LinkMerge>,
    ci: CiStatus,
}

/// Links the merge request to every issue it names, merges it when someone asked for it, and completes those its merge
/// closes. Returns how many it names. `merge`: how, where it may.
pub async fn track(
    bento: &dyn Bento,
    forge: &dyn Forge,
    mr: &MergeRequest,
    merge: Option<Method>,
) -> Result<usize, TrackError> {
    let linked = follow(bento, forge, mr, merge).await?;
    let asked: Vec<(&Linked, &LinkMerge)> = linked.iter().filter_map(|l| Some((l, l.asked.as_ref()?))).collect();
    let Some((first, ask)) = asked.first().filter(|_| matches!(mr.state, LinkState::Open | LinkState::Draft)) else {
        return Ok(linked.len());
    };
    let why = match merge {
        None => "bento-git may not merge in this repository.".to_owned(),
        // Read from the forge just now: what Bento was told may be older.
        Some(_) if !matches!(first.ci, CiStatus::Success | CiStatus::None) => {
            "The CI of this commit has not passed.".to_owned()
        }
        Some(_) if ask.rule.is_some() && linked.len() != 1 => "It names several issues: a person decides.".to_owned(),
        Some(method) => match merge_asked(forge, mr, ask, method).await {
            Ok(()) => {
                tracing::info!(url = %mr.url, sha = %ask.head, "merged");
                follow(bento, forge, &forge.merge_request(mr.number).await?, merge).await?;
                return Ok(linked.len());
            }
            Err(ForgeError::Refused(why)) => {
                // It was merged or pushed to meanwhile: Bento says that by itself.
                let now = forge.merge_request(mr.number).await?;
                if now.state == LinkState::Merged || now.sha != ask.head {
                    follow(bento, forge, &now, merge).await?;
                    return Ok(linked.len());
                }
                why
            }
            // It may pass: the next pass asks again.
            Err(e) => return Err(e.into()),
        },
    };
    tracing::info!(url = %mr.url, sha = %ask.head, why, "not merged");
    let reason: String = why.chars().take(REFUSAL_MAX).collect();
    for (linked, ask) in asked {
        let refusal = RefuseMerge { url: mr.url.clone(), head: ask.head.clone(), reason: reason.clone() };
        bento.refuse(&linked.issue.id, &refusal).await?;
    }
    Ok(linked.len())
}

/// Merges it as asked. No person looked at what a rule asks for: the forge is read once more, and says the same.
async fn merge_asked(forge: &dyn Forge, mr: &MergeRequest, ask: &LinkMerge, method: Method) -> Result<(), ForgeError> {
    if ask.rule.is_some() {
        let refused = |why: &str| Err(ForgeError::Refused(why.to_owned()));
        let ci = forge.ci(&ask.head).await?;
        if ci.status != CiStatus::Success || !ci.sure {
            return refused("Its CI did not succeed, or skipped everything: a person decides.");
        }
        // Another target branch changes the diff, and not the commit.
        let Some(diff) = forge.lands(mr).await? else {
            return refused("It does not go to the default branch, or did not always: a person decides.");
        };
        let diff = snapshot(&diff);
        let sha256 = hex::encode(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, diff.as_bytes()));
        if ask.diff_sha256.as_ref() != Some(&sha256) {
            return refused("Its diff is not the one the rule read: a person decides.");
        }
        let now = forge.merge_request(mr.number).await?;
        if now.sha != ask.head || now.state != LinkState::Open {
            return refused("It changed since the rule read it: a person decides.");
        }
    }
    forge.merge(mr.number, &ask.head, method, &ask.message).await
}

/// What Bento keeps of a refusal, in characters.
const REFUSAL_MAX: usize = 1000;

/// Links it, and completes the issues its merge closes.
async fn follow(
    bento: &dyn Bento,
    forge: &dyn Forge,
    mr: &MergeRequest,
    merge: Option<Method>,
) -> Result<Vec<Linked>, TrackError> {
    let linked = link(bento, forge, mr, merge.is_some()).await?;
    let closes =
        if mr.state == LinkState::Merged { closed_keys(&format!("{}\n{}", mr.title, mr.body)) } else { Vec::new() };
    for Linked { key, issue, .. } in &linked {
        if closes.contains(key) {
            complete(bento, issue).await?;
        }
    }
    Ok(linked)
}

/// Links the merge request to every issue it names, in its branch, title or description, and returns them. Once merged,
/// it marks the ones it reverts as undone.
pub async fn link(
    bento: &dyn Bento,
    forge: &dyn Forge,
    mr: &MergeRequest,
    mergeable: bool,
) -> Result<Vec<Linked>, TrackError> {
    let linked = write(bento, forge, mr, (mergeable, false)).await?;
    if mr.state == LinkState::Merged
        && let Err(e) = undo(bento, forge, mr).await
    {
        tracing::warn!(url = %mr.url, error = %e, "cannot tell what it reverts; `bento-git backfill` tries again");
    }
    Ok(linked)
}

/// Marks the merge requests of the same repository that `mr` says it reverts, by their number or one of their commits.
async fn undo(bento: &dyn Bento, forge: &dyn Forge, mr: &MergeRequest) -> Result<(), TrackError> {
    let Some((repository, _)) = mr.url.rsplit_once('/') else { return Ok(()) };
    let (mut numbers, commits) = reverted(repository, &mr.body);
    for commit in commits {
        let urls = bento.brought(&commit).await?;
        let of_ours =
            urls.iter().filter_map(|url| url.strip_prefix(repository)?.strip_prefix('/')?.parse::<i64>().ok());
        numbers.extend(of_ours);
    }
    numbers.sort_unstable();
    numbers.dedup();
    for number in numbers.into_iter().filter(|number| *number != mr.number) {
        let old = forge.merge_request(number).await?;
        if old.state == LinkState::Merged {
            write(bento, forge, &old, (false, true)).await?;
        }
    }
    Ok(())
}

/// What the text the forges and git write says is reverted: `Reverts acme/r#3`, `This reverts merge request !3` and
/// `This reverts commit <sha>`. A repository named in full must be the one whose merge requests are under `repository`.
fn reverted(repository: &str, body: &str) -> (Vec<i64>, Vec<String>) {
    let (mut numbers, mut commits) = (Vec::new(), Vec::new());
    for line in body.lines() {
        let line = line.trim();
        let Some(what) = line.strip_prefix("Reverts ").or_else(|| line.strip_prefix("This reverts ")) else { continue };
        let what = what.strip_prefix("merge request ").or_else(|| what.strip_prefix("pull request ")).unwrap_or(what);
        let first = what.split_whitespace().next().unwrap_or_default().trim_end_matches('.');
        if let Some(sha) = what.strip_prefix("commit ") {
            let sha: String = sha.chars().take_while(char::is_ascii_hexdigit).collect();
            commits.extend(Some(sha).filter(|sha| sha.len() >= 40));
        } else if let Some((name, number)) = first.split_once(['#', '!'])
            && (name.is_empty() || repository.contains(&format!("/{name}/")))
        {
            numbers.extend(number.parse::<i64>().ok());
        }
    }
    (numbers, commits)
}

async fn write(
    bento: &dyn Bento,
    forge: &dyn Forge,
    mr: &MergeRequest,
    (mergeable, undone): (bool, bool),
) -> Result<Vec<Linked>, TrackError> {
    let keys = issue_keys(&format!("{} {} {}", mr.branch, mr.title, mr.body));
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let ci = forge.ci(&mr.sha).await?;
    let mut linked = Vec::new();
    // Asked once for all the issues, as the diff.
    let mut commits: Option<Commits> = None;
    let name = diff_name(&mr.sha);
    // Fetched once for all the issues, and only for those that do not have it at this commit.
    let mut diff: Option<Option<Vec<u8>>> = None;
    for key in keys {
        let Some(issue) = bento.issue(&key).await? else { continue };
        let sessions = bento.sessions(&issue.id).await?;
        let session = sessions.into_iter().find(|s| s.branch.as_deref() == Some(mr.branch.as_str())).map(|s| s.id);
        let (mut attachment, mut unread) = (None, false);
        if bento.snapshot(&issue.id, &mr.url).await?.as_deref() != Some(name.as_str()) {
            if diff.is_none() {
                diff = Some(match forge.diff(mr).await {
                    Ok(diff) => Some(snapshot(&diff).into_bytes()),
                    Err(e) => {
                        tracing::warn!(url = %mr.url, error = %e, "cannot read the diff; the next pass tries again");
                        None
                    }
                });
            }
            if let Some(Some(body)) = &diff {
                attachment = Some(bento.attach(&issue.id, &name, body.clone()).await?);
            }
            unread = attachment.is_none();
        }
        if mr.state == LinkState::Merged && commits.is_none() {
            commits = Some(forge.merged_commits(mr.number).await.unwrap_or_else(|e| {
                tracing::warn!(url = %mr.url, error = %e, "cannot read its commits; `bento-git backfill` tries again");
                Commits::default()
            }));
        }
        let Commits { shas, partial } = commits.clone().unwrap_or_default();
        let link = LinkUpsert {
            url: mr.url.clone(),
            kind: LinkKind::MergeRequest,
            provider: Some(forge.provider()),
            title: Some(mr.title.clone()),
            state: Some(mr.state),
            head: Some(mr.sha.clone()).filter(|sha| !sha.is_empty()),
            ci_status: ci.status,
            ci_url: ci.url.clone(),
            session,
            attachment,
            commits: shas,
            commits_partial: partial,
            mergeable: Some(mergeable),
            undone: undone.then_some(true),
        };
        // Without the forge's diff, what was approved may be someone else's: the next pass tells.
        let asked = bento.link(&issue.id, &link).await?.filter(|_| !unread);
        linked.push(Linked { key, issue, asked, ci: ci.status });
    }
    Ok(linked)
}

/// The state the team has for what is done. A server from before teams could choose does not say: the first completed.
pub fn done_state(states: &[WorkflowState]) -> Option<&WorkflowState> {
    let chosen = states.iter().find(|state| state.role == Some(StateRole::Done));
    chosen.or_else(|| states.iter().find(|state| state.category == StateCategory::Completed))
}

/// Moves the issue to its team's done state, unless it is over already.
async fn complete(bento: &dyn Bento, issue: &Issue) -> Result<(), TrackError> {
    let states = bento.states(&issue.team).await?;
    let over = |state: &WorkflowState| matches!(state.category, StateCategory::Completed | StateCategory::Canceled);
    if states.iter().any(|state| state.id == issue.state && over(state)) {
        return Ok(());
    }
    if let Some(done) = done_state(&states) {
        bento.move_to(&issue.id, &done.id).await?;
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use std::sync::{Arc, Mutex};

    use actix_web::http::header::HeaderMap;
    use bento_sdk::types::{CiStatus, LinkProvider, RuleSignature};

    use super::*;
    use crate::forge::{Ci, Told};

    /// An issue, a file name and its body.
    pub type File = (String, String, Vec<u8>);

    /// Bento with issues ENG-1 (open) and ENG-2 (done), and what was asked of it.
    /// Clones share what was asked.
    #[derive(Clone, Default)]
    pub struct FakeBento {
        pub links: Arc<Mutex<Vec<(String, LinkUpsert)>>>,
        pub moved: Arc<Mutex<Vec<(String, String)>>>,
        pub files: Arc<Mutex<Vec<File>>>,
        /// The commit someone asked to merge, on ENG-1.
        pub asked: Arc<Mutex<Option<String>>>,
        /// A rule asked, which read the diff of this SHA-256.
        pub rule: Option<String>,
        pub refused: Arc<Mutex<Vec<String>>>,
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

        async fn link(&self, issue: &str, link: &LinkUpsert) -> Result<Option<LinkMerge>, bento_sdk::Error> {
            self.links.lock().unwrap().push((issue.to_owned(), link.clone()));
            let mut asked = self.asked.lock().unwrap();
            asked.take_if(|head| link.head.as_ref() != Some(head));
            Ok(asked.clone().filter(|_| issue == "ENG-1").map(|head| LinkMerge {
                head,
                by: self.rule.is_none().then(|| "ann".into()),
                rule: self.rule.as_ref().map(|_| RuleSignature { name: "Docs".into(), author: "ann".into() }),
                diff_sha256: self.rule.clone(),
                at: String::new(),
                message: "Asked by Ann".into(),
                state: MergeState::Asked,
                refusal: None,
                via: None,
            }))
        }

        async fn refuse(&self, _: &str, refusal: &RefuseMerge) -> Result<(), bento_sdk::Error> {
            self.refused.lock().unwrap().push(refusal.reason.clone());
            *self.asked.lock().unwrap() = None;
            Ok(())
        }

        async fn brought(&self, commit: &str) -> Result<Vec<String>, bento_sdk::Error> {
            let links = self.links.lock().unwrap();
            let brought = links.iter().filter(|(_, link)| link.commits.iter().any(|sha| sha == commit));
            Ok(brought.map(|(_, link)| link.url.clone()).collect())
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

        async fn snapshot(&self, issue: &str, url: &str) -> Result<Option<String>, bento_sdk::Error> {
            let links = self.links.lock().unwrap();
            let held = links.iter().rev().find(|(i, link)| i == issue && link.url == url && link.attachment.is_some());
            let id = held.and_then(|(_, link)| link.attachment.clone());
            Ok(id.and_then(|id| self.files.lock().unwrap().get(id.parse::<usize>().unwrap()).map(|f| f.1.clone())))
        }

        async fn attach(&self, issue: &str, name: &str, body: Vec<u8>) -> Result<String, bento_sdk::Error> {
            let mut files = self.files.lock().unwrap();
            files.push((issue.to_owned(), name.to_owned(), body));
            Ok(files.len().saturating_sub(1).to_string())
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
        async fn merge_request(&self, number: i64) -> Result<MergeRequest, ForgeError> {
            if number == 3 { Ok(mr(LinkState::Merged, "Closes ENG-1")) } else { Err(ForgeError::Status(404)) }
        }
        async fn open_merge_requests(&self) -> Result<Vec<MergeRequest>, ForgeError> {
            Ok(Vec::new())
        }
        async fn merged(&self, page: usize) -> Result<Option<Vec<MergeRequest>>, ForgeError> {
            Ok((page == 1).then(|| vec![mr(LinkState::Merged, "Closes ENG-1")]))
        }
        async fn merged_commits(&self, _: i64) -> Result<Commits, ForgeError> {
            Ok(Commits { shas: vec!["abc".into(), "merge".into()], partial: false })
        }
        async fn ci(&self, _: &str) -> Result<Ci, ForgeError> {
            Ok(Ci { status: CiStatus::Failure, sure: false, url: Some("https://ci/1".into()) })
        }
        async fn diff(&self, mr: &MergeRequest) -> Result<String, ForgeError> {
            Ok(format!("diff --git a/{0} b/{0}\n", mr.sha))
        }
        async fn lands(&self, _: &MergeRequest) -> Result<Option<String>, ForgeError> {
            Ok(None)
        }
        async fn may_merge(&self) -> Result<bool, ForgeError> {
            Ok(false)
        }
        async fn merge(&self, _: i64, _: &str, _: Method, _: &str) -> Result<(), ForgeError> {
            Err(ForgeError::Status(404))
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
        let linked = track(&bento, &FakeForge, &mr(LinkState::Open, "Also ENG-2, and ENG-404"), None).await.unwrap();
        assert_eq!(linked, 2, "the unknown key is skipped");
        let links = bento.links.lock().unwrap();
        let (issue, link) = &links[0];
        assert_eq!((issue.as_str(), link.kind, link.state), ("ENG-1", LinkKind::MergeRequest, Some(LinkState::Open)));
        assert_eq!((link.ci_status, link.ci_url.as_deref()), (CiStatus::Failure, Some("https://ci/1")));
        assert_eq!((link.head.as_deref(), link.commits.len()), (Some("abc"), 0), "at its head, nothing landed yet");
        assert_eq!(link.session.as_deref(), Some("s1"), "the run that pushed the branch");
        assert_eq!(links[1].1.session, None);
        assert!(bento.moved.lock().unwrap().is_empty(), "open: nothing is closed");
        drop(links);
        let files = bento.files.lock().unwrap().clone();
        assert_eq!(files.len(), 2, "its diff on each issue");
        assert_eq!(
            (files[0].1.as_str(), files[0].2.as_slice()),
            ("diff-abc.diff", b"diff --git a/abc b/abc\n".as_slice())
        );
        assert_eq!(bento.links.lock().unwrap()[0].1.attachment.as_deref(), Some("0"));
    }

    #[tokio::test]
    async fn the_diff_is_taken_again_after_a_push_only() {
        let bento = FakeBento::default();
        track(&bento, &FakeForge, &mr(LinkState::Open, ""), None).await.unwrap();
        track(&bento, &FakeForge, &mr(LinkState::Open, ""), None).await.unwrap();
        assert_eq!(bento.files.lock().unwrap().len(), 1, "the same commit");
        assert_eq!(bento.links.lock().unwrap()[1].1.attachment, None, "the link keeps the one it has");
        track(&bento, &FakeForge, &MergeRequest { sha: "def".into(), ..mr(LinkState::Open, "") }, None).await.unwrap();
        assert_eq!(bento.files.lock().unwrap()[1].1, "diff-def.diff");
    }

    #[tokio::test]
    async fn a_merge_that_closes_an_issue_completes_it_once() {
        let bento = FakeBento::default();
        track(&bento, &FakeForge, &mr(LinkState::Merged, "Closes ENG-1, fixes ENG-2"), None).await.unwrap();
        assert_eq!(*bento.moved.lock().unwrap(), [("ENG-1".to_owned(), "done".to_owned())], "ENG-2 is done already");
        assert_eq!(bento.links.lock().unwrap()[1].1.commits, ["abc", "merge"], "on each issue");
        let bento = FakeBento::default();
        track(&bento, &FakeForge, &mr(LinkState::Closed, "Closes ENG-1"), None).await.unwrap();
        assert!(bento.moved.lock().unwrap().is_empty(), "closed without merging closes nothing");
        let none = MergeRequest { branch: "main".into(), title: "Typo".into(), ..mr(LinkState::Open, "") };
        assert_eq!(track(&bento, &FakeForge, &none, None).await.unwrap(), 0);
    }

    #[test]
    fn a_merge_completes_with_the_state_the_team_chose() {
        let state = |id: &str, category: &str, role: serde_json::Value| {
            let state =
                serde_json::json!({ "id": id, "name": id, "category": category, "color": "#000", "role": role });
            serde_json::from_value::<WorkflowState>(state).unwrap()
        };
        let none = serde_json::Value::Null;
        let states = [
            state("doing", "started", "review".into()),
            state("shipped", "completed", none.clone()),
            state("done", "completed", "done".into()),
        ];
        assert_eq!(done_state(&states).unwrap().id, "done", "not the first in order");
        assert_eq!(done_state(&states[..2]).unwrap().id, "shipped", "a server from before the roles");
        assert!(done_state(&states[..1]).is_none());
    }

    #[tokio::test]
    async fn a_merged_revert_marks_what_it_reverts() {
        let revert = |state, body: &str| MergeRequest {
            number: 4,
            url: "https://git.example.org/acme/r/pulls/4".into(),
            title: "Revert \"Fix the login\"".into(),
            branch: "revert-3".into(),
            ..mr(state, body)
        };
        for (state, body, undone) in [
            (LinkState::Merged, "Reverts acme/r#3", 1),
            (LinkState::Merged, "This reverts merge request !3", 1),
            (LinkState::Merged, "Reverts other/r#3", 0),
            (LinkState::Merged, "Reverts #404", 0),
            (LinkState::Open, "Reverts acme/r#3", 0),
        ] {
            let bento = FakeBento::default();
            assert_eq!(track(&bento, &FakeForge, &revert(state, body), None).await.unwrap(), 0, "it names no issue");
            let links = bento.links.lock().unwrap();
            assert_eq!(links.len(), undone, "{body}");
            assert!(links.iter().all(|(issue, link)| issue == "ENG-1" && link.undone == Some(true)));
            assert!(bento.moved.lock().unwrap().is_empty(), "the issue stays where it is");
        }
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let said = format!("Revert \"x\"\n\nThis reverts commit {sha}.\nReverts #12.");
        assert_eq!(reverted("https://git.example.org/acme/r/pulls", &said), (vec![12], vec![sha.to_owned()]));
    }

    /// A forge whose merge request 3 is at `now`, and that answers a merge as told.
    struct Merging {
        now: Mutex<MergeRequest>,
        answers: Mutex<Vec<Result<(), ForgeError>>>,
        ci: CiStatus,
        /// Its CI at each reading, instead of `ci`.
        later: Mutex<Vec<CiStatus>>,
        skipped: bool,
        diff: String,
        /// What it brings to the default branch.
        lands: Option<String>,
        merges: Mutex<Vec<(String, Method, String)>>,
    }

    #[async_trait]
    impl Forge for Merging {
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
            Ok(self.now.lock().unwrap().clone())
        }
        async fn open_merge_requests(&self) -> Result<Vec<MergeRequest>, ForgeError> {
            Ok(Vec::new())
        }
        async fn merged(&self, _: usize) -> Result<Option<Vec<MergeRequest>>, ForgeError> {
            Ok(None)
        }
        async fn merged_commits(&self, _: i64) -> Result<Commits, ForgeError> {
            Ok(Commits { shas: vec!["merge".into()], partial: false })
        }
        async fn ci(&self, _: &str) -> Result<Ci, ForgeError> {
            let mut later = self.later.lock().unwrap();
            let ci = if later.len() > 1 { later.remove(0) } else { self.ci };
            Ok(Ci { status: ci, sure: ci == CiStatus::Success && !self.skipped, url: None })
        }
        async fn diff(&self, _: &MergeRequest) -> Result<String, ForgeError> {
            if self.diff == "down" { Err(ForgeError::Status(502)) } else { Ok(self.diff.clone()) }
        }
        async fn lands(&self, _: &MergeRequest) -> Result<Option<String>, ForgeError> {
            Ok(self.lands.clone())
        }
        async fn may_merge(&self) -> Result<bool, ForgeError> {
            Ok(true)
        }
        async fn merge(&self, _: i64, sha: &str, method: Method, message: &str) -> Result<(), ForgeError> {
            self.merges.lock().unwrap().push((sha.into(), method, message.into()));
            let answer = self.answers.lock().unwrap().remove(0);
            if answer.is_ok() {
                self.now.lock().unwrap().state = LinkState::Merged;
            }
            answer
        }
    }

    #[tokio::test]
    async fn what_was_asked_is_merged_once_at_its_commit_and_a_refusal_is_told() {
        let open = || mr(LinkState::Open, "Closes ENG-1");
        let asked = || FakeBento { asked: Arc::new(Mutex::new(Some("abc".into()))), ..FakeBento::default() };
        let forge = |ci, answers| Merging {
            now: Mutex::new(open()),
            answers: Mutex::new(answers),
            ci,
            later: Mutex::default(),
            skipped: false,
            diff: String::new(),
            lands: None,
            merges: Mutex::default(),
        };
        let count = |forge: &Merging| forge.merges.lock().unwrap().len();
        let refused = |why: &str| Err(ForgeError::Refused(why.into()));
        let squash = Some(Method::Squash);

        // An outage is tried again, then it is merged, and its issue is done.
        let (bento, git) = (asked(), forge(CiStatus::Success, vec![Err(ForgeError::Status(502)), Ok(())]));
        assert!(track(&bento, &git, &open(), squash).await.is_err());
        assert!(bento.refused.lock().unwrap().is_empty());
        track(&bento, &git, &open(), squash).await.unwrap();
        assert_eq!(git.merges.lock().unwrap()[1], ("abc".into(), Method::Squash, "Asked by Ann".into()));
        let last = bento.links.lock().unwrap().last().unwrap().1.clone();
        assert_eq!((last.state, last.mergeable), (Some(LinkState::Merged), Some(true)));
        assert_eq!(bento.moved.lock().unwrap().len(), 1);

        // Its diff cannot be read, so whose Bento shows is unknown: it waits.
        let (bento, git) = (asked(), Merging { diff: "down".into(), ..forge(CiStatus::Success, vec![Ok(())]) });
        track(&bento, &git, &open(), squash).await.unwrap();
        assert_eq!((count(&git), bento.refused.lock().unwrap().len()), (0, 0));

        // A refusal is told, and not tried again.
        let (bento, git) = (asked(), forge(CiStatus::None, vec![refused("There is a conflict.")]));
        for _ in 0..2 {
            track(&bento, &git, &open(), squash).await.unwrap();
        }
        assert_eq!(
            (count(&git), bento.refused.lock().unwrap().as_slice()),
            (1, ["There is a conflict.".into()].as_slice())
        );

        // Pushed to, or merged by someone else, since it was read: said by what it is now.
        for now in [MergeRequest { sha: "def".into(), ..open() }, mr(LinkState::Merged, "")] {
            let (bento, git) = (asked(), forge(CiStatus::Success, vec![refused("The head moved.")]));
            *git.now.lock().unwrap() = now.clone();
            track(&bento, &git, &open(), squash).await.unwrap();
            assert!(bento.refused.lock().unwrap().is_empty());
            let last = bento.links.lock().unwrap().last().unwrap().1.clone();
            assert_eq!((last.head, last.state), (Some(now.sha), Some(now.state)));
        }

        // Neither without the right to, nor without its CI.
        for (ci, merge) in [(CiStatus::Success, None), (CiStatus::Failure, squash), (CiStatus::Running, squash)] {
            let (bento, git) = (asked(), forge(ci, vec![]));
            track(&bento, &git, &open(), merge).await.unwrap();
            assert_eq!((count(&git), bento.refused.lock().unwrap().len()), (0, 1));
        }
    }

    #[tokio::test]
    async fn what_a_rule_asks_for_is_read_once_more_before_it_is_merged() {
        const DIFF: &str = "diff --git a/docs/a.md b/docs/a.md\n";
        // printf 'diff --git a/docs/a.md b/docs/a.md\n' | sha256sum
        let read = "9d874f6b63fba9c17074f3f0a7308b4eb0db731f881cc1226405724201f364bf";
        let forge = || Merging {
            now: Mutex::new(mr(LinkState::Open, "")),
            answers: Mutex::new(vec![Ok(())]),
            ci: CiStatus::Success,
            later: Mutex::default(),
            skipped: false,
            diff: DIFF.into(),
            lands: Some(DIFF.into()),
            merges: Mutex::default(),
        };
        let merges = async |git: Merging, body: &str| {
            let asked = Arc::new(Mutex::new(Some("abc".into())));
            let bento = FakeBento { asked, rule: Some(read.into()), ..FakeBento::default() };
            track(&bento, &git, &mr(LinkState::Open, body), Some(Method::Squash)).await.unwrap();
            let count = git.merges.lock().unwrap().len();
            (count, bento.refused.lock().unwrap().len())
        };
        assert_eq!(merges(forge(), "").await, (1, 0));
        // Green when it was linked, red when it merges.
        let red = Mutex::new(vec![CiStatus::Success, CiStatus::Failure, CiStatus::Failure]);
        assert_eq!(merges(Merging { later: red, ..forge() }, "").await, (0, 1));
        assert_eq!(merges(Merging { ci: CiStatus::None, ..forge() }, "").await, (0, 1), "none is not a yes");
        assert_eq!(merges(Merging { skipped: true, ..forge() }, "").await, (0, 1), "nor is what was skipped");
        // The same commit: what the merge request shows is of a branch of its author's, or was.
        assert_eq!(merges(Merging { lands: Some(DIFF.replace("docs", "src")), ..forge() }, "").await, (0, 1));
        assert_eq!(merges(Merging { lands: None, ..forge() }, "").await, (0, 1), "not to the default branch");
        assert_eq!(merges(forge(), "Also ENG-2").await, (0, 1), "nobody judged the other issue");
        let draft = Mutex::new(mr(LinkState::Draft, ""));
        assert_eq!(merges(Merging { now: draft, ..forge() }, "").await, (0, 1));
        let pushed = Mutex::new(MergeRequest { sha: "def".into(), ..mr(LinkState::Open, "") });
        assert_eq!(merges(Merging { now: pushed, ..forge() }, "").await, (0, 0), "said by what it is now");
    }
}
