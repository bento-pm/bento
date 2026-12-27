//! What a source holds, as [`Item`]s: a CSV file whose columns are named, the CSV exports of Linear and Jira (columns
//! named for you), or the issues of a GitHub repository.

use bento_sdk::types::{ExternalRef, LinkProvider, Priority, StateCategory};
use chrono::NaiveDate;
use serde::Deserialize;

/// An issue as its source tells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Where it comes from: a second run finds the issue it made by it.
    pub from: ExternalRef,
    pub url: Option<String>,
    pub title: String,
    pub description: String,
    /// The name of its state in the source.
    pub state: Option<String>,
    /// The kind of state, when the source says it.
    pub category: Option<StateCategory>,
    pub priority: Priority,
    pub labels: Vec<String>,
    pub estimate: Option<u8>,
    /// Such as `2026-12-31`.
    pub due_date: Option<String>,
    /// An email, or a name.
    pub assignee: Option<String>,
    /// What must be true for it to be done. Only a Bento export has them.
    pub criteria: Vec<String>,
    /// Each as it is written in Bento: the text, then who wrote it where.
    pub comments: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("CSV: {0}")]
    Csv(#[from] csv::Error),
    #[error("the file has no column for {0}")]
    Column(&'static str),
    #[error("line {line}: {message}")]
    Row { line: u64, message: String },
    #[error("GitHub: {0}")]
    Github(#[from] reqwest::Error),
    #[error("the archive: {0}")]
    Archive(String),
}

/// The fields a CSV column can be mapped to.
pub const FIELDS: [&str; 12] = [
    "id",
    "title",
    "description",
    "state",
    "category",
    "priority",
    "labels",
    "estimate",
    "due_date",
    "assignee",
    "url",
    "comments",
];

/// A CSV file, and which of its columns hold what.
#[derive(Debug)]
pub struct Csv {
    /// Such as `jira`: where its rows come from, in their external reference.
    pub source: &'static str,
    /// As people call it, under the comments it copies.
    pub name: &'static str,
    /// (field, header) pairs. A field with several columns takes the first one filled; labels and comments take
    /// them all, as Jira repeats its `Labels` and `Comment` columns.
    pub columns: Vec<(String, String)>,
    /// Such as `https://acme.atlassian.net/browse/{id}`, for sources whose file has no address.
    pub url: Option<String>,
}

fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(field, header)| ((*field).to_owned(), (*header).to_owned())).collect()
}

impl Csv {
    /// Linear's export (Settings → Import / Export → Export CSV).
    pub fn linear(url: Option<String>) -> Self {
        let columns = pairs(&[
            ("id", "ID"),
            ("title", "Title"),
            ("description", "Description"),
            ("state", "Status"),
            ("priority", "Priority"),
            ("labels", "Labels"),
            ("estimate", "Estimate"),
            ("due_date", "Due Date"),
            ("assignee", "Assignee"),
        ]);
        Self { source: "linear", name: "Linear", columns, url }
    }

    /// Jira's export of a search (Export → CSV, all fields).
    pub fn jira(url: Option<String>) -> Self {
        let columns = pairs(&[
            ("id", "Issue key"),
            ("title", "Summary"),
            ("description", "Description"),
            ("state", "Status"),
            ("category", "Status Category"),
            ("priority", "Priority"),
            ("labels", "Labels"),
            ("estimate", "Custom field (Story Points)"),
            ("estimate", "Custom field (Story point estimate)"),
            ("due_date", "Due date"),
            ("assignee", "Assignee"),
            ("comments", "Comment"),
        ]);
        Self { source: "jira", name: "Jira", columns, url }
    }

    /// Any CSV: `columns` says which header holds each field; `id` and `title` are needed.
    pub fn generic(columns: Vec<(String, String)>, url: Option<String>) -> Result<Self, String> {
        if let Some((field, _)) = columns.iter().find(|(field, _)| !FIELDS.contains(&field.as_str())) {
            return Err(format!("no field {field:?}: one of {}", FIELDS.join(", ")));
        }
        for needed in ["id", "title"] {
            if !columns.iter().any(|(field, _)| field == needed) {
                return Err(format!("name the column of {needed}: --column {needed}=<header>"));
            }
        }
        Ok(Self { source: "csv", name: "CSV", columns, url })
    }

    pub fn read(&self, data: impl std::io::Read) -> Result<Vec<Item>, SourceError> {
        let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(data);
        let headers: Vec<String> = reader.headers()?.iter().map(|h| h.trim().to_lowercase()).collect();
        let at = |field: &str| -> Vec<usize> {
            let named = |header: &String| self.columns.iter().any(|(f, h)| f == field && h.to_lowercase() == *header);
            headers.iter().enumerate().filter(|(_, header)| named(header)).map(|(i, _)| i).collect()
        };
        let columns: Vec<(&str, Vec<usize>)> = FIELDS.iter().map(|field| (*field, at(field))).collect();
        for needed in ["id", "title"] {
            if columns.iter().any(|(field, at)| *field == needed && at.is_empty()) {
                return Err(SourceError::Column(needed));
            }
        }
        let mut items = Vec::new();
        for record in reader.records() {
            let record = record?;
            let line = record.position().map_or(0, csv::Position::line);
            let all = |field: &str| -> Vec<&str> {
                let at = columns.iter().find(|(f, _)| *f == field).map(|(_, at)| at.as_slice()).unwrap_or_default();
                at.iter().filter_map(|i| record.get(*i)).map(str::trim).filter(|v| !v.is_empty()).collect()
            };
            let one = |field: &str| all(field).first().copied();
            let row = |message: String| SourceError::Row { line, message };
            let Some(id) = one("id") else {
                if record.iter().all(|cell| cell.trim().is_empty()) {
                    continue;
                }
                return Err(row("no id".into()));
            };
            let from = reference(self.source, id)
                .ok_or_else(|| row(format!("the id {id:?} is neither a number nor KEY-number")))?;
            let title = one("title").ok_or_else(|| row("no title".into()))?;
            let mut labels: Vec<String> = Vec::new();
            for label in all("labels").iter().flat_map(|cell| cell.split(',')).map(str::trim) {
                if !label.is_empty() && !labels.iter().any(|l| l.eq_ignore_ascii_case(label)) {
                    labels.push(label.to_owned());
                }
            }
            let url = one("url").map(str::to_owned).or_else(|| self.url.as_ref().map(|url| url.replace("{id}", id)));
            items.push(Item {
                from,
                url,
                title: title.lines().next().unwrap_or_default().trim().to_owned(),
                description: one("description").unwrap_or_default().to_owned(),
                state: one("state").map(str::to_owned),
                category: one("category").and_then(category),
                priority: one("priority").map_or(Priority::None, priority),
                labels,
                estimate: one("estimate").and_then(estimate),
                due_date: one("due_date").and_then(date),
                assignee: one("assignee").map(str::to_owned),
                criteria: Vec::new(),
                comments: all("comments").into_iter().map(|c| self.comment(c)).collect(),
            });
        }
        Ok(items)
    }

    /// Jira writes a comment as `date;author's account id;text`: the id says nothing to a reader, the date does.
    fn comment(&self, cell: &str) -> String {
        let mut parts = cell.splitn(3, ';');
        match (self.source, parts.next(), parts.next(), parts.next()) {
            ("jira", Some(date), Some(_), Some(text)) => {
                format!("{}\n\n— on {}, {}", text.trim(), self.name, date.trim())
            }
            _ => format!("{cell}\n\n— on {}", self.name),
        }
    }
}

/// `ENG-12` is number 12 of `<source>:ENG`, `12` number 12 of `<source>`.
pub fn reference(source: &str, id: &str) -> Option<ExternalRef> {
    let (prefix, number) = match id.rsplit_once('-') {
        Some((prefix, number)) => (Some(prefix), number),
        None => (None, id),
    };
    let number = number.parse::<u64>().ok().filter(|n| *n > 0)?;
    let repository = prefix.map_or_else(|| source.to_owned(), |prefix| format!("{source}:{prefix}"));
    Some(ExternalRef { provider: LinkProvider::Other, repository, number })
}

/// What a state's name says of its kind, in the words trackers use.
pub fn category(name: &str) -> Option<StateCategory> {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if has(&["cancel", "won't", "wont", "duplicate", "reject", "not planned", "invalid"]) {
        Some(StateCategory::Canceled)
    } else if has(&["done", "closed", "complete", "resolved", "fixed", "shipped", "released"]) {
        Some(StateCategory::Completed)
    } else if has(&["progress", "review", "started", "doing", "testing", "qa"]) {
        Some(StateCategory::Started)
    } else if has(&["backlog", "icebox", "triage"]) {
        Some(StateCategory::Backlog)
    } else if has(&["todo", "to do", "open", "new", "unstarted", "selected", "ready"]) {
        Some(StateCategory::Unstarted)
    } else {
        None
    }
}

fn priority(name: &str) -> Priority {
    match name.to_lowercase().as_str() {
        "urgent" | "highest" | "blocker" | "critical" | "p0" => Priority::Urgent,
        "high" | "major" | "p1" => Priority::High,
        "medium" | "normal" | "p2" => Priority::Medium,
        "low" | "lowest" | "minor" | "trivial" | "p3" | "p4" => Priority::Low,
        _ => Priority::None,
    }
}

/// `3`, or `3.0` as Jira writes story points; a fraction is dropped.
fn estimate(value: &str) -> Option<u8> {
    value.split('.').next()?.parse().ok()
}

/// `2026-12-31`, with a time or not, or Jira's `31/Dec/26 12:00 AM`.
fn date(value: &str) -> Option<String> {
    let day = value
        .get(..10)
        .and_then(|day| NaiveDate::parse_from_str(day, "%Y-%m-%d").ok())
        .or_else(|| NaiveDate::parse_from_str(value.split_whitespace().next()?, "%d/%b/%y").ok())?;
    Some(day.format("%Y-%m-%d").to_string())
}

#[derive(Deserialize)]
pub struct GithubIssue {
    number: u64,
    html_url: String,
    title: String,
    body: Option<String>,
    state: String,
    state_reason: Option<String>,
    #[serde(default)]
    labels: Vec<GithubLabel>,
    assignee: Option<GithubUser>,
    comments: u64,
    comments_url: String,
    /// Set on a pull request, which the issues route lists too.
    pull_request: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct GithubLabel {
    name: String,
}

#[derive(Deserialize)]
struct GithubUser {
    login: String,
}

#[derive(Deserialize)]
pub struct GithubComment {
    html_url: String,
    body: Option<String>,
    user: Option<GithubUser>,
}

/// A GitHub issue of `owner/name`, and its comments.
pub fn github_item(repository: &str, issue: GithubIssue, comments: Vec<GithubComment>) -> Item {
    let category = match (issue.state.as_str(), issue.state_reason.as_deref()) {
        ("open", _) => StateCategory::Unstarted,
        (_, Some("not_planned" | "duplicate")) => StateCategory::Canceled,
        _ => StateCategory::Completed,
    };
    Item {
        from: ExternalRef { provider: LinkProvider::Github, repository: repository.to_owned(), number: issue.number },
        url: Some(issue.html_url),
        title: issue.title,
        description: issue.body.unwrap_or_default(),
        state: None,
        category: Some(category),
        priority: Priority::None,
        labels: issue.labels.into_iter().map(|label| label.name).collect(),
        estimate: None,
        due_date: None,
        assignee: issue.assignee.map(|user| user.login),
        criteria: Vec::new(),
        comments: comments
            .into_iter()
            .map(|c| {
                let who = c.user.map_or_else(|| "someone".to_owned(), |user| user.login);
                // As bento-git writes a forge comment: it knows it again if the repository is synced later.
                format!("{}\n\n— **{who}** on GitHub: {}", c.body.unwrap_or_default(), c.html_url)
            })
            .collect(),
    }
}

/// Every issue of `owner/name`, open or closed, with their comments. Without a token, public repositories only, and
/// GitHub's lower rate limit.
pub async fn github(repository: &str, token: Option<&str>) -> Result<Vec<Item>, SourceError> {
    let http = reqwest::Client::builder().user_agent(concat!("bento-import/", env!("CARGO_PKG_VERSION"))).build()?;
    let issues: Vec<GithubIssue> =
        pages(&http, token, &format!("https://api.github.com/repos/{repository}/issues?state=all")).await?;
    let mut items = Vec::new();
    for issue in issues.into_iter().filter(|issue| issue.pull_request.is_none()) {
        let comments = if issue.comments > 0 { pages(&http, token, &issue.comments_url).await? } else { Vec::new() };
        items.push(github_item(repository, issue, comments));
    }
    Ok(items)
}

async fn pages<T: serde::de::DeserializeOwned>(
    http: &reqwest::Client,
    token: Option<&str>,
    url: &str,
) -> Result<Vec<T>, reqwest::Error> {
    let mut all = Vec::new();
    let mut url = Some(format!("{url}{}per_page=100", if url.contains('?') { '&' } else { '?' }));
    while let Some(at) = url.take() {
        let mut request = http.get(at).header("Accept", "application/vnd.github+json");
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let answer = request.send().await?.error_for_status()?;
        let link = answer.headers().get("link").and_then(|link| link.to_str().ok()).and_then(next);
        url = link.map(str::to_owned);
        all.extend(answer.json::<Vec<T>>().await?);
    }
    Ok(all)
}

/// The next page GitHub names in its `Link` header: past a few pages, it is not `page=N+1`.
fn next(link: &str) -> Option<&str> {
    let part = link.split(',').find(|part| part.contains("rel=\"next\""))?;
    part.split(';').next()?.trim().strip_prefix('<')?.strip_suffix('>')
}

/// What `bento-import` reads of a Bento export (wiki/Export.md, format 1).
mod export {
    use bento_sdk::types::{Priority, StateCategory};
    use serde::Deserialize;

    #[derive(Deserialize)]
    pub struct Manifest {
        pub format: String,
        pub version: u32,
    }

    #[derive(Deserialize)]
    pub struct Team {
        pub id: String,
        pub key: String,
        pub states: Vec<State>,
    }

    #[derive(Deserialize)]
    pub struct State {
        pub id: String,
        pub name: String,
        pub category: StateCategory,
    }

    #[derive(Deserialize)]
    pub struct Named {
        pub id: String,
        pub name: Option<String>,
        pub email: Option<String>,
    }

    #[derive(Deserialize)]
    pub struct Issue {
        pub id: String,
        pub team: String,
        pub number: u64,
        pub title: String,
        #[serde(default)]
        pub description: Option<String>,
        pub state: String,
        pub priority: Priority,
        pub estimate: Option<u8>,
        pub due_date: Option<String>,
        pub assignee: Option<String>,
        #[serde(default)]
        pub labels: Vec<String>,
        #[serde(default)]
        pub criteria: Vec<Criterion>,
        pub trashed_at: Option<String>,
    }

    #[derive(Deserialize)]
    pub struct Criterion {
        pub text: String,
    }

    #[derive(Deserialize)]
    pub struct Comment {
        pub issue: String,
        pub author: String,
        pub body: String,
        pub created_at: String,
    }
}

/// The issues of one team of a Bento export: the only team in it, or the one whose key is `team`.
pub fn bento(archive: impl std::io::Read, team: &str) -> Result<Vec<Item>, SourceError> {
    use std::collections::HashMap;
    use std::io::Read as _;

    let wrong = |e: &dyn std::fmt::Display| SourceError::Archive(e.to_string());
    let mut files: HashMap<String, Vec<u8>> = HashMap::new();
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for entry in tar.entries().map_err(|e| wrong(&e))? {
        let mut entry = entry.map_err(|e| wrong(&e))?;
        let path = entry.path().map_err(|e| wrong(&e))?.to_string_lossy().into_owned();
        // Under the archive's own folder; the attachments' files are not read.
        let Some(name) = path.split_once('/').map(|(_, name)| name).filter(|name| name.ends_with(".json")) else {
            continue;
        };
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|e| wrong(&e))?;
        files.insert(name.to_owned(), bytes);
    }
    fn file<T: serde::de::DeserializeOwned>(files: &HashMap<String, Vec<u8>>, name: &str) -> Result<T, SourceError> {
        let bytes = files.get(name).ok_or_else(|| SourceError::Archive(format!("no {name}: not a Bento export")))?;
        serde_json::from_slice(bytes).map_err(|e| SourceError::Archive(format!("{name}: {e}")))
    }
    let manifest: export::Manifest = file(&files, "manifest.json")?;
    if manifest.format != "bento-export" || manifest.version != 1 {
        return Err(SourceError::Archive(format!(
            "{} version {}: this importer reads version 1",
            manifest.format, manifest.version
        )));
    }
    let teams: Vec<export::Team> = file(&files, "teams.json")?;
    let from = match teams.as_slice() {
        [only] => only,
        _ => teams.iter().find(|t| t.key.eq_ignore_ascii_case(team)).ok_or_else(|| {
            let keys: Vec<&str> = teams.iter().map(|t| t.key.as_str()).collect();
            SourceError::Archive(format!("no team {team} in it, but {}", keys.join(", ")))
        })?,
    };
    let labels: Vec<export::Named> = file(&files, "labels.json")?;
    let members: Vec<export::Named> = file(&files, "members.json")?;
    let comments: Vec<export::Comment> = file(&files, "comments.json")?;
    let issues: Vec<export::Issue> = file(&files, "issues.json")?;
    let name =
        |id: &str| members.iter().find(|m| m.id == id).and_then(|m| m.name.clone()).unwrap_or_else(|| "Someone".into());
    Ok(issues
        .into_iter()
        .filter(|issue| issue.team == from.id && issue.trashed_at.is_none())
        .map(|issue| {
            let state = from.states.iter().find(|s| s.id == issue.state);
            Item {
                from: ExternalRef {
                    provider: LinkProvider::Other,
                    repository: format!("bento:{}", from.key),
                    number: issue.number,
                },
                url: None,
                title: issue.title,
                description: issue.description.unwrap_or_default(),
                state: state.map(|s| s.name.clone()),
                category: state.map(|s| s.category),
                priority: issue.priority,
                labels: issue
                    .labels
                    .iter()
                    .filter_map(|id| labels.iter().find(|l| l.id == *id).and_then(|l| l.name.clone()))
                    .collect(),
                estimate: issue.estimate,
                due_date: issue.due_date,
                assignee: issue.assignee.and_then(|id| {
                    members.iter().find(|m| m.id == id).and_then(|m| m.email.clone().or_else(|| m.name.clone()))
                }),
                criteria: issue.criteria.into_iter().map(|criterion| criterion.text).collect(),
                comments: comments
                    .iter()
                    .filter(|c| c.issue == issue.id)
                    .map(|c| {
                        format!(
                            "{}\n\n— **{}** in Bento, {}",
                            c.body,
                            name(&c.author),
                            c.created_at.get(..10).unwrap_or_default()
                        )
                    })
                    .collect(),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::fs::File {
        std::fs::File::open(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn linear_rows_become_items() {
        let items = Csv::linear(Some("https://linear.app/acme/issue/{id}".into())).read(fixture("linear.csv")).unwrap();
        assert_eq!(items.len(), 2);
        let first = &items[0];
        assert_eq!(first.from, reference("linear", "ENG-12").unwrap());
        assert_eq!(first.from.repository, "linear:ENG");
        assert_eq!(first.url.as_deref(), Some("https://linear.app/acme/issue/ENG-12"));
        assert_eq!(first.title, "Export the invoices");
        assert_eq!(first.description, "As CSV.\n\nAnd **PDF**.");
        assert_eq!(first.state.as_deref(), Some("In Progress"));
        assert_eq!(first.priority, Priority::High);
        assert_eq!(first.labels, ["Bug", "Billing"]);
        assert_eq!(first.estimate, Some(3));
        assert_eq!(first.due_date.as_deref(), Some("2026-12-31"));
        assert_eq!(first.assignee.as_deref(), Some("Ann Lee"));
        assert!(first.comments.is_empty(), "Linear's export has none");
        assert_eq!(items[1].priority, Priority::None);
        assert_eq!(items[1].due_date, None);
    }

    #[test]
    fn jira_reads_repeated_columns_and_its_comments() {
        let items = Csv::jira(None).read(fixture("jira.csv")).unwrap();
        assert_eq!(items.len(), 2);
        let first = &items[0];
        assert_eq!(first.from.repository, "jira:OPS");
        assert_eq!(first.from.number, 7);
        assert_eq!(first.url, None);
        assert_eq!(first.category, Some(StateCategory::Completed));
        assert_eq!(first.priority, Priority::Urgent, "Highest");
        assert_eq!(first.labels, ["infra", "db"], "two Labels columns");
        assert_eq!(first.estimate, Some(5), "5.0 story points");
        assert_eq!(first.due_date.as_deref(), Some("2026-12-31"), "31/Dec/26");
        assert_eq!(
            first.comments,
            ["Done; it was the disk.\n\n— on Jira, 20/Dec/26 9:15 AM", "Thanks\n\n— on Jira, 21/Dec/26 10:00 AM"]
        );
        assert_eq!(items[1].estimate, Some(2), "the other story points column");
    }

    #[test]
    fn a_generic_csv_needs_its_columns_named() {
        let columns = |pairs: &[(&str, &str)]| pairs.iter().map(|(f, h)| ((*f).into(), (*h).into())).collect();
        assert!(Csv::generic(columns(&[("title", "Name")]), None).unwrap_err().contains("id"));
        assert!(Csv::generic(columns(&[("id", "N"), ("title", "T"), ("colour", "C")]), None).is_err());
        let csv = Csv::generic(
            columns(&[("id", "Number"), ("title", "Name"), ("state", "Where"), ("url", "Link"), ("comments", "Note")]),
            None,
        )
        .unwrap();
        let items = csv.read(fixture("generic.csv")).unwrap();
        assert_eq!(items.len(), 2, "the blank line is skipped");
        assert_eq!(items[0].from, reference("csv", "4").unwrap());
        assert_eq!(items[0].from.repository, "csv");
        assert_eq!(items[0].url.as_deref(), Some("https://example.com/4"));
        assert_eq!(items[0].comments, ["Call them back\n\n— on CSV"]);
        assert_eq!(items[1].title, "Second line is dropped", "a title is one line");

        let wrong = csv.read("Number,Name\nabc,Title\n".as_bytes()).unwrap_err();
        assert!(wrong.to_string().starts_with("line 2:"), "{wrong}");
        assert!(matches!(csv.read("Name\nx\n".as_bytes()), Err(SourceError::Column("id"))));
    }

    #[test]
    fn github_issues_and_comments_become_items() {
        let issues: Vec<GithubIssue> = serde_json::from_reader(fixture("github-issues.json")).unwrap();
        let comments: Vec<GithubComment> = serde_json::from_reader(fixture("github-comments.json")).unwrap();
        let mut issues = issues.into_iter();
        let open = github_item("acme/web", issues.next().unwrap(), comments);
        assert_eq!(open.from, ExternalRef { provider: LinkProvider::Github, repository: "acme/web".into(), number: 3 });
        assert_eq!(open.url.as_deref(), Some("https://github.com/acme/web/issues/3"));
        assert_eq!(open.category, Some(StateCategory::Unstarted));
        assert_eq!(open.labels, ["bug"]);
        assert_eq!(open.assignee.as_deref(), Some("ann"));
        assert_eq!(
            open.comments,
            ["Seen it too\n\n— **bob** on GitHub: https://github.com/acme/web/issues/3#issuecomment-11"]
        );
        let closed = github_item("acme/web", issues.next().unwrap(), Vec::new());
        assert_eq!(closed.category, Some(StateCategory::Canceled), "closed as not planned");
        assert_eq!(closed.description, "");
        assert!(issues.next().unwrap().pull_request.is_some(), "a pull request, left out by github()");
    }

    #[test]
    fn the_next_page_is_the_one_github_links() {
        let link = r#"<https://api.github.com/repositories/1/issues?page=2>; rel="next", <https://api.github.com/repositories/1/issues?page=9>; rel="last""#;
        assert_eq!(next(link), Some("https://api.github.com/repositories/1/issues?page=2"));
        assert_eq!(next(r#"<https://api.github.com/x?page=1>; rel="prev""#), None);
    }

    /// A Bento export of two teams, as the server writes it.
    fn archive() -> Vec<u8> {
        let files = [
            ("manifest.json", r#"{"format": "bento-export", "version": 1, "workspace": {"id": "w"}}"#),
            (
                "teams.json",
                r#"[{"id": "t1", "key": "ENG", "states": [{"id": "s1", "name": "Doing", "category": "started"}]},
                               {"id": "t2", "key": "OPS", "states": []}]"#,
            ),
            ("labels.json", r#"[{"id": "l1", "name": "Bug", "team": null, "group": null}]"#),
            (
                "members.json",
                r#"[{"id": "m1", "name": "Ann", "email": "ann@example.com"}, {"id": "a1", "name": "Bot", "email": null}]"#,
            ),
            (
                "issues.json",
                r#"[
                {"id": "i1", "team": "t1", "number": 4, "title": "Ship", "description": "Now", "state": "s1",
                 "priority": "high", "estimate": 2, "due_date": "2026-12-31", "assignee": "m1", "labels": ["l1"], "criteria": [{"id": "k1", "text": "It ships", "author": "m1"}],
                 "trashed_at": null},
                {"id": "i2", "team": "t1", "number": 5, "title": "Gone", "state": "s1", "priority": "none",
                 "estimate": null, "due_date": null, "assignee": null, "trashed_at": "2026-12-01T00:00:00Z"},
                {"id": "i3", "team": "t2", "number": 1, "title": "Other team", "state": "x", "priority": "none",
                 "estimate": null, "due_date": null, "assignee": null, "trashed_at": null}]"#,
            ),
            (
                "comments.json",
                r#"[{"id": "c1", "issue": "i1", "author": "a1", "body": "Done?", "created_at": "2026-12-20T10:00:00.000Z"}]"#,
            ),
            ("attachments/x/a.bin", "not read"),
        ];
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        for (path, text) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, format!("bento-export-2026-12-26/{path}"), text.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn a_bento_export_is_read_back() {
        let items = bento(archive().as_slice(), "eng").unwrap();
        assert_eq!(items.len(), 1, "the trashed one and the other team's are left");
        let item = &items[0];
        assert_eq!(item.from, reference("bento", "ENG-4").unwrap());
        assert_eq!((item.title.as_str(), item.description.as_str()), ("Ship", "Now"));
        assert_eq!((item.state.as_deref(), item.category), (Some("Doing"), Some(StateCategory::Started)));
        assert_eq!((item.priority, item.estimate), (Priority::High, Some(2)));
        assert_eq!(item.labels, ["Bug"]);
        assert_eq!(item.criteria, ["It ships"]);
        assert_eq!(item.assignee.as_deref(), Some("ann@example.com"));
        assert_eq!(item.comments, ["Done?\n\n— **Bot** in Bento, 2026-12-20"]);

        let wrong = bento(archive().as_slice(), "web").unwrap_err().to_string();
        assert!(wrong.contains("ENG, OPS"), "{wrong}");
        assert!(bento(&b"not gzip"[..], "eng").is_err());
    }

    #[test]
    fn state_names_say_their_kind() {
        for (name, kind) in [
            ("Backlog", StateCategory::Backlog),
            ("To Do", StateCategory::Unstarted),
            ("In Review", StateCategory::Started),
            ("Done", StateCategory::Completed),
            ("Won't Do", StateCategory::Canceled),
        ] {
            assert_eq!(category(name), Some(kind), "{name}");
        }
        assert_eq!(category("Limbo"), None);
    }
}
