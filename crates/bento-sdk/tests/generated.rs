//! Writes `src/generated.rs` from `openapi.json`: a method of `Client` for each route a key may use (ADR-0006).
//! Fails when the file is older than `openapi.json`; `BENTO_SDK_WRITE=1` writes it, as `task sdk` does.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "a generator run as a test: it stops at what openapi.json says that it cannot write"
)]

use std::fmt::Write as _;

use serde_json::Value;

const SPEC: &str = include_str!("../../../openapi.json");
const OUT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/generated.rs");

fn schema_name(reference: &str) -> String {
    let name = reference.rsplit('/').next().unwrap();
    format!("bento_api::{name}")
}

/// What a JSON schema is in Rust: a type of `bento_api`, a `String`, a `Vec` of one, or `None` for nothing.
fn rust_type(schema: &Value) -> Option<String> {
    if let Some(reference) = schema["$ref"].as_str() {
        return Some(schema_name(reference));
    }
    if schema["type"] == "array" {
        return Some(format!("Vec<{}>", rust_type(&schema["items"])?));
    }
    if schema["type"] == "string" {
        return Some("String".to_owned());
    }
    if schema.is_null() || schema["type"] == "null" {
        return None;
    }
    panic!("no Rust type for {schema}")
}

fn doc(out: &mut String, text: &str) {
    for line in text.lines() {
        if line.is_empty() { out.push_str("    ///\n") } else { writeln!(out, "    /// {line}").unwrap() }
    }
}

struct Param {
    name: String,
    rust: String,
    required: bool,
    description: String,
    /// A type of `bento_api`, sent as the name serde gives it.
    named: bool,
}

fn param(p: &Value) -> Param {
    let name = p["name"].as_str().unwrap().to_owned();
    let required = p["required"].as_bool().unwrap_or(false);
    if let Some(reference) = p["schema"]["$ref"].as_str() {
        assert!(required || p["in"] == "query", "an optional {name} of a type of bento_api in the path");
        let description = p["description"].as_str().unwrap_or_default().to_owned();
        let rust = if required { schema_name(reference) } else { format!("Option<{}>", schema_name(reference)) };
        return Param { name, rust, required, description, named: true };
    }
    let rust = match (p["schema"]["type"].as_str(), p["schema"]["format"].as_str()) {
        (Some("string"), _) => "&str",
        (Some("boolean"), _) => "bool",
        (Some("integer"), Some("int64")) => "i64",
        (Some("integer"), Some("int32")) => "u32",
        other => panic!("no Rust type for the parameter {name}: {other:?}"),
    };
    let rust = if required { rust.to_owned() } else { format!("Option<{rust}>") };
    Param { name, rust, required, description: p["description"].as_str().unwrap_or_default().to_owned(), named: false }
}

fn generate() -> String {
    let spec: Value = serde_json::from_str(SPEC).unwrap();
    let mut out = String::from(
        "// Written by tests/generated.rs from openapi.json. Do not edit: run `task sdk`.\n\n\
         use bytes::Bytes;\nuse reqwest::Method;\n\nuse crate::{Client, Result, segment};\n\nimpl Client {\n",
    );
    let mut names = Vec::new();
    for (path, methods) in spec["paths"].as_object().unwrap() {
        for (method, op) in methods.as_object().unwrap() {
            let keyed = op["security"].as_array().into_iter().flatten().any(|s| s.get("api_key").is_some());
            let websocket = op["description"].as_str().unwrap_or_default().starts_with("A WebSocket");
            if !keyed || websocket {
                continue;
            }
            let name = op["operationId"].as_str().unwrap().to_owned();
            assert!(!names.contains(&name), "two routes are named {name}");
            names.push(name.clone());

            let params: Vec<Param> = op["parameters"].as_array().into_iter().flatten().map(param).collect();
            let (in_path, in_query): (Vec<_>, Vec<_>) =
                op["parameters"].as_array().into_iter().flatten().zip(&params).partition(|(p, _)| p["in"] == "path");

            // The body: JSON of a type of bento_api, maybe `null`, or bytes.
            let body = op["requestBody"]["content"].as_object().map(|content| {
                let (kind, media) = content.iter().next().unwrap();
                if kind == "application/octet-stream" {
                    return ("body: impl Into<reqwest::Body>".to_owned(), ".body(body)".to_owned());
                }
                let schema = &media["schema"];
                match schema["oneOf"].as_array() {
                    Some(either) => {
                        let some = either.iter().find_map(rust_type).unwrap();
                        (format!("body: Option<&{some}>"), ".json(&body)".to_owned())
                    }
                    None => (format!("body: &{}", rust_type(schema).unwrap()), ".json(body)".to_owned()),
                }
            });

            // The answer of the first 2xx: JSON, bytes, or nothing.
            let (_, answer) =
                op["responses"].as_object().unwrap().iter().find(|(code, _)| code.starts_with('2')).unwrap();
            let (returns, read) = match answer["content"].as_object().and_then(|c| c.iter().next()) {
                Some((kind, media)) if kind == "application/json" => match rust_type(&media["schema"]) {
                    Some(rust) => (rust, "json"),
                    None => ("()".to_owned(), "nothing"),
                },
                Some(_) => ("Bytes".to_owned(), "bytes"),
                None => ("()".to_owned(), "nothing"),
            };

            doc(&mut out, op["summary"].as_str().unwrap_or(&name));
            if let Some(description) = op["description"].as_str() {
                out.push_str("    ///\n");
                doc(&mut out, description);
            }
            if !params.is_empty() {
                out.push_str("    ///\n");
                for p in &params {
                    writeln!(out, "    /// - `{}`: {}", p.name, p.description).unwrap();
                }
            }
            writeln!(out, "    ///\n    /// `{} {path}`", method.to_uppercase()).unwrap();
            let mut args: Vec<String> = params.iter().map(|p| format!("{}: {}", p.name, p.rust)).collect();
            if let Some((arg, _)) = &body {
                args.push(arg.clone());
            }
            // One argument per parameter of the route, as the spec lists them.
            if args.len() >= 7 {
                out.push_str("    #[expect(clippy::too_many_arguments, reason = \"one per query parameter\")]\n");
            }
            let args = args.iter().map(|a| format!(", {a}")).collect::<String>();
            writeln!(out, "    pub async fn {name}(&self{args}) -> Result<{returns}> {{").unwrap();

            let segments: Vec<String> = in_path
                .iter()
                .map(|(_, p)| {
                    if p.named {
                        format!("{0} = segment(&crate::name(&{0}))", p.name)
                    } else {
                        format!("{0} = segment({0})", p.name)
                    }
                })
                .collect();
            let url = if segments.is_empty() {
                format!("\"{path}\"")
            } else {
                format!("&format!(\"{path}\", {})", segments.join(", "))
            };
            let verb = method.to_uppercase();
            write!(out, "        let request = self.request(Method::{verb}, {url})").unwrap();
            if !in_query.is_empty() {
                let pairs: Vec<String> = in_query
                    .iter()
                    .map(|(_, p)| {
                        if p.named && p.required {
                            format!("Some((\"{0}\", crate::name(&{0})))", p.name)
                        } else if p.named {
                            format!("{0}.map(|v| (\"{0}\", crate::name(&v)))", p.name)
                        } else if p.required {
                            format!("Some((\"{0}\", {0}.to_string()))", p.name)
                        } else {
                            format!("{0}.map(|v| (\"{0}\", v.to_string()))", p.name)
                        }
                    })
                    .collect();
                write!(out, ".query(&[{}].into_iter().flatten().collect::<Vec<_>>())", pairs.join(", ")).unwrap();
            }
            if let Some((_, send)) = &body {
                out.push_str(send);
            }
            let read = if read == "nothing" {
                "Self::bytes(request).await.map(drop)".to_owned()
            } else {
                format!("Self::{read}(request).await")
            };
            writeln!(out, ";\n        {read}\n    }}\n").unwrap();
        }
    }
    out.truncate(out.trim_end().len());
    out.push_str("\n}\n");
    out
}

#[test]
fn the_client_is_written_from_openapi_json() {
    let code = generate();
    if std::env::var_os("BENTO_SDK_WRITE").is_some() {
        std::fs::write(OUT, &code).unwrap();
        return;
    }
    let written = std::fs::read_to_string(OUT).unwrap_or_default();
    assert!(written == code, "src/generated.rs is older than openapi.json: run `task sdk`");
}
