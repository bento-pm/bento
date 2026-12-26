//! `bento-import`: brings a backlog from Linear, Jira, GitHub, a CSV file or a Bento export into a Bento team (#241,
//! #245). Like
//! `bento-git` (ADR-0021), it is outside the server and writes through the public API as one key. It only says what
//! it would do, unless given `--apply`; a second run updates what the first made (ADR-0022).

mod apply;
mod source;

use std::process::ExitCode;

use crate::apply::{Sdk, Summary};
use crate::source::{Csv, Item};

const USAGE: &str = "\
Usage: bento-import <source> <from> --team <KEY> [--column <field>=<header>]... [--url <template>]
                    [--from-team <KEY>] [--apply]

  <source> <from>   linear <file.csv>, jira <file.csv>, csv <file.csv>, github <owner/name>,
                    or bento <export.tar.gz> (an export of a Bento workspace)
  --team KEY        the Bento team the issues go to
  --column f=H      for csv: the header of each field (id and title needed), such as --column title=Name
                    Fields: id, title, description, state, category, priority, labels, estimate, due_date,
                    assignee, url, comments
  --url TEMPLATE    the address of each issue where it comes from, {id} replaced by its id, such as
                    https://acme.atlassian.net/browse/{id}: it becomes a link on the Bento issue
  --from-team KEY   for bento: the team of the export to read, when it has several; --team's key otherwise
  --apply           write; without it, only print what would be written

Environment: BENTO_URL, BENTO_API_KEY (a key that may write in the team), GITHUB_TOKEN (for github, optional)";

#[derive(Debug, thiserror::Error)]
enum Failed {
    #[error("{0}\n\n{USAGE}")]
    Usage(String),
    #[error("{0} is not set")]
    Env(&'static str),
    #[error("cannot read {0}: {1}")]
    File(String, std::io::Error),
    #[error(transparent)]
    Source(#[from] source::SourceError),
    #[error("Bento: {0}")]
    Bento(#[from] bento_sdk::Error),
    #[error(transparent)]
    Import(#[from] apply::ImportError),
}

struct Args {
    source: String,
    from: String,
    team: String,
    from_team: Option<String>,
    columns: Vec<(String, String)>,
    url: Option<String>,
    apply: bool,
}

fn args(mut args: impl Iterator<Item = String>) -> Result<Args, Failed> {
    let usage = |message: &str| Failed::Usage(message.to_owned());
    let (mut positional, mut team, mut columns, mut url, mut apply) = (Vec::new(), None, Vec::new(), None, false);
    let mut from_team = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--apply" => apply = true,
            "--team" => team = Some(args.next().ok_or_else(|| usage("--team needs a key"))?),
            "--from-team" => from_team = Some(args.next().ok_or_else(|| usage("--from-team needs a key"))?),
            "--url" => url = Some(args.next().ok_or_else(|| usage("--url needs a template"))?),
            "--column" => {
                let pair = args.next().ok_or_else(|| usage("--column needs field=header"))?;
                let (field, header) = pair.split_once('=').ok_or_else(|| usage("--column needs field=header"))?;
                columns.push((field.trim().to_owned(), header.trim().to_owned()));
            }
            "-h" | "--help" => return Err(usage("")),
            other if other.starts_with("--") => return Err(Failed::Usage(format!("no option {other}"))),
            _ => positional.push(arg),
        }
    }
    let mut positional = positional.into_iter();
    let (Some(source), Some(from), None) = (positional.next(), positional.next(), positional.next()) else {
        return Err(usage("name a source and what to read"));
    };
    let team = team.ok_or_else(|| usage("--team is needed"))?;
    if !columns.is_empty() && source != "csv" {
        return Err(usage("--column is for csv only"));
    }
    if from_team.is_some() && source != "bento" {
        return Err(usage("--from-team is for bento only"));
    }
    Ok(Args { source, from, team, from_team, columns, url, apply })
}

async fn items(args: &Args) -> Result<Vec<Item>, Failed> {
    let csv = match args.source.as_str() {
        "github" => {
            let token = std::env::var("GITHUB_TOKEN").ok().filter(|token| !token.is_empty());
            return Ok(source::github(&args.from, token.as_deref()).await?);
        }
        "bento" => {
            let file = std::fs::File::open(&args.from).map_err(|e| Failed::File(args.from.clone(), e))?;
            return Ok(source::bento(file, args.from_team.as_deref().unwrap_or(&args.team))?);
        }
        "linear" => Csv::linear(args.url.clone()),
        "jira" => Csv::jira(args.url.clone()),
        "csv" => Csv::generic(args.columns.clone(), args.url.clone()).map_err(Failed::Usage)?,
        other => return Err(Failed::Usage(format!("no source {other:?}"))),
    };
    let file = std::fs::File::open(&args.from).map_err(|e| Failed::File(args.from.clone(), e))?;
    Ok(csv.read(file)?)
}

async fn main_() -> Result<(), Failed> {
    let args = args(std::env::args().skip(1))?;
    let items = items(&args).await?;
    let env = |name: &'static str| std::env::var(name).ok().filter(|v| !v.is_empty()).ok_or(Failed::Env(name));
    let client = bento_sdk::Client::new(env("BENTO_URL")?, env("BENTO_API_KEY")?)?;
    let workspace = client.read_account().await?.current_workspace.unwrap_or_default();
    let teams = client.read_teams(&workspace).await?;
    let Some(team) = teams.into_iter().find(|team| team.key.eq_ignore_ascii_case(&args.team)) else {
        return Err(Failed::Usage(format!("the key sees no team {}", args.team)));
    };
    let sdk = Sdk { client, workspace, team: team.id };
    let Summary { created, updated, unchanged, trashed, comments, labels } =
        apply::run(&sdk, &items, args.apply).await?;
    let verb = if args.apply { "" } else { "to be " };
    println!(
        "\n{} read: {created} {verb}created, {updated} {verb}updated, {unchanged} unchanged, {trashed} in the trash \
         (left there); {comments} comments and {labels} labels {verb}added.",
        items.len()
    );
    if !args.apply {
        println!("Nothing was written: run again with --apply.");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    match main_().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bento-import: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Args, Failed> {
        args(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn arguments() {
        let ok = parse("csv a.csv --team eng --column id=N --column title=Name --apply").unwrap();
        assert_eq!((ok.source.as_str(), ok.from.as_str(), ok.team.as_str(), ok.apply), ("csv", "a.csv", "eng", true));
        assert_eq!(ok.columns, [("id".to_owned(), "N".to_owned()), ("title".into(), "Name".into())]);
        assert!(!parse("jira a.csv --team eng").unwrap().apply, "a dry run unless told");
        assert!(parse("jira a.csv").is_err(), "no team");
        assert!(parse("jira --team eng").is_err(), "no file");
        assert!(parse("jira a.csv --team eng --column id=N").is_err(), "columns are for csv");
        assert!(parse("jira a.csv --team eng --force").is_err());
        assert_eq!(parse("bento x.tar.gz --team new --from-team eng").unwrap().from_team.as_deref(), Some("eng"));
        assert!(parse("jira a.csv --team eng --from-team ops").is_err(), "from-team is for bento");
    }
}
