//! What may merge without a person (#319, ADR-0040). Everything here says no when in doubt: a person decides then.

use std::collections::BTreeSet;

use crate::links::named;
use crate::{AgentSessionId, CiStatus, ExternalLink, LabelId, MemberId, MergeRuleId};

/// The first line `bento-git` writes in a diff it kept the files of only.
const CUT: &str = "bento: too large";

/// The reviews of people a rule is compared to before it may be turned on.
pub const MERGE_RULE_TRIALS: i64 = 20;

/// Files that pin dependencies: only a rule that says so lets them change.
const LOCK_FILES: [&str; 18] = [
    "bun.lock",
    "bun.lockb",
    "cargo.lock",
    "composer.lock",
    "deno.lock",
    "flake.lock",
    "gemfile.lock",
    "go.sum",
    "gradle.lockfile",
    "mise.lock",
    "npm-shrinkwrap.json",
    "package-lock.json",
    "packages.lock.json",
    "pipfile.lock",
    "pnpm-lock.yaml",
    "poetry.lock",
    "uv.lock",
    "yarn.lock",
];

/// The paths that need a person until an admin says otherwise.
pub const PERSON_PATHS: [&str; 16] = [
    ".github",
    ".gitlab",
    ".gitlab-ci.yml",
    ".forgejo",
    ".gitea",
    ".circleci",
    ".woodpecker",
    "Jenkinsfile",
    "CODEOWNERS",
    ".gitattributes",
    ".gitmodules",
    "**/migrations",
    "**/auth",
    "**/auth.*",
    "**/authentication",
    "**/oauth*",
];

/// Why a rule leaves a merge request to a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    /// It is a draft, or whoever writes its link cannot merge it.
    NotReady,
    /// Its CI did not succeed. None is not a yes.
    Ci,
    /// It is linked to other issues too, whose criteria nobody looked at.
    OtherIssues,
    /// A label the rule wants was not put there by a person.
    Label,
    /// The issue has no criterion, or one that no person wrote.
    Criteria,
    /// No proof that a criterion is met, at this commit.
    Unproved,
    /// No diff of this commit from the account that writes the links.
    NoDiff,
    /// Its diff is too large.
    Cut,
    /// A part of its diff cannot be read: a binary file, a symbolic link, a strange name.
    Unreadable,
    /// A path that always needs a person.
    PersonPath,
    LockFile,
    /// A path the rule does not allow.
    Path,
    /// More lines than the rule allows.
    Lines,
}
named!(Doubt {
    NotReady => "not_ready", Ci => "ci", OtherIssues => "other_issues", Label => "label", Criteria => "criteria",
    Unproved => "unproved", NoDiff => "no_diff", Cut => "cut", Unreadable => "unreadable",
    PersonPath => "person_path", LockFile => "lock_file", Path => "path", Lines => "lines",
});

/// A doubt, and what it is about: a path, a criterion, a number of lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doubted {
    pub why: Doubt,
    pub about: Option<String>,
}

impl From<Doubt> for Doubted {
    fn from(why: Doubt) -> Self {
        Self { why, about: None }
    }
}

fn about(why: Doubt, about: impl Into<String>) -> Doubted {
    Doubted { why, about: Some(about.into()) }
}

/// What an admin writes of a rule: all of it must hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeRuleDetails {
    pub name: String,
    /// One of them made the merge request.
    pub agents: Vec<MemberId>,
    /// The issue has them all.
    pub labels: Vec<LabelId>,
    /// Every file is under one of them.
    pub paths: Vec<String>,
    /// Added and removed.
    pub max_lines: i32,
    /// It may change files that pin dependencies.
    pub lock_files: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeRule {
    pub id: MergeRuleId,
    pub details: MergeRuleDetails,
    /// Otherwise it only says what it would have done.
    pub on: bool,
    /// Who wrote it last.
    pub author: MemberId,
    /// How many times it would have approved what a person then decided on, since it was last written.
    pub tried: i64,
    /// Of those, how many the person approved.
    pub agreed: i64,
}

/// What holds for all the rules of a workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeRuling {
    /// No rule approves anything, on or not.
    pub stopped: bool,
    /// The agent `bento-git` writes the links as: the only one the rules believe. `None`: they look at nothing.
    pub forge: Option<MemberId>,
    pub person_paths: Vec<String>,
}

impl Default for MergeRuling {
    fn default() -> Self {
        Self { stopped: false, forge: None, person_paths: PERSON_PATHS.map(str::to_owned).to_vec() }
    }
}

/// What a rule said of a merge request, at a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeRuleSaid {
    pub rule: MergeRuleId,
    pub name: String,
    pub url: String,
    pub head: String,
    /// `None`: it would approve it, or did.
    pub doubt: Option<Doubted>,
}

/// The rule that decided, in place of a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleSignature {
    /// As it was then.
    pub name: String,
    /// Who had written it.
    pub author: MemberId,
}

/// The files a diff changes, both names of one that moved, and how many lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Touched {
    pub paths: BTreeSet<String>,
    pub lines: usize,
}

/// A merge request whose link was just written, for the rules to look at.
#[derive(Clone, Debug)]
pub struct MergeCandidate {
    /// Who wrote it.
    pub by: MemberId,
    /// As it was saved: if it changed since, no rule approves it.
    pub link: ExternalLink,
    /// The one they said is behind it, not one the link had before.
    pub session: Option<AgentSessionId>,
    /// What the diff attached to the link changes, and its SHA-256 in hex.
    pub touched: Result<Touched, Doubted>,
    pub diff: String,
    /// The address of the issue, for the merge commit.
    pub place: String,
}

/// What a rule looks at.
#[derive(Clone, Debug)]
pub struct MergeFacts {
    /// Open, and whoever writes its link can merge it.
    pub ready: bool,
    pub ci: CiStatus,
    /// No other issue has the merge request.
    pub alone: bool,
    /// The agent of the session behind it.
    pub agent: Option<MemberId>,
    /// The labels of the issue, and whether a person put them.
    pub labels: Vec<(LabelId, bool)>,
    /// Its criteria: their text, whether a person wrote them, and whether that session proved them at this commit.
    pub criteria: Vec<(String, bool, bool)>,
    pub touched: Result<Touched, Doubted>,
}

impl MergeRuleDetails {
    /// Whether the merge request is of an agent and an issue the rule names. It says nothing of the others.
    pub fn concerns(&self, facts: &MergeFacts) -> bool {
        facts.agent.is_some_and(|agent| self.agents.contains(&agent))
            && !self.labels.is_empty()
            && self.labels.iter().all(|label| facts.labels.iter().any(|(has, _)| has == label))
    }

    /// Whether it may merge without a person. Call it for those the rule `concerns`.
    pub fn decide(&self, facts: &MergeFacts, person_paths: &[String]) -> Result<(), Doubted> {
        if !self.concerns(facts) {
            return Err(Doubt::Label.into());
        }
        // The paths first: what they say holds whatever happens next, unlike a CI that is still running.
        let touched = facts.touched.as_ref().map_err(Clone::clone)?;
        if touched.paths.is_empty() {
            return Err(Doubt::Unreadable.into());
        }
        for path in &touched.paths {
            if person_paths.iter().any(|pattern| covers(pattern, path)) {
                return Err(about(Doubt::PersonPath, path));
            }
            let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
            if !self.lock_files && LOCK_FILES.contains(&name.as_str()) {
                return Err(about(Doubt::LockFile, path));
            }
            if !self.paths.iter().any(|pattern| allows(pattern, path)) {
                return Err(about(Doubt::Path, path));
            }
        }
        if !usize::try_from(self.max_lines).is_ok_and(|max| touched.lines <= max) {
            return Err(about(Doubt::Lines, touched.lines.to_string()));
        }
        if !facts.alone {
            return Err(Doubt::OtherIssues.into());
        }
        let by_person = |label| facts.labels.iter().any(|(has, person)| has == label && *person);
        if !self.labels.iter().all(by_person) {
            return Err(Doubt::Label.into());
        }
        if facts.criteria.is_empty() {
            return Err(Doubt::Criteria.into());
        }
        for (text, by_person, proved) in &facts.criteria {
            if !by_person {
                return Err(about(Doubt::Criteria, text));
            }
            if !proved {
                return Err(about(Doubt::Unproved, text));
            }
        }
        if facts.ci != CiStatus::Success {
            return Err(Doubt::Ci.into());
        }
        if !facts.ready {
            return Err(Doubt::NotReady.into());
        }
        Ok(())
    }
}

/// Whether a segment of a path fits one of a pattern, where `*` is any run of characters.
fn fits(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0_usize, 0_usize);
    // The last `*`, and where what it holds ends: it takes one more each time the rest does not fit.
    let mut star: Option<(usize, usize)> = None;
    while let Some(byte) = text.get(t) {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, t));
                p = p.saturating_add(1);
            }
            Some(wanted) if wanted == byte => {
                p = p.saturating_add(1);
                t = t.saturating_add(1);
            }
            _ => {
                let Some((at, held)) = star else { return false };
                let held = held.saturating_add(1);
                star = Some((at, held));
                (p, t) = (at.saturating_add(1), held);
            }
        }
    }
    pattern.iter().skip(p).all(|byte| *byte == b'*')
}

/// Whether the pattern holds for the whole path (`under`: or for a folder it is in). `**` is any number of folders.
fn matches(pattern: &str, path: &str, under: bool) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    // Which starts of the path the pattern read so far holds for, by their number of segments.
    let mut reached = vec![false; segments.len().saturating_add(1)];
    if let Some(none) = reached.first_mut() {
        *none = true;
    }
    for wanted in pattern.trim_end_matches('/').split('/') {
        let mut next = vec![false; reached.len()];
        let mut before = false;
        for (at, slot) in next.iter_mut().enumerate() {
            let here = reached.get(at).copied().unwrap_or_default();
            let last = at.checked_sub(1).and_then(|last| segments.get(last));
            *slot = if wanted == "**" {
                here || before
            } else {
                let came = at.checked_sub(1).and_then(|last| reached.get(last)).copied().unwrap_or_default();
                came && last.is_some_and(|segment| fits(wanted.as_bytes(), segment.as_bytes()))
            };
            before = *slot;
        }
        reached = next;
    }
    if under { reached.iter().skip(1).any(|at| *at) } else { reached.last().copied().unwrap_or_default() }
}

/// Whether a path the rule allows covers this one: exactly as written, and one file only unless it ends with `/**`.
fn allows(pattern: &str, path: &str) -> bool {
    matches(pattern, path, false)
}

/// Whether a path that needs a person covers this one: whatever the case, with all there is under it, and at any depth
/// when it is only a name.
fn covers(pattern: &str, path: &str) -> bool {
    let (pattern, path) = (pattern.to_ascii_lowercase(), path.to_ascii_lowercase());
    let pattern = pattern.trim_end_matches('/');
    if pattern.contains('/') { matches(pattern, &path, true) } else { matches(&format!("**/{pattern}"), &path, true) }
}

/// A path the rules can read: plain ASCII, from the root, without a detour.
fn plain(path: &str) -> bool {
    path.bytes().all(|b| b == b' ' || (b.is_ascii_graphic() && !matches!(b, b'\\' | b'"')))
        && path.split('/').all(|segment| !matches!(segment, "" | "." | ".."))
}

/// A pattern an admin may write.
pub fn valid_merge_path(pattern: &str) -> bool {
    pattern.len() <= 200 && plain(pattern.trim_end_matches('/'))
}

/// `12` of `-3,12` and `1` of `-3`.
fn count(range: &str, sign: char) -> Option<usize> {
    let range = range.strip_prefix(sign)?;
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    start.parse::<usize>().ok()?;
    count.parse().ok()
}

/// The lines before and after a hunk of `@@ -3,12 +3,14 @@ fn it()`.
fn hunk(line: &str) -> Option<(usize, usize)> {
    let mut words = line.strip_prefix("@@ ")?.splitn(4, ' ');
    let (old, new, end) = (words.next()?, words.next()?, words.next()?);
    (end == "@@").then_some(())?;
    Some((count(old, '-')?, count(new, '+')?))
}

/// Reads a diff in git's format, whole, or not at all: each line must be one that git writes, where it writes it. What a
/// file says cannot pass for the name of another, since the lines of a hunk are counted.
pub fn touched(diff: &str) -> Result<Touched, Doubted> {
    if diff.starts_with(CUT) {
        return Err(Doubt::Cut.into());
    }
    let mut found = Touched::default();
    let mut lines = diff.strip_suffix('\n').unwrap_or(diff).split('\n').peekable();
    while let Some(first) = lines.next() {
        let doubt = || about(Doubt::Unreadable, first.chars().take(200).collect::<String>());
        let names = first.strip_prefix("diff --git ").ok_or_else(doubt)?;
        // `None`: not said. `Some(None)`: not there before, or after.
        let (mut old, mut new): (Option<Option<&str>>, Option<Option<&str>>) = (None, None);
        let (mut from, mut to) = (None, None);
        let (mut regular, mut changed) = (false, false);
        while let Some(line) = lines.next_if(|line| !line.starts_with("diff --git ")) {
            if let Some((mut before, mut after)) = hunk(line) {
                changed = true;
                while before > 0 || after > 0 {
                    let line = lines.next().ok_or_else(doubt)?;
                    let (is_old, is_new) = match line.as_bytes().first() {
                        Some(b' ') => (true, true),
                        Some(b'-') => (true, false),
                        Some(b'+') => (false, true),
                        Some(b'\\') => continue,
                        _ => return Err(doubt()),
                    };
                    before = before.checked_sub(usize::from(is_old)).ok_or_else(doubt)?;
                    after = after.checked_sub(usize::from(is_new)).ok_or_else(doubt)?;
                    if is_old != is_new {
                        found.lines = found.lines.saturating_add(1);
                    }
                }
                continue;
            }
            if changed {
                // Between two hunks, only the word that there is no end of line.
                if line.starts_with('\\') {
                    continue;
                }
                return Err(doubt());
            }
            let side = |name: &'static str| {
                let path = line.strip_prefix(name)?.trim_end_matches('\t');
                Some(if path == "/dev/null" { None } else { Some(path) })
            };
            if let Some(path) = side("--- ") {
                old = Some(path.map(|path| path.strip_prefix("a/").ok_or_else(doubt)).transpose()?);
            } else if let Some(path) = side("+++ ") {
                new = Some(path.map(|path| path.strip_prefix("b/").ok_or_else(doubt)).transpose()?);
            } else if let Some(path) = line.strip_prefix("rename from ").or_else(|| line.strip_prefix("copy from ")) {
                from = Some(path);
            } else if let Some(path) = line.strip_prefix("rename to ").or_else(|| line.strip_prefix("copy to ")) {
                to = Some(path);
            } else if let Some(mode) = ["old mode ", "new mode ", "new file mode ", "deleted file mode "]
                .iter()
                .find_map(|kind| line.strip_prefix(kind))
            {
                // Not a symbolic link, nor another repository.
                regular = matches!(mode, "100644" | "100755").then_some(true).ok_or_else(doubt)?;
            } else if let Some(index) = line.strip_prefix("index ") {
                if let Some((_, mode)) = index.split_once(' ') {
                    regular = matches!(mode, "100644" | "100755").then_some(true).ok_or_else(doubt)?;
                }
            } else if !line.starts_with("similarity index ") && !line.starts_with("dissimilarity index ") {
                return Err(doubt());
            }
        }
        // Without its lines or its kind, nobody knows what it is: a binary file, or one moved as it was.
        let (Some(old), Some(new), true, true) = (old, new, regular, changed) else { return Err(doubt()) };
        let (Some(was), Some(is)) = (old.or(new), new.or(old)) else { return Err(doubt()) };
        let same = from.is_none_or(|from| from == was) && to.is_none_or(|to| to == is);
        if !same || names != format!("a/{was} b/{is}") || !plain(was) || !plain(is) {
            return Err(doubt());
        }
        found.paths.extend([was.to_owned(), is.to_owned()]);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDIT: &str = "diff --git a/docs/a.md b/docs/a.md\nindex 1..2 100644\n--- a/docs/a.md\n+++ b/docs/a.md\n\
                        @@ -1,2 +1,2 @@ Title\n one\n-two\n+three\n\\ No newline at end of file\n";

    fn why(diff: &str) -> Doubt {
        touched(diff).unwrap_err().why
    }

    #[test]
    fn a_diff_gives_every_name_and_every_line() {
        let moved = "diff --git a/src/a b.rs b/docs/a b.rs\nsimilarity index 90%\nrename from src/a b.rs\n\
                     rename to docs/a b.rs\nindex 1..2 100644\n--- a/src/a b.rs\t\n+++ b/docs/a b.rs\t\n@@ -1 +1 @@\n-a\n+b\n";
        let gone = "diff --git a/old.md b/old.md\ndeleted file mode 100644\nindex 1..0\n--- a/old.md\n+++ /dev/null\n\
                    @@ -1 +0,0 @@\n-a\n";
        let made = "diff --git a/new.md b/new.md\nnew file mode 100755\nindex 0..1\n--- /dev/null\n+++ b/new.md\n\
                    @@ -0,0 +1 @@\n+a\n";
        let read = touched(&[EDIT, moved, gone, made].concat()).unwrap();
        let paths: Vec<&str> = read.paths.iter().map(String::as_str).collect();
        assert_eq!(paths, ["docs/a b.rs", "docs/a.md", "new.md", "old.md", "src/a b.rs"], "both names of a rename");
        assert_eq!(read.lines, 6);
    }

    #[test]
    fn a_diff_that_hides_something_is_not_read() {
        assert_eq!(why("bento: too large, only its files are listed\ndiff --git a/a b/a\n"), Doubt::Cut);
        let link = "diff --git a/docs/l b/docs/l\nnew file mode 120000\nindex 0..1\n--- /dev/null\n+++ b/docs/l\n\
                    @@ -0,0 +1 @@\n+/etc/passwd\n\\ No newline at end of file\n";
        for hidden in [
            link,
            &EDIT.replace("100644", "120000"),
            &EDIT.replace("100644", "160000"),
            // No kind, no lines, or a name that is not the one of the first line.
            &EDIT.replace("index 1..2 100644\n", ""),
            &EDIT.replace("+++ b/docs/a.md", "+++ b/.github/x"),
            &EDIT.replace("a/docs/a.md b/docs/a.md", "a/docs/b.md b/docs/a.md"),
            "diff --git a/i.png b/i.png\nindex 1..2 100644\nBinary files a/i.png and b/i.png differ\n",
            "diff --git a/src/a b/docs/a\nsimilarity index 100%\nrename from src/a\nrename to docs/a\n",
            // More lines than it says, or fewer.
            &EDIT.replace("-1,2 +1,2", "-1,2 +1,1"),
            &EDIT.replace("-1,2 +1,2", "-1,2 +1,9"),
            &EDIT.replace("docs/a.md", "docs/../.github/a"),
            &EDIT.replace("docs/a.md", "docs//a"),
            &EDIT.replace("docs/a.md", "docs/\u{e9}.md"),
            &EDIT.replace("a/docs/a.md", "\"a/docs/a.md\""),
            "something else\n",
            "",
        ] {
            assert_eq!(why(hidden), Doubt::Unreadable, "{hidden}");
        }
        // What is in a file does not end it: these two lines are removed and added ones.
        let inside = "diff --git a/d b/d\nindex 1..2 100644\n--- a/d\n+++ b/d\n@@ -1 +1 @@\n--- a/x\n+++ b/x\n";
        let read = touched(inside).unwrap();
        assert_eq!((read.paths.len(), read.lines), (1, 2));
    }

    #[test]
    fn paths_fit_their_patterns() {
        for (pattern, path, fits) in [
            ("docs/**", "docs/a/b.md", true),
            ("docs/**", "docs2/a.md", false),
            ("docs", "docs/a.md", false),
            ("**/*.md", "a.md", true),
            ("*.md", "docs/a.md", false),
            ("a/**/z", "a/z", true),
            ("a/**/z", "a/b/c/z", true),
            ("a*b*c", "axxbxbc", true),
            ("a*b*c", "axxbxb", false),
            ("Docs/**", "docs/a", false),
        ] {
            assert_eq!(allows(pattern, path), fits, "{pattern} allows {path}");
        }
        for (pattern, path, fits) in [
            (".github", ".GitHub/workflows/ci.yml", true),
            ("**/migrations", "crates/db/migrations/1.sql", true),
            ("**/migrations", "migrations/1.sql", true),
            ("src/auth/", "src/auth/deep/a.rs", true),
            ("src/auth", "lib/src/auth/a.rs", false),
            ("CODEOWNERS", "docs/CODEOWNERS", true),
            ("**/auth.*", "src/auth.rs", true),
            ("**/auth", "src/author.rs", false),
        ] {
            assert_eq!(covers(pattern, path), fits, "{pattern} covers {path}");
        }
        assert!(PERSON_PATHS.iter().all(|path| valid_merge_path(path)));
        assert!(["", "/", "/etc", "a//b", "../a", "a\nb"].iter().all(|path| !valid_merge_path(path)));
    }

    #[test]
    fn a_rule_wants_all_it_names_and_a_path_that_needs_a_person_wins() {
        let (agent, label) = (MemberId::new(), LabelId::new());
        let rule = MergeRuleDetails {
            name: "Docs".into(),
            agents: vec![agent],
            labels: vec![label],
            paths: vec!["**".into()],
            max_lines: 2,
            lock_files: false,
        };
        let on = |paths: &[&str]| MergeFacts {
            ready: true,
            ci: CiStatus::Success,
            alone: true,
            agent: Some(agent),
            labels: vec![(label, true)],
            criteria: vec![("It reads well".into(), true, true)],
            touched: Ok(Touched { paths: paths.iter().map(|&p| p.to_owned()).collect(), lines: 2 }),
        };
        let person = MergeRuling::default().person_paths;
        let says = |facts: &MergeFacts| rule.decide(facts, &person).err().map(|doubted| doubted.why);
        let good = on(&["docs/a.md"]);
        assert_eq!(says(&good), None);
        assert_eq!(says(&on(&["docs/a.md", ".github/workflows/ci.yml"])), Some(Doubt::PersonPath), "it allows `**`");
        assert_eq!(says(&on(&["docs/ci.yml", ".github/workflows/ci.yml"])), Some(Doubt::PersonPath), "a rename out");
        assert_eq!(says(&on(&["web/Yarn.lock"])), Some(Doubt::LockFile));
        assert_eq!(says(&on(&[])), Some(Doubt::Unreadable));
        for (facts, doubt) in [
            (MergeFacts { ready: false, ..good.clone() }, Doubt::NotReady),
            (MergeFacts { ci: CiStatus::None, ..good.clone() }, Doubt::Ci),
            (MergeFacts { ci: CiStatus::Failure, ..good.clone() }, Doubt::Ci),
            (MergeFacts { alone: false, ..good.clone() }, Doubt::OtherIssues),
            (MergeFacts { labels: vec![(label, false)], ..good.clone() }, Doubt::Label),
            (MergeFacts { criteria: vec![], ..good.clone() }, Doubt::Criteria),
            (MergeFacts { criteria: vec![("x".into(), false, true)], ..good.clone() }, Doubt::Criteria),
            (MergeFacts { criteria: vec![("x".into(), true, false)], ..good.clone() }, Doubt::Unproved),
            (MergeFacts { touched: Err(Doubt::Cut.into()), ..good.clone() }, Doubt::Cut),
        ] {
            assert_eq!(says(&facts), Some(doubt));
        }
        let long = MergeRuleDetails { max_lines: 1, ..rule.clone() };
        assert_eq!(long.decide(&good, &person).unwrap_err().why, Doubt::Lines);
        let docs = MergeRuleDetails { paths: vec!["docs/**".into()], ..rule.clone() };
        assert_eq!(docs.decide(&on(&["src/a.rs"]), &person).unwrap_err().why, Doubt::Path);
        for other in [MergeFacts { agent: None, ..good.clone() }, MergeFacts { labels: vec![], ..good.clone() }] {
            assert!(!rule.concerns(&other) && rule.decide(&other, &person).is_err());
        }
        assert!(!MergeRuleDetails { labels: vec![], ..rule }.concerns(&good), "no label is not every label");
    }
}
