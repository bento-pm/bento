//! Brings [`Item`]s into one team: an issue is found again by where it comes from (its external reference), so a
//! second run updates what the first made. What the source does not say (an estimate, an assignee no member matches)
//! is left as it is in Bento, and labels are only added.

use bento_sdk::types::{
    Comment, ExternalRef, Issue, IssueChange, Label, LinkKind, LinkUpsert, Member, NewComment, NewIssue, NewLabel,
    StateRole, WorkflowState,
};

use crate::source::{Item, category};

/// What importing needs of Bento, in one team.
pub trait Bento {
    async fn states(&self) -> Result<Vec<WorkflowState>, bento_sdk::Error>;
    /// The labels the team may use: the workspace's and its own.
    async fn labels(&self) -> Result<Vec<Label>, bento_sdk::Error>;
    /// The members of the team, with their email.
    async fn people(&self) -> Result<Vec<Member>, bento_sdk::Error>;
    async fn find(&self, from: &ExternalRef) -> Result<Option<Issue>, bento_sdk::Error>;
    async fn create(&self, issue: &NewIssue) -> Result<Issue, bento_sdk::Error>;
    async fn set_ref(&self, issue: &str, from: &ExternalRef) -> Result<(), bento_sdk::Error>;
    async fn change(&self, issue: &str, change: &IssueChange) -> Result<(), bento_sdk::Error>;
    async fn link(&self, issue: &str, link: &LinkUpsert) -> Result<(), bento_sdk::Error>;
    async fn comments(&self, issue: &str) -> Result<Vec<Comment>, bento_sdk::Error>;
    async fn comment(&self, issue: &str, body: &str) -> Result<(), bento_sdk::Error>;
    /// A label of the team.
    async fn create_label(&self, name: &str) -> Result<Label, bento_sdk::Error>;
}

/// The SDK, in the workspace of its key and one of its teams.
pub struct Sdk {
    pub client: bento_sdk::Client,
    pub workspace: String,
    pub team: String,
}

impl Bento for Sdk {
    async fn states(&self) -> Result<Vec<WorkflowState>, bento_sdk::Error> {
        self.client.read_states(&self.workspace, &self.team).await
    }

    async fn labels(&self) -> Result<Vec<Label>, bento_sdk::Error> {
        let labels = self.client.read_labels(&self.workspace).await?.labels;
        Ok(labels.into_iter().filter(|l| l.team.as_ref().is_none_or(|team| *team == self.team)).collect())
    }

    async fn people(&self) -> Result<Vec<Member>, bento_sdk::Error> {
        let team = self.client.read_people(&self.workspace, &self.team).await?;
        let members = self.client.read_members(&self.workspace).await?;
        Ok(members.into_iter().filter(|m| team.iter().any(|p| p.id == m.id && p.joined)).collect())
    }

    async fn find(&self, from: &ExternalRef) -> Result<Option<Issue>, bento_sdk::Error> {
        let number = i64::try_from(from.number).unwrap_or(i64::MAX);
        match self.client.find_external_ref(&self.workspace, from.provider, &from.repository, number).await {
            Ok(issue) => Ok(Some(issue)),
            Err(bento_sdk::Error::Api { status, .. }) if status.as_u16() == 404 => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn create(&self, issue: &NewIssue) -> Result<Issue, bento_sdk::Error> {
        self.client.create_issue(&self.workspace, &self.team, issue).await
    }

    async fn set_ref(&self, issue: &str, from: &ExternalRef) -> Result<(), bento_sdk::Error> {
        self.client.set_external_ref(&self.workspace, issue, from).await.map(drop)
    }

    async fn change(&self, issue: &str, change: &IssueChange) -> Result<(), bento_sdk::Error> {
        self.client.change_issue(&self.workspace, issue, change).await.map(drop)
    }

    async fn link(&self, issue: &str, link: &LinkUpsert) -> Result<(), bento_sdk::Error> {
        self.client.upsert_external_link(&self.workspace, issue, link).await.map(drop)
    }

    async fn comments(&self, issue: &str) -> Result<Vec<Comment>, bento_sdk::Error> {
        self.client.read_comments(&self.workspace, issue).await
    }

    async fn comment(&self, issue: &str, body: &str) -> Result<(), bento_sdk::Error> {
        let comment = NewComment { body: body.to_owned(), parent: None };
        self.client.create_comment(&self.workspace, issue, &comment).await.map(drop)
    }

    async fn create_label(&self, name: &str) -> Result<Label, bento_sdk::Error> {
        let label =
            NewLabel { name: name.to_owned(), color: "#8b8b8b".into(), team: Some(self.team.clone()), group: None };
        self.client.create_label(&self.workspace, &label).await
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{at}: {error}")]
pub struct ImportError {
    /// The item, such as `jira:OPS-7`.
    at: String,
    error: bento_sdk::Error,
}

/// What a run did, or would do.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub created: usize,
    pub updated: usize,
    pub unchanged: usize,
    /// In the trash in Bento: left there.
    pub trashed: usize,
    pub comments: usize,
    pub labels: usize,
}

/// Where an item comes from, as people write it.
pub fn named(from: &ExternalRef) -> String {
    match from.repository.split_once(':') {
        Some(_) => format!("{}-{}", from.repository, from.number),
        None if from.repository.contains('/') => format!("{}#{}", from.repository, from.number),
        None => format!("{}:{}", from.repository, from.number),
    }
}

/// Prints what it does, or with `apply` false what it would do, and does nothing.
pub async fn run(bento: &impl Bento, items: &[Item], apply: bool) -> Result<Summary, ImportError> {
    let fail = |at: &str| {
        let at = at.to_owned();
        move |error| ImportError { at, error }
    };
    let states = bento.states().await.map_err(fail("the team's states"))?;
    let mut labels = bento.labels().await.map_err(fail("the labels"))?;
    let people = bento.people().await.map_err(fail("the team's members"))?;
    let mut done = Summary::default();
    for item in items {
        let at = named(&item.from);
        let mut ids = Vec::new();
        for name in &item.labels {
            let id = match labels.iter().find(|l| l.name.eq_ignore_ascii_case(name)) {
                Some(label) => label.id.clone(),
                None => {
                    println!("label   {name}");
                    done.labels = done.labels.saturating_add(1);
                    let label = if apply {
                        bento.create_label(name).await.map_err(fail(&at))?
                    } else {
                        Label { id: String::new(), team: None, group: None, name: name.clone(), color: String::new() }
                    };
                    labels.push(label.clone());
                    label.id
                }
            };
            ids.push(id);
        }
        let state = state_of(&states, item);
        let assignee = item.assignee.as_deref().and_then(|who| member(&people, who));
        let issue = bento.find(&item.from).await.map_err(fail(&at))?;
        let (issue, comments) = match issue {
            Some(issue) if issue.trashed_at.is_some() => {
                println!("trashed {} ← {at}", issue.identifier);
                done.trashed = done.trashed.saturating_add(1);
                continue;
            }
            Some(issue) => {
                let change = change(&issue, item, state, assignee, &ids);
                let fields = changed(&change);
                if fields.is_empty() {
                    done.unchanged = done.unchanged.saturating_add(1);
                } else {
                    println!("update  {} ({}) ← {at}", issue.identifier, fields.join(", "));
                    done.updated = done.updated.saturating_add(1);
                    if apply {
                        bento.change(&issue.id, &change).await.map_err(fail(&at))?;
                    }
                }
                let comments = bento.comments(&issue.id).await.map_err(fail(&at))?;
                (Some(issue), comments)
            }
            None => {
                println!("create  {} ← {at}", item.title);
                done.created = done.created.saturating_add(1);
                let new = NewIssue {
                    title: item.title.clone(),
                    description: item.description.clone(),
                    state: state.map(str::to_owned),
                    priority: item.priority,
                    estimate: item.estimate,
                    due_date: item.due_date.clone(),
                    assignee: assignee.map(str::to_owned),
                    labels: ids,
                    criteria: item.criteria.clone(),
                    ..NewIssue::default()
                };
                let made = if apply {
                    let made = bento.create(&new).await.map_err(fail(&at))?;
                    bento.set_ref(&made.id, &item.from).await.map_err(fail(&at))?;
                    Some(made)
                } else {
                    None
                };
                (made, Vec::new())
            }
        };
        let missing: Vec<&String> = item
            .comments
            .iter()
            .filter(|body| !comments.iter().any(|c| c.deleted_at.is_none() && same(&c.body, body)))
            .collect();
        if !missing.is_empty() {
            println!("comment {} × {} ← {at}", issue.as_ref().map_or("new", |i| i.identifier.as_str()), missing.len());
            done.comments = done.comments.saturating_add(missing.len());
        }
        let Some(issue) = issue.filter(|_| apply) else { continue };
        for body in missing {
            bento.comment(&issue.id, body).await.map_err(fail(&at))?;
        }
        if let Some(url) = &item.url {
            let link = LinkUpsert {
                url: url.clone(),
                kind: LinkKind::Issue,
                provider: None,
                title: Some(item.title.clone()),
                state: None,
                head: None,
                ci_status: bento_sdk::types::CiStatus::default(),
                ci_url: None,
                session: None,
                attachment: None,
                commits: Vec::new(),
                commits_partial: false,
                mergeable: None,
                undone: None,
                closes: None,
            };
            bento.link(&issue.id, &link).await.map_err(fail(&at))?;
        }
    }
    Ok(done)
}

/// The team's state of the same name, or else its first of the same kind, the one of what is done before the others.
fn state_of<'a>(states: &'a [WorkflowState], item: &Item) -> Option<&'a str> {
    let named = item.state.as_deref().and_then(|name| states.iter().find(|s| s.name.eq_ignore_ascii_case(name)));
    let kind = item.category.or_else(|| item.state.as_deref().and_then(category));
    let alike = || states.iter().filter(|s| Some(s.category) == kind).min_by_key(|s| s.role != Some(StateRole::Done));
    named.or_else(alike).map(|s| s.id.as_str())
}

/// By email, or by name when only one member has it.
fn member<'a>(people: &'a [Member], who: &str) -> Option<&'a str> {
    if who.contains('@') {
        return people.iter().find(|m| m.email.eq_ignore_ascii_case(who)).map(|m| m.id.as_str());
    }
    let mut named = people.iter().filter(|m| m.name.eq_ignore_ascii_case(who));
    match (named.next(), named.next()) {
        (Some(m), None) => Some(m.id.as_str()),
        _ => None,
    }
}

/// What the source says that differs from the issue.
fn change(issue: &Issue, item: &Item, state: Option<&str>, assignee: Option<&str>, labels: &[String]) -> IssueChange {
    let mut change = IssueChange::default();
    if issue.title != item.title {
        change.title = Some(item.title.clone());
    }
    if let Some(state) = state.filter(|state| *state != issue.state) {
        change.state = Some(state.to_owned());
    }
    if item.priority != bento_sdk::types::Priority::None && item.priority != issue.priority {
        change.priority = Some(item.priority);
    }
    if item.estimate.is_some() && item.estimate != issue.estimate {
        change.estimate = Some(item.estimate);
    }
    if item.due_date.is_some() && item.due_date != issue.due_date {
        change.due_date = Some(item.due_date.clone());
    }
    if let Some(assignee) = assignee.filter(|a| issue.assignee.as_deref() != Some(a)) {
        change.assignee = Some(Some(assignee.to_owned()));
    }
    let added: Vec<&String> = labels.iter().filter(|l| !issue.labels.contains(l)).collect();
    if !added.is_empty() {
        change.labels = Some(issue.labels.iter().chain(added).cloned().collect());
    }
    if !item.description.is_empty() && !same(issue.description.as_deref().unwrap_or_default(), &item.description) {
        change.description = Some(item.description.clone());
        change.description_version = Some(issue.description_version.unwrap_or_default());
    }
    change
}

fn changed(change: &IssueChange) -> Vec<&'static str> {
    let fields = [
        ("title", change.title.is_some()),
        ("state", change.state.is_some()),
        ("priority", change.priority.is_some()),
        ("estimate", change.estimate.is_some()),
        ("due date", change.due_date.is_some()),
        ("assignee", change.assignee.is_some()),
        ("labels", change.labels.is_some()),
        ("description", change.description.is_some()),
    ];
    fields.into_iter().filter(|(_, is)| *is).map(|(name, _)| name).collect()
}

/// Line ends and trailing space aside.
fn same(a: &str, b: &str) -> bool {
    a.replace("\r\n", "\n").trim_end() == b.replace("\r\n", "\n").trim_end()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use bento_sdk::types::{LinkProvider, Priority, Role, StateCategory};

    use super::*;

    /// A team in memory.
    #[derive(Default)]
    struct Team {
        issues: Mutex<Vec<(Issue, Option<ExternalRef>)>>,
        comments: Mutex<Vec<Comment>>,
        links: Mutex<Vec<(String, String)>>,
        labels: Mutex<Vec<Label>>,
    }

    fn state(id: &str, name: &str, category: StateCategory) -> WorkflowState {
        WorkflowState { id: id.into(), name: name.into(), category, color: String::new(), role: None }
    }

    impl Bento for Team {
        async fn states(&self) -> Result<Vec<WorkflowState>, bento_sdk::Error> {
            Ok(vec![
                state("s-backlog", "Backlog", StateCategory::Backlog),
                state("s-todo", "Todo", StateCategory::Unstarted),
                state("s-doing", "In Progress", StateCategory::Started),
                state("s-done", "Done", StateCategory::Completed),
            ])
        }
        async fn labels(&self) -> Result<Vec<Label>, bento_sdk::Error> {
            Ok(self.labels.lock().unwrap().clone())
        }
        async fn people(&self) -> Result<Vec<Member>, bento_sdk::Error> {
            let ann = Member {
                id: "m-ann".into(),
                user: "u-ann".into(),
                name: "Ann Lee".into(),
                email: "ann@example.com".into(),
                avatar: None,
                role: Role::Member,
                create_agents: false,
                joined_at: String::new(),
            };
            Ok(vec![ann])
        }
        async fn find(&self, from: &ExternalRef) -> Result<Option<Issue>, bento_sdk::Error> {
            let issues = self.issues.lock().unwrap();
            Ok(issues.iter().find(|(_, r)| r.as_ref() == Some(from)).map(|(i, _)| i.clone()))
        }
        async fn create(&self, new: &NewIssue) -> Result<Issue, bento_sdk::Error> {
            let mut issues = self.issues.lock().unwrap();
            let n = issues.len().saturating_add(1);
            let issue: Issue = serde_json::from_value(serde_json::json!({
                "id": format!("i{n}"), "identifier": format!("ENG-{n}"), "team": "eng", "title": new.title,
                "description": new.description, "description_version": 1, "state": new.state.clone().unwrap_or("s-backlog".into()),
                "priority": new.priority, "estimate": new.estimate, "due_date": new.due_date, "creator": null,
                "assignee": new.assignee, "created_at": "", "updated_at": "", "started_at": null,
                "completed_at": null, "canceled_at": null, "trashed_at": null, "labels": new.labels, "parent": null,
                "project": null, "milestone": null, "cycle": null, "recurring_task": null,
            }))
            .unwrap();
            issues.push((issue.clone(), None));
            Ok(issue)
        }
        async fn set_ref(&self, issue: &str, from: &ExternalRef) -> Result<(), bento_sdk::Error> {
            let mut issues = self.issues.lock().unwrap();
            issues.iter_mut().find(|(i, _)| i.id == issue).unwrap().1 = Some(from.clone());
            Ok(())
        }
        async fn change(&self, issue: &str, change: &IssueChange) -> Result<(), bento_sdk::Error> {
            let mut issues = self.issues.lock().unwrap();
            let (issue, _) = issues.iter_mut().find(|(i, _)| i.id == issue).unwrap();
            if let Some(title) = &change.title {
                issue.title = title.clone();
            }
            if let Some(state) = &change.state {
                issue.state = state.clone();
            }
            if let Some(labels) = &change.labels {
                issue.labels = labels.clone();
            }
            if let Some(description) = &change.description {
                issue.description = Some(description.clone());
            }
            Ok(())
        }
        async fn link(&self, issue: &str, link: &LinkUpsert) -> Result<(), bento_sdk::Error> {
            let mut links = self.links.lock().unwrap();
            if !links.iter().any(|(i, url)| i == issue && *url == link.url) {
                links.push((issue.into(), link.url.clone()));
            }
            Ok(())
        }
        async fn comments(&self, issue: &str) -> Result<Vec<Comment>, bento_sdk::Error> {
            Ok(self.comments.lock().unwrap().iter().filter(|c| c.issue == issue).cloned().collect())
        }
        async fn comment(&self, issue: &str, body: &str) -> Result<(), bento_sdk::Error> {
            self.comments.lock().unwrap().push(Comment {
                id: String::new(),
                issue: issue.into(),
                parent: None,
                author: "m-import".into(),
                body: body.into(),
                created_at: String::new(),
                edited_at: None,
                deleted_at: None,
            });
            Ok(())
        }
        async fn create_label(&self, name: &str) -> Result<Label, bento_sdk::Error> {
            let label = Label {
                id: format!("l-{name}"),
                team: Some("eng".into()),
                group: None,
                name: name.into(),
                color: String::new(),
            };
            self.labels.lock().unwrap().push(label.clone());
            Ok(label)
        }
    }

    fn item() -> Item {
        Item {
            from: ExternalRef { provider: LinkProvider::Other, repository: "jira:OPS".into(), number: 7 },
            url: Some("https://acme.atlassian.net/browse/OPS-7".into()),
            title: "The database is full".into(),
            description: "The disk is at 100%.".into(),
            state: Some("Closed".into()),
            category: Some(StateCategory::Completed),
            priority: Priority::Urgent,
            labels: vec!["infra".into()],
            estimate: Some(5),
            due_date: Some("2026-12-31".into()),
            assignee: Some("ANN@example.com".into()),
            criteria: Vec::new(),
            comments: vec!["Done\n\n— on Jira".into()],
        }
    }

    #[tokio::test]
    async fn a_dry_run_writes_nothing() {
        let team = Team::default();
        let done = run(&team, &[item()], false).await.unwrap();
        assert_eq!(done, Summary { created: 1, comments: 1, labels: 1, ..Summary::default() });
        assert!(team.issues.lock().unwrap().is_empty());
        assert!(team.labels.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_second_run_updates_and_duplicates_nothing() {
        let team = Team::default();
        let first = run(&team, &[item()], true).await.unwrap();
        assert_eq!(first, Summary { created: 1, comments: 1, labels: 1, ..Summary::default() });
        {
            let issues = team.issues.lock().unwrap();
            let (issue, from) = &issues[0];
            assert_eq!(from.as_ref(), Some(&item().from));
            assert_eq!(issue.state, "s-done", "Closed is none of the team's: its first completed state");
            assert_eq!(issue.assignee.as_deref(), Some("m-ann"), "by email, whatever its case");
            assert_eq!(issue.labels, ["l-infra"]);
            assert_eq!(issue.priority, Priority::Urgent);
        }
        assert_eq!(team.links.lock().unwrap().len(), 1);

        let again = run(&team, &[item()], true).await.unwrap();
        assert_eq!(again, Summary { unchanged: 1, ..Summary::default() });

        let mut edited = item();
        edited.title = "The database is full again".into();
        edited.state = Some("In Progress".into());
        edited.labels.push("db".into());
        edited.comments.push("Again\n\n— on Jira".into());
        let third = run(&team, &[edited], true).await.unwrap();
        assert_eq!(third, Summary { updated: 1, comments: 1, labels: 1, ..Summary::default() });
        let issues = team.issues.lock().unwrap();
        assert_eq!(issues.len(), 1, "one issue, still");
        assert_eq!(issues[0].0.title, "The database is full again");
        assert_eq!(issues[0].0.state, "s-doing", "a state of the same name");
        assert_eq!(issues[0].0.labels, ["l-infra", "l-db"]);
        assert_eq!(team.comments.lock().unwrap().len(), 2);
        assert_eq!(team.links.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_name_names_a_member_only_when_one_has_it() {
        let person = |id: &str, name: &str| Member {
            id: id.into(),
            user: String::new(),
            name: name.into(),
            email: format!("{id}@example.com"),
            avatar: None,
            role: Role::Member,
            create_agents: false,
            joined_at: String::new(),
        };
        let people = [person("a", "Ann"), person("b", "Bob"), person("c", "bob")];
        assert_eq!(member(&people, "ann"), Some("a"));
        assert_eq!(member(&people, "Bob"), None, "two Bobs");
        assert_eq!(member(&people, "c@example.com"), Some("c"));
        assert_eq!(member(&people, "z@example.com"), None);
    }

    #[test]
    fn items_are_named_as_their_source_writes_them() {
        let at = |repository: &str| {
            named(&ExternalRef { provider: LinkProvider::Other, repository: repository.into(), number: 3 })
        };
        assert_eq!(at("jira:OPS"), "jira:OPS-3");
        assert_eq!(at("acme/web"), "acme/web#3");
        assert_eq!(at("csv"), "csv:3");
    }
}
