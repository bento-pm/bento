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
