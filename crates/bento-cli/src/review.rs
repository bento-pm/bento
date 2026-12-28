//! Reading a merge request and deciding on it. An approval is of the commit that was read (ADR-0035), which `bt`
//! remembers from what `bt review` showed.

use std::collections::BTreeMap;

use aws_lc_rs::digest;
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use bento_sdk::types::diff::{Diff, DiffFile, commit, parse};
use bento_sdk::types::{
    AgentSession, AskMerge, CiStatus, Criterion, Decision, EvidenceResult, ExternalLink, Issue, LinkKind, LinkState,
    NewReview, ReviewNote, Side, Verdict, behind,
};
use serde_json::json;

use crate::config::{self, Shown, now};
use crate::out::{self, bold, dim, one, say, tell};
use crate::{Bt, Stop, Which, date, editor, given, word};

/// What the editor opens with, above the diff.
const HOW: &str = "Write under a line of the diff: it becomes a note on that line. Write above the first file: it is your \
                   text.\nThe lines that start with > are the diff: leave them, or delete those you do not need.";

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// The path, the line and the side of each line of a hunk. `None` for its `@@`.
fn places(file: &DiffFile) -> impl Iterator<Item = (&str, Option<(i32, Side)>)> {
    let (mut old, mut new) = (0_i32, 0_i32);
    file.hunks.lines().map(move |line| {
        if let Some(at) = line.strip_prefix("@@") {
            // `-12,3 +14,5`: where each side starts.
            let start = |sign: char| {
                let numbers = at.split_whitespace().find_map(|word| word.strip_prefix(sign))?;
                numbers.split(',').next()?.parse::<i32>().ok()
            };
            (old, new) = (start('-').unwrap_or_default(), start('+').unwrap_or_default());
            return (line, None);
        }
        let place = match line.chars().next() {
            Some('-') => Some((old, Side::Old)),
            // « \ No newline at end of file »
            Some('\\') => None,
            _ => Some((new, Side::New)),
        };
        if !line.starts_with(['+', '\\']) {
            old = old.saturating_add(1);
        }
        if !line.starts_with(['-', '\\']) {
            new = new.saturating_add(1);
        }
        (line, place)
    })
}

/// A path, a line and its side.
type Place<'a> = (&'a str, i32, Side);

/// Each line that goes to the editor, and where a note under it belongs.
fn quoted(diff: &Diff) -> Vec<(String, Option<Place<'_>>)> {
    let mut lines = Vec::new();
    for file in &diff.files {
        lines.push((format!("> {}", head(file)), None));
        for (line, place) in places(file) {
            lines.push((format!("> {line}"), place.map(|(n, side)| (file.path.as_str(), n, side))));
        }
    }
    lines
}

/// What the person wrote, as in an email: the lines that are no longer the diff.
fn written(diff: &Diff, text: &str) -> (String, Vec<ReviewNote>) {
    let quoted = quoted(diff);
    let mut left = quoted.as_slice();
    let mut place = None;
    let mut general = String::new();
    let mut notes: Vec<ReviewNote> = Vec::new();
    let mut fresh = false;
    let start = text.strip_prefix(HOW).unwrap_or(text);
    for line in start.lines() {
        // Some editors take the spaces off the ends of lines.
        let same = |(quote, _): &(String, _)| quote.trim_end() == line.trim_end();
        if line.starts_with('>')
            && let Some(at) = left.iter().position(same)
        {
            // Those deleted before it are passed over.
            let (_, rest) = left.split_at(at);
            if let Some(((_, found), rest)) = rest.split_first() {
                (place, left, fresh) = (*found, rest, true);
            }
            continue;
        }
        match (place, notes.last_mut()) {
            (None, _) => {
                general.push_str(line);
                general.push('\n');
            }
            (Some(_), Some(note)) if !fresh => {
                note.text.push('\n');
                note.text.push_str(line);
            }
            // The empty line someone leaves before they write.
            (Some(_), _) if line.trim().is_empty() => {}
            (Some((path, n, side)), _) => {
                notes.push(ReviewNote { path: path.to_owned(), line: n, side, text: line.to_owned() });
                fresh = false;
            }
        }
    }
    for note in &mut notes {
        note.text = note.text.trim().to_owned();
    }
    (general.trim().to_owned(), notes)
}

fn head(file: &DiffFile) -> String {
    format!("diff --git a/{0} b/{0}", file.path)
}

fn shown_diff<'a>(files: impl Iterator<Item = &'a DiffFile>) -> String {
    let one = |file: &DiffFile| {
        let binary = if file.binary { "A binary file: it does not show.\n" } else { "" };
        // A pager that colors diffs looks for these lines.
        let names = if file.hunks.is_empty() { String::new() } else { format!("--- a/{0}\n+++ b/{0}\n", file.path) };
        format!("{}\n{names}{binary}{}", bold(&one(&head(file))), out::diff(&file.hunks))
    };
    files.map(one).collect()
}

fn hashes(diff: &Diff) -> BTreeMap<String, String> {
    let hash = |file: &DiffFile| {
        let sum = digest::digest(&digest::SHA256, format!("{}{}", file.binary, file.hunks).as_bytes());
        BASE64_URL_SAFE_NO_PAD.encode(sum)
    };
    diff.files.iter().map(|file| (file.path.clone(), hash(file))).collect()
}

/// What the agent says of each criterion, as its word.
fn proofs(criteria: &[Criterion], run: Option<&AgentSession>, page: impl Fn(&str) -> String) -> String {
    let mut text = String::new();
    for criterion in criteria {
        let proof = run.and_then(|run| run.evidence.iter().find(|proof| proof.criterion == criterion.id));
        let Some(proof) = proof else {
            text.push_str(&format!("no proof     {}\n", one(&criterion.text)));
            continue;
        };
        let result = match proof.result {
            EvidenceResult::Met => "met",
            EvidenceResult::NotMet => "NOT MET",
            EvidenceResult::NotChecked => "not checked",
        };
        let mut late = String::new();
        late.push_str(if proof.outdated { ", on an earlier commit" } else { "" });
        late.push_str(if proof.reworded { ", for an earlier wording" } else { "" });
        text.push_str(&format!("{result:<12} {} ({}{late})\n", one(&criterion.text), word(&proof.kind)));
        text.extend(proof.text.trim().lines().map(|line| format!("             {}\n", dim(line))));
        let links = proof.url.clone().into_iter().chain(proof.attachment.as_deref().map(&page));
        text.extend(links.map(|url| format!("             {}\n", one(&url))));
    }
    text
}

/// What was decided while the agent worked, each with its reason.
fn decided(decisions: &[&Decision]) -> String {
    let mut text = String::new();
    for decision in decisions {
        let who = if decision.answered_by.is_some() { "A person answered: " } else { "" };
        text.push_str(&format!("- {who}{}\n", one(&decision.what)));
        for (what, said) in
            [("Asked", &decision.question), ("Because", &decision.why), ("Instead of", &decision.instead_of)]
        {
            text.extend(said.iter().map(|said| format!("  {}\n", dim(&format!("{what}: {}", one(said))))));
        }
    }
    text
}

/// A merge request, and what was read of it.
struct Read {
    issue: Issue,
    link: ExternalLink,
    /// The commit it is at.
    head: String,
    /// Under which name `bt` remembers it.
    key: String,
}

impl Bt {
    async fn merge_request(&self, which: &Which) -> Result<Read, Stop> {
        let issue = self.issue(which.issue.as_deref()).await?;
        let mut open = self.api.read_external_links(&self.ws, &issue.id).await?;
        open.retain(|link| {
            link.kind == LinkKind::MergeRequest
                && match &which.url {
                    Some(url) => &link.url == url,
                    None => matches!(link.state, Some(LinkState::Open | LinkState::Draft)),
                }
        });
        if open.len() > 1 {
            let urls: Vec<_> = open.iter().map(|link| one(&link.url)).collect();
            return Err(Stop::Usage(format!("Say which merge request, with --url: {}", urls.join(" "))));
        }
        let none = || Stop::Refused(format!("{} has no open merge request.", issue.identifier));
        let link = open.pop().ok_or_else(none)?;
        let unknown = || Stop::Refused("Bento does not know at which commit it is, so nothing can be decided.".into());
        let head = link.head.clone().ok_or_else(unknown)?;
        let key = format!("{} {}", self.profile.name, link.url);
        Ok(Read { issue, link, head, key })
    }

    /// The diff at the commit the merge request is at. `Err` says why there is none.
    async fn diff(&self, read: &Read) -> Result<Result<Diff, &'static str>, Stop> {
        let Some(id) = &read.link.attachment else { return Ok(Err("Bento does not have its diff")) };
        let files = self.api.read_attachments(&self.ws, &read.issue.id).await?;
        let at = files.iter().find(|file| &file.id == id).and_then(|file| commit(&file.file_name));
        if !at.is_some_and(|sha| read.head.starts_with(sha) || sha.starts_with(&read.head)) {
            return Ok(Err("Bento has the diff of an earlier commit only"));
        }
        let bytes = self.api.download_attachment(&self.ws, id).await?;
        let diff = parse(&String::from_utf8_lossy(&bytes));
        Ok(if diff.too_large { Err("Its diff is too large for Bento") } else { Ok(diff) })
    }

    pub async fn review(&self, which: &Which, edit: bool) -> Result<(), Stop> {
        let read = self.merge_request(which).await?;
        let (issue, link) = (&read.issue, &read.link);
        let criteria = self.api.read_criteria(&self.ws, &issue.id).await?;
        let runs = self.api.read_agent_sessions(&self.ws, &issue.id).await?;
        let run = runs.iter().find(|run| Some(&run.id) == link.session.as_ref());
        let decisions: Vec<_> = behind(&runs, link).into_iter().rev().flat_map(|run| &run.decisions).collect();
        let mut reviews = self.api.read_reviews(&self.ws, &issue.id).await?;
        reviews.retain(|review| review.url == link.url);
        let diff = self.diff(&read).await?;

        if self.json {
            let files = diff.as_ref().ok().map(|diff| {
                let file = |f: &DiffFile| json!({ "path": f.path, "added": f.added, "removed": f.removed, "binary": f.binary, "diff": f.hunks });
                diff.files.iter().map(file).collect::<Vec<_>>()
            });
            say(&out::json(&json!({
                "issue": issue, "criteria": criteria, "session": run, "link": link, "reviews": reviews, "files": files,
                "decisions": decisions,
            })));
        } else {
            let page = |id: &str| format!("{}/api/v1/workspaces/{}/attachments/{id}/preview", self.server, self.ws);
            let mut text = format!("{} {}\n{}\n", bold(&issue.identifier), bold(&one(&issue.title)), one(&link.url));
            let ci =
                if link.ci_status == CiStatus::None { "no CI".into() } else { format!("CI {}", word(&link.ci_status)) };
            text.push_str(&format!("at {} · {ci}\n", short(&read.head)));
            if !criteria.is_empty() {
                text.push_str(&format!("\n{}\n", bold("Says the agent, of what it must do")));
                text.push_str(&proofs(&criteria, run, page));
            }
            if let Some(said) = run.and_then(|run| run.summary.as_deref()) {
                text.push_str(&format!("\n{}\n{}\n", bold("Its summary"), said.trim()));
            }
            if !decisions.is_empty() {
                text.push_str(&format!("\n{}\n{}", bold("Decided on the way"), decided(&decisions)));
            }
            for review in &reviews {
                let old = if review.outdated || review.replaced { ", no longer counts" } else { "" };
                let via = review.via.as_ref().map(|via| format!(", through {}", one(via))).unwrap_or_default();
                let at = short(&review.head);
                text.push_str(&format!("\n{} at {at}, {}{via}{old}", word(&review.verdict), date(&review.created_at)));
            }
            if let Ok(diff) = &diff {
                let sum = |of: fn(&DiffFile) -> usize| diff.files.iter().map(of).fold(0_usize, usize::saturating_add);
                let (added, removed) = (sum(|file| file.added), sum(|file| file.removed));
                text.push_str(&format!("\n{} files, +{added} -{removed}\n", diff.files.len()));
            }
            say(&text);
        }
        let diff = match diff {
            Ok(diff) => diff,
            Err(why) => {
                let url = one(&link.url);
                tell(&format!("\n{why}: read it at {url}, then decide with --head {}", short(&read.head)));
                return Ok(());
            }
        };
        // What they wrote and did not send stays, as long as it is of this commit.
        let kept = config::shown(&read.key)?.filter(|old| old.head == read.head).unwrap_or_default();
        let (mut text, mut notes) = (kept.text, kept.notes);
        if edit {
            let lines: Vec<_> = quoted(&diff).into_iter().map(|(line, _)| line).collect();
            (text, notes) = written(&diff, &editor(&format!("{HOW}\n\n{}\n", lines.join("\n")))?);
            let count = notes.len();
            tell(&format!("{count} notes kept. Send them with: bt changes {0}, or bt approve {0}", issue.identifier));
        } else if !self.json {
            out::page(&shown_diff(diff.files.iter()));
        }
        config::show(&read.key, Shown { head: read.head, at: now(), files: hashes(&diff), text, notes })
    }

    /// That what they decide on is what they read. Else shows what is new, which is then read.
    async fn was_read(&self, read: &Read, given: Option<&str>) -> Result<Shown, Stop> {
        let shown = config::shown(&read.key)?;
        let (name, now_at) = (&read.issue.identifier, short(&read.head));
        if let Some(given) = given {
            if given.len() < 7 || !read.head.starts_with(given) {
                return Err(Stop::Refused(format!("It is at {}, not at {}.", read.head, one(given))));
            }
            return Ok(shown.filter(|shown| shown.head == read.head).unwrap_or_default());
        }
        let Some(shown) = shown else {
            return Err(Stop::Usage(format!(
                "Read it first, with bt review {name}, or say what you read with --head."
            )));
        };
        if shown.head == read.head {
            return Ok(shown);
        }
        let was = short(&shown.head);
        for note in &shown.notes {
            tell(&format!("Your note at {was}, not sent: {}:{} {}", one(&note.path), note.line, one(&note.text)));
        }
        let diff = self.diff(read).await?.map_err(|why| {
            Stop::Refused(format!(
                "It was at {was} when you read it and is at {now_at} now. {why}: read it on the forge."
            ))
        })?;
        let files = hashes(&diff);
        let new = diff.files.iter().filter(|file| shown.files.get(&file.path) != files.get(&file.path));
        let gone = shown.files.keys().filter(|path| !files.contains_key(*path));
        let gone: String = gone.map(|path| format!("No longer changed: {}\n", one(path))).collect();
        out::page(&format!("{}{gone}", shown_diff(new)));
        let next = Shown { head: read.head.clone(), at: now(), files, text: shown.text, notes: Vec::new() };
        config::show(&read.key, next)?;
        Err(Stop::Refused(format!(
            "It was at {was} when you read it and is at {now_at} now. The files that changed since are above: \
             run this again to decide on them."
        )))
    }

    /// `message`: on top of what was written in the editor.
    async fn decide(&self, which: &Which, verdict: Verdict, message: String, head: Option<&str>) -> Result<Read, Stop> {
        let read = self.merge_request(which).await?;
        let shown = self.was_read(&read, head).await?;
        let text = [shown.text.as_str(), message.trim()].join("\n\n").trim().to_owned();
        if verdict == Verdict::ChangesRequested && text.is_empty() && shown.notes.is_empty() {
            return Err(Stop::Usage("Say what to change, with -m or bt review --edit.".into()));
        }
        let review = NewReview {
            url: read.link.url.clone(),
            head: read.head.clone(),
            verdict,
            text,
            notes: shown.notes.clone(),
        };
        let sent = self.api.submit_review(&self.ws, &read.issue.id, &review).await.map_err(not_allowed)?;
        if !shown.head.is_empty() {
            // Sent: only what was read stays, to tell what the next push changes.
            config::show(&read.key, Shown { text: String::new(), notes: Vec::new(), ..shown })?;
        }
        self.answer(&sent, || {
            let done = format!("{} is {} at {}.", bold(&read.issue.identifier), word(&verdict), short(&read.head));
            match (&sent.session, sent.not_sent_back) {
                (Some(_), _) => format!("{done} The agent is back to work."),
                (None, Some(why)) => format!("{done} The agent was not sent back: {}.", word(&why)),
                (None, None) => done,
            }
        });
        Ok(read)
    }

    pub async fn approve(&self, which: &Which, head: Option<&str>, merge: bool) -> Result<(), Stop> {
        let read = self.decide(which, Verdict::Approved, String::new(), head).await?;
        if merge { self.ask_merge(&read).await } else { Ok(()) }
    }

    pub async fn changes(&self, which: &Which, message: Option<String>, head: Option<&str>) -> Result<(), Stop> {
        let message = message.map(given).transpose()?.unwrap_or_default();
        self.decide(which, Verdict::ChangesRequested, message, head).await.map(|_| ())
    }

    pub async fn merge(&self, which: &Which) -> Result<(), Stop> {
        // The server refuses a commit whose last review does not approve it.
        self.ask_merge(&self.merge_request(which).await?).await
    }

    async fn ask_merge(&self, read: &Read) -> Result<(), Stop> {
        let ask = AskMerge { url: read.link.url.clone(), head: read.head.clone() };
        let link = self.api.ask_merge(&self.ws, &read.issue.id, &ask).await.map_err(not_allowed)?;
        self.answer(&link, || {
            format!(
                "Asked to merge {} at {}: the forge has the last word.",
                bold(&read.issue.identifier),
                short(&read.head)
            )
        });
        Ok(())
    }
}

/// A refusal for want of the right says how to get it.
fn not_allowed(e: bento_sdk::Error) -> Stop {
    match e {
        bento_sdk::Error::Api { status, message } if status.as_u16() == 403 => {
            Stop::Refused(format!("{message} For bt: bt login --review <server>"))
        }
        other => other.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -10,3 +10,3 @@ fn a()\n same\n-old\n+new\n > quote\n\
                        diff --git a/b.rs b/b.rs\n@@ -1 +1,2 @@\n same\n+new\n";

    fn note(path: &str, line: i32, side: Side, text: &str) -> ReviewNote {
        ReviewNote { path: path.into(), line, side, text: text.into() }
    }

    #[test]
    fn what_is_written_under_a_line_is_a_note_on_it() {
        let diff = parse(DIFF);
        let lines: Vec<_> = quoted(&diff).into_iter().map(|(line, _)| line).collect();
        let untouched = format!("{HOW}\n\n{}\n", lines.join("\n"));
        assert_eq!(written(&diff, &untouched), (String::new(), vec![]));

        let edited = untouched
            .replacen("\n\n> diff", "\n\nAlmost there.\n> diff", 1)
            .replacen("> -old\n", "> -old\nWhy drop it?\n\n> not of the diff\n", 1)
            // Lines deleted on the way, and one whose last space the editor took.
            .replacen(">  > quote\n> diff --git a/b.rs b/b.rs\n> @@ -1 +1,2 @@\n", "", 1);
        let edited = format!("{}\n\nAdd a test.\n", edited.trim_end());
        let (text, notes) = written(&diff, &edited);
        assert_eq!(text, "Almost there.");
        let wanted = [
            note("a.rs", 11, Side::Old, "Why drop it?\n\n> not of the diff"),
            note("b.rs", 2, Side::New, "Add a test."),
        ];
        assert_eq!(notes, wanted);
    }

    #[test]
    fn a_push_is_seen_file_by_file() {
        let (before, after) =
            (hashes(&parse(DIFF)), hashes(&parse(&DIFF.replace("+1,2 @@\n same\n+new", "+1,2 @@\n same\n+newer"))));
        assert_eq!(before["a.rs"], after["a.rs"]);
        assert_ne!(before["b.rs"], after["b.rs"]);
    }
}
