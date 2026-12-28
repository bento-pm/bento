//! `bt why`: from a line to its reasons (#317). git says here which commits brought it: only their ids, and the issues
//! their messages name when Bento does not know them, go to the server.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use bento_sdk::Error;
use bento_sdk::types::rules::{WHY_COMMITS_MAX, issue_keys};
use bento_sdk::types::{Decision, Issue, Why};
use serde::Serialize;

use crate::agents::{Names, name};
use crate::hand::git_at;
use crate::out::{bold, dim, one, tell};
use crate::{Bt, Stop, date};

/// How many issues that only a message names are looked for.
const GUESSES_MAX: usize = 20;
/// Windows takes 32 767 characters for a whole command line.
const COMMITS_AT_ONCE: usize = 500;

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Line {
    line: usize,
    commit: String,
    text: String,
}

#[derive(Serialize)]
struct Commit {
    id: String,
    author: String,
    /// `2026-12-31`
    date: String,
    summary: String,
    #[serde(skip)]
    at: i64,
    #[serde(skip)]
    message: String,
}

/// An issue that the message of commits names, and nothing else links to them.
#[derive(Serialize)]
struct Guess {
    commits: Vec<String>,
    issue: Issue,
}

#[derive(Serialize)]
struct Found {
    file: String,
    lines: Vec<Line>,
    /// The last one first.
    commits: Vec<Commit>,
    why: Vec<Why>,
    guesses: Vec<Guess>,
    /// The commits nothing is known of.
    unknown: Vec<String>,
}

/// `src/a.rs:12` and `src/a.rs:12-20`, as a file and the lines git takes. A file of that very name wins.
fn place(given: &str) -> (&str, Option<String>) {
    let whole = (given, None);
    if Path::new(given).exists() {
        return whole;
    }
    let Some((file, lines)) = given.rsplit_once(':') else { return whole };
    let (from, to) = lines.split_once(['-', ',']).unwrap_or((lines, lines));
    match (from.parse::<usize>(), to.parse::<usize>()) {
        (Ok(from), Ok(to)) => (file, Some(format!("{from},{to}"))),
        _ => whole,
    }
}

/// What `git blame --porcelain` says: the lines, and the commits where the history starts.
fn blamed(said: &str) -> (Vec<Line>, HashSet<String>) {
    let (mut lines, mut starts) = (Vec::<Line>::new(), HashSet::new());
    let mut is_head = true;
    for row in said.lines() {
        if let Some(text) = row.strip_prefix('\t') {
            if let Some(last) = lines.last_mut() {
                text.clone_into(&mut last.text);
            }
            is_head = true;
        } else if is_head {
            let mut words = row.split(' ');
            let commit = words.next().unwrap_or_default().to_owned();
            let line = words.nth(1).and_then(|line| line.parse().ok()).unwrap_or_default();
            lines.push(Line { line, commit, text: String::new() });
            is_head = false;
        } else if row == "boundary" {
            starts.extend(lines.last().map(|last| last.commit.clone()));
        }
    }
    (lines, starts)
}

/// The commits, the last one first.
fn commits(at: &Path, ids: &[&str]) -> Result<Vec<Commit>, Stop> {
    let mut all = Vec::new();
    for ids in ids.chunks(COMMITS_AT_ONCE) {
        let mut args =
            vec!["log", "--no-walk", "--no-show-signature", "--format=%H%x1f%ct%x1f%cs%x1f%an%x1f%s%x1f%B%x1e"];
        args.extend(ids);
        for row in git_at(Some(at), &args)?.split('\u{1e}') {
            let mut parts = row.trim_start().splitn(6, '\u{1f}');
            let mut next = || parts.next().unwrap_or_default().to_owned();
            let (id, time) = (next(), next());
            if !id.is_empty() {
                let (date, author, summary, message) = (next(), next(), next(), next());
                all.push(Commit { id, author, date, summary, at: time.parse().unwrap_or_default(), message });
            }
        }
    }
    all.sort_by_key(|commit| std::cmp::Reverse(commit.at));
    Ok(all)
}

fn row(label: &str, text: &str) -> String {
    format!("  {} {}\n", dim(&format!("{label:<9}")), one(text))
}

fn decided(decision: &Decision, names: &Names) -> String {
    let mut text = match &decision.answered_by {
        None => row("Decided", &decision.what),
        Some(by) => {
            let by = names.get(by).map_or("a person", String::as_str);
            row("Answered", &format!("{} ({by}, {})", decision.what, date(&decision.created_at)))
        }
    };
    let rest = [("Asked", &decision.question), ("Because", &decision.why), ("Instead of", &decision.instead_of)];
    for (what, said) in rest {
        text.extend(said.iter().map(|said| row("", &format!("{what}: {said}"))));
    }
    text
}

/// All there is on one merge request.
fn told(why: &Why, names: &Names) -> String {
    let mut text = format!("{} {}\n", bold(&why.identifier), bold(&one(&why.title)));
    for criterion in &why.criteria {
        text.push_str(&row("Done when", &criterion.text));
    }
    let by = why.sessions.last().map(|last| {
        let rounds = why.sessions.len();
        let rounds = if rounds == 1 { String::new() } else { format!(", in {rounds} rounds") };
        format!("{}{rounds}", name(names, &last.agent))
    });
    let approved = why.approval.as_ref().map(|review| match (&review.rule, &review.author) {
        (Some(rule), _) => format!("approved by the rule \"{}\", nobody looked", one(&rule.name)),
        (None, author) => {
            let author = author.as_ref().and_then(|author| names.get(author));
            format!("approved by {}", author.map_or("a person", String::as_str))
        }
    });
    let facts: Vec<_> = by.into_iter().chain(approved).chain([why.link.url.clone()]).collect();
    text.push_str(&row("Done by", &facts.join(" · ")));
    let mut decisions = why.sessions.iter().flat_map(|run| &run.decisions).peekable();
    if decisions.peek().is_none() {
        text.push_str(&row("Decided", "nothing was written down"));
    }
    text.extend(decisions.map(|decision| decided(decision, names)));
    text
}

impl Found {
    fn count(&self, commits: &[String]) -> String {
        match self.lines.iter().filter(|line| commits.contains(&line.commit)).count() {
            1 => "1 line".into(),
            lines => format!("{lines} lines"),
        }
    }

    fn commit(&self, id: &str) -> String {
        let short = id.get(..7).unwrap_or(id);
        let known = self.commits.iter().find(|commit| commit.id == id);
        known
            .map_or_else(|| short.to_owned(), |c| format!("{short} {} {}: {}", c.date, one(&c.author), one(&c.summary)))
    }

    /// A few lines, with all there is on them.
    fn lines(&self, names: &Names) -> String {
        let mut text = match self.lines.as_slice() {
            [only] => format!("{}:{}  {}\n", one(&self.file), only.line, only.text.trim()),
            all => format!("{}, {} lines\n", one(&self.file), all.len()),
        };
        text.extend(self.why.iter().map(|why| format!("\n{}", told(why, names))));
        for Guess { commits, issue } in &self.guesses {
            text.push_str(&format!("\n{} {}\n", bold(&issue.identifier), bold(&one(&issue.title))));
            text.push_str(&row("A guess", "only the message of the commit names this issue"));
            text.extend(commits.iter().map(|id| row("Commit", &self.commit(id))));
        }
        for id in &self.unknown {
            text.push_str(&format!("\n{}\nBento does not know why: no issue leads to this commit.\n", self.commit(id)));
        }
        text
    }

    /// A whole file: its issues, the last one first.
    fn summary(&self, names: &Names) -> String {
        let mut text = format!("{}, {} lines\n", one(&self.file), self.lines.len());
        for why in &self.why {
            let count = self.count(&why.commits);
            text.push_str(&format!("\n{} {} {}\n", bold(&why.identifier), one(&why.title), dim(&count)));
            text.extend(why.sessions.iter().flat_map(|run| &run.decisions).map(|decision| decided(decision, names)));
        }
        for Guess { commits, issue } in &self.guesses {
            let count = format!("{}, a guess from the message of the commit", self.count(commits));
            text.push_str(&format!("\n{} {} {}\n", bold(&issue.identifier), one(&issue.title), dim(&count)));
        }
        if !self.unknown.is_empty() {
            text.push_str(&format!("\nBento does not know why for {}, from:\n", self.count(&self.unknown)));
            text.extend(self.unknown.iter().map(|id| format!("  {}\n", self.commit(id))));
        }
        text
    }
}

impl Bt {
    pub async fn why(&self, given: &str) -> Result<(), Stop> {
        let (file, range) = place(given);
        let path = Path::new(file);
        // From its own folder: it may be in another repository than this one.
        let at = path.parent().filter(|at| !at.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let about = git_at(Some(at), &["rev-parse", "--is-shallow-repository", "--show-toplevel"])?;
        let (shallow, top) = about.split_once('\n').unwrap_or_default();
        let ignored = Path::new(top).join(".git-blame-ignore-revs");
        let ignored = ignored.exists().then(|| format!("--ignore-revs-file={}", ignored.display()));
        let range = range.map(|range| format!("-L{range}"));
        let mut args = vec!["blame", "--porcelain"];
        args.extend(ignored.as_deref());
        args.extend(range.as_deref());
        args.extend(["--", &name]);
        let (lines, starts) = blamed(&git_at(Some(at), &args)?);

        let is_saved = |id: &str| id.chars().any(|c| c != '0');
        // In a shallow clone, git gives all that is older to the oldest commit it has.
        let is_cut = |id: &str| shallow == "true" && starts.contains(id);
        if lines.iter().any(|line| !is_saved(&line.commit)) {
            tell(&dim("Some of it is not committed yet."));
        }
        if lines.iter().any(|line| is_cut(&line.commit)) {
            tell(&dim("Some of it is older than this shallow clone. To have it all: git fetch --unshallow"));
        }
        let mut seen = HashSet::new();
        let ids: Vec<_> = lines.iter().map(|line| line.commit.as_str()).collect();
        let ids: Vec<_> = ids.into_iter().filter(|id| is_saved(id) && !is_cut(id) && seen.insert(*id)).collect();
        let commits = if ids.is_empty() { Vec::new() } else { commits(at, &ids)? };

        let mut why: Vec<Why> = Vec::new();
        for some in commits.chunks(WHY_COMMITS_MAX) {
            let some: Vec<_> = some.iter().map(|commit| commit.id.as_str()).collect();
            for new in self.api.read_why(&self.ws, &some.join(",")).await? {
                match why.iter_mut().find(|old| old.issue == new.issue && old.link.url == new.link.url) {
                    Some(old) => old.commits.extend(new.commits),
                    None => why.push(new),
                }
            }
        }
        let known: HashSet<_> = why.iter().flat_map(|why| &why.commits).collect();
        let left: Vec<_> = commits.iter().filter(|commit| !known.contains(&commit.id)).collect();
        let guesses = self.guesses(&left).await?;
        let guessed: HashSet<_> = guesses.iter().flat_map(|guess| &guess.commits).collect();
        let unknown = left.iter().map(|commit| &commit.id).filter(|id| !guessed.contains(id)).cloned().collect();
        let names = if self.json || why.is_empty() { Names::new() } else { self.everyone().await? };
        let found = Found { file: file.to_owned(), lines, commits, why, guesses, unknown };
        self.answer(&found, || if range.is_some() { found.lines(&names) } else { found.summary(&names) });
        Ok(())
    }

    /// The first issue there is that the message of each commit names.
    async fn guesses(&self, commits: &[&Commit]) -> Result<Vec<Guess>, Stop> {
        let mut named: Vec<(&Commit, Vec<String>)> =
            commits.iter().map(|commit| (*commit, issue_keys(&commit.message))).collect();
        named.retain(|(_, keys)| !keys.is_empty());
        if named.is_empty() {
            return Ok(Vec::new());
        }
        // `UTF-8` is no issue, and what is of no team stays here.
        let teams: HashSet<_> = self.api.read_teams(&self.ws).await?.into_iter().map(|team| team.key).collect();
        let mut met: HashMap<String, Option<Issue>> = HashMap::new();
        let mut found: Vec<Guess> = Vec::new();
        for (commit, keys) in named {
            for key in keys.into_iter().filter(|key| key.split('-').next().is_some_and(|team| teams.contains(team))) {
                if !met.contains_key(&key) {
                    if met.len() >= GUESSES_MAX {
                        continue;
                    }
                    let issue = match self.api.read_issue(&self.ws, &key).await {
                        Err(Error::Api { status, .. }) if status.as_u16() == 404 => None,
                        read => Some(read?),
                    };
                    met.insert(key.clone(), issue);
                }
                let Some(issue) = met.get(&key).cloned().flatten() else { continue };
                match found.iter_mut().find(|guess| guess.issue.id == issue.id) {
                    Some(guess) => guess.commits.push(commit.id.clone()),
                    None => found.push(Guess { commits: vec![commit.id.clone()], issue }),
                }
                break;
            }
        }
        Ok(found)
    }

    /// The names of the agents, and of the people for who may read them.
    async fn everyone(&self) -> Result<Names, Stop> {
        let mut names = self.agent_names().await?;
        match self.api.read_members(&self.ws).await {
            Ok(people) => names.extend(people.into_iter().map(|person| (person.id, person.name))),
            Err(Error::Api { status, .. }) if status.as_u16() == 403 => {}
            Err(e) => return Err(e.into()),
        }
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_a_file_and_maybe_lines() {
        assert_eq!(place("src/a.rs"), ("src/a.rs", None));
        assert_eq!(place("src/a.rs:12"), ("src/a.rs", Some("12,12".into())));
        assert_eq!(place("src/a.rs:12-20"), ("src/a.rs", Some("12,20".into())));
        assert_eq!(place("C:\\a.rs:12,20"), ("C:\\a.rs", Some("12,20".into())));
        assert_eq!(place("C:\\a.rs"), ("C:\\a.rs", None));
        assert_eq!(place("a.rs:-3"), ("a.rs:-3", None));
    }

    #[test]
    fn what_git_blames_is_read_whatever_the_lines_hold() {
        // The second line of the first commit has no header of its own, and the last line, empty, lost its tab.
        let said =
            "aaa 1 4 2\nauthor A\nboundary\nfilename f\n\taaa 9 9\naaa 2 5\n\t\tboundary\nbbb 7 6 1\nsummary aaa 1 1";
        let (lines, starts) = blamed(said);
        let line = |line, commit: &str, text: &str| Line { line, commit: commit.into(), text: text.into() };
        assert_eq!(lines, [line(4, "aaa", "aaa 9 9"), line(5, "aaa", "\tboundary"), line(6, "bbb", "")]);
        assert_eq!(starts, HashSet::from(["aaa".to_owned()]));
    }
}
