//! Two-way sync of a repository's issues with a Bento project (#190, ADR-0021). `bento-git` keeps nothing of its own:
//! the forge issue an issue is lives in its external reference, a mirrored comment carries where it came from, and what
//! it wrote itself (as its key in Bento, as its token on the forge) is never read back.
//!
//! What both sides last had in common of an issue tells which one changed a field since, so two people changing two
//! fields on either side both keep theirs, whichever of an event or the pass sees them first (#282). A field changed on
//! both, or never seen the same, goes to the side the event is from; in the pass, to the side written last.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bento_sdk::types::{
    Comment, ExternalRef, Issue, IssueChange, Label, LinkProvider, Member, NewIssue, NewLabel, StateCategory,
    WorkflowState,
};
use chrono::{DateTime, Utc};

use crate::forge::{Field, ForgeError, ForgeIssue, IssueEdit, Issues};
use crate::marks::{Agreed, Marks};
use crate::track::TrackError;

/// What sync needs of Bento, in one workspace.
#[async_trait]
pub trait Project: Send + Sync {
    /// The issue that is this one of a forge.
    async fn find(&self, external: &ExternalRef) -> Result<Option<Issue>, bento_sdk::Error>;
    async fn read(&self, issue: &str) -> Result<Option<Issue>, bento_sdk::Error>;
    async fn external_ref(&self, issue: &str) -> Result<Option<ExternalRef>, bento_sdk::Error>;
    async fn set_external_ref(&self, issue: &str, external: &ExternalRef) -> Result<(), bento_sdk::Error>;
    async fn issues(&self, project: &str) -> Result<Vec<Issue>, bento_sdk::Error>;
    async fn create(&self, team: &str, new: &NewIssue) -> Result<Issue, bento_sdk::Error>;
    async fn change(&self, issue: &str, change: &IssueChange) -> Result<(), bento_sdk::Error>;
    async fn comments(&self, issue: &str) -> Result<Vec<Comment>, bento_sdk::Error>;
    async fn comment(&self, issue: &str, body: &str) -> Result<(), bento_sdk::Error>;
    async fn change_comment(&self, issue: &str, comment: &str, body: &str) -> Result<(), bento_sdk::Error>;
    async fn delete_comment(&self, issue: &str, comment: &str) -> Result<(), bento_sdk::Error>;
    async fn labels(&self) -> Result<Vec<Label>, bento_sdk::Error>;
    async fn create_label(&self, new: &NewLabel) -> Result<Label, bento_sdk::Error>;
    async fn states(&self, team: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error>;
    async fn members(&self) -> Result<Vec<Member>, bento_sdk::Error>;
}

/// Which side was written last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Bento,
    Forge,
}

/// What both sides carry of an issue, in the forge's terms.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Shape {
    title: String,
    body: String,
    open: bool,
    labels: Vec<String>,
    /// A login, when the member is mapped to one.
    assignee: Option<String>,
}

impl Shape {
    /// A digest of a field, the same for values both sides hold as equal.
    fn digest(&self, field: Field) -> String {
        let value = match field {
            Field::Title => self.title.trim().to_owned(),
            Field::Body => self.body.replace("\r\n", "\n").trim().to_owned(),
            Field::State => self.open.to_string(),
            Field::Labels => {
                let mut names: Vec<String> = self.labels.iter().map(|label| label.to_lowercase()).collect();
                names.sort();
                names.join("\n")
            }
            Field::Assignee => self.assignee.clone().unwrap_or_default(),
        };
        hex::encode(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, value.as_bytes()))
    }
}

/// The fields among these that differ.
fn differing(a: &Shape, b: &Shape, fields: &[Field]) -> Vec<Field> {
    fields.iter().copied().filter(|field| a.digest(*field) != b.digest(*field)).collect()
}

fn over(category: StateCategory) -> bool {
    matches!(category, StateCategory::Completed | StateCategory::Canceled)
}

fn time(rfc3339: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(rfc3339).ok().map(|at| at.with_timezone(&Utc))
}

/// Where a pass left off, on each side's own clock.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Since {
    forge: Option<String>,
    bento: Option<DateTime<Utc>>,
}

/// A repository whose issues are synced with a project.
pub struct Mirror {
    pub forge: Box<dyn Issues>,
    pub bento: Box<dyn Project>,
    pub provider: LinkProvider,
    /// `owner/name`.
    pub repository: String,
    pub team: String,
    pub project: String,
    /// Whether closed issues not in the other side yet are brought there too.
    pub closed: bool,
    /// Forge logins and the members they are.
    pub members: Vec<(String, String)>,
    /// Who `bento-git` is on each side.
    pub me_forge: String,
    pub me_bento: String,
    since: Mutex<Since>,
    /// Where `since` is kept across restarts, if a database is set.
    marks: Option<Arc<Marks>>,
    /// What both sides last had in common of each forge issue, when there are no `marks` to keep it in.
    agreed: Mutex<HashMap<i64, Agreed>>,
    /// A webhook and the pass may sync the same issue at once: one would write what the other read before a change, or
    /// both make the missing copy.
    // ponytail: one lock for the repository; one per issue if webhooks wait too long behind a pass.
    syncing: tokio::sync::Mutex<()>,
}

impl Mirror {
    #[expect(clippy::too_many_arguments, reason = "built once, at start, from the configuration")]
    pub fn new(
        forge: Box<dyn Issues>,
        bento: Box<dyn Project>,
        provider: LinkProvider,
        repository: &str,
        (team, project): (&str, &str),
        closed: bool,
        members: Vec<(String, String)>,
        (me_forge, me_bento): (String, String),
    ) -> Self {
        Self {
            forge,
            bento,
            provider,
            repository: repository.to_owned(),
            team: team.to_owned(),
            project: project.to_owned(),
            closed,
            members,
            me_forge,
            me_bento,
            since: Mutex::default(),
            marks: None,
            agreed: Mutex::default(),
            syncing: tokio::sync::Mutex::default(),
        }
    }

    /// Keeps where each pass left off in `marks`, and starts from there.
    #[must_use]
    pub fn keeping(self, marks: Arc<Marks>) -> Self {
        Self { marks: Some(marks), ..self }
    }

    fn external(&self, number: i64) -> ExternalRef {
        ExternalRef { provider: self.provider, repository: self.repository.clone(), number: number.unsigned_abs() }
    }

    fn ours(&self, external: &ExternalRef) -> bool {
        // To the letter, as `find` looks it up: Bento keeps `Acme/r#1` and `acme/r#1` as two references.
        external.provider == self.provider && external.repository == self.repository
    }

    /// Anyone may write a reference on an issue of theirs: only those of the project reach the repository.
    fn synced(&self, issue: &Issue) -> bool {
        let synced = issue.project.as_deref() == Some(self.project.as_str());
        if !synced {
            tracing::warn!(repository = %self.repository, issue = %issue.identifier, "not synced: it is not in the project");
        }
        synced
    }

    fn login_of(&self, member: Option<&str>) -> Option<String> {
        let member = member?;
        self.members.iter().find(|(_, id)| id == member).map(|(login, _)| login.clone())
    }

    fn member_of(&self, logins: &[String]) -> Option<String> {
        logins.iter().find_map(|login| {
            self.members.iter().find(|(l, _)| l.eq_ignore_ascii_case(login)).map(|(_, id)| id.clone())
        })
    }

    fn forge_shape(&self, issue: &ForgeIssue) -> Shape {
        Shape {
            title: issue.title.clone(),
            body: issue.body.clone(),
            open: issue.open,
            labels: issue.labels.clone(),
            assignee: issue
                .assignees
                .iter()
                .find(|login| self.member_of(std::slice::from_ref(login)).is_some())
                .cloned(),
        }
    }

    fn bento_shape(&self, issue: &Issue, labels: &[Label], states: &[WorkflowState]) -> Shape {
        let open = !states.iter().any(|state| state.id == issue.state && over(state.category));
        let names =
            issue.labels.iter().filter_map(|id| labels.iter().find(|label| &label.id == id)).map(|l| l.name.clone());
        Shape {
            title: issue.title.clone(),
            body: issue.description.clone().unwrap_or_default(),
            open,
            labels: names.collect(),
            assignee: self.login_of(issue.assignee.as_deref()),
        }
    }

    /// The ids of these labels in Bento, made in the team when missing.
    async fn label_ids(&self, names: &[String], labels: &mut Vec<Label>) -> Result<Vec<String>, TrackError> {
        let mut ids = Vec::new();
        for name in names {
            let usable = |label: &&Label| {
                label.name.eq_ignore_ascii_case(name) && label.team.as_deref().is_none_or(|team| team == self.team)
            };
            let id = match labels.iter().find(usable) {
                Some(label) => label.id.clone(),
                None => {
                    let new = NewLabel {
                        name: name.clone(),
                        color: "#6b7280".into(),
                        team: Some(self.team.clone()),
                        group: None,
                    };
                    let label = self.bento.create_label(&new).await?;
                    labels.push(label.clone());
                    label.id
                }
            };
            ids.push(id);
        }
        Ok(ids)
    }

    /// The team's state for an open or a closed issue: the first unstarted (else backlog, else started) one, or the
    /// first completed one.
    fn state_for(open: bool, states: &[WorkflowState]) -> Option<String> {
        let order: &[StateCategory] = if open {
            &[StateCategory::Unstarted, StateCategory::Backlog, StateCategory::Started]
        } else {
            &[StateCategory::Completed]
        };
        order.iter().find_map(|category| states.iter().find(|state| state.category == *category)).map(|s| s.id.clone())
    }

    async fn write_bento(&self, issue: &Issue, from: &Shape, fields: &[Field]) -> Result<(), TrackError> {
        let mut change = IssueChange::default();
        let mut labels = Vec::new();
        for field in fields {
            match field {
                Field::Title => change.title = Some(from.title.clone()),
                Field::Body => {
                    change.description = Some(from.body.clone());
                    change.description_version = Some(issue.description_version.unwrap_or_default());
                }
                Field::State => change.state = Self::state_for(from.open, &self.bento.states(&issue.team).await?),
                Field::Labels => {
                    if labels.is_empty() {
                        labels = self.bento.labels().await?;
                    }
                    change.labels = Some(self.label_ids(&from.labels, &mut labels).await?);
                }
                Field::Assignee => {
                    change.assignee =
                        Some(from.assignee.as_ref().and_then(|login| self.member_of(std::slice::from_ref(login))));
                }
            }
        }
        self.bento.change(&issue.id, &change).await?;
        Ok(())
    }

    async fn write_forge(&self, number: i64, from: &Shape, fields: &[Field]) -> Result<(), ForgeError> {
        let mut edit = IssueEdit::default();
        for field in fields {
            match field {
                Field::Title => edit.title = Some(from.title.clone()),
                Field::Body => edit.body = Some(from.body.clone()),
                Field::State => edit.open = Some(from.open),
                Field::Labels => edit.labels = Some(from.labels.clone()),
                Field::Assignee => edit.assignee = Some(from.assignee.clone()),
            }
        }
        self.forge.edit_issue(number, &edit).await
    }

    async fn agreed(&self, number: i64) -> Result<Agreed, TrackError> {
        match &self.marks {
            Some(marks) => Ok(marks.agreed(&self.project, number).await?),
            None => Ok(self.agreed.lock().ok().and_then(|all| all.get(&number).cloned()).unwrap_or_default()),
        }
    }

    /// Both sides have these fields of `shape` now.
    async fn agree(&self, number: i64, shape: &Shape, fields: &[Field]) -> Result<(), TrackError> {
        let before = self.agreed(number).await?;
        let mut agreed = before.clone();
        agreed.extend(fields.iter().map(|field| (*field, shape.digest(*field))));
        if agreed == before {
            return Ok(());
        }
        match &self.marks {
            Some(marks) => marks.agree(&self.project, number, &agreed).await?,
            None => {
                if let Ok(mut all) = self.agreed.lock() {
                    all.insert(number, agreed);
                }
            }
        }
        Ok(())
    }

    /// Brings each of these fields that differs to the side that did not change it. `last` (by default, the side
    /// written last) wins those changed on both.
    async fn pair(
        &self,
        forge: &ForgeIssue,
        bento: &Issue,
        last: Option<Side>,
        fields: &[Field],
    ) -> Result<(), TrackError> {
        let (labels, states) = (self.bento.labels().await?, self.bento.states(&bento.team).await?);
        let (ours, theirs) = (self.bento_shape(bento, &labels, &states), self.forge_shape(forge));
        let same: Vec<Field> =
            Field::ALL.into_iter().filter(|field| ours.digest(*field) == theirs.digest(*field)).collect();
        self.agree(forge.number, &ours, &same).await?;
        let changed = differing(&ours, &theirs, fields);
        if changed.is_empty() {
            return Ok(());
        }
        let last = last.unwrap_or(match (time(&forge.updated_at), time(&bento.updated_at)) {
            (Some(forge), Some(bento)) if forge > bento => Side::Forge,
            _ => Side::Bento,
        });
        let agreed = self.agreed(forge.number).await?;
        let (mut to_bento, to_forge): (Vec<Field>, Vec<Field>) =
            changed.into_iter().partition(|field| match agreed.get(field) {
                Some(was) if *was == ours.digest(*field) => true,
                Some(was) if *was == theirs.digest(*field) => false,
                _ => last == Side::Forge,
            });
        // The team has no state to say it with.
        to_bento.retain(|field| *field != Field::State || Self::state_for(theirs.open, &states).is_some());
        if !to_bento.is_empty() {
            self.write_bento(bento, &theirs, &to_bento).await?;
            self.agree(forge.number, &theirs, &to_bento).await?;
        }
        if !to_forge.is_empty() {
            self.write_forge(forge.number, &ours, &to_forge).await?;
            self.agree(forge.number, &ours, &to_forge).await?;
        }
        Ok(())
    }

    /// Makes the forge issue in the project.
    async fn import(&self, forge: &ForgeIssue) -> Result<Issue, TrackError> {
        let shape = self.forge_shape(forge);
        let mut labels = self.bento.labels().await?;
        let new = NewIssue {
            title: forge.title.clone(),
            description: forge.body.clone(),
            state: Self::state_for(forge.open, &self.bento.states(&self.team).await?),
            labels: self.label_ids(&shape.labels, &mut labels).await?,
            assignee: self.member_of(&forge.assignees),
            project: Some(self.project.clone()),
            ..NewIssue::default()
        };
        let issue = self.bento.create(&self.team, &new).await?;
        self.bento.set_external_ref(&issue.id, &self.external(forge.number)).await?;
        let opened = format!("Opened by **{}** on {}: {}", forge.author, crate::name(self.provider), forge.url);
        self.bento.comment(&issue.id, &opened).await?;
        self.agree(forge.number, &shape, &Field::ALL).await?;
        Ok(issue)
    }

    /// Makes the Bento issue in the repository.
    async fn export(&self, issue: &Issue) -> Result<ForgeIssue, TrackError> {
        let made = self.forge.create_issue(&issue.title, issue.description.as_deref().unwrap_or_default()).await?;
        self.bento.set_external_ref(&issue.id, &self.external(made.number)).await?;
        let (labels, states) = (self.bento.labels().await?, self.bento.states(&issue.team).await?);
        let shape = self.bento_shape(issue, &labels, &states);
        let rest = differing(&shape, &self.forge_shape(&made), &[Field::State, Field::Labels, Field::Assignee]);
        if !rest.is_empty() {
            self.write_forge(made.number, &shape, &rest).await?;
        }
        self.agree(made.number, &shape, &Field::ALL).await?;
        self.forge.comment(made.number, &format!("Opened in Bento as {}.", issue.identifier)).await?;
        Ok(made)
    }

    /// Mirrors what people commented on either side: a new comment is made on the other, an edited one rewrites its
    /// mirror, and a deleted one deletes it.
    async fn comments(&self, number: i64, issue: &str) -> Result<(), TrackError> {
        let (forge, bento) = (self.forge.comments(number).await?, self.bento.comments(issue).await?);
        let bento_mirrors = || bento.iter().filter(|b| b.author == self.me_bento && b.deleted_at.is_none());
        for comment in forge.iter().filter(|c| c.author != self.me_forge) {
            let body = format!(
                "{}\n\n— **{}** on {}: {}",
                comment.body,
                comment.author,
                crate::name(self.provider),
                comment.url
            );
            match bento_mirrors().find(|b| from_forge(&b.body) == Some(comment.id)) {
                None => self.bento.comment(issue, &body).await?,
                Some(mirror) if !same(&mirror.body, &body) => {
                    self.bento.change_comment(issue, &mirror.id, &body).await?
                }
                Some(_) => {}
            }
        }
        for mirror in bento_mirrors() {
            if from_forge(&mirror.body).is_some_and(|id| !forge.iter().any(|c| c.id == id)) {
                self.bento.delete_comment(issue, &mirror.id).await?;
            }
        }
        let forge_mirrors = || forge.iter().filter(|f| f.author == self.me_forge);
        let mut members = None;
        for comment in bento.iter().filter(|c| c.author != self.me_bento && c.deleted_at.is_none()) {
            if members.is_none() {
                members = Some(self.bento.members().await?);
            }
            let name = members.iter().flatten().find(|m| m.id == comment.author).map_or("Someone", |m| m.name.as_str());
            let body = format!(
                "{}\n\n— **{name}** in Bento. Edit it there: a change made here is undone.\n\n<!-- bento:{} -->",
                comment.body, comment.id
            );
            match forge_mirrors().find(|f| from_bento(&f.body) == Some(comment.id.as_str())) {
                None => self.forge.comment(number, &body).await?,
                Some(mirror) if !same(&mirror.body, &body) => self.forge.edit_comment(number, mirror.id, &body).await?,
                Some(_) => {}
            }
        }
        for mirror in forge_mirrors() {
            let kept = |id: &str| bento.iter().any(|c| c.id == id && c.deleted_at.is_none());
            if from_bento(&mirror.body).is_some_and(|id| !kept(id)) {
                self.forge.delete_comment(number, mirror.id).await?;
            }
        }
        Ok(())
    }

    /// A forge webhook: someone else changed these fields of an issue, or opened it.
    pub async fn forge_changed(&self, number: i64, fields: &[Field]) -> Result<(), TrackError> {
        let _one_at_a_time = self.syncing.lock().await;
        let forge = self.forge.issue(number).await?;
        let issue = match self.bento.find(&self.external(number)).await? {
            Some(issue) if !self.synced(&issue) => return Ok(()),
            Some(issue) => {
                self.pair(&forge, &issue, Some(Side::Forge), fields).await?;
                issue
            }
            None => self.import(&forge).await?,
        };
        self.comments(number, &issue.id).await
    }

    /// A Bento webhook: someone else changed these fields of an issue (all of them: made it, or moved it in), or
    /// commented on it.
    pub async fn bento_changed(&self, issue: &str, fields: &[Field]) -> Result<(), TrackError> {
        let _one_at_a_time = self.syncing.lock().await;
        let Some(issue) = self.bento.read(issue).await?.filter(|issue| issue.trashed_at.is_none()) else {
            return Ok(());
        };
        let number = match self.bento.external_ref(&issue.id).await? {
            Some(external) if self.ours(&external) && self.synced(&issue) => {
                let number = i64::try_from(external.number).unwrap_or_default();
                self.pair(&self.forge.issue(number).await?, &issue, Some(Side::Bento), fields).await?;
                number
            }
            Some(_) => return Ok(()),
            None if issue.project.as_deref() == Some(self.project.as_str()) => self.export(&issue).await?.number,
            None => return Ok(()),
        };
        self.comments(number, &issue.id).await
    }

    /// Compares what changed on either side since the last pass, and makes what is missing: the first pass imports
    /// the repository's open issues (all of them if asked) and exports the project's.
    pub async fn reconcile(&self) {
        let mut since = self.since.lock().map(|since| since.clone()).unwrap_or_default();
        if let (Some(marks), Since { forge: None, bento: None }) = (&self.marks, &since) {
            match marks.load(&self.project).await {
                Ok(Some((forge, bento))) => since = Since { forge, bento },
                Ok(None) => {}
                Err(e) => tracing::warn!(repository = self.repository, "where the last pass left off: {e}"),
            }
        }
        let first = since.forge.is_none() && since.bento.is_none();
        let mut next = since.clone();
        // A side with an issue that failed keeps its mark, so that the next pass lists that issue again.
        let (mut forge_failed, mut bento_failed) = (false, false);
        // The forge issues compared, and when their Bento issue had been written: written again since, it is read again.
        let mut seen = HashMap::new();
        let warn = |what: &str, e: &dyn std::fmt::Display| {
            tracing::warn!(repository = %self.repository, error = %e, "cannot sync {what}; the next pass tries again");
        };
        match self.forge.issues(since.forge.as_deref(), !first || self.closed).await {
            Ok(issues) => {
                for forge in issues {
                    if next.forge.as_deref().and_then(time) < time(&forge.updated_at) {
                        next.forge = Some(forge.updated_at.clone());
                    }
                    let synced = async {
                        let _one_at_a_time = self.syncing.lock().await;
                        let issue = match self.bento.find(&self.external(forge.number)).await? {
                            Some(issue) if !self.synced(&issue) => return Ok(()),
                            Some(issue) => {
                                // Read again: a webhook may have synced it since the list.
                                let forge = self.forge.issue(forge.number).await?;
                                self.pair(&forge, &issue, None, &Field::ALL).await?;
                                issue
                            }
                            // Closed, and closed ones are not wanted.
                            None if !forge.open && !self.closed => return Ok(()),
                            None => self.import(&forge).await?,
                        };
                        seen.insert(forge.number, issue.updated_at.clone());
                        self.comments(forge.number, &issue.id).await
                    };
                    if let Err(e) = synced.await {
                        warn(&format!("issue {}", forge.number), &e);
                        forge_failed = true;
                    }
                }
            }
            Err(e) => warn("the repository's issues", &e),
        }
        match self.bento.issues(&self.project).await {
            Ok(issues) => {
                for issue in issues.iter().filter(|issue| issue.trashed_at.is_none()) {
                    let at = time(&issue.updated_at);
                    if since.bento.is_some() && at <= since.bento {
                        continue;
                    }
                    next.bento = next.bento.max(at);
                    let synced = async {
                        let _one_at_a_time = self.syncing.lock().await;
                        // Lists leave the description out: compared as it is, it would empty the forge's.
                        let Some(issue) = &self.bento.read(&issue.id).await? else { return Ok(()) };
                        let number = match self.bento.external_ref(&issue.id).await? {
                            Some(external) if self.ours(&external) => {
                                let number = i64::try_from(external.number).unwrap_or_default();
                                if seen.get(&number) == Some(&issue.updated_at) {
                                    return Ok(());
                                }
                                self.pair(&self.forge.issue(number).await?, issue, None, &Field::ALL).await?;
                                number
                            }
                            Some(_) => return Ok(()),
                            None => {
                                let states = self.bento.states(&issue.team).await?;
                                let closed = states.iter().any(|state| state.id == issue.state && over(state.category));
                                if closed && !self.closed {
                                    return Ok(());
                                }
                                self.export(issue).await?.number
                            }
                        };
                        self.comments(number, &issue.id).await
                    };
                    if let Err(e) = synced.await {
                        warn(&issue.identifier, &e);
                        bento_failed = true;
                    }
                }
            }
            Err(e) => warn("the project's issues", &e),
        }
        if forge_failed {
            next.forge = since.forge.clone();
        }
        if bento_failed {
            next.bento = since.bento;
        }
        if let Some(marks) = self.marks.as_ref().filter(|_| next != since)
            && let Err(e) = marks.save(&self.project, &(next.forge.clone(), next.bento)).await
        {
            tracing::warn!(repository = self.repository, "where this pass left off is not kept: {e}");
        }
        if let Ok(mut since) = self.since.lock() {
            *since = next;
        }
    }
}

/// The forge comment a Bento comment mirrors, by the number its address ends with: `— **ann** on GitHub: <url>`.
fn from_forge(body: &str) -> Option<i64> {
    let (_, url) = body.trim_end().rsplit_once('\n')?.1.strip_prefix("— **")?.rsplit_once(": ")?;
    let (_, anchor) = url.rsplit_once('#')?;
    anchor.rsplit(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// The Bento comment a forge comment mirrors, by its hidden mark: `<!-- bento:<id> -->`.
fn from_bento(body: &str) -> Option<&str> {
    body.trim_end().strip_suffix(" -->")?.rsplit_once("<!-- bento:").map(|(_, id)| id)
}

/// Forges keep line ends and trailing space as they please.
fn same(a: &str, b: &str) -> bool {
    a.replace("\r\n", "\n").trim_end() == b.replace("\r\n", "\n").trim_end()
}

fn missing<T>(found: Result<T, bento_sdk::Error>) -> Result<Option<T>, bento_sdk::Error> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(bento_sdk::Error::Api { status, .. }) if status.as_u16() == 404 => Ok(None),
        Err(e) => Err(e),
    }
}

#[async_trait]
impl Project for crate::track::Sdk {
    async fn find(&self, external: &ExternalRef) -> Result<Option<Issue>, bento_sdk::Error> {
        let number = i64::try_from(external.number).unwrap_or_default();
        missing(self.client.find_external_ref(&self.workspace, external.provider, &external.repository, number).await)
    }

    async fn read(&self, issue: &str) -> Result<Option<Issue>, bento_sdk::Error> {
        missing(self.client.read_issue(&self.workspace, issue).await)
    }

    async fn external_ref(&self, issue: &str) -> Result<Option<ExternalRef>, bento_sdk::Error> {
        missing(self.client.read_external_ref(&self.workspace, issue).await)
    }

    async fn set_external_ref(&self, issue: &str, external: &ExternalRef) -> Result<(), bento_sdk::Error> {
        self.client.set_external_ref(&self.workspace, issue, external).await.map(drop)
    }

    async fn issues(&self, project: &str) -> Result<Vec<Issue>, bento_sdk::Error> {
        let (mut all, mut before) = (Vec::new(), None);
        for _ in 0..40 {
            let page = self.client.read_project_issues(&self.workspace, project, before.as_deref(), None, None).await?;
            all.extend(page.issues);
            match page.next {
                Some(next) => before = Some(next),
                None => break,
            }
        }
        Ok(all)
    }

    async fn create(&self, team: &str, new: &NewIssue) -> Result<Issue, bento_sdk::Error> {
        self.client.create_issue(&self.workspace, team, new).await
    }

    async fn change(&self, issue: &str, change: &IssueChange) -> Result<(), bento_sdk::Error> {
        self.client.change_issue(&self.workspace, issue, change).await.map(drop)
    }

    async fn comments(&self, issue: &str) -> Result<Vec<Comment>, bento_sdk::Error> {
        self.client.read_comments(&self.workspace, issue).await
    }

    async fn comment(&self, issue: &str, body: &str) -> Result<(), bento_sdk::Error> {
        let new = bento_sdk::types::NewComment { body: body.to_owned(), parent: None };
        self.client.create_comment(&self.workspace, issue, &new).await.map(drop)
    }

    async fn change_comment(&self, issue: &str, comment: &str, body: &str) -> Result<(), bento_sdk::Error> {
        let change = bento_sdk::types::CommentChange { body: body.to_owned() };
        self.client.change_comment(&self.workspace, issue, comment, &change).await.map(drop)
    }

    async fn delete_comment(&self, issue: &str, comment: &str) -> Result<(), bento_sdk::Error> {
        self.client.delete_comment(&self.workspace, issue, comment).await.map(drop)
    }

    async fn labels(&self) -> Result<Vec<Label>, bento_sdk::Error> {
        Ok(self.client.read_labels(&self.workspace).await?.labels)
    }

    async fn create_label(&self, new: &NewLabel) -> Result<Label, bento_sdk::Error> {
        self.client.create_label(&self.workspace, new).await
    }

    async fn states(&self, team: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error> {
        self.client.read_states(&self.workspace, team).await
    }

    async fn members(&self) -> Result<Vec<Member>, bento_sdk::Error> {
        self.client.read_members(&self.workspace).await
    }
}

/// The fields a Bento event changed, by the names its `before` and `after` give them; all of them when the issue was
/// made or moved into a project.
pub fn bento_fields(event: &str, payload: &serde_json::Value) -> Vec<Field> {
    match event {
        "issue.created" | "issue.restored" => Field::ALL.to_vec(),
        "issue.updated" => {
            let changed = |key: &str| ["before", "after"].iter().any(|side| payload[side].get(key).is_some());
            if changed("project") {
                return Field::ALL.to_vec();
            }
            let names = [
                ("title", Field::Title),
                ("description", Field::Body),
                ("state", Field::State),
                ("labels", Field::Labels),
                ("assignee", Field::Assignee),
            ];
            names.into_iter().filter(|(key, _)| changed(key)).map(|(_, field)| field).collect()
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::forge::ForgeComment;

    fn issue(id: &str, title: &str, state: &str, updated_at: &str) -> Issue {
        serde_json::from_value(serde_json::json!({
            "id": id, "identifier": id.to_uppercase(), "team": "eng", "title": title, "description": "Body",
            "description_version": 1, "state": state, "priority": "none", "estimate": null, "due_date": null,
            "creator": null, "assignee": null, "created_at": updated_at, "updated_at": updated_at, "started_at": null,
            "completed_at": null, "canceled_at": null, "trashed_at": null, "labels": [], "parent": null,
            "project": "p", "milestone": null, "cycle": null, "recurring_task": null
        }))
        .unwrap()
    }

    fn forge_issue(number: i64, title: &str, open: bool, updated_at: &str) -> ForgeIssue {
        ForgeIssue {
            number,
            url: format!("https://git.example.org/acme/r/issues/{number}"),
            title: title.into(),
            body: "Body".into(),
            open,
            labels: Vec::new(),
            assignees: Vec::new(),
            author: "ann".into(),
            updated_at: updated_at.into(),
        }
    }

    /// Bento's issues, and the forge issue each is.
    type Linked = Vec<(Issue, Option<i64>)>;

    /// A project and a repository in memory. Clones share them.
    #[derive(Clone, Default)]
    pub struct Both {
        pub bento: Arc<Mutex<Linked>>,
        pub bento_comments: Arc<Mutex<Vec<Comment>>>,
        pub labels: Arc<Mutex<Vec<Label>>>,
        pub forge: Arc<Mutex<Vec<ForgeIssue>>>,
        pub forge_comments: Arc<Mutex<Vec<(i64, ForgeComment)>>>,
        /// Bento issues whose next read fails, as a dropped connection would.
        pub failing_reads: Arc<Mutex<Vec<String>>>,
        /// The `since` of each listing of the forge's issues.
        pub listed_since: Arc<Mutex<Vec<Option<String>>>>,
    }

    impl Both {
        fn sync(&self, members: Vec<(String, String)>) -> Mirror {
            Mirror::new(
                Box::new(self.clone()),
                Box::new(self.clone()),
                LinkProvider::Forgejo,
                "acme/r",
                ("eng", "p"),
                false,
                members,
                ("bot".into(), "agent".into()),
            )
        }

        fn issue(&self, id: &str) -> Issue {
            self.bento.lock().unwrap().iter().find(|(i, _)| i.id == id).unwrap().0.clone()
        }

        fn forge_issue(&self, number: i64) -> ForgeIssue {
            self.forge.lock().unwrap().iter().find(|i| i.number == number).unwrap().clone()
        }
    }

    fn not_found() -> bento_sdk::Error {
        bento_sdk::Error::Api { status: reqwest::StatusCode::NOT_FOUND, message: String::new() }
    }

    #[async_trait]
    impl Project for Both {
        async fn find(&self, external: &ExternalRef) -> Result<Option<Issue>, bento_sdk::Error> {
            let number = i64::try_from(external.number).unwrap();
            Ok(self.bento.lock().unwrap().iter().find(|(_, n)| *n == Some(number)).map(|(i, _)| i.clone()))
        }
        async fn read(&self, issue: &str) -> Result<Option<Issue>, bento_sdk::Error> {
            let mut failing = self.failing_reads.lock().unwrap();
            if let Some(at) = failing.iter().position(|id| id == issue) {
                failing.remove(at);
                return Err(bento_sdk::Error::Api { status: reqwest::StatusCode::BAD_GATEWAY, message: String::new() });
            }
            drop(failing);
            Ok(self.bento.lock().unwrap().iter().find(|(i, _)| i.id == issue).map(|(i, _)| i.clone()))
        }
        async fn external_ref(&self, issue: &str) -> Result<Option<ExternalRef>, bento_sdk::Error> {
            let found = self.bento.lock().unwrap().iter().find(|(i, _)| i.id == issue).and_then(|(_, n)| *n);
            Ok(found.map(|n| ExternalRef {
                provider: LinkProvider::Forgejo,
                repository: "acme/r".into(),
                number: n.unsigned_abs(),
            }))
        }
        async fn set_external_ref(&self, issue: &str, external: &ExternalRef) -> Result<(), bento_sdk::Error> {
            let mut all = self.bento.lock().unwrap();
            let found = all.iter_mut().find(|(i, _)| i.id == issue).ok_or_else(not_found)?;
            found.1 = Some(i64::try_from(external.number).unwrap());
            Ok(())
        }
        /// As Bento lists them: without their description.
        async fn issues(&self, _: &str) -> Result<Vec<Issue>, bento_sdk::Error> {
            let listed =
                |(i, _): &(Issue, Option<i64>)| Issue { description: None, description_version: None, ..i.clone() };
            Ok(self.bento.lock().unwrap().iter().map(listed).collect())
        }
        async fn create(&self, _: &str, new: &NewIssue) -> Result<Issue, bento_sdk::Error> {
            let mut all = self.bento.lock().unwrap();
            let mut made = issue(
                &format!("eng-{}", all.len().saturating_add(1)),
                &new.title,
                new.state.as_deref().unwrap(),
                "2026-12-25T12:00:00Z",
            );
            made.description = Some(new.description.clone());
            made.labels = new.labels.clone();
            made.assignee = new.assignee.clone();
            all.push((made.clone(), None));
            Ok(made)
        }
        async fn change(&self, id: &str, change: &IssueChange) -> Result<(), bento_sdk::Error> {
            let mut all = self.bento.lock().unwrap();
            let (issue, _) = all.iter_mut().find(|(i, _)| i.id == id).ok_or_else(not_found)?;
            if let Some(title) = &change.title {
                issue.title = title.clone();
            }
            if let Some(body) = &change.description {
                issue.description = Some(body.clone());
            }
            if let Some(state) = &change.state {
                issue.state = state.clone();
            }
            if let Some(labels) = &change.labels {
                issue.labels = labels.clone();
            }
            if let Some(assignee) = &change.assignee {
                issue.assignee = assignee.clone();
            }
            Ok(())
        }
        async fn comments(&self, issue: &str) -> Result<Vec<Comment>, bento_sdk::Error> {
            Ok(self.bento_comments.lock().unwrap().iter().filter(|c| c.issue == issue).cloned().collect())
        }
        async fn comment(&self, issue: &str, body: &str) -> Result<(), bento_sdk::Error> {
            let mut all = self.bento_comments.lock().unwrap();
            let id = format!("c{}", all.len());
            all.push(comment(&id, issue, "agent", body));
            Ok(())
        }
        async fn change_comment(&self, _: &str, comment: &str, body: &str) -> Result<(), bento_sdk::Error> {
            let mut all = self.bento_comments.lock().unwrap();
            all.iter_mut().filter(|c| c.id == comment).for_each(|c| c.body = body.into());
            Ok(())
        }
        async fn delete_comment(&self, _: &str, comment: &str) -> Result<(), bento_sdk::Error> {
            self.bento_comments.lock().unwrap().retain(|c| c.id != comment);
            Ok(())
        }
        async fn labels(&self) -> Result<Vec<Label>, bento_sdk::Error> {
            Ok(self.labels.lock().unwrap().clone())
        }
        async fn create_label(&self, new: &NewLabel) -> Result<Label, bento_sdk::Error> {
            let mut all = self.labels.lock().unwrap();
            let label = Label {
                id: format!("l{}", all.len()),
                team: new.team.clone(),
                group: None,
                name: new.name.clone(),
                color: new.color.clone(),
            };
            all.push(label.clone());
            Ok(label)
        }
        async fn states(&self, _: &str) -> Result<Vec<WorkflowState>, bento_sdk::Error> {
            let state = |id: &str, category: &str| {
                serde_json::from_value(
                    serde_json::json!({ "id": id, "name": id, "category": category, "color": "#000", "position": 0 }),
                )
                .unwrap()
            };
            Ok(vec![state("backlog", "backlog"), state("todo", "unstarted"), state("done", "completed")])
        }
        async fn members(&self) -> Result<Vec<Member>, bento_sdk::Error> {
            Ok(vec![
                serde_json::from_value(serde_json::json!({
                    "id": "m-cy", "user": "u", "name": "Cy", "email": "cy@b.c", "avatar": null, "role": "member",
                    "create_agents": false, "joined_at": "2026-12-25T10:00:00Z"
                }))
                .unwrap(),
            ])
        }
    }

    pub fn comment(id: &str, issue: &str, author: &str, body: &str) -> Comment {
        Comment {
            id: id.into(),
            issue: issue.into(),
            parent: None,
            author: author.into(),
            body: body.into(),
            created_at: "2026-12-25T10:00:00Z".into(),
            edited_at: None,
            deleted_at: None,
        }
    }

    #[async_trait]
    impl Issues for Both {
        async fn me(&self) -> Result<String, ForgeError> {
            Ok("bot".into())
        }
        async fn issues(&self, since: Option<&str>, closed: bool) -> Result<Vec<ForgeIssue>, ForgeError> {
            self.listed_since.lock().unwrap().push(since.map(str::to_owned));
            Ok(self.forge.lock().unwrap().iter().filter(|i| closed || i.open).cloned().collect())
        }
        async fn issue(&self, number: i64) -> Result<ForgeIssue, ForgeError> {
            self.forge.lock().unwrap().iter().find(|i| i.number == number).cloned().ok_or(ForgeError::Status(404))
        }
        async fn create_issue(&self, title: &str, body: &str) -> Result<ForgeIssue, ForgeError> {
            let mut all = self.forge.lock().unwrap();
            let mut made =
                forge_issue(i64::try_from(all.len()).unwrap().saturating_add(100), title, true, "2026-12-25T12:00:00Z");
            (made.body, made.author) = (body.into(), "bot".into());
            all.push(made.clone());
            Ok(made)
        }
        async fn edit_issue(&self, number: i64, edit: &IssueEdit) -> Result<(), ForgeError> {
            let mut all = self.forge.lock().unwrap();
            let issue = all.iter_mut().find(|i| i.number == number).ok_or(ForgeError::Status(404))?;
            if let Some(title) = &edit.title {
                issue.title = title.clone();
            }
            if let Some(body) = &edit.body {
                issue.body = body.clone();
            }
            if let Some(open) = edit.open {
                issue.open = open;
            }
            if let Some(labels) = &edit.labels {
                issue.labels = labels.clone();
            }
            if let Some(assignee) = &edit.assignee {
                issue.assignees = assignee.iter().cloned().collect();
            }
            Ok(())
        }
        async fn comments(&self, number: i64) -> Result<Vec<ForgeComment>, ForgeError> {
            Ok(self
                .forge_comments
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| *n == number)
                .map(|(_, c)| c.clone())
                .collect())
        }
        async fn comment(&self, number: i64, body: &str) -> Result<(), ForgeError> {
            let mut all = self.forge_comments.lock().unwrap();
            let id = 100_i64.checked_add(i64::try_from(all.len()).unwrap()).unwrap();
            let url = format!("https://git.example.org/acme/r/issues/{number}#issuecomment-{id}");
            all.push((number, ForgeComment { id, url, author: "bot".into(), body: body.into() }));
            Ok(())
        }
        async fn edit_comment(&self, _: i64, id: i64, body: &str) -> Result<(), ForgeError> {
            let mut all = self.forge_comments.lock().unwrap();
            all.iter_mut().filter(|(_, c)| c.id == id).for_each(|(_, c)| c.body = body.into());
            Ok(())
        }
        async fn delete_comment(&self, _: i64, id: i64) -> Result<(), ForgeError> {
            self.forge_comments.lock().unwrap().retain(|(_, c)| c.id != id);
            Ok(())
        }
    }

    #[sqlx::test(migrations = false)]
    async fn after_a_restart_the_pass_starts_where_the_last_one_left_off(
        _: sqlx::postgres::PgPoolOptions,
        options: sqlx::postgres::PgConnectOptions,
    ) {
        let marks = Arc::new(Marks::connect(options, "git").await.unwrap());
        let both = Both::default();
        both.forge.lock().unwrap().push(forge_issue(1, "Login is slow", true, "2026-12-25T10:00:00Z"));
        both.sync(Vec::new()).keeping(marks.clone()).reconcile().await;
        // Started again: nothing in memory, the mark from the database.
        both.sync(Vec::new()).keeping(marks).reconcile().await;
        assert_eq!(*both.listed_since.lock().unwrap(), [None, Some("2026-12-25T10:00:00Z".to_owned())]);
    }

    #[tokio::test]
    async fn the_first_pass_imports_the_open_issues_and_exports_the_project() {
        let both = Both::default();
        let mut bug = forge_issue(1, "Login is slow", true, "2026-12-25T10:00:00+01:00");
        (bug.labels, bug.assignees) = (vec!["bug".into()], vec!["cy-git".into()]);
        both.forge.lock().unwrap().extend([bug, forge_issue(2, "Old", false, "2026-12-25T10:00:00Z")]);
        both.bento.lock().unwrap().push((issue("eng-9", "Tax table", "todo", "2026-12-25T10:00:00Z"), None));
        let sync = both.sync(vec![("cy-git".into(), "m-cy".into())]);
        sync.reconcile().await;

        let (imported, number) = both.bento.lock().unwrap()[1].clone();
        assert_eq!((imported.title.as_str(), number), ("Login is slow", Some(1)), "linked to where it is");
        assert_eq!(imported.state, "todo", "open: the first unstarted state");
        assert_eq!(imported.assignee.as_deref(), Some("m-cy"), "a mapped login");
        assert_eq!(both.labels.lock().unwrap()[0].name, "bug", "made in Bento");
        assert_eq!(both.bento.lock().unwrap().len(), 2, "the closed issue is not imported");
        assert!(both.bento_comments.lock().unwrap()[0].body.contains("Opened by **ann** on Forgejo"));

        let exported = both.forge.lock().unwrap().iter().find(|i| i.title == "Tax table").cloned().unwrap();
        assert_eq!(both.bento.lock().unwrap()[0].1, Some(exported.number));
        assert!(both.forge_comments.lock().unwrap()[0].1.body.contains("ENG-9"));

        let before = (both.bento.lock().unwrap().len(), both.forge.lock().unwrap().len());
        sync.reconcile().await;
        assert_eq!((both.bento.lock().unwrap().len(), both.forge.lock().unwrap().len()), before, "nothing twice");
        assert_eq!(both.bento_comments.lock().unwrap().len(), 1);
        assert_eq!(both.forge_comments.lock().unwrap().len(), 1, "what it wrote is not mirrored back");
    }

    #[tokio::test]
    async fn an_event_moves_only_its_fields_and_the_pass_lets_the_last_writer_win() {
        let both = Both::default();
        both.forge.lock().unwrap().push(forge_issue(1, "Forge title", true, "2026-12-25T10:00:00Z"));
        both.bento.lock().unwrap().push((issue("eng-1", "Bento title", "done", "2026-12-25T11:00:00Z"), Some(1)));
        let sync = both.sync(Vec::new());

        sync.forge_changed(1, &[Field::State]).await.unwrap();
        assert_eq!(both.issue("eng-1").state, "todo", "reopened: the forge says open");
        assert_eq!(both.issue("eng-1").title, "Bento title", "the title was not in the event");

        sync.bento_changed("eng-1", &[Field::Title]).await.unwrap();
        assert_eq!(both.forge_issue(1).title, "Bento title");

        both.forge.lock().unwrap()[0].body = "Newer on the forge".into();
        both.forge.lock().unwrap()[0].updated_at = "2026-12-25T13:00:00+01:00".into();
        sync.reconcile().await;
        assert_eq!(both.issue("eng-1").description.as_deref(), Some("Newer on the forge"), "12:00 UTC is after 11:00");
    }

    /// Someone changes the body on the forge, then someone else the title in Bento.
    fn change_both(both: &Both) {
        let mut forge = both.forge.lock().unwrap();
        (forge[0].body, forge[0].updated_at) = ("Through the bank API.".into(), "2026-12-25T12:00:00Z".into());
        let mut bento = both.bento.lock().unwrap();
        (bento[0].0.title, bento[0].0.updated_at) = ("Refund flow, v3".into(), "2026-12-25T12:00:00.4Z".into());
    }

    fn assert_both_kept(both: &Both) {
        let (bento, forge) = (both.issue("eng-1"), both.forge_issue(1));
        assert_eq!((bento.title.as_str(), forge.title.as_str()), ("Refund flow, v3", "Refund flow, v3"));
        assert_eq!(bento.description.as_deref(), Some("Through the bank API."));
        assert_eq!(forge.body, "Through the bank API.");
    }

    #[tokio::test]
    async fn a_pass_before_the_webhooks_keeps_a_field_changed_on_each_side() {
        let both = Both::default();
        both.forge.lock().unwrap().push(forge_issue(1, "Refund flow", true, "2026-12-25T10:00:00Z"));
        both.bento.lock().unwrap().push((issue("eng-1", "Refund flow", "todo", "2026-12-25T10:00:00Z"), Some(1)));
        let sync = both.sync(Vec::new());
        sync.reconcile().await;
        change_both(&both);
        sync.reconcile().await;
        assert_both_kept(&both);
    }

    #[sqlx::test(migrations = false)]
    async fn after_a_restart_too_a_field_changed_on_each_side_is_kept(
        _: sqlx::postgres::PgPoolOptions,
        options: sqlx::postgres::PgConnectOptions,
    ) {
        let marks = Arc::new(Marks::connect(options, "git").await.unwrap());
        let both = Both::default();
        both.forge.lock().unwrap().push(forge_issue(1, "Refund flow", true, "2026-12-25T10:00:00Z"));
        both.sync(Vec::new()).keeping(marks.clone()).reconcile().await;
        change_both(&both);
        both.sync(Vec::new()).keeping(marks).reconcile().await;
        assert_both_kept(&both);
    }

    #[tokio::test]
    async fn a_late_webhook_does_not_undo_a_change_made_since_on_the_other_side() {
        let both = Both::default();
        both.forge.lock().unwrap().push(forge_issue(1, "One", true, "2026-12-25T10:00:00Z"));
        both.bento.lock().unwrap().push((issue("eng-1", "One", "todo", "2026-12-25T10:00:00Z"), Some(1)));
        let sync = both.sync(Vec::new());
        both.forge.lock().unwrap()[0].title = "Two".into();
        both.forge.lock().unwrap()[0].updated_at = "2026-12-25T11:00:00Z".into();
        sync.reconcile().await;
        assert_eq!(both.issue("eng-1").title, "Two", "the pass came before its webhook");
        both.bento.lock().unwrap()[0].0.title = "Three".into();
        sync.forge_changed(1, &[Field::Title]).await.unwrap();
        assert_eq!((both.issue("eng-1").title, both.forge_issue(1).title), ("Three".into(), "Three".into()));
    }

    #[tokio::test]
    async fn a_reference_written_on_an_issue_out_of_the_project_reaches_nothing() {
        let both = Both::default();
        both.forge.lock().unwrap().push(forge_issue(1, "Secret", true, "2026-12-25T10:00:00Z"));
        let outside = Issue { project: None, ..issue("ops-1", "Mine now", "done", "2026-12-25T11:00:00Z") };
        both.bento.lock().unwrap().push((outside.clone(), Some(1)));
        let url = "https://git.example.org/acme/r/issues/1#issuecomment-9";
        let theirs = ForgeComment { id: 9, url: url.into(), author: "ann".into(), body: "Secret too".into() };
        both.forge_comments.lock().unwrap().push((1, theirs));
        both.bento_comments.lock().unwrap().push(comment("k1", "ops-1", "m-cy", "Hello"));
        let (sync, before) = (both.sync(Vec::new()), both.forge_issue(1));
        sync.bento_changed("ops-1", &Field::ALL).await.unwrap();
        sync.forge_changed(1, &Field::ALL).await.unwrap();
        // The fake lists every issue as the project's, which Bento does not: only the forge's half is read here.
        both.failing_reads.lock().unwrap().push("ops-1".into());
        sync.reconcile().await;
        assert_eq!((both.forge_issue(1), both.issue("ops-1")), (before, outside));
        assert_eq!((both.forge_comments.lock().unwrap().len(), both.bento_comments.lock().unwrap().len()), (1, 1));
    }

    #[tokio::test]
    async fn an_issue_that_failed_is_tried_again_at_the_next_pass() {
        let both = Both::default();
        both.bento.lock().unwrap().push((issue("eng-1", "Refund flow", "todo", "2026-12-25T10:00:00Z"), None));
        let sync = both.sync(Vec::new());
        sync.reconcile().await;

        let exported = |both: &Both| both.forge.lock().unwrap().iter().any(|i| i.title == "Invoice rounding");
        both.bento.lock().unwrap().push((issue("eng-2", "Invoice rounding", "todo", "2026-12-25T12:00:00Z"), None));
        both.failing_reads.lock().unwrap().push("eng-2".into());
        sync.reconcile().await;
        assert!(!exported(&both), "its read failed");
        sync.reconcile().await;
        assert!(exported(&both), "not left behind by the mark of the pass that failed");
    }

    #[tokio::test]
    async fn the_pass_compares_whole_issues_not_the_list_without_descriptions() {
        let both = Both::default();
        // Closed on both sides: the first pass lists the forge's open issues only, so this one comes from Bento's list.
        both.forge.lock().unwrap().push(forge_issue(1, "T", false, "2026-12-25T10:00:00Z"));
        both.bento.lock().unwrap().push((issue("eng-1", "T", "done", "2026-12-25T11:00:00Z"), Some(1)));
        let fresh = issue("eng-2", "New", "todo", "2026-12-25T11:00:00Z");
        both.bento.lock().unwrap().push((fresh, None));
        both.sync(Vec::new()).reconcile().await;
        assert_eq!(both.forge_issue(1).body, "Body", "Bento was written last, and has the same description");
        let exported = both.forge.lock().unwrap().iter().find(|i| i.title == "New").cloned().unwrap();
        assert_eq!(exported.body, "Body", "exported with its description");
    }

    #[tokio::test]
    async fn comments_are_mirrored_once_with_who_wrote_them() {
        let both = Both::default();
        both.forge.lock().unwrap().push(forge_issue(1, "T", true, "2026-12-25T10:00:00Z"));
        both.bento.lock().unwrap().push((issue("eng-1", "T", "todo", "2026-12-25T10:00:00Z"), Some(1)));
        let url = "https://git.example.org/acme/r/issues/1#issuecomment-9";
        let theirs = ForgeComment { id: 9, url: url.into(), author: "ann".into(), body: "From the forge".into() };
        both.forge_comments.lock().unwrap().push((1, theirs));
        both.bento_comments.lock().unwrap().push(comment("k1", "eng-1", "m-cy", "From Bento"));
        let sync = both.sync(Vec::new());
        sync.forge_changed(1, &[]).await.unwrap();
        sync.bento_changed("eng-1", &[]).await.unwrap();

        let bento = both.bento_comments.lock().unwrap().clone();
        assert_eq!(bento.len(), 2);
        assert!(
            bento[1].body.starts_with("From the forge") && bento[1].body.contains(url) && bento[1].body.contains("ann")
        );
        let forge = both.forge_comments.lock().unwrap().clone();
        assert_eq!(forge.len(), 2);
        assert!(
            forge[1].1.body.contains("**Cy** in Bento. Edit it there") && forge[1].1.body.contains("<!-- bento:k1 -->")
        );
    }

    #[tokio::test]
    async fn edited_and_deleted_comments_rewrite_and_delete_their_mirror() {
        let both = Both::default();
        both.forge.lock().unwrap().push(forge_issue(1, "T", true, "2026-12-25T10:00:00Z"));
        both.bento.lock().unwrap().push((issue("eng-1", "T", "todo", "2026-12-25T10:00:00Z"), Some(1)));
        let url = |id: i64| format!("https://git.example.org/acme/r/issues/1#issuecomment-{id}");
        let theirs = |id: i64, body: &str| ForgeComment { id, url: url(id), author: "ann".into(), body: body.into() };
        both.forge_comments.lock().unwrap().extend([(1, theirs(9, "Nine")), (1, theirs(90, "Ninety"))]);
        both.bento_comments.lock().unwrap().push(comment("k1", "eng-1", "m-cy", "Kept"));
        both.bento_comments.lock().unwrap().push(comment("k2", "eng-1", "m-cy", "Gone soon"));
        let sync = both.sync(Vec::new());
        sync.forge_changed(1, &[]).await.unwrap();
        assert_eq!(both.bento_comments.lock().unwrap().len(), 4, "#9 and #90 are told apart");
        assert_eq!(both.forge_comments.lock().unwrap().len(), 4);

        both.forge_comments.lock().unwrap().retain(|(_, c)| c.id != 90);
        both.forge_comments
            .lock()
            .unwrap()
            .iter_mut()
            .filter(|(_, c)| c.id == 9)
            .for_each(|(_, c)| c.body = "Nine!".into());
        {
            let mut bento = both.bento_comments.lock().unwrap();
            bento.retain(|c| c.id != "k2");
            bento.iter_mut().filter(|c| c.id == "k1").for_each(|c| c.body = "Kept, edited".into());
        }
        sync.forge_changed(1, &[]).await.unwrap();

        let bento: Vec<String> = both.bento_comments.lock().unwrap().iter().map(|c| c.body.clone()).collect();
        assert_eq!(bento.len(), 2, "{bento:?}");
        assert!(bento[1].starts_with("Nine!\n\n— **ann**") && bento[1].ends_with(&url(9)));
        let forge: Vec<String> = both.forge_comments.lock().unwrap().iter().map(|(_, c)| c.body.clone()).collect();
        assert_eq!(forge.len(), 2, "{forge:?}");
        assert!(forge[1].starts_with("Kept, edited\n\n— **Cy** in Bento"));

        let (bento, forge) = (both.bento_comments.lock().unwrap().clone(), both.forge_comments.lock().unwrap().clone());
        sync.forge_changed(1, &[]).await.unwrap();
        assert_eq!((&bento, &forge), (&*both.bento_comments.lock().unwrap(), &*both.forge_comments.lock().unwrap()));
    }

    #[test]
    fn mirrors_say_what_they_mirror() {
        assert_eq!(from_forge("Hi\n\n— **ann** on GitHub: https://h/o/r/issues/1#issuecomment-42"), Some(42));
        assert_eq!(from_forge("Hi\n\n— **ann** on GitLab: https://h/o/r/-/issues/1#note_7\n"), Some(7));
        assert_eq!(from_forge("Opened by **ann** on GitHub: https://h/o/r/issues/1"), None);
        assert_eq!(from_forge("— **ann** wrote: see https://h/x#a-1"), None, "not the last line of a mirror");
        assert_eq!(from_bento("Hi\n\n— **Cy** in Bento\n\n<!-- bento:k1 -->\r\n"), Some("k1"));
        assert_eq!(from_bento("Opened in Bento as ENG-1."), None);
    }

    #[test]
    fn a_bento_event_names_the_fields_it_changed() {
        let changed =
            serde_json::json!({ "before": { "title": "a", "labels": [] }, "after": { "title": "b", "labels": ["x"] } });
        assert_eq!(bento_fields("issue.updated", &changed), [Field::Title, Field::Labels]);
        let moved = serde_json::json!({ "before": { "project": null }, "after": { "project": "p" } });
        assert_eq!(bento_fields("issue.updated", &moved), Field::ALL);
        assert!(bento_fields("issue.updated", &serde_json::json!({ "before": { "cycle": 1 } })).is_empty());
        assert!(bento_fields("issue.trashed", &serde_json::Value::Null).is_empty());
    }
}
