//! Makes the AI suggestions a workspace asks of a model (#67): a chat completions call per issue, in
//! OpenAI's format or Anthropic's, with what the model needs to know of its team, and only what it names of that kept (ADR-0017).

use std::time::Duration;

use actix_web::web::Data;
use bento_api::SuggestionAnswer;
use bento_domain::{DueSuggestion, IssueFilter, IssueId, IssueRef, Priority, StateCategory, WorkspaceId};
use reqwest::{Client, StatusCode};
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
/// The version of Anthropic's API this speaks, which it asks for in each call.
const ANTHROPIC_VERSION: &str = "2026-10-21";
/// It has to be given. It counts what the model thinks before its answer.
const ANTHROPIC_TOKENS: u32 = 8192;
/// Characters kept of why a model refused.
const REASON_MAX: usize = 300;
const MODELS_MAX: usize = 1000;
/// Criteria kept of a suggestion.
const CRITERIA_MAX: usize = 6;

const INSTRUCTIONS: &str = "You help a software team sort a new issue. Answer with one JSON object only, with these \
keys: \"summary\" (two or three plain sentences saying what the issue asks), \"duplicates\" (ids of the listed issues \
it repeats, most likely first, at most 5, often none), \"priority\" (one of \"urgent\", \"high\", \"medium\", \"low\", \
or null when unsure), \"labels\" (ids of the listed labels that fit, often none), \"assignee\" (the id of the listed \
person best placed for it, or null), \"criteria\" (what must be true for the issue to be done, 2 to 6 short lines \
one can check, in the language of the issue, without those it has already, none when it does not say enough). Use only \
the ids given.";

/// What the model is told, and the ids it may answer with.
pub struct Context {
    pub prompt: Value,
    issues: Vec<String>,
    labels: Vec<String>,
    people: Vec<String>,
}

/// The texts of a list in what a model answered, each on one line.
fn lines<'a>(value: &'a Value, name: &str) -> impl Iterator<Item = String> + 'a {
    let list = value.get(name).and_then(Value::as_array).into_iter().flatten();
    list.filter_map(Value::as_str).map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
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
        criteria: lines(&value, "criteria")
            .filter(|text| bento_api::rules::valid_criterion(text))
            .take(CRITERIA_MAX)
            .collect(),
        error: None,
    })
}

/// The issue, the labels and people of its team, and its other open issues. `None`: it is gone.
pub async fn context(
    stores: &Stores,
    workspace: WorkspaceId,
    issue: IssueId,
) -> bento_domain::ports::Result<Option<Context>> {
    let (issue, description) = match stores.issues.read(workspace, &IssueRef::Id(issue)).await {
        Ok(found) => found,
        Err(bento_domain::ports::StoreError::NotFound) => return Ok(None),
        Err(e) => return Err(e),
    };
    let (_, labels) = stores.labels.labels(workspace, &[issue.team]).await?;
    let people = stores.teams.people(workspace, issue.team).await?;
    let states = stores.teams.states(workspace, issue.team).await?;
    let open: Vec<_> = states
        .iter()
        .filter(|state| !matches!(state.category, StateCategory::Completed | StateCategory::Canceled))
        .map(|state| state.id)
        .collect();
    let filter = IssueFilter { teams: vec![issue.team], ..IssueFilter::default() };
    let neighbours = stores.issues.list(workspace, &filter, None, NEIGHBOURS).await?;
    let neighbours: Vec<_> =
        neighbours.into_iter().filter(|other| other.id != issue.id && open.contains(&other.state)).collect();
    let criteria = stores.issues.criteria(workspace, issue.id).await?;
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
            "criteria": criteria.iter().map(|criterion| &criterion.text).collect::<Vec<_>>(),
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

/// Where a model answers, and with what key. The URL says the rest: its path the format, its host how the key is sent.
pub struct Model<'a> {
    pub url: &'a str,
    pub name: &'a str,
    pub key: Option<&'a str>,
}

impl Model<'_> {
    /// Anthropic's Messages API. Every other URL is OpenAI-compatible chat completions.
    fn anthropic(&self) -> bool {
        self.url.trim_end_matches('/').ends_with("/messages")
    }

    async fn send(&self, client: &Client, url: &str, body: Option<&Value>) -> Result<(StatusCode, Vec<u8>), String> {
        let mut request = match body {
            Some(body) => client.post(url).header("Content-Type", "application/json").body(body.to_string()),
            None => client.get(url),
        }
        .timeout(TIMEOUT);
        if self.anthropic() {
            request = request.header("anthropic-version", ANTHROPIC_VERSION);
        }
        if let Some(key) = self.key {
            let host = reqwest::Url::parse(url).ok().and_then(|url| url.host_str().map(str::to_owned));
            request = if host.is_some_and(|host| host.ends_with(".openai.azure.com")) {
                request.header("api-key", key)
            } else {
                request.bearer_auth(key)
            };
        }
        let answer = request.send().await.map_err(|e| {
            if e.is_timeout() {
                "No answer within 60 seconds.".to_owned()
            } else {
                "The model could not be reached.".to_owned()
            }
        })?;
        let status = answer.status();
        let bytes = answer.bytes().await.map_err(|_| "The model's answer was cut.".to_owned())?;
        Ok((status, bytes.to_vec()))
    }

    /// Why it refused, in its own words when it gives some, without the key.
    fn refused(&self, status: StatusCode, body: &[u8]) -> String {
        let value: Value = serde_json::from_slice(body).unwrap_or_default();
        let said = ["/error/message", "/message", "/detail", "/error"]
            .iter()
            // Gemini puts it in a list.
            .find_map(|at| value.pointer(at).or_else(|| value.get(0)?.pointer(at)).and_then(Value::as_str))
            .unwrap_or_default();
        let said = match self.key {
            Some(key) => said.replace(key, "…"),
            None => said.to_owned(),
        };
        let said: String = said.trim().chars().take(REASON_MAX).collect();
        if said.is_empty() {
            format!("The model answered {status}.")
        } else {
            format!("The model answered {status}: {said}")
        }
    }

    /// Asks it for one JSON object.
    pub(crate) async fn ask(&self, client: &Client, system: &str, user: &str) -> Result<String, String> {
        let mut body = if self.anthropic() {
            json!({
                "model": self.name,
                "max_tokens": ANTHROPIC_TOKENS,
                "system": system,
                "messages": [{ "role": "user", "content": user }],
            })
        } else {
            json!({
                "model": self.name,
                "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
                "response_format": { "type": "json_object" },
            })
        };
        let (mut status, mut bytes) = self.send(client, self.url, Some(&body)).await?;
        // Not every model has a JSON mode; the instructions ask for JSON too.
        if matches!(status.as_u16(), 400 | 422)
            && body.as_object_mut().is_some_and(|body| body.remove("response_format").is_some())
        {
            (status, bytes) = self.send(client, self.url, Some(&body)).await?;
        }
        if !status.is_success() {
            return Err(self.refused(status, &bytes));
        }
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|_| "The model did not answer in JSON.".to_owned())?;
        let text = if self.anthropic() {
            // Its thinking, when it has some, comes in blocks of its own.
            let blocks = value.get("content").and_then(Value::as_array).into_iter().flatten();
            Some(blocks.filter_map(|block| block.get("text")?.as_str()).collect::<String>())
                .filter(|text| !text.is_empty())
        } else {
            value.pointer("/choices/0/message/content").and_then(Value::as_str).map(str::to_owned)
        };
        text.ok_or_else(|| "The model's answer has no message.".to_owned())
    }

    /// One short call that asks for JSON as a suggestion does: whether the settings work.
    pub async fn test(&self, client: &Client) -> Result<(), String> {
        let text = self.ask(client, "Answer with one JSON object only.", "Answer {\"ok\": true}, in JSON.").await?;
        if text.contains('{') { Ok(()) } else { Err("The model did not answer the JSON asked for.".to_owned()) }
    }

    /// The models its key may use, by name.
    pub async fn list(&self, client: &Client) -> Result<Vec<String>, String> {
        let url = self.url.trim_end_matches('/');
        let base = url.strip_suffix("/chat/completions").or_else(|| url.strip_suffix("/messages"));
        let Some(base) = base else { return Err("This URL does not say where its models are listed.".to_owned()) };
        // Anthropic gives 20 at a time unless told.
        let url = if self.anthropic() { format!("{base}/models?limit=1000") } else { format!("{base}/models") };
        let (status, bytes) = self.send(client, &url, None).await?;
        if !status.is_success() {
            return Err(self.refused(status, &bytes));
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| "The list is not in JSON.".to_owned())?;
        // Together answers with the list itself.
        let list = value.get("data").unwrap_or(&value).as_array().into_iter().flatten();
        let mut names: Vec<String> =
            list.filter_map(|model| model.get("id")?.as_str()).take(MODELS_MAX).map(str::to_owned).collect();
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }
}

/// The client that calls models: to public addresses only.
pub fn client() -> reqwest::Result<Client> {
    outside(true, "Bento-AI")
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
    let context = match context(stores, due.workspace, due.issue).await {
        Ok(Some(context)) => context,
        Ok(None) => return,
        Err(e) => {
            tracing::error!(error = ?e, "cannot read what a suggestion needs");
            return fail("Bento could not read the issue.").await;
        }
    };
    if let Some(problem) = url_problem(&due.url) {
        return fail(problem).await;
    }
    let model = Model { url: &due.url, name: &due.model, key: key.as_deref() };
    let content = match model.ask(client, INSTRUCTIONS, &context.prompt.to_string()).await {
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
    let client = match client() {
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
    use actix_web::{App, HttpRequest, HttpResponse, HttpServer, web};

    use super::*;

    /// A provider of both formats: it has no JSON mode, and wants the key `k`.
    async fn provider(req: HttpRequest, body: web::Bytes) -> HttpResponse {
        let header = |name: &str| req.headers().get(name).and_then(|value| value.to_str().ok()).unwrap_or_default();
        if header("authorization") != "Bearer k" {
            let said = format!("Wrong key: {}", header("authorization"));
            return HttpResponse::Unauthorized().json(json!({ "error": { "message": said } }));
        }
        let body: Value = serde_json::from_slice(&body).unwrap_or_default();
        match req.path() {
            "/v1/models" => HttpResponse::Ok().json(json!({ "data": [{ "id": "small" }, { "id": "large" }] })),
            _ if body.get("response_format").is_some() => HttpResponse::BadRequest().finish(),
            "/v1/messages" if header("anthropic-version").is_empty() || body.get("max_tokens").is_none() => {
                HttpResponse::BadRequest().finish()
            }
            "/v1/messages" => HttpResponse::Ok().json(json!({ "content": [
                { "type": "thinking", "thinking": "Hm." }, { "type": "text", "text": "{\"ok\": true}" },
            ] })),
            _ => HttpResponse::Ok().json(json!({ "choices": [{ "message": { "content": "{\"ok\": true}" } }] })),
        }
    }

    #[actix_web::test]
    async fn a_model_is_called_in_the_format_of_its_url() {
        let server = HttpServer::new(|| App::new().default_service(web::to(provider)))
            .workers(1)
            .bind(("127.0.0.1", 0))
            .unwrap();
        let base = format!("http://{}/v1", server.addrs()[0]);
        actix_web::rt::spawn(server.run());
        let client = outside(false, "test").unwrap();
        for path in ["chat/completions", "messages"] {
            let url = format!("{base}/{path}");
            let model = Model { url: &url, name: "small", key: Some("k") };
            assert_eq!(model.test(&client).await, Ok(()), "{path}");
            assert_eq!(model.list(&client).await.unwrap(), ["large", "small"], "{path}");
            let why = Model { key: Some("sk-secret"), ..model }.test(&client).await.unwrap_err();
            assert_eq!(why, "The model answered 401 Unauthorized: Wrong key: Bearer …", "{path}");
        }
    }

    #[test]
    fn only_the_ids_it_was_given_are_kept() {
        let context = Context {
            prompt: Value::Null,
            issues: vec!["i1".into(), "i2".into()],
            labels: vec!["l1".into()],
            people: vec!["p1".into()],
        };
        let content = "```json\n{\"summary\": \"Saving crashes.\", \"duplicates\": [\"i2\", \"zz\"], \
                       \"priority\": \"high\", \"labels\": [\"l1\", \"l9\"], \"assignee\": \"p9\", \
                       \"criteria\": [\"Saving\\n works.\", \"\"]}\n```";
        let answer = reply(&context, content).unwrap();
        assert_eq!(answer.summary.as_deref(), Some("Saving crashes."));
        assert_eq!((answer.duplicates, answer.labels), (vec!["i2".to_owned()], vec!["l1".to_owned()]));
        assert_eq!(answer.criteria, ["Saving works."]);
        assert_eq!((answer.priority, answer.assignee), (Some(bento_api::Priority::High), None));
        assert!(reply(&context, "I cannot help with that.").is_none());
        let unsure = reply(&context, "{\"priority\": \"maybe\"}").unwrap();
        assert_eq!(unsure.priority, None);
    }
}
