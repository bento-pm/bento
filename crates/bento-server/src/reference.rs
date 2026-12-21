//! The API's reference, a page built from the same document as `openapi.json`: no script, nothing fetched
//! elsewhere, so it is served as the rest of Bento is.

use std::fmt::Write;

use actix_web::web::{Data, ServiceConfig, get};
use actix_web::{HttpResponse, http::header::ContentType};
use serde_json::Value;

/// The document and its page, made once at start.
pub struct Reference {
    json: String,
    html: String,
}

impl Reference {
    pub fn new(doc: &utoipa::openapi::OpenApi) -> Self {
        let value = serde_json::to_value(doc).unwrap_or_default();
        Self { json: value.to_string(), html: page(&value) }
    }
}

pub fn routes(cfg: &mut ServiceConfig) {
    cfg.route("/api", get().to(html)).route("/api/v1/openapi.json", get().to(json));
}

async fn html(reference: Data<Reference>) -> HttpResponse {
    HttpResponse::Ok().content_type(ContentType::html()).body(reference.html.clone())
}

async fn json(reference: Data<Reference>) -> HttpResponse {
    HttpResponse::Ok().content_type(ContentType::json()).body(reference.json.clone())
}

const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

fn page(doc: &Value) -> String {
    let title = esc(doc.pointer("/info/title").unwrap_or(&Value::Null).as_str().unwrap_or("API"));
    let version = esc(doc.pointer("/info/version").unwrap_or(&Value::Null).as_str().unwrap_or_default());
    let mut nav = String::new();
    let mut body = String::new();
    for tag in doc["tags"].as_array().into_iter().flatten() {
        let name = tag["name"].as_str().unwrap_or_default();
        write!(nav, r##"<a href="#tag-{0}">{0}</a>"##, esc(name)).unwrap_or_default();
        write!(
            body,
            r#"<section id="tag-{0}"><h2>{0}</h2><p class="muted">{1}</p>"#,
            esc(name),
            prose(tag["description"].as_str().unwrap_or_default())
        )
        .unwrap_or_default();
        for (path, item) in doc["paths"].as_object().into_iter().flatten() {
            for method in METHODS {
                let op = &item[method];
                let tagged = op["tags"].as_array().is_some_and(|tags| tags.iter().any(|t| t == name));
                if tagged {
                    operation(&mut body, method, path, op);
                }
            }
        }
        body.push_str("</section>");
    }
    write!(nav, r##"<a href="#schemas">schemas</a>"##).unwrap_or_default();
    body.push_str(r#"<section id="schemas"><h2>schemas</h2>"#);
    for (name, schema) in doc.pointer("/components/schemas").unwrap_or(&Value::Null).as_object().into_iter().flatten() {
        write!(body, r#"<div class="schema" id="schema-{0}"><h3>{0}</h3>"#, esc(name)).unwrap_or_default();
        if let Some(text) = schema["description"].as_str() {
            write!(body, "<p>{}</p>", prose(text)).unwrap_or_default();
        }
        match schema["properties"].as_object() {
            Some(properties) => {
                let required = schema["required"].as_array();
                body.push_str("<table>");
                for (field, property) in properties {
                    let needed = required.is_some_and(|r| r.iter().any(|f| f == field.as_str()));
                    row(&mut body, field, needed, property);
                }
                body.push_str("</table>");
            }
            None => {
                write!(body, "<p><code>{}</code></p>", kind(schema)).unwrap_or_default();
            }
        }
        body.push_str("</div>");
    }
    body.push_str("</section>");
    format!(
        r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} API reference</title><style>{STYLE}</style></head>
<body><nav><strong>{title} API</strong> <span class="muted">{version}</span>{nav}
<a href="/api/v1/openapi.json">openapi.json</a></nav><main><h1>{title} API reference</h1>
<p class="muted">Every route of <code>/api/v1</code>. A program sends an API key, made in Settings, as <code>Authorization: Bearer bento_…</code>. The routes marked “session only” need the <code>bento_session</code> cookie of someone signed in.</p>
{body}</main></body></html>"#
    )
}

fn operation(out: &mut String, method: &str, path: &str, op: &Value) {
    write!(
        out,
        r#"<div class="op" id="{id}"><h3><span class="method {method}">{upper}</span> <code>{path}</code></h3><p>{summary}</p>"#,
        id = esc(op["operationId"].as_str().unwrap_or_default()),
        upper = method.to_uppercase(),
        path = esc(path),
        summary = prose(op["summary"].as_str().unwrap_or_default()),
    ).unwrap_or_default();
    if let Some(text) = op["description"].as_str() {
        write!(out, r#"<p class="muted">{}</p>"#, prose(text)).unwrap_or_default();
    }
    if session_only(op) {
        out.push_str(r#"<p class="muted">Session only.</p>"#);
    }
    if let Some(parameters) = op["parameters"].as_array().filter(|p| !p.is_empty()) {
        out.push_str("<h4>Parameters</h4><table>");
        for parameter in parameters {
            let name = format!(
                "{} ({})",
                parameter["name"].as_str().unwrap_or_default(),
                parameter["in"].as_str().unwrap_or_default()
            );
            row(
                out,
                &name,
                parameter["required"] == true,
                &with_description(&parameter["schema"], &parameter["description"]),
            );
        }
        out.push_str("</table>");
    }
    if let Some(content) = op.pointer("/requestBody/content").unwrap_or(&Value::Null).as_object() {
        out.push_str("<h4>Body</h4><ul>");
        for (media, body) in content {
            write!(out, "<li><code>{}</code> {}</li>", esc(media), kind(&body["schema"])).unwrap_or_default();
        }
        out.push_str("</ul>");
    }
    out.push_str("<h4>Responses</h4><ul>");
    for (status, response) in op["responses"].as_object().into_iter().flatten() {
        let schema = response["content"].as_object().and_then(|c| c.values().next()).map(|m| kind(&m["schema"]));
        write!(
            out,
            "<li><code>{}</code> {} {}</li>",
            esc(status),
            prose(response["description"].as_str().unwrap_or_default()),
            schema.unwrap_or_default()
        )
        .unwrap_or_default();
    }
    out.push_str("</ul></div>");
}

/// Whether it takes someone signed in, and no API key.
fn session_only(op: &Value) -> bool {
    let ways = op["security"].as_array().map(Vec::as_slice).unwrap_or_default();
    let by = |name: &str| ways.iter().any(|way| way.get(name).is_some());
    by("session") && !by("api_key")
}

fn with_description(schema: &Value, description: &Value) -> Value {
    let mut schema = schema.clone();
    if let (Some(object), Some(text)) = (schema.as_object_mut(), description.as_str()) {
        object.insert("description".into(), text.into());
    }
    schema
}

fn row(out: &mut String, name: &str, required: bool, schema: &Value) {
    write!(
        out,
        "<tr><td><code>{}</code>{}</td><td>{}</td><td>{}</td></tr>",
        esc(name),
        if required { r#" <span class="req">required</span>"# } else { "" },
        kind(schema),
        prose(schema["description"].as_str().unwrap_or_default())
    )
    .unwrap_or_default();
}

/// A schema in a few words, with links to the named ones.
fn kind(schema: &Value) -> String {
    if let Some(reference) = schema["$ref"].as_str() {
        let name = esc(reference.rsplit('/').next().unwrap_or(reference));
        return format!(r##"<a href="#schema-{name}">{name}</a>"##);
    }
    if let Some(choices) = schema["oneOf"].as_array().or(schema["anyOf"].as_array()) {
        return choices.iter().map(kind).collect::<Vec<_>>().join(" | ");
    }
    if let Some(values) = schema["enum"].as_array() {
        return values.iter().map(|v| format!("<code>{}</code>", esc(&v.to_string()))).collect::<Vec<_>>().join(" | ");
    }
    let types: Vec<String> = match &schema["type"] {
        Value::String(one) => vec![one.clone()],
        Value::Array(many) => many.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    };
    let words: Vec<String> = types
        .iter()
        .map(|t| match t.as_str() {
            "array" => format!("array of {}", kind(&schema["items"])),
            "string" => match schema["format"].as_str() {
                Some(format) => format!("string ({})", esc(format)),
                None => "string".to_owned(),
            },
            other => esc(other),
        })
        .collect();
    if words.is_empty() { "any".to_owned() } else { words.join(" | ") }
}

/// A description: escaped, with its `code` spans.
fn prose(text: &str) -> String {
    esc(text)
        .split('`')
        .enumerate()
        .map(|(at, part)| if at % 2 == 1 { format!("<code>{part}</code>") } else { part.to_owned() })
        .collect()
}

fn esc(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

const STYLE: &str = "
:root{color-scheme:light dark;--bg:#08090a;--panel:#101112;--line:#23252a;--text:#f7f8f8;--muted:#8a8f98;--accent:#7170ff}
@media (prefers-color-scheme:light){:root{--bg:#fcfcfd;--panel:#f4f5f8;--line:#e0e1e6;--text:#1b1c1f;--muted:#6b6f76;--accent:#5e6ad2}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--text);font:14px/1.5 Inter,system-ui,sans-serif;display:flex}
nav{position:sticky;top:0;height:100vh;overflow:auto;width:220px;flex:none;padding:20px 16px;border-right:1px solid var(--line);display:flex;flex-direction:column;gap:4px}
nav a{color:var(--muted);text-decoration:none;padding:3px 8px;border-radius:6px}nav a:hover{background:var(--panel);color:var(--text)}
main{max-width:960px;padding:24px 40px;min-width:0}h1{font-size:24px;margin:0 0 4px}h2{font-size:18px;margin:40px 0 4px;text-transform:capitalize}
h3{font-size:14px;margin:0 0 4px;font-weight:600}h4{font-size:12px;color:var(--muted);margin:12px 0 4px;font-weight:500}
.muted{color:var(--muted)}a{color:var(--accent)}code{font:12px ui-monospace,SFMono-Regular,Menlo,monospace}
.op,.schema{background:var(--panel);border:1px solid var(--line);border-radius:8px;padding:14px 16px;margin:12px 0}
.method{display:inline-block;min-width:56px;font-size:11px;font-weight:600;text-align:center;border-radius:4px;padding:1px 6px;margin-right:4px}
.get{background:#1f3a2c;color:#4cb782}.post{background:#1f2c48;color:#7a9dff}.put,.patch{background:#3d321b;color:#f2c94c}.delete{background:#40201f;color:#eb5757}
table{border-collapse:collapse;width:100%}td{border-top:1px solid var(--line);padding:6px 8px 6px 0;vertical-align:top}td:first-child{white-space:nowrap}
ul{margin:0;padding-left:18px}.req{font-size:11px;color:var(--accent)}
@media (max-width:720px){nav{display:none}main{padding:16px}}";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_lists_every_route_and_escapes_what_it_shows() {
        let doc = serde_json::json!({
            "info": {"title": "Bento", "version": "1"},
            "tags": [{"name": "issues", "description": "Issues <of a team>, by `key`"}],
            "paths": {"/api/v1/issues/{id}": {"get": {
                "tags": ["issues"], "operationId": "read_issue", "summary": "Read one", "security": [{"session": []}],
                "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}],
                "responses": {"200": {"description": "It", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Issue"}}}}}
            }}},
            "components": {"schemas": {"Issue": {"type": "object", "required": ["title"],
                "properties": {"title": {"type": "string"}, "labels": {"type": "array", "items": {"type": ["string", "null"]}}}}}}
        });
        let html = page(&doc);
        assert!(html.contains(r#"<span class="method get">GET</span> <code>/api/v1/issues/{id}</code>"#));
        assert!(html.contains("Issues &lt;of a team&gt;, by <code>key</code>"), "never raw HTML from the document");
        assert!(html.contains(r##"<a href="#schema-Issue">Issue</a>"##));
        assert!(html.contains("array of string | null"));
        assert!(html.contains("Session only."));
        assert!(html.contains(r#"<code>title</code> <span class="req">required</span>"#));
    }

    #[test]
    fn every_route_of_bento_is_on_the_page() {
        let doc = serde_json::to_value(crate::openapi::document()).unwrap();
        let html = page(&doc);
        for (path, item) in doc["paths"].as_object().unwrap() {
            for method in METHODS.iter().filter(|m| item.get(**m).is_some()) {
                let id = item[*method]["operationId"].as_str().unwrap();
                assert!(html.contains(&format!(r#"id="{id}""#)), "{method} {path} has no tag listed in the document");
            }
        }
    }
}
