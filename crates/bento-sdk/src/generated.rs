// Written by tests/generated.rs from openapi.json. Do not edit: run `task sdk`.

use bytes::Bytes;
use reqwest::Method;

use crate::{Client, Result, segment};

impl Client {
    /// Report an error
    ///
    /// For a program to say that something is broken, with a key of the `errors` scope, which does nothing else. It makes
    /// an issue in the project of the key, with the label `external-error` and the name of the key before its title. While
    /// that issue is open, the same title makes no other.
    ///
    /// `POST /api/v1/errors`
    pub async fn report_error(&self, body: &bento_api::NewError) -> Result<bento_api::ReportedError> {
        let request = self.request(Method::POST, "/api/v1/errors").json(body);
        Self::json(request).await
    }

    /// Read the signed-in account and its workspaces
    ///
    /// With an API key: the member it acts as, and its workspace only. With an OAuth token: those it was given, and
    /// `current_workspace` is null when there are several. An agent has no account: `id` is its membership and `email` is
    /// empty.
    ///
    /// `GET /api/v1/me`
    pub async fn read_account(&self) -> Result<bento_api::Account> {
        let request = self.request(Method::GET, "/api/v1/me");
        Self::json(request).await
    }

    /// Read the runner whose key calls
    ///
    /// What its admin registered: its name, its labels, its workspace and the agents it runs.
    ///
    /// `GET /api/v1/runner`
    pub async fn read_runner(&self) -> Result<bento_api::RunnerSelf> {
        let request = self.request(Method::GET, "/api/v1/runner");
        Self::json(request).await
    }

    /// List the sessions of the agent or runner whose key calls
    ///
    /// With the agent's key: its sessions, the oldest first, with their issues: the open ones (pending, running, waiting),
    /// or those in `status`. An interactive runner lists the pending
    /// ones for a person to pick, then claims that one. With a registered runner's key: the pending ones it may take, and
    /// those it runs, of all its agents.
    ///
    /// - `id`: Id of the workspace
    /// - `status`: Only those in this status. Left out: the open ones
    ///
    /// `GET /api/v1/workspaces/{id}/agent-sessions`
    pub async fn read_own_sessions(&self, id: &str, status: Option<bento_api::SessionStatus>) -> Result<Vec<bento_api::SessionWithIssue>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/agent-sessions", id = segment(id))).query(&[status.map(|v| ("status", crate::name(&v)))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Take a session to run
    ///
    /// With the agent's key. Every later call about the session sends the `claim` of the answer: a runner that lost the
    /// session gets 409 and stops, and cannot hold it for the runner that took it next. Takes the oldest pending session of the agent whose `runs_on` this runner matches (its
    /// labels, or its name), or waits up to `wait` seconds for one. The runner then calls within `lease_seconds`, or the
    /// session goes back to pending.
    ///
    /// With a registered runner's key: among the sessions of its agents, by the name and labels it was registered with;
    /// `name` and `labels` are not read. Once an agent has a registered runner, the agent's own key gets 403.
    ///
    /// With an OAuth token that has the `sessions` scope: only a `session` the person started, of an interactive agent they
    /// may start.
    ///
    /// - `id`: Id of the workspace
    ///
    /// `POST /api/v1/workspaces/{id}/agent-sessions/claim`
    pub async fn claim_agent_session(&self, id: &str, body: &bento_api::Claim) -> Result<bento_api::ClaimedSession> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/agent-sessions/claim", id = segment(id))).json(body);
        Self::json(request).await
    }

    /// List the sessions one sees
    ///
    /// Those on the issues one sees, whichever the agent, with their issues.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Only those of this issue: its id or identifier, such as ENG-123
    /// - `agent`: Only those of this agent: the id of its membership
    /// - `mine`: Only those one owns: started, or whose recurring task one made
    /// - `all`: Those that ended too. Left out: pending, running or waiting
    ///
    /// `GET /api/v1/workspaces/{id}/agent-sessions/seen`
    pub async fn read_seen_sessions(&self, id: &str, issue: Option<&str>, agent: Option<&str>, mine: Option<bool>, all: Option<bool>) -> Result<Vec<bento_api::SessionWithIssue>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/agent-sessions/seen", id = segment(id))).query(&[issue.map(|v| ("issue", v.to_string())), agent.map(|v| ("agent", v.to_string())), mine.map(|v| ("mine", v.to_string())), all.map(|v| ("all", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Read a session, with its issue
    ///
    /// On an issue one sees. With an OAuth token that has only the `sessions` scope: one the person may run.
    ///
    /// - `id`: Id of the workspace
    /// - `session`: Id of the session
    ///
    /// `GET /api/v1/workspaces/{id}/agent-sessions/{session}`
    pub async fn read_agent_session(&self, id: &str, session: &str) -> Result<bento_api::SessionWithIssue> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/agent-sessions/{session}", id = segment(id), session = segment(session)));
        Self::json(request).await
    }

    /// Tell where a session is
    ///
    /// With the agent's key: `running`, or `waiting` for a person, and the session's page in the runner.
    ///
    /// - `id`: Id of the workspace
    /// - `session`: Id of the session
    /// - `claim`: The `claim` the session was taken with
    ///
    /// `PATCH /api/v1/workspaces/{id}/agent-sessions/{session}`
    pub async fn report_agent_session(&self, id: &str, session: &str, claim: &str, body: &bento_api::SessionReport) -> Result<bento_api::SessionState> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/agent-sessions/{session}", id = segment(id), session = segment(session))).query(&[Some(("claim", claim.to_string()))].into_iter().flatten().collect::<Vec<_>>()).json(body);
        Self::json(request).await
    }

    /// Comment the issue of a session one runs
    ///
    /// With a registered runner's key: written as the agent of the session.
    ///
    /// - `id`: Id of the workspace
    /// - `session`: Id of the session
    /// - `claim`: The `claim` the session was taken with
    ///
    /// `POST /api/v1/workspaces/{id}/agent-sessions/{session}/comments`
    pub async fn comment_session_issue(&self, id: &str, session: &str, claim: &str, body: &bento_api::NewComment) -> Result<bento_api::Comment> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/agent-sessions/{session}/comments", id = segment(id), session = segment(session))).query(&[Some(("claim", claim.to_string()))].into_iter().flatten().collect::<Vec<_>>()).json(body);
        Self::json(request).await
    }

    /// Send what shows that the criteria of the issue hold
    ///
    /// With the agent's key, on the session it runs. Each proof replaces what the session said of the same criterion; the
    /// others stay. They show as the agent's word, not as checked. A session may finish without any.
    ///
    /// - `id`: Id of the workspace
    /// - `session`: Id of the session
    /// - `claim`: The `claim` the session was taken with
    ///
    /// `PUT /api/v1/workspaces/{id}/agent-sessions/{session}/evidence`
    pub async fn prove_agent_session(&self, id: &str, session: &str, claim: &str, body: &bento_api::SessionEvidence) -> Result<bento_api::SessionState> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/agent-sessions/{session}/evidence", id = segment(id), session = segment(session))).query(&[Some(("claim", claim.to_string()))].into_iter().flatten().collect::<Vec<_>>()).json(body);
        Self::json(request).await
    }

    /// Finish a session
    ///
    /// With the agent's key: `succeeded` or `failed`, what it did, the branch and pull request it made, and what it decided
    /// that would surprise who reads the code later.
    ///
    /// - `id`: Id of the workspace
    /// - `session`: Id of the session
    /// - `claim`: The `claim` the session was taken with
    ///
    /// `POST /api/v1/workspaces/{id}/agent-sessions/{session}/finish`
    pub async fn finish_agent_session(&self, id: &str, session: &str, claim: &str, body: &bento_api::SessionEnd) -> Result<bento_api::SessionState> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/agent-sessions/{session}/finish", id = segment(id), session = segment(session))).query(&[Some(("claim", claim.to_string()))].into_iter().flatten().collect::<Vec<_>>()).json(body);
        Self::json(request).await
    }

    /// Hold a session
    ///
    /// With the agent's key, within its lease. `canceled` in the answer: stop the agent.
    ///
    /// - `id`: Id of the workspace
    /// - `session`: Id of the session
    /// - `claim`: The `claim` the session was taken with
    ///
    /// `POST /api/v1/workspaces/{id}/agent-sessions/{session}/heartbeat`
    pub async fn hold_agent_session(&self, id: &str, session: &str, claim: &str) -> Result<bento_api::SessionState> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/agent-sessions/{session}/heartbeat", id = segment(id), session = segment(session))).query(&[Some(("claim", claim.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Read the issue of a session one runs
    ///
    /// With a registered runner's key: the only issues it reads.
    ///
    /// - `id`: Id of the workspace
    /// - `session`: Id of the session
    /// - `claim`: The `claim` the session was taken with
    ///
    /// `GET /api/v1/workspaces/{id}/agent-sessions/{session}/issue`
    pub async fn read_session_issue(&self, id: &str, session: &str, claim: &str) -> Result<bento_api::Issue> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/agent-sessions/{session}/issue", id = segment(id), session = segment(session))).query(&[Some(("claim", claim.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Report the steps of a session
    ///
    /// With the agent's key. Each step is an `agent_session.step` event of the session, and its usage adds up.
    ///
    /// - `id`: Id of the workspace
    /// - `session`: Id of the session
    /// - `claim`: The `claim` the session was taken with
    ///
    /// `POST /api/v1/workspaces/{id}/agent-sessions/{session}/steps`
    pub async fn add_session_steps(&self, id: &str, session: &str, claim: &str, body: &bento_api::SessionSteps) -> Result<bento_api::SessionState> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/agent-sessions/{session}/steps", id = segment(id), session = segment(session))).query(&[Some(("claim", claim.to_string()))].into_iter().flatten().collect::<Vec<_>>()).json(body);
        Self::json(request).await
    }

    /// List the agents
    ///
    /// With, for each, whether the caller may start it: pickers offer only those.
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/agents`
    pub async fn read_agents(&self, id: &str) -> Result<Vec<bento_api::Agent>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/agents", id = segment(id)));
        Self::json(request).await
    }

    /// Read how the workspace makes AI suggestions
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/ai`
    pub async fn read_ai(&self, id: &str) -> Result<bento_api::WorkspaceAi> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/ai", id = segment(id)));
        Self::json(request).await
    }

    /// Delete an attachment
    ///
    /// - `id`: Id of the workspace
    /// - `attachment`: Id of the attachment
    ///
    /// `DELETE /api/v1/workspaces/{id}/attachments/{attachment}`
    pub async fn delete_attachment(&self, id: &str, attachment: &str) -> Result<bento_api::Attachment> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/attachments/{attachment}", id = segment(id), attachment = segment(attachment)));
        Self::json(request).await
    }

    /// Download an attachment
    ///
    /// Always as a file to save, never shown in the browser.
    ///
    /// - `id`: Id of the workspace
    /// - `attachment`: Id of the attachment
    ///
    /// `GET /api/v1/workspaces/{id}/attachments/{attachment}`
    pub async fn download_attachment(&self, id: &str, attachment: &str) -> Result<Bytes> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/attachments/{attachment}", id = segment(id), attachment = segment(attachment)));
        Self::bytes(request).await
    }

    /// Show an image attachment
    ///
    /// Only a PNG, JPEG, GIF or WebP image of 4 MB at most (`rules::has_preview`), whose bytes are one. A
    /// bigger one than 320 px is shown shrunk to fit in 320 px, as a PNG or a JPEG: download it for the
    /// original.
    ///
    /// - `id`: Id of the workspace
    /// - `attachment`: Id of the attachment
    ///
    /// `GET /api/v1/workspaces/{id}/attachments/{attachment}/preview`
    pub async fn preview_attachment(&self, id: &str, attachment: &str) -> Result<Bytes> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/attachments/{attachment}/preview", id = segment(id), attachment = segment(attachment)));
        Self::bytes(request).await
    }

    /// Read what needs one's attention
    ///
    /// The questions of agents they may answer, the merge requests to review, and their runs that failed: what is so now,
    /// where the inbox says what happened. An item leaves once someone deals with it.
    ///
    /// - `id`: Id of the workspace
    /// - `after`: The `next` of the page before
    ///
    /// `GET /api/v1/workspaces/{id}/attention`
    pub async fn read_attention(&self, id: &str, after: Option<&str>) -> Result<bento_api::AttentionPage> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/attention", id = segment(id))).query(&[after.map(|v| ("after", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Dismiss a run that failed
    ///
    /// It no longer needs their attention. The run itself does not change.
    ///
    /// - `id`: Id of the workspace
    /// - `session`: Id of the session
    ///
    /// `DELETE /api/v1/workspaces/{id}/attention/{session}`
    pub async fn dismiss_failure(&self, id: &str, session: &str) -> Result<bento_api::AttentionPage> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/attention/{session}", id = segment(id), session = segment(session)));
        Self::json(request).await
    }

    /// Name a cycle
    ///
    /// - `id`: Id of the workspace
    /// - `cycle`: Id of the cycle
    ///
    /// `PATCH /api/v1/workspaces/{id}/cycles/{cycle}`
    pub async fn change_cycle(&self, id: &str, cycle: &str, body: &bento_api::CycleChange) -> Result<bento_api::TeamCycles> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/cycles/{cycle}", id = segment(id), cycle = segment(cycle))).json(body);
        Self::json(request).await
    }

    /// Read the burn-up of a cycle
    ///
    /// - `id`: Id of the workspace
    /// - `cycle`: Id of the cycle
    ///
    /// `GET /api/v1/workspaces/{id}/cycles/{cycle}/burnup`
    pub async fn read_burnup(&self, id: &str, cycle: &str) -> Result<bento_api::Burnup> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/cycles/{cycle}/burnup", id = segment(id), cycle = segment(cycle)));
        Self::json(request).await
    }

    /// List the issues of a cycle
    ///
    /// - `id`: Id of the workspace
    /// - `cycle`: Id of the cycle
    /// - `before`: The `next` of the page before
    /// - `recurring_task`: Only those this recurring task created, or `any`: those of any recurring task
    /// - `filter`: Only those that `Conditions`, in JSON, keep: `{"groups":[{"conditions":[{"property":"due_date","op":"before","values":["2026-12-31"]}]}]}`. 422 when it is not valid
    ///
    /// `GET /api/v1/workspaces/{id}/cycles/{cycle}/issues`
    pub async fn read_cycle_issues(&self, id: &str, cycle: &str, before: Option<&str>, recurring_task: Option<&str>, filter: Option<&str>) -> Result<bento_api::IssuePage> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/cycles/{cycle}/issues", id = segment(id), cycle = segment(cycle))).query(&[before.map(|v| ("before", v.to_string())), recurring_task.map(|v| ("recurring_task", v.to_string())), filter.map(|v| ("filter", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// List the docs
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/docs`
    pub async fn read_docs(&self, id: &str) -> Result<Vec<bento_api::Doc>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/docs", id = segment(id)));
        Self::json(request).await
    }

    /// Create a doc
    ///
    /// - `id`: Id of the workspace
    ///
    /// `POST /api/v1/workspaces/{id}/docs`
    pub async fn create_doc(&self, id: &str, body: &bento_api::NewDoc) -> Result<bento_api::Doc> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/docs", id = segment(id))).json(body);
        Self::json(request).await
    }

    /// Delete a doc
    ///
    /// - `id`: Id of the workspace
    /// - `doc`: Id of the doc
    ///
    /// `DELETE /api/v1/workspaces/{id}/docs/{doc}`
    pub async fn delete_doc(&self, id: &str, doc: &str) -> Result<()> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/docs/{doc}", id = segment(id), doc = segment(doc)));
        Self::bytes(request).await.map(drop)
    }

    /// Read a doc
    ///
    /// - `id`: Id of the workspace
    /// - `doc`: Id of the doc
    ///
    /// `GET /api/v1/workspaces/{id}/docs/{doc}`
    pub async fn read_doc(&self, id: &str, doc: &str) -> Result<bento_api::Doc> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/docs/{doc}", id = segment(id), doc = segment(doc)));
        Self::json(request).await
    }

    /// Change a doc
    ///
    /// A new text is merged with what others wrote since `content_version`: the answer has the result.
    ///
    /// - `id`: Id of the workspace
    /// - `doc`: Id of the doc
    ///
    /// `PATCH /api/v1/workspaces/{id}/docs/{doc}`
    pub async fn change_doc(&self, id: &str, doc: &str, body: &bento_api::DocChange) -> Result<bento_api::Doc> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/docs/{doc}", id = segment(id), doc = segment(doc))).json(body);
        Self::json(request).await
    }

    /// Find the links that brought a commit
    ///
    /// The merge requests, of the issues they see, that this commit was merged with.
    ///
    /// - `id`: Id of the workspace
    /// - `commit`: Its whole id
    ///
    /// `GET /api/v1/workspaces/{id}/external_links`
    pub async fn find_commit_links(&self, id: &str, commit: &str) -> Result<Vec<bento_api::CommitLink>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/external_links", id = segment(id))).query(&[Some(("commit", commit.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Find the issue at a place on a forge
    ///
    /// - `id`: Id of the workspace
    /// - `provider`: The forge
    /// - `repository`: Such as `owner/name`
    /// - `number`: The number of the issue there
    ///
    /// `GET /api/v1/workspaces/{id}/external_refs`
    pub async fn find_external_ref(&self, id: &str, provider: bento_api::LinkProvider, repository: &str, number: i64) -> Result<bento_api::Issue> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/external_refs", id = segment(id))).query(&[Some(("provider", crate::name(&provider))), Some(("repository", repository.to_string())), Some(("number", number.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// List the forges of the workspace on domains of their own
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/forges`
    pub async fn read_forges(&self, id: &str) -> Result<Vec<bento_api::Forge>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/forges", id = segment(id)));
        Self::json(request).await
    }

    /// List the initiatives
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/initiatives`
    pub async fn read_initiatives(&self, id: &str) -> Result<Vec<bento_api::Initiative>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/initiatives", id = segment(id)));
        Self::json(request).await
    }

    /// Create an initiative
    ///
    /// - `id`: Id of the workspace
    ///
    /// `POST /api/v1/workspaces/{id}/initiatives`
    pub async fn create_initiative(&self, id: &str, body: &bento_api::NewInitiative) -> Result<bento_api::Initiative> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/initiatives", id = segment(id))).json(body);
        Self::json(request).await
    }

    /// Delete an initiative
    ///
    /// Its projects and docs stay, in no initiative.
    ///
    /// - `id`: Id of the workspace
    /// - `initiative`: Id of the initiative
    ///
    /// `DELETE /api/v1/workspaces/{id}/initiatives/{initiative}`
    pub async fn delete_initiative(&self, id: &str, initiative: &str) -> Result<()> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/initiatives/{initiative}", id = segment(id), initiative = segment(initiative)));
        Self::bytes(request).await.map(drop)
    }

    /// Read an initiative
    ///
    /// - `id`: Id of the workspace
    /// - `initiative`: Id of the initiative
    ///
    /// `GET /api/v1/workspaces/{id}/initiatives/{initiative}`
    pub async fn read_initiative(&self, id: &str, initiative: &str) -> Result<bento_api::Initiative> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/initiatives/{initiative}", id = segment(id), initiative = segment(initiative)));
        Self::json(request).await
    }

    /// Change an initiative
    ///
    /// A new description is merged with what others wrote since `description_version`: the answer has the result.
    ///
    /// - `id`: Id of the workspace
    /// - `initiative`: Id of the initiative
    ///
    /// `PATCH /api/v1/workspaces/{id}/initiatives/{initiative}`
    pub async fn change_initiative(&self, id: &str, initiative: &str, body: &bento_api::InitiativeChange) -> Result<bento_api::Initiative> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/initiatives/{initiative}", id = segment(id), initiative = segment(initiative))).json(body);
        Self::json(request).await
    }

    /// List the templates of issues
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/issue-templates`
    pub async fn read_issue_templates(&self, id: &str) -> Result<Vec<bento_api::NamedTemplate>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issue-templates", id = segment(id)));
        Self::json(request).await
    }

    /// Create a template of issues
    ///
    /// To create an issue from it, give its id as the `template` of the new issue.
    ///
    /// - `id`: Id of the workspace
    ///
    /// `POST /api/v1/workspaces/{id}/issue-templates`
    pub async fn create_issue_template(&self, id: &str, body: &bento_api::NewNamedTemplate) -> Result<bento_api::NamedTemplate> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issue-templates", id = segment(id))).json(body);
        Self::json(request).await
    }

    /// Delete a template of issues
    ///
    /// The issues made from it stay. A team that started from it starts from an empty issue.
    ///
    /// - `id`: Id of the workspace
    /// - `template`: Id of the template
    ///
    /// `DELETE /api/v1/workspaces/{id}/issue-templates/{template}`
    pub async fn delete_issue_template(&self, id: &str, template: &str) -> Result<Vec<bento_api::NamedTemplate>> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/issue-templates/{template}", id = segment(id), template = segment(template)));
        Self::json(request).await
    }

    /// Change a template of issues
    ///
    /// The issues made from it stay as they are.
    ///
    /// - `id`: Id of the workspace
    /// - `template`: Id of the template
    ///
    /// `PATCH /api/v1/workspaces/{id}/issue-templates/{template}`
    pub async fn change_issue_template(&self, id: &str, template: &str, body: &bento_api::NamedTemplateChange) -> Result<bento_api::NamedTemplate> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/issue-templates/{template}", id = segment(id), template = segment(template))).json(body);
        Self::json(request).await
    }

    /// Put an issue in the trash
    ///
    /// It can be restored for 30 days, then it is deleted with its files.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `DELETE /api/v1/workspaces/{id}/issues/{issue}`
    pub async fn trash_issue(&self, id: &str, issue: &str) -> Result<bento_api::Issue> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/issues/{issue}", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Read an issue
    ///
    /// An identifier it had in another team, or under another key of its team, finds it too.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}`
    pub async fn read_issue(&self, id: &str, issue: &str) -> Result<bento_api::Issue> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Change an issue, or move it to another team
    ///
    /// A new description is merged with what others wrote since `description_version`: the answer has the result.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `PATCH /api/v1/workspaces/{id}/issues/{issue}`
    pub async fn change_issue(&self, id: &str, issue: &str, body: &bento_api::IssueChange) -> Result<bento_api::Issue> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/issues/{issue}", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// Read what happened to an issue
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    /// - `after`: The `next` of the page before, or the id of the last one known
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/activity`
    pub async fn read_activity(&self, id: &str, issue: &str, after: Option<&str>) -> Result<bento_api::ActivityPage> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/activity", id = segment(id), issue = segment(issue))).query(&[after.map(|v| ("after", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// List the agent sessions of an issue
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as ENG-123
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/agent-sessions`
    pub async fn read_agent_sessions(&self, id: &str, issue: &str) -> Result<Vec<bento_api::AgentSession>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Launch an agent on an issue
    ///
    /// Opens a pending session for a runner of the agent to take: to run the issue again, or with another agent than its
    /// assignee. Assigning the issue to an agent does the same, without an order. `follows` goes on from an earlier session,
    /// on its branch, and its runner gets what that one made.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as ENG-123
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/agent-sessions`
    pub async fn launch_agent(&self, id: &str, issue: &str, body: &bento_api::NewAgentSession) -> Result<Vec<bento_api::AgentSession>> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// Answer a waiting agent
    ///
    /// By its owner: who started the session, or for one a recurring task opened on its schedule, who created the task
    /// while they are in the issue's team. By an admin, or someone they invited to. Its runner gets the answer at its
    /// next call.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as ENG-123
    /// - `session`: Id of the session
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/answer`
    pub async fn answer_agent_session(&self, id: &str, issue: &str, session: &str, body: &bento_api::SessionAnswer) -> Result<Vec<bento_api::AgentSession>> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/answer", id = segment(id), issue = segment(issue), session = segment(session))).json(body);
        Self::json(request).await
    }

    /// Cancel an agent session
    ///
    /// By its owner or an admin. Its runner sees it at its next heartbeat, and stops.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as ENG-123
    /// - `session`: Id of the session
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/cancel`
    pub async fn cancel_agent_session(&self, id: &str, issue: &str, session: &str) -> Result<Vec<bento_api::AgentSession>> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/cancel", id = segment(id), issue = segment(issue), session = segment(session)));
        Self::json(request).await
    }

    /// Invite someone to answer a session
    ///
    /// By its owner or an admin. They must see the issue: a guest, only in a team they are in.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as ENG-123
    /// - `session`: Id of the session
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/invited`
    pub async fn invite_to_answer(&self, id: &str, issue: &str, session: &str, body: &bento_api::SessionInvite) -> Result<Vec<bento_api::AgentSession>> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/invited", id = segment(id), issue = segment(issue), session = segment(session))).json(body);
        Self::json(request).await
    }

    /// No longer let someone answer a session
    ///
    /// By its owner or an admin.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as ENG-123
    /// - `session`: Id of the session
    /// - `member`: Id of the membership invited
    ///
    /// `DELETE /api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/invited/{member}`
    pub async fn uninvite_to_answer(&self, id: &str, issue: &str, session: &str, member: &str) -> Result<Vec<bento_api::AgentSession>> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/invited/{member}", id = segment(id), issue = segment(issue), session = segment(session), member = segment(member)));
        Self::json(request).await
    }

    /// Read what a session did
    ///
    /// Without `after` nor `before`: the last page, to show a run as it is now. `before` goes back from there, `after`
    /// follows it.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as ENG-123
    /// - `session`: Id of the session
    /// - `after`: The `next` of the page before, or the id of the last one known
    /// - `before`: The `earlier` of the page after, or the id of the first one known
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/log`
    pub async fn read_session_log(&self, id: &str, issue: &str, session: &str, after: Option<&str>, before: Option<&str>) -> Result<bento_api::SessionLogPage> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/agent-sessions/{session}/log", id = segment(id), issue = segment(issue), session = segment(session))).query(&[after.map(|v| ("after", v.to_string())), before.map(|v| ("before", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// List the attachments of an issue
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/attachments`
    pub async fn read_attachments(&self, id: &str, issue: &str) -> Result<Vec<bento_api::Attachment>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/attachments", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Attach a file to an issue
    ///
    /// The body is the file itself. Its size limit is set by the instance admins, in Settings → Storage.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    /// - `name`: Its file name, without a folder
    /// - `comment`: Id of a comment of theirs on this issue, to add it to
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/attachments`
    pub async fn create_attachment(&self, id: &str, issue: &str, name: &str, comment: Option<&str>, body: impl Into<reqwest::Body>) -> Result<bento_api::Attachment> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/attachments", id = segment(id), issue = segment(issue))).query(&[Some(("name", name.to_string())), comment.map(|v| ("comment", v.to_string()))].into_iter().flatten().collect::<Vec<_>>()).body(body);
        Self::json(request).await
    }

    /// Read the comments of an issue
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/comments`
    pub async fn read_comments(&self, id: &str, issue: &str) -> Result<Vec<bento_api::Comment>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/comments", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Comment an issue, or answer a comment
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/comments`
    pub async fn create_comment(&self, id: &str, issue: &str, body: &bento_api::NewComment) -> Result<bento_api::Comment> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/comments", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// Delete one's comment
    ///
    /// Its text is gone for good. If someone answered it, it stays in the thread, empty.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    /// - `comment`: Id of the comment
    ///
    /// `DELETE /api/v1/workspaces/{id}/issues/{issue}/comments/{comment}`
    pub async fn delete_comment(&self, id: &str, issue: &str, comment: &str) -> Result<bento_api::Comment> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/issues/{issue}/comments/{comment}", id = segment(id), issue = segment(issue), comment = segment(comment)));
        Self::json(request).await
    }

    /// Change the text of one's comment
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    /// - `comment`: Id of the comment
    ///
    /// `PATCH /api/v1/workspaces/{id}/issues/{issue}/comments/{comment}`
    pub async fn change_comment(&self, id: &str, issue: &str, comment: &str, body: &bento_api::CommentChange) -> Result<bento_api::Comment> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/issues/{issue}/comments/{comment}", id = segment(id), issue = segment(issue), comment = segment(comment))).json(body);
        Self::json(request).await
    }

    /// Read the criteria of an issue
    ///
    /// What must be true for it to be done, in order.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/criteria`
    pub async fn read_criteria(&self, id: &str, issue: &str) -> Result<Vec<bento_api::Criterion>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/criteria", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Write the criteria of an issue
    ///
    /// The whole list, in order: one sent with its id stays, maybe reworded, one without is added, one left out is
    /// removed. An agent never changes them: it would edit what it is judged by.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `PUT /api/v1/workspaces/{id}/issues/{issue}/criteria`
    pub async fn set_criteria(&self, id: &str, issue: &str, body: &Vec<bento_api::CriterionDraft>) -> Result<Vec<bento_api::Criterion>> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/issues/{issue}/criteria", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// List the extension actions of an issue
    ///
    /// Those that show on it and on its agent sessions for the caller, with their URL filled in. A client opens it in a
    /// tab, or in its dock if it has one and `open` asks for it.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/extension-actions`
    pub async fn read_issue_actions(&self, id: &str, issue: &str) -> Result<Vec<bento_api::ObjectAction>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/extension-actions", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Delete a link of an issue, with its attachment
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    /// - `url`: Its URL
    ///
    /// `DELETE /api/v1/workspaces/{id}/issues/{issue}/external_links`
    pub async fn delete_external_link(&self, id: &str, issue: &str, url: &str) -> Result<()> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/issues/{issue}/external_links", id = segment(id), issue = segment(issue))).query(&[Some(("url", url.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::bytes(request).await.map(drop)
    }

    /// List the links of an issue
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/external_links`
    pub async fn read_external_links(&self, id: &str, issue: &str) -> Result<Vec<bento_api::ExternalLink>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/external_links", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Add a link to an issue, or change the one at its URL
    ///
    /// What is not sent is cleared, but the attachment and the session: without one, the link keeps its own. With `closes`, a
    /// merge request that changes state moves the issue as `GET …/teams/{team}/pull_requests` says.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `PUT /api/v1/workspaces/{id}/issues/{issue}/external_links`
    pub async fn upsert_external_link(&self, id: &str, issue: &str, body: &bento_api::LinkUpsert) -> Result<bento_api::ExternalLink> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/issues/{issue}/external_links", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// Merge a merge request
    ///
    /// Asks the integration that writes the link to merge the commit that was approved. Only people ask: no API key
    /// does, and an OAuth token only with the scope `review`.
    /// What becomes of it is in the `merge` of the link, and the forge keeps the last word.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/external_links/merge`
    pub async fn ask_merge(&self, id: &str, issue: &str, body: &bento_api::AskMerge) -> Result<bento_api::ExternalLink> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/external_links/merge", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// Say that a merge was not done
    ///
    /// For the integration that was to do it: the forge refused. Who asked is told. Without effect when it was called off or
    /// asked again since.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/external_links/merge/refusal`
    pub async fn refuse_merge(&self, id: &str, issue: &str, body: &bento_api::RefuseMerge) -> Result<()> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/external_links/merge/refusal", id = segment(id), issue = segment(issue))).json(body);
        Self::bytes(request).await.map(drop)
    }

    /// Forget where an issue is on a forge
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `DELETE /api/v1/workspaces/{id}/issues/{issue}/external_ref`
    pub async fn delete_external_ref(&self, id: &str, issue: &str) -> Result<()> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/issues/{issue}/external_ref", id = segment(id), issue = segment(issue)));
        Self::bytes(request).await.map(drop)
    }

    /// Read where an issue is on a forge
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/external_ref`
    pub async fn read_external_ref(&self, id: &str, issue: &str) -> Result<bento_api::ExternalRef> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/external_ref", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Say where an issue is on a forge
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `PUT /api/v1/workspaces/{id}/issues/{issue}/external_ref`
    pub async fn set_external_ref(&self, id: &str, issue: &str, body: &bento_api::ExternalRef) -> Result<bento_api::ExternalRef> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/issues/{issue}/external_ref", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// Read the parent, sub-issues and relations of an issue
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/links`
    pub async fn read_links(&self, id: &str, issue: &str) -> Result<bento_api::IssueLinks> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/links", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Read what the rules say of the merge requests of an issue
    ///
    /// Those whose agents and labels are the ones of the issue, at each commit they looked at.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/merge-rules`
    pub async fn read_merge_rules_say(&self, id: &str, issue: &str) -> Result<Vec<bento_api::MergeRuleSaid>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/merge-rules", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Relate an issue to another
    ///
    /// The other issue may be in any team they see. Nothing changes when the relation is there already.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/relations`
    pub async fn relate(&self, id: &str, issue: &str, body: &bento_api::NewRelation) -> Result<bento_api::IssueLinks> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/relations", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// Take a relation off
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    /// - `kind`: As the issue says it, such as `blocked_by`
    /// - `other`: Id of the other issue
    ///
    /// `DELETE /api/v1/workspaces/{id}/issues/{issue}/relations/{kind}/{other}`
    pub async fn unrelate(&self, id: &str, issue: &str, kind: bento_api::RelationKind, other: &str) -> Result<bento_api::IssueLinks> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/issues/{issue}/relations/{kind}/{other}", id = segment(id), issue = segment(issue), kind = segment(&crate::name(&kind)), other = segment(other)));
        Self::json(request).await
    }

    /// Set a reminder on an issue
    ///
    /// A notification about it arrives in one's inbox within a minute of that time, if they may still see the issue.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/reminders`
    pub async fn set_reminder(&self, id: &str, issue: &str, body: &bento_api::Snooze) -> Result<Vec<bento_api::Notification>> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/reminders", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// Take an issue out of the trash
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `PUT /api/v1/workspaces/{id}/issues/{issue}/restore`
    pub async fn restore_issue(&self, id: &str, issue: &str) -> Result<bento_api::Issue> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/issues/{issue}/restore", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// List the reviews of an issue
    ///
    /// Those of all its merge requests. For each, the one that counts is neither `outdated` nor `replaced`.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/reviews`
    pub async fn read_reviews(&self, id: &str, issue: &str) -> Result<Vec<bento_api::Review>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/reviews", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Review a merge request
    ///
    /// Approves the commit that was read, or asks for changes. Only people review: no API key does, and an OAuth token only
    /// with the scope `review`. A review is never
    /// changed: a later one of the same commit takes its place. Asking for changes moves the issue to its team's first
    /// started state, and launches the agent behind the merge request again, told the text and every note. Approving does
    /// not merge.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/reviews`
    pub async fn submit_review(&self, id: &str, issue: &str, body: &bento_api::NewReview) -> Result<bento_api::ReviewSubmitted> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/reviews", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// Whether one follows an issue
    ///
    /// Its creator, its assignee and who commented follow it until they stop.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/subscription`
    pub async fn read_subscription(&self, id: &str, issue: &str) -> Result<bento_api::Subscription> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/subscription", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Follow an issue, or stop
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `PUT /api/v1/workspaces/{id}/issues/{issue}/subscription`
    pub async fn change_subscription(&self, id: &str, issue: &str, body: &bento_api::Subscription) -> Result<bento_api::Subscription> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/issues/{issue}/subscription", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// Dismiss the suggestion about an issue
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `DELETE /api/v1/workspaces/{id}/issues/{issue}/suggestion`
    pub async fn dismiss_suggestion(&self, id: &str, issue: &str) -> Result<()> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/issues/{issue}/suggestion", id = segment(id), issue = segment(issue)));
        Self::bytes(request).await.map(drop)
    }

    /// Read the AI suggestion about an issue
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `GET /api/v1/workspaces/{id}/issues/{issue}/suggestion`
    pub async fn read_suggestion(&self, id: &str, issue: &str) -> Result<bento_api::Suggestion> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/issues/{issue}/suggestion", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Ask AI for a suggestion about an issue
    ///
    /// In place of the last one. It is pending until the agent or the model answers: listen for its change.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `POST /api/v1/workspaces/{id}/issues/{issue}/suggestion`
    pub async fn ask_suggestion(&self, id: &str, issue: &str) -> Result<bento_api::Suggestion> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/issues/{issue}/suggestion", id = segment(id), issue = segment(issue)));
        Self::json(request).await
    }

    /// Answer the pending suggestion about an issue
    ///
    /// What the agent of its session sends, or the registered runner that holds it, or a member of the team. Once, with what it suggests or with an `error`.
    ///
    /// - `id`: Id of the workspace
    /// - `issue`: Id or identifier of the issue, such as `ENG-123`
    ///
    /// `PUT /api/v1/workspaces/{id}/issues/{issue}/suggestion`
    pub async fn answer_suggestion(&self, id: &str, issue: &str, body: &bento_api::SuggestionAnswer) -> Result<bento_api::Suggestion> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/issues/{issue}/suggestion", id = segment(id), issue = segment(issue))).json(body);
        Self::json(request).await
    }

    /// Create a group of labels
    ///
    /// An issue holds one label of a group at most.
    ///
    /// - `id`: Id of the workspace
    ///
    /// `POST /api/v1/workspaces/{id}/label-groups`
    pub async fn create_label_group(&self, id: &str, body: &bento_api::NewLabelGroup) -> Result<bento_api::LabelGroup> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/label-groups", id = segment(id))).json(body);
        Self::json(request).await
    }

    /// Delete a group of labels
    ///
    /// Its labels stay, out of any group.
    ///
    /// - `id`: Id of the workspace
    /// - `group`: Id of the group
    ///
    /// `DELETE /api/v1/workspaces/{id}/label-groups/{group}`
    pub async fn delete_label_group(&self, id: &str, group: &str) -> Result<bento_api::Labels> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/label-groups/{group}", id = segment(id), group = segment(group)));
        Self::json(request).await
    }

    /// Rename a group of labels
    ///
    /// - `id`: Id of the workspace
    /// - `group`: Id of the group
    ///
    /// `PATCH /api/v1/workspaces/{id}/label-groups/{group}`
    pub async fn rename_label_group(&self, id: &str, group: &str, body: &bento_api::LabelGroupChange) -> Result<bento_api::LabelGroup> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/label-groups/{group}", id = segment(id), group = segment(group))).json(body);
        Self::json(request).await
    }

    /// Read the labels and their groups
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/labels`
    pub async fn read_labels(&self, id: &str) -> Result<bento_api::Labels> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/labels", id = segment(id)));
        Self::json(request).await
    }

    /// Create a label
    ///
    /// - `id`: Id of the workspace
    ///
    /// `POST /api/v1/workspaces/{id}/labels`
    pub async fn create_label(&self, id: &str, body: &bento_api::NewLabel) -> Result<bento_api::Label> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/labels", id = segment(id))).json(body);
        Self::json(request).await
    }

    /// Delete a label
    ///
    /// It is taken off its issues too.
    ///
    /// - `id`: Id of the workspace
    /// - `label`: Id of the label
    ///
    /// `DELETE /api/v1/workspaces/{id}/labels/{label}`
    pub async fn delete_label(&self, id: &str, label: &str) -> Result<bento_api::Labels> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/labels/{label}", id = segment(id), label = segment(label)));
        Self::json(request).await
    }

    /// Change a label
    ///
    /// - `id`: Id of the workspace
    /// - `label`: Id of the label
    ///
    /// `PATCH /api/v1/workspaces/{id}/labels/{label}`
    pub async fn change_label(&self, id: &str, label: &str, body: &bento_api::LabelChange) -> Result<bento_api::Label> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/labels/{label}", id = segment(id), label = segment(label))).json(body);
        Self::json(request).await
    }

    /// List the people of a workspace
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/members`
    pub async fn read_members(&self, id: &str) -> Result<Vec<bento_api::Member>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/members", id = segment(id)));
        Self::json(request).await
    }

    /// List someone's issues
    ///
    /// Those assigned to a member of the workspace, or created by them, across the teams the signed-in person sees,
    /// without the trash.
    ///
    /// - `id`: Id of the workspace
    /// - `member`: Id of their membership
    /// - `role`: `assignee`: assigned to them. `creator`: created by them. `mentioned`: `@` and their name is in the description or a comment
    /// - `before`: The `next` of the page before
    /// - `filter`: Only those that `Conditions`, in JSON, keep: `{"groups":[{"conditions":[{"property":"due_date","op":"before","values":["2026-12-31"]}]}]}`. 422 when it is not valid
    ///
    /// `GET /api/v1/workspaces/{id}/members/{member}/issues`
    pub async fn read_member_issues(&self, id: &str, member: &str, role: &str, before: Option<&str>, filter: Option<&str>) -> Result<bento_api::IssuePage> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/members/{member}/issues", id = segment(id), member = segment(member))).query(&[Some(("role", role.to_string())), before.map(|v| ("before", v.to_string())), filter.map(|v| ("filter", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Delete a milestone
    ///
    /// Its issues move to `move_to`, or out of any milestone.
    ///
    /// - `id`: Id of the workspace
    /// - `milestone`: Id of the milestone
    /// - `move_to`: Id of another milestone of the project, for its issues
    ///
    /// `DELETE /api/v1/workspaces/{id}/milestones/{milestone}`
    pub async fn delete_milestone(&self, id: &str, milestone: &str, move_to: Option<&str>) -> Result<bento_api::Project> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/milestones/{milestone}", id = segment(id), milestone = segment(milestone))).query(&[move_to.map(|v| ("move_to", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Change a milestone, or move it in the list
    ///
    /// - `id`: Id of the workspace
    /// - `milestone`: Id of the milestone
    ///
    /// `PATCH /api/v1/workspaces/{id}/milestones/{milestone}`
    pub async fn change_milestone(&self, id: &str, milestone: &str, body: &bento_api::MilestoneChange) -> Result<bento_api::Project> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/milestones/{milestone}", id = segment(id), milestone = segment(milestone))).json(body);
        Self::json(request).await
    }

    /// List the signed-in person's issues
    ///
    /// Across the teams they see in this workspace, without the trash.
    ///
    /// - `id`: Id of the workspace
    /// - `role`: `assignee`: assigned to them. `creator`: created by them
    /// - `before`: The `next` of the page before
    /// - `filter`: Only those that `Conditions`, in JSON, keep: `{"groups":[{"conditions":[{"property":"due_date","op":"before","values":["2026-12-31"]}]}]}`. 422 when it is not valid
    ///
    /// `GET /api/v1/workspaces/{id}/my-issues`
    pub async fn read_my_issues(&self, id: &str, role: &str, before: Option<&str>, filter: Option<&str>) -> Result<bento_api::IssuePage> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/my-issues", id = segment(id))).query(&[Some(("role", role.to_string())), before.map(|v| ("before", v.to_string())), filter.map(|v| ("filter", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Read one's inbox
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/notifications`
    pub async fn read_inbox(&self, id: &str) -> Result<Vec<bento_api::Notification>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/notifications", id = segment(id)));
        Self::json(request).await
    }

    /// Mark everything in one's inbox as read
    ///
    /// - `id`: Id of the workspace
    ///
    /// `PUT /api/v1/workspaces/{id}/notifications/read`
    pub async fn read_all(&self, id: &str) -> Result<Vec<bento_api::Notification>> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/notifications/read", id = segment(id)));
        Self::json(request).await
    }

    /// Read what one snoozed
    ///
    /// The notifications put off, and the reminders to come.
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/notifications/snoozed`
    pub async fn read_snoozed(&self, id: &str) -> Result<Vec<bento_api::Notification>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/notifications/snoozed", id = segment(id)));
        Self::json(request).await
    }

    /// Take a notification out of one's inbox
    ///
    /// - `id`: Id of the workspace
    /// - `notification`: Id of the notification
    ///
    /// `DELETE /api/v1/workspaces/{id}/notifications/{notification}`
    pub async fn archive_notification(&self, id: &str, notification: &str) -> Result<Vec<bento_api::Notification>> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/notifications/{notification}", id = segment(id), notification = segment(notification)));
        Self::json(request).await
    }

    /// Mark a notification as read, or unread
    ///
    /// - `id`: Id of the workspace
    /// - `notification`: Id of the notification
    ///
    /// `PATCH /api/v1/workspaces/{id}/notifications/{notification}`
    pub async fn change_notification(&self, id: &str, notification: &str, body: &bento_api::ReadChange) -> Result<Vec<bento_api::Notification>> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/notifications/{notification}", id = segment(id), notification = segment(notification))).json(body);
        Self::json(request).await
    }

    /// Bring a snoozed notification back now
    ///
    /// It is unread in the inbox. To cancel a reminder, take the notification out of the inbox instead.
    ///
    /// - `id`: Id of the workspace
    /// - `notification`: Id of the notification
    ///
    /// `DELETE /api/v1/workspaces/{id}/notifications/{notification}/snooze`
    pub async fn unsnooze_notification(&self, id: &str, notification: &str) -> Result<Vec<bento_api::Notification>> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/notifications/{notification}/snooze", id = segment(id), notification = segment(notification)));
        Self::json(request).await
    }

    /// Snooze a notification
    ///
    /// It leaves the inbox, and comes back unread within a minute of that time. Until then it is not sent by email. One
    /// already snoozed, or a reminder, is moved to that time.
    ///
    /// - `id`: Id of the workspace
    /// - `notification`: Id of the notification
    ///
    /// `PUT /api/v1/workspaces/{id}/notifications/{notification}/snooze`
    pub async fn snooze_notification(&self, id: &str, notification: &str, body: &bento_api::Snooze) -> Result<Vec<bento_api::Notification>> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/notifications/{notification}/snooze", id = segment(id), notification = segment(notification))).json(body);
        Self::json(request).await
    }

    /// Delete one's update
    ///
    /// For good. The one before gives the health of the project again.
    ///
    /// - `id`: Id of the workspace
    /// - `update`: Id of the update
    ///
    /// `DELETE /api/v1/workspaces/{id}/project-updates/{update}`
    pub async fn delete_project_update(&self, id: &str, update: &str) -> Result<Vec<bento_api::ProjectUpdate>> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/project-updates/{update}", id = segment(id), update = segment(update)));
        Self::json(request).await
    }

    /// Change one's update
    ///
    /// - `id`: Id of the workspace
    /// - `update`: Id of the update
    ///
    /// `PATCH /api/v1/workspaces/{id}/project-updates/{update}`
    pub async fn change_project_update(&self, id: &str, update: &str, body: &bento_api::ProjectUpdateChange) -> Result<bento_api::ProjectUpdate> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/project-updates/{update}", id = segment(id), update = segment(update))).json(body);
        Self::json(request).await
    }

    /// List the projects
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/projects`
    pub async fn read_projects(&self, id: &str) -> Result<Vec<bento_api::Project>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/projects", id = segment(id)));
        Self::json(request).await
    }

    /// Create a project
    ///
    /// - `id`: Id of the workspace
    ///
    /// `POST /api/v1/workspaces/{id}/projects`
    pub async fn create_project(&self, id: &str, body: &bento_api::NewProject) -> Result<bento_api::Project> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/projects", id = segment(id))).json(body);
        Self::json(request).await
    }

    /// Delete a project
    ///
    /// Its issues stay, out of any project. Its milestones, its updates and its docs go.
    ///
    /// - `id`: Id of the workspace
    /// - `project`: Id of the project
    ///
    /// `DELETE /api/v1/workspaces/{id}/projects/{project}`
    pub async fn delete_project(&self, id: &str, project: &str) -> Result<Vec<bento_api::Project>> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/projects/{project}", id = segment(id), project = segment(project)));
        Self::json(request).await
    }

    /// Read a project
    ///
    /// - `id`: Id of the workspace
    /// - `project`: Id of the project
    ///
    /// `GET /api/v1/workspaces/{id}/projects/{project}`
    pub async fn read_project(&self, id: &str, project: &str) -> Result<bento_api::Project> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/projects/{project}", id = segment(id), project = segment(project)));
        Self::json(request).await
    }

    /// Change a project
    ///
    /// A new description is merged with what others wrote since `description_version`: the answer has the result.
    ///
    /// - `id`: Id of the workspace
    /// - `project`: Id of the project
    ///
    /// `PATCH /api/v1/workspaces/{id}/projects/{project}`
    pub async fn change_project(&self, id: &str, project: &str, body: &bento_api::ProjectChange) -> Result<bento_api::Project> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/projects/{project}", id = segment(id), project = segment(project))).json(body);
        Self::json(request).await
    }

    /// List the extension actions of a project
    ///
    /// Those that show on it for the caller, with their URL filled in.
    ///
    /// - `id`: Id of the workspace
    /// - `project`: Id of the project
    ///
    /// `GET /api/v1/workspaces/{id}/projects/{project}/extension-actions`
    pub async fn read_project_actions(&self, id: &str, project: &str) -> Result<Vec<bento_api::ObjectAction>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/projects/{project}/extension-actions", id = segment(id), project = segment(project)));
        Self::json(request).await
    }

    /// List the issues of a project
    ///
    /// - `id`: Id of the workspace
    /// - `project`: Id of the project
    /// - `before`: The `next` of the page before
    /// - `recurring_task`: Only those this recurring task created, or `any`: those of any recurring task
    /// - `filter`: Only those that `Conditions`, in JSON, keep: `{"groups":[{"conditions":[{"property":"due_date","op":"before","values":["2026-12-31"]}]}]}`. 422 when it is not valid
    ///
    /// `GET /api/v1/workspaces/{id}/projects/{project}/issues`
    pub async fn read_project_issues(&self, id: &str, project: &str, before: Option<&str>, recurring_task: Option<&str>, filter: Option<&str>) -> Result<bento_api::IssuePage> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/projects/{project}/issues", id = segment(id), project = segment(project))).query(&[before.map(|v| ("before", v.to_string())), recurring_task.map(|v| ("recurring_task", v.to_string())), filter.map(|v| ("filter", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Add a milestone to a project
    ///
    /// - `id`: Id of the workspace
    /// - `project`: Id of the project
    ///
    /// `POST /api/v1/workspaces/{id}/projects/{project}/milestones`
    pub async fn create_milestone(&self, id: &str, project: &str, body: &bento_api::NewMilestone) -> Result<bento_api::Project> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/projects/{project}/milestones", id = segment(id), project = segment(project))).json(body);
        Self::json(request).await
    }

    /// List the updates of a project
    ///
    /// - `id`: Id of the workspace
    /// - `project`: Id of the project
    ///
    /// `GET /api/v1/workspaces/{id}/projects/{project}/updates`
    pub async fn read_project_updates(&self, id: &str, project: &str) -> Result<Vec<bento_api::ProjectUpdate>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/projects/{project}/updates", id = segment(id), project = segment(project)));
        Self::json(request).await
    }

    /// Post an update on a project
    ///
    /// How it goes: a health, which becomes that of the project, and a text. For its lead, and the members who may change it.
    ///
    /// - `id`: Id of the workspace
    /// - `project`: Id of the project
    ///
    /// `POST /api/v1/workspaces/{id}/projects/{project}/updates`
    pub async fn create_project_update(&self, id: &str, project: &str, body: &bento_api::NewProjectUpdate) -> Result<bento_api::ProjectUpdate> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/projects/{project}/updates", id = segment(id), project = segment(project))).json(body);
        Self::json(request).await
    }

    /// List the runners of a workspace
    ///
    /// Every runner that claimed for one of its agents, the last seen first. Online: heard from in the last 90 seconds.
    ///
    /// - `id`: Id of the workspace
    /// - `online`: Only those online, or only those offline. Left out: all
    ///
    /// `GET /api/v1/workspaces/{id}/runners`
    pub async fn read_runners(&self, id: &str, online: Option<bool>) -> Result<Vec<bento_api::Runner>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/runners", id = segment(id))).query(&[online.map(|v| ("online", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Say a runner is there
    ///
    /// With the agent's key, at least every 90 seconds, by a runner that waits for a person to pick a session rather than
    /// claiming: it stays listed online. A registered runner need not: each of its calls says so.
    ///
    /// - `id`: Id of the workspace
    ///
    /// `POST /api/v1/workspaces/{id}/runners/presence`
    pub async fn runner_presence(&self, id: &str, body: &bento_api::RunnerPresence) -> Result<()> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/runners/presence", id = segment(id))).json(body);
        Self::bytes(request).await.map(drop)
    }

    /// Search the issues
    ///
    /// Those that hold every word, in any order, in their title, description or comments, or that have this identifier,
    /// across the teams the signed-in person sees in this workspace, without the trash. `/search/all` finds projects,
    /// docs and initiatives too, the best first.
    ///
    /// - `id`: Id of the workspace
    /// - `q`: What to look for, 1 to 200 characters
    /// - `before`: The `next` of the page before
    /// - `filter`: Only those that `Conditions`, in JSON, keep: `{"groups":[{"conditions":[{"property":"due_date","op":"before","values":["2026-12-31"]}]}]}`. 422 when it is not valid
    ///
    /// `GET /api/v1/workspaces/{id}/search`
    pub async fn search_issues(&self, id: &str, q: &str, before: Option<&str>, filter: Option<&str>) -> Result<bento_api::IssuePage> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/search", id = segment(id))).query(&[Some(("q", q.to_string())), before.map(|v| ("before", v.to_string())), filter.map(|v| ("filter", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Search issues, projects, docs and initiatives
    ///
    /// Those the signed-in person may open and that hold every word, in any order, in their title, their text or, for an
    /// issue, its comments. A word may be the start of one. An issue is also found by its identifier, an old one included.
    /// The best first: an identifier, then a title, then a text, and in each what is open before what is closed.
    ///
    /// - `id`: Id of the workspace
    /// - `q`: What to look for, 1 to 200 characters
    /// - `before`: The `next` of the page before
    ///
    /// `GET /api/v1/workspaces/{id}/search/all`
    pub async fn search_everything(&self, id: &str, q: &str, before: Option<&str>) -> Result<bento_api::SearchPage> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/search/all", id = segment(id))).query(&[Some(("q", q.to_string())), before.map(|v| ("before", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// List the teams of a workspace
    ///
    /// A private team is only there for its members and the admins of the workspace.
    ///
    /// - `id`: Id of the workspace
    ///
    /// `GET /api/v1/workspaces/{id}/teams`
    pub async fn read_teams(&self, id: &str) -> Result<Vec<bento_api::Team>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams", id = segment(id)));
        Self::json(request).await
    }

    /// Create a team
    ///
    /// Everyone in the workspace joins it, or only its creator when it is private.
    ///
    /// - `id`: Id of the workspace
    ///
    /// `POST /api/v1/workspaces/{id}/teams`
    pub async fn create_team(&self, id: &str, body: &bento_api::TeamDetails) -> Result<Vec<bento_api::Team>> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/teams", id = segment(id))).json(body);
        Self::json(request).await
    }

    /// Change a team
    ///
    /// Issues can still be found with the identifiers they had under the old key.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `PATCH /api/v1/workspaces/{id}/teams/{team}`
    pub async fn change_team(&self, id: &str, team: &str, body: &bento_api::TeamDetails) -> Result<Vec<bento_api::Team>> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/teams/{team}", id = segment(id), team = segment(team))).json(body);
        Self::json(request).await
    }

    /// Read what the agents may spend in a team
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/budget`
    pub async fn read_team_budget(&self, id: &str, team: &str) -> Result<bento_api::BudgetUse> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/budget", id = segment(id), team = segment(team)));
        Self::json(request).await
    }

    /// Read the cycles of a team
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/cycles`
    pub async fn read_cycles(&self, id: &str, team: &str) -> Result<bento_api::TeamCycles> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/cycles", id = segment(id), team = segment(team)));
        Self::json(request).await
    }

    /// Turn cycles on, schedule them, or turn them off
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `PUT /api/v1/workspaces/{id}/teams/{team}/cycles`
    pub async fn set_cycles(&self, id: &str, team: &str, body: Option<&bento_api::CycleSettings>) -> Result<bento_api::TeamCycles> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/teams/{team}/cycles", id = segment(id), team = segment(team))).json(&body);
        Self::json(request).await
    }

    /// Choose the template new issues of a team start from
    ///
    /// The app fills its form with it. An issue the API creates takes a template only when it names one.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `PUT /api/v1/workspaces/{id}/teams/{team}/default-template`
    pub async fn set_default_template(&self, id: &str, team: &str, body: &bento_api::DefaultTemplate) -> Result<Vec<bento_api::NamedTemplate>> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/teams/{team}/default-template", id = segment(id), team = segment(team))).json(body);
        Self::json(request).await
    }

    /// Read how a team handles its flow of issues
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/flow`
    pub async fn read_flow(&self, id: &str, team: &str) -> Result<bento_api::TeamFlow> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/flow", id = segment(id), team = segment(team)));
        Self::json(request).await
    }

    /// Change how a team handles its flow of issues
    ///
    /// With triage on, someone outside the team may create issues in it: they wait in its triage queue until a member
    /// takes them in. Turned off, those waiting stay there. A deadline counts from when an issue is created or taken in;
    /// a new one counts for the issues changed from then.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `PUT /api/v1/workspaces/{id}/teams/{team}/flow`
    pub async fn set_flow(&self, id: &str, team: &str, body: &bento_api::TeamFlow) -> Result<bento_api::TeamFlow> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/teams/{team}/flow", id = segment(id), team = segment(team))).json(body);
        Self::json(request).await
    }

    /// Read the results of a team's agents
    ///
    /// What became of the issues each agent worked on: how many were merged, in how many rounds, at what cost. Counted when
    /// asked, from the sessions, merge requests and reviews. It says nothing of who reviewed, and is no ranking: agents do
    /// not get the same issues.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `days`: How far back, 1 to 366. Left out: 90
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/insights/agents`
    pub async fn read_agent_results(&self, id: &str, team: &str, days: Option<u32>) -> Result<bento_api::AgentResults> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/insights/agents", id = segment(id), team = segment(team))).query(&[days.map(|v| ("days", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Read the issues a team created and closed
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/insights/created-closed`
    pub async fn read_created_closed(&self, id: &str, team: &str) -> Result<bento_api::CreatedClosed> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/insights/created-closed", id = segment(id), team = segment(team)));
        Self::json(request).await
    }

    /// Read the cycle time and lead time of a team
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/insights/cycle-time`
    pub async fn read_cycle_time(&self, id: &str, team: &str) -> Result<bento_api::CycleTime> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/insights/cycle-time", id = segment(id), team = segment(team)));
        Self::json(request).await
    }

    /// Read the velocity of a team
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/insights/velocity`
    pub async fn read_velocity(&self, id: &str, team: &str) -> Result<bento_api::Velocity> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/insights/velocity", id = segment(id), team = segment(team)));
        Self::json(request).await
    }

    /// List the issues of a team, or its trash
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `trashed`: The trash instead of the issues
    /// - `before`: The `next` of the page before
    /// - `label`: Only those with this label
    /// - `recurring_task`: Only those this recurring task created, or `any`: those of any recurring task
    /// - `triage`: `true`: only those waiting in triage. `false`: only those taken in
    /// - `filter`: Only those that `Conditions`, in JSON, keep: `{"groups":[{"conditions":[{"property":"due_date","op":"before","values":["2026-12-31"]}]}]}`. 422 when it is not valid
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/issues`
    #[expect(clippy::too_many_arguments, reason = "one per query parameter")]
    pub async fn read_issues(&self, id: &str, team: &str, trashed: Option<bool>, before: Option<&str>, label: Option<&str>, recurring_task: Option<&str>, triage: Option<bool>, filter: Option<&str>) -> Result<bento_api::IssuePage> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/issues", id = segment(id), team = segment(team))).query(&[trashed.map(|v| ("trashed", v.to_string())), before.map(|v| ("before", v.to_string())), label.map(|v| ("label", v.to_string())), recurring_task.map(|v| ("recurring_task", v.to_string())), triage.map(|v| ("triage", v.to_string())), filter.map(|v| ("filter", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Create an issue
    ///
    /// Someone outside a team with triage creates one too, without a state, an assignee or a cycle: it waits in the
    /// team's triage queue until a member takes it in.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `POST /api/v1/workspaces/{id}/teams/{team}/issues`
    pub async fn create_issue(&self, id: &str, team: &str, body: &bento_api::NewIssue) -> Result<bento_api::Issue> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/teams/{team}/issues", id = segment(id), team = segment(team))).json(body);
        Self::json(request).await
    }

    /// List the people of a workspace, and who is in the team
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/members`
    pub async fn read_people(&self, id: &str, team: &str) -> Result<Vec<bento_api::TeamPerson>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/members", id = segment(id), team = segment(team)));
        Self::json(request).await
    }

    /// Take someone out of a team
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `member`: Id of their membership in the workspace
    ///
    /// `DELETE /api/v1/workspaces/{id}/teams/{team}/members/{member}`
    pub async fn remove_from_team(&self, id: &str, team: &str, member: &str) -> Result<Vec<bento_api::Team>> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/teams/{team}/members/{member}", id = segment(id), team = segment(team), member = segment(member)));
        Self::json(request).await
    }

    /// Add someone to a team
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `member`: Id of their membership in the workspace
    ///
    /// `PUT /api/v1/workspaces/{id}/teams/{team}/members/{member}`
    pub async fn add_to_team(&self, id: &str, team: &str, member: &str) -> Result<Vec<bento_api::Team>> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/teams/{team}/members/{member}", id = segment(id), team = segment(team), member = segment(member)));
        Self::json(request).await
    }

    /// Read where the issues of a team go along with their pull requests
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/pull_requests`
    pub async fn read_pull_request_states(&self, id: &str, team: &str) -> Result<bento_api::PullRequestStates> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/pull_requests", id = segment(id), team = segment(team)));
        Self::json(request).await
    }

    /// Change where the issues of a team go along with their pull requests
    ///
    /// It counts for the pull requests that change from then: no issue moves at once.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `PUT /api/v1/workspaces/{id}/teams/{team}/pull_requests`
    pub async fn set_pull_request_states(&self, id: &str, team: &str, body: &bento_api::PullRequestStates) -> Result<bento_api::PullRequestStates> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/teams/{team}/pull_requests", id = segment(id), team = segment(team))).json(body);
        Self::json(request).await
    }

    /// List the recurring tasks of a team
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/recurring-tasks`
    pub async fn read_recurring_tasks(&self, id: &str, team: &str) -> Result<Vec<bento_api::RecurringTask>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks", id = segment(id), team = segment(team)));
        Self::json(request).await
    }

    /// Create a recurring task
    ///
    /// Each time its schedule comes, an issue is made from its template in each project it covers, unless the last one
    /// there is still open. An agent as assignee opens a session on each issue.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `POST /api/v1/workspaces/{id}/teams/{team}/recurring-tasks`
    pub async fn create_recurring_task(&self, id: &str, team: &str, body: &bento_api::NewRecurringTask) -> Result<bento_api::RecurringTask> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks", id = segment(id), team = segment(team))).json(body);
        Self::json(request).await
    }

    /// Runs to come of a schedule, from now
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `cron`: 5 fields, such as `0 9 * * 1`
    /// - `time_zone`: An IANA name, such as `Europe/Paris`
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/recurring-tasks/next-runs`
    pub async fn read_next_runs(&self, id: &str, team: &str, cron: &str, time_zone: &str) -> Result<Vec<String>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/next-runs", id = segment(id), team = segment(team))).query(&[Some(("cron", cron.to_string())), Some(("time_zone", time_zone.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Delete a recurring task
    ///
    /// The issues it made stay, without it.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `task`: Id of the recurring task
    ///
    /// `DELETE /api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}`
    pub async fn delete_recurring_task(&self, id: &str, team: &str, task: &str) -> Result<Vec<bento_api::RecurringTask>> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}", id = segment(id), team = segment(team), task = segment(task)));
        Self::json(request).await
    }

    /// Read a recurring task
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `task`: Id of the recurring task
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}`
    pub async fn read_recurring_task(&self, id: &str, team: &str, task: &str) -> Result<bento_api::RecurringTask> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}", id = segment(id), team = segment(team), task = segment(task)));
        Self::json(request).await
    }

    /// Change, pause or resume a recurring task
    ///
    /// A new schedule, or a resume, moves the next run to the first one from now: missed runs are not made up.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `task`: Id of the recurring task
    ///
    /// `PATCH /api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}`
    pub async fn change_recurring_task(&self, id: &str, team: &str, task: &str, body: &bento_api::RecurringTaskChange) -> Result<bento_api::RecurringTask> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}", id = segment(id), team = segment(team), task = segment(task))).json(body);
        Self::json(request).await
    }

    /// Fire a recurring task now
    ///
    /// Out of its schedule, which stays: an issue in each project it covers, but where its last one is still open.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `task`: Id of the recurring task
    ///
    /// `POST /api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/run`
    pub async fn run_recurring_task(&self, id: &str, team: &str, task: &str) -> Result<bento_api::RecurringTaskRun> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/run", id = segment(id), team = segment(team), task = segment(task)));
        Self::json(request).await
    }

    /// The last runs of a recurring task
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `task`: Id of the recurring task
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/runs`
    pub async fn read_recurring_task_runs(&self, id: &str, team: &str, task: &str) -> Result<Vec<bento_api::RecurringTaskRun>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/runs", id = segment(id), team = segment(team), task = segment(task)));
        Self::json(request).await
    }

    /// Stop following a recurring task
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `task`: Id of the recurring task
    ///
    /// `DELETE /api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/subscription`
    pub async fn unfollow_task(&self, id: &str, team: &str, task: &str) -> Result<bento_api::RecurringTaskSubscription> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/subscription", id = segment(id), team = segment(team), task = segment(task)));
        Self::json(request).await
    }

    /// Whether one follows a recurring task
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `task`: Id of the recurring task
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/subscription`
    pub async fn read_task_subscription(&self, id: &str, team: &str, task: &str) -> Result<bento_api::RecurringTaskSubscription> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/subscription", id = segment(id), team = segment(team), task = segment(task)));
        Self::json(request).await
    }

    /// Follow a recurring task
    ///
    /// For oneself, whoever sees the team. Its followers hear when one of its issues closes by itself; with
    /// `occurrences`, they also follow every issue it creates from now on.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `task`: Id of the recurring task
    ///
    /// `PUT /api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/subscription`
    pub async fn follow_task(&self, id: &str, team: &str, task: &str, body: &bento_api::RecurringTaskFollow) -> Result<bento_api::RecurringTaskSubscription> {
        let request = self.request(Method::PUT, &format!("/api/v1/workspaces/{id}/teams/{team}/recurring-tasks/{task}/subscription", id = segment(id), team = segment(team), task = segment(task))).json(body);
        Self::json(request).await
    }

    /// List the states the issues of a team go through
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `GET /api/v1/workspaces/{id}/teams/{team}/states`
    pub async fn read_states(&self, id: &str, team: &str) -> Result<Vec<bento_api::WorkflowState>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/teams/{team}/states", id = segment(id), team = segment(team)));
        Self::json(request).await
    }

    /// Add a state to a team
    ///
    /// It goes last of its category.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    ///
    /// `POST /api/v1/workspaces/{id}/teams/{team}/states`
    pub async fn create_state(&self, id: &str, team: &str, body: &bento_api::NewWorkflowState) -> Result<Vec<bento_api::WorkflowState>> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/teams/{team}/states", id = segment(id), team = segment(team))).json(body);
        Self::json(request).await
    }

    /// Delete a state of a team
    ///
    /// Its issues go to another state of the team, and the saved views that name it name that one. What it did for Bento,
    /// its role, goes there too, or else to another state of its category.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `state`: Id of the state
    /// - `to`: Id of the state its issues go to
    ///
    /// `DELETE /api/v1/workspaces/{id}/teams/{team}/states/{state}`
    pub async fn delete_state(&self, id: &str, team: &str, state: &str, to: &str) -> Result<Vec<bento_api::WorkflowState>> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/teams/{team}/states/{state}", id = segment(id), team = segment(team), state = segment(state))).query(&[Some(("to", to.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Change a state of a team
    ///
    /// Its category stays. The saved views that filter on it keep finding its issues.
    ///
    /// - `id`: Id of the workspace
    /// - `team`: Id of the team
    /// - `state`: Id of the state
    ///
    /// `PATCH /api/v1/workspaces/{id}/teams/{team}/states/{state}`
    pub async fn change_state(&self, id: &str, team: &str, state: &str, body: &bento_api::WorkflowStateChange) -> Result<Vec<bento_api::WorkflowState>> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/teams/{team}/states/{state}", id = segment(id), team = segment(team), state = segment(state))).json(body);
        Self::json(request).await
    }

    /// Read the saved views
    ///
    /// - `id`: Id of the workspace
    /// - `format`: The form of filters a signed-in app reads: 2. Not for a key
    ///
    /// `GET /api/v1/workspaces/{id}/views`
    pub async fn read_views(&self, id: &str, format: Option<u32>) -> Result<Vec<bento_api::SavedView>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/views", id = segment(id))).query(&[format.map(|v| ("format", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Save a view
    ///
    /// Its filter is checked against the team: a condition on a state, a person, a label, a project, a milestone, a cycle or
    /// a recurring task it does not know is refused.
    ///
    /// - `id`: Id of the workspace
    /// - `format`: The form of filters a signed-in app reads: 2. Not for a key
    ///
    /// `POST /api/v1/workspaces/{id}/views`
    pub async fn create_view(&self, id: &str, format: Option<u32>, body: &bento_api::NewSavedView) -> Result<bento_api::SavedView> {
        let request = self.request(Method::POST, &format!("/api/v1/workspaces/{id}/views", id = segment(id))).query(&[format.map(|v| ("format", v.to_string()))].into_iter().flatten().collect::<Vec<_>>()).json(body);
        Self::json(request).await
    }

    /// Delete a saved view
    ///
    /// - `id`: Id of the workspace
    /// - `view`: Id of the view
    /// - `format`: The form of filters a signed-in app reads: 2. Not for a key
    ///
    /// `DELETE /api/v1/workspaces/{id}/views/{view}`
    pub async fn delete_view(&self, id: &str, view: &str, format: Option<u32>) -> Result<Vec<bento_api::SavedView>> {
        let request = self.request(Method::DELETE, &format!("/api/v1/workspaces/{id}/views/{view}", id = segment(id), view = segment(view))).query(&[format.map(|v| ("format", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Read a saved view
    ///
    /// - `id`: Id of the workspace
    /// - `view`: Id of the view
    /// - `format`: The form of filters a signed-in app reads: 2. Not for a key
    ///
    /// `GET /api/v1/workspaces/{id}/views/{view}`
    pub async fn read_view(&self, id: &str, view: &str, format: Option<u32>) -> Result<bento_api::SavedView> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/views/{view}", id = segment(id), view = segment(view))).query(&[format.map(|v| ("format", v.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }

    /// Change a saved view
    ///
    /// - `id`: Id of the workspace
    /// - `view`: Id of the view
    /// - `format`: The form of filters a signed-in app reads: 2. Not for a key
    ///
    /// `PATCH /api/v1/workspaces/{id}/views/{view}`
    pub async fn change_view(&self, id: &str, view: &str, format: Option<u32>, body: &bento_api::SavedViewChange) -> Result<bento_api::SavedView> {
        let request = self.request(Method::PATCH, &format!("/api/v1/workspaces/{id}/views/{view}", id = segment(id), view = segment(view))).query(&[format.map(|v| ("format", v.to_string()))].into_iter().flatten().collect::<Vec<_>>()).json(body);
        Self::json(request).await
    }

    /// Ask why commits are there
    ///
    /// For each merge request that brought some of them: its issue and criteria, the agent's sessions behind it with what
    /// was decided and why, and the approval. A commit that is in none of the answers is not known, or leads to an issue
    /// one does not see.
    ///
    /// - `id`: Id of the workspace
    /// - `commit`: Whole ids, 1 to 20, with commas between them
    ///
    /// `GET /api/v1/workspaces/{id}/why`
    pub async fn read_why(&self, id: &str, commit: &str) -> Result<Vec<bento_api::Why>> {
        let request = self.request(Method::GET, &format!("/api/v1/workspaces/{id}/why", id = segment(id))).query(&[Some(("commit", commit.to_string()))].into_iter().flatten().collect::<Vec<_>>());
        Self::json(request).await
    }
}
