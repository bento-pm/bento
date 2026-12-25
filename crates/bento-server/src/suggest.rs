//! Makes the AI suggestions a workspace asks of a model (#67): an OpenAI-compatible chat completions call per issue,
//! with what the model needs to know of its team, and only what it names of that kept (ADR-0017).

use std::time::Duration;

use actix_web::web::Data;
use bento_api::SuggestionAnswer;
use bento_domain::{DueSuggestion, IssueFilter, IssueRef, Priority, StateCategory};
use reqwest::Client;
use serde_json::{Value, json};

use crate::Stores;
use crate::webhooks::{Seal, outside, url_problem};

/// Calls of one suggestion before it fails.
const TRIES: i16 = 3;
const LEASE_SECONDS: u16 = 120;
const BATCH: u16 = 10;
/// The open issues of the team the model compares with, the last created first.
const NEIGHBOURS: u16 = 100;
/// Characters of the description sent.
const DESCRIPTION_MAX: usize = 8000;
const TIMEOUT: Duration = Duration::from_secs(60);

const INSTRUCTIONS: &str = "You help a software team sort a new issue. Answer with one JSON object only, with these \
keys: \"summary\" (two or three plain sentences saying what the issue asks), \"duplicates\" (ids of the listed issues \
it repeats, most likely first, at most 5, often none), \"priority\" (one of \"urgent\", \"high\", \"medium\", \"low\", \
or null when unsure), \"labels\" (ids of the listed labels that fit, often none), \"assignee\" (the id of the listed \
person best placed for it, or null). Use only the ids given.";

/// What the model is told, and the ids it may answer with.
pub struct Context {
    pub prompt: Value,
    issues: Vec<String>,
    labels: Vec<String>,
    people: Vec<String>,
}

/// What a model answered, kept to the ids it was given. `None`: not the JSON asked for.
pub fn reply(context: &Context, content: &str) -> Option<SuggestionAnswer> {
    // Some models wrap it in a code block.
    let start = content.find('{')?;
    let end = content.rfind('}')?;
    let value: Value = serde_json::from_str(content.get(start..=end)?).ok()?;
    let ids = |name: &str, known: &[String]| -> Vec<String> {
        let list = value.get(name).and_then(Value::as_array).into_iter().flatten();
        list.filter_map(Value::as_str).filter(|id| known.iter().any(|k| k == id)).map(str::to_owned).collect()
    };
    let mut duplicates = ids("duplicates", &context.issues);
    duplicates.truncate(5);
    let priority = match value.get("priority").and_then(Value::as_str) {
        Some("urgent") => Some(bento_api::Priority::Urgent),
        Some("high") => Some(bento_api::Priority::High),
        Some("medium") => Some(bento_api::Priority::Medium),
        Some("low") => Some(bento_api::Priority::Low),
        _ => None,
    };
    let assignee = value.get("assignee").and_then(Value::as_str).filter(|id| context.people.iter().any(|p| p == id));
    let summary = value.get("summary").and_then(Value::as_str).map(|text| text.chars().take(2000).collect());
    Some(SuggestionAnswer {
        summary,
        duplicates,
        priority,
        labels: ids("labels", &context.labels),
        assignee: assignee.map(str::to_owned),
        error: None,
    })
}

/// The issue, the labels and people of its team, and its other open issues. `None`: it is gone.
pub async fn context(stores: &Stores, due: &DueSuggestion) -> bento_domain::ports::Result<Option<Context>> {
    let (issue, description) = match stores.issues.read(due.workspace, &IssueRef::Id(due.issue)).await {
        Ok(found) => found,
        Err(bento_domain::ports::StoreError::NotFound) => return Ok(None),
        Err(e) => return Err(e),
    };
    let (_, labels) = stores.labels.labels(due.workspace, &[issue.team]).await?;
    let people = stores.teams.people(due.workspace, issue.team).await?;
    let states = stores.teams.states(due.workspace, issue.team).await?;
    let open: Vec<_> = states
        .iter()
        .filter(|state| !matches!(state.category, StateCategory::Completed | StateCategory::Canceled))
        .map(|state| state.id)
        .collect();
    let filter = IssueFilter { teams: vec![issue.team], ..IssueFilter::default() };
    let neighbours = stores.issues.list(due.workspace, &filter, None, NEIGHBOURS).await?;
    let neighbours: Vec<_> =
        neighbours.into_iter().filter(|other| other.id != issue.id && open.contains(&other.state)).collect();
    let people: Vec<_> = people.into_iter().filter(|person| person.joined && person.user.is_some()).collect();
    let priority = match issue.priority {
        Priority::None => "none",
        Priority::Urgent => "urgent",
        Priority::High => "high",
        Priority::Medium => "medium",
        Priority::Low => "low",
    };
    let prompt = json!({
        "issue": {
            "identifier": issue.identifier(),
            "title": issue.title,
            "description": description.text.chars().take(DESCRIPTION_MAX).collect::<String>(),
            "priority": priority,
        },
        "open_issues": neighbours.iter().map(|other| json!({ "id": other.id, "identifier": other.identifier(), "title": other.title })).collect::<Vec<_>>(),
        "labels": labels.iter().map(|label| json!({ "id": label.id, "name": label.details.name })).collect::<Vec<_>>(),
        "people": people.iter().map(|person| json!({ "id": person.id, "name": person.name })).collect::<Vec<_>>(),
    });
    Ok(Some(Context {
        prompt,
        issues: neighbours.iter().map(|other| other.id.to_string()).collect(),
        labels: labels.iter().map(|label| label.id.to_string()).collect(),
        people: people.iter().map(|person| person.id.to_string()).collect(),
    }))
}

/// One call to the model. `Err` says why, without the key.
async fn call(client: &Client, due: &DueSuggestion, key: Option<&str>, context: &Context) -> Result<String, String> {
    if let Some(problem) = url_problem(&due.url) {
        return Err(problem.to_owned());
    }
    let body = json!({
        "model": due.model,
        "messages": [
            { "role": "system", "content": INSTRUCTIONS },
            { "role": "user", "content": context.prompt.to_string() },
        ],
        "response_format": { "type": "json_object" },
    });
    let mut request =
        client.post(&due.url).timeout(TIMEOUT).header("Content-Type", "application/json").body(body.to_string());
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    let answer = request.send().await.map_err(|e| {
        if e.is_timeout() {
            "No answer within 60 seconds.".to_owned()
        } else {
            "The model could not be reached.".to_owned()
        }
    })?;
    let status = answer.status();
    if !status.is_success() {
        return Err(format!("The model answered {status}."));
    }
    let bytes = answer.bytes().await.map_err(|_| "The model's answer was cut.".to_owned())?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "The model did not answer in JSON.".to_owned())?;
    value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "The model's answer has no message.".to_owned())
}

/// Makes one suggestion, or gives it back for another try.
async fn make(stores: &Stores, client: &Client, seal: Option<&Seal>, due: &DueSuggestion) {
    let fail = async |why: &str| {
        if let Err(e) = stores.suggestions.retry_suggestion(due.workspace, due.issue, why, TRIES).await {
            tracing::error!(error = ?e, "cannot give a suggestion back");
        }
    };
    let key = match due.sealed_key.as_deref().filter(|sealed| !sealed.is_empty()) {
        None => None,
        Some(sealed) => match seal.and_then(|seal| seal.open(sealed)).and_then(|key| String::from_utf8(key).ok()) {
            Some(key) => Some(key),
            None => return fail("The key of the model was sealed with another instance key.").await,
        },
    };
    let context = match context(stores, due).await {
        Ok(Some(context)) => context,
        Ok(None) => return,
        Err(e) => {
            tracing::error!(error = ?e, "cannot read what a suggestion needs");
            return fail("Bento could not read the issue.").await;
        }
    };
    let content = match call(client, due, key.as_deref(), &context).await {
        Ok(content) => content,
        Err(why) => return fail(&why).await,
    };
    let Some(answer) = reply(&context, &content) else {
        return fail("The model did not answer the JSON asked for.").await;
    };
    let answer = match crate::api::flow::checked(answer) {
        Ok(answer) => answer,
        Err(_) => return fail("The model's answer is not valid.").await,
    };
    if let Err(e) = stores.suggestions.answer_suggestion(due.workspace, None, due.issue, Ok(&answer)).await {
        tracing::warn!(error = ?e, issue = %due.issue.0, "cannot keep a model's suggestion");
        fail("The model's answer does not fit the issue any more.").await;
    }
}

/// Makes the suggestions asked of a model, every 5 seconds.
pub async fn run(stores: Data<Stores>, seal: Option<Seal>) {
    let client = match outside(true, "Bento-AI") {
        Ok(client) => client,
        Err(e) => return tracing::error!(error = ?e, "cannot make a client for AI suggestions: none are made"),
    };
    let mut every = tokio::time::interval(Duration::from_secs(5));
    loop {
        every.tick().await;
        let due = match stores.suggestions.take_due_suggestions(BATCH, LEASE_SECONDS).await {
            Ok(due) => due,
            Err(e) => {
                tracing::error!(error = ?e, "cannot read the suggestions to make, next try in 5 seconds");
                continue;
            }
        };
        for one in &due {
            make(&stores, &client, seal.as_ref(), one).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_ids_it_was_given_are_kept() {
        let context = Context {
            prompt: Value::Null,
            issues: vec!["i1".into(), "i2".into()],
            labels: vec!["l1".into()],
            people: vec!["p1".into()],
        };
        let content = "```json\n{\"summary\": \"Saving crashes.\", \"duplicates\": [\"i2\", \"zz\"], \
                       \"priority\": \"high\", \"labels\": [\"l1\", \"l9\"], \"assignee\": \"p9\"}\n```";
        let answer = reply(&context, content).unwrap();
        assert_eq!(answer.summary.as_deref(), Some("Saving crashes."));
        assert_eq!((answer.duplicates, answer.labels), (vec!["i2".to_owned()], vec!["l1".to_owned()]));
        assert_eq!((answer.priority, answer.assignee), (Some(bento_api::Priority::High), None));
        assert!(reply(&context, "I cannot help with that.").is_none());
        let unsure = reply(&context, "{\"priority\": \"maybe\"}").unwrap();
        assert_eq!(unsure.priority, None);
    }
}
