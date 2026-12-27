//! The lines of a diff, and what differs between two diffs of one merge request (#308): what changed since a review.

use bento_api::Side;

use crate::code::{Diff, DiffFile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `@@ -1,2 +1,3 @@`.
    Hunk,
    Same,
    Added,
    Removed,
    /// It was in the diff before, and no longer is.
    Undone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    /// Its number in the file, before the change for a removed line. 0: it has none.
    pub number: i32,
    pub text: String,
    /// It was not in the diff before.
    pub fresh: bool,
}

impl Line {
    /// Which version of the file its number is of. None: no note can be made there.
    pub fn side(&self) -> Option<Side> {
        match self.kind {
            _ if self.number == 0 => None,
            Kind::Same | Kind::Added => Some(Side::New),
            Kind::Removed => Some(Side::Old),
            Kind::Hunk | Kind::Undone => None,
        }
    }
}

/// What a file is, when it deserves a closer look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Test,
    Migration,
    Dependencies,
}

/// By its path only: a hint for the eye, not a promise.
pub fn mark(path: &str) -> Option<Mark> {
    let path = path.to_lowercase();
    let name = path.rsplit('/').next().unwrap_or_default();
    let within = |folder: &str| path.split('/').rev().skip(1).any(|part| part == folder);
    let lists = [
        "cargo.toml",
        "cargo.lock",
        "package.json",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "go.mod",
        "go.sum",
        "requirements.txt",
        "pyproject.toml",
        "poetry.lock",
        "uv.lock",
        "gemfile",
        "gemfile.lock",
        "composer.json",
        "composer.lock",
        "pom.xml",
    ];
    if lists.contains(&name) {
        Some(Mark::Dependencies)
    } else if within("migrations") || within("migrate") {
        Some(Mark::Migration)
    } else if within("tests")
        || within("test")
        || within("__tests__")
        || ["tests.rs", "_test.go", "_test.py", "_test.rs"].iter().any(|end| name.ends_with(end))
        || [".test.", ".spec."].iter().any(|middle| name.contains(middle))
        || name.starts_with("test_")
    {
        Some(Mark::Test)
    } else {
        None
    }
}

/// `@@ -12,3 +14,5 @@`: 12 and 14.
fn starts(hunk: &str) -> Option<(i32, i32)> {
    let mut parts = hunk.split(' ').skip(1);
    let mut next = |sign| parts.next()?.strip_prefix(sign)?.split(',').next()?.parse().ok();
    Some((next('-')?, next('+')?))
}

pub fn lines(file: &DiffFile) -> Vec<Line> {
    let (mut old, mut new) = (0i32, 0i32);
    let mut lines = Vec::new();
    for text in file.hunks.lines() {
        if text.starts_with("@@") {
            (old, new) = starts(text).unwrap_or_default();
            lines.push(Line { kind: Kind::Hunk, number: 0, text: text.to_owned(), fresh: false });
            continue;
        }
        let mut chars = text.chars();
        let (kind, number) = match chars.next() {
            Some('+') => (Kind::Added, new),
            Some('-') => (Kind::Removed, old),
            // `\ No newline at end of file`.
            Some('\\') => (Kind::Same, 0),
            _ => (Kind::Same, new),
        };
        if kind != Kind::Added && number != 0 {
            old = old.saturating_add(1);
        }
        if kind != Kind::Removed && number != 0 {
            new = new.saturating_add(1);
        }
        lines.push(Line { kind, number, text: chars.as_str().to_owned(), fresh: false });
    }
    lines
}

/// Past this many pairs of lines to compare, the whole file counts as changed.
const PAIRS_MAX: usize = 4_000_000;

/// The pairs of lines both have, in order.
fn common(before: &[Line], now: &[Line]) -> Vec<(usize, usize)> {
    let same = |a: &Line, b: &Line| a.kind == b.kind && a.text == b.text;
    let head = before.iter().zip(now).take_while(|(a, b)| same(a, b)).count();
    let left = before.len().min(now.len()).saturating_sub(head);
    let tail = before.iter().rev().zip(now.iter().rev()).take(left).take_while(|(a, b)| same(a, b)).count();
    let a = before.get(head..before.len().saturating_sub(tail)).unwrap_or_default();
    let b = now.get(head..now.len().saturating_sub(tail)).unwrap_or_default();
    let mut pairs: Vec<(usize, usize)> = (0..head).map(|at| (at, at)).collect();
    if a.len().saturating_mul(b.len()) <= PAIRS_MAX {
        // How many lines the rest of each has in common, from each pair on.
        let wide = b.len().saturating_add(1);
        let mut longest = vec![0u32; a.len().saturating_add(1).saturating_mul(wide)];
        let cell = |i: usize, j: usize| i.saturating_mul(wide).saturating_add(j);
        let get = |longest: &[u32], i, j| longest.get(cell(i, j)).copied().unwrap_or_default();
        for (i, x) in a.iter().enumerate().rev() {
            for (j, y) in b.iter().enumerate().rev() {
                let (i1, j1) = (i.saturating_add(1), j.saturating_add(1));
                let best = if same(x, y) {
                    get(&longest, i1, j1).saturating_add(1)
                } else {
                    get(&longest, i1, j).max(get(&longest, i, j1))
                };
                if let Some(slot) = longest.get_mut(cell(i, j)) {
                    *slot = best;
                }
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
            let (i1, j1) = (i.saturating_add(1), j.saturating_add(1));
            if same(x, y) {
                pairs.push((head.saturating_add(i), head.saturating_add(j)));
                (i, j) = (i1, j1);
            } else if get(&longest, i1, j) >= get(&longest, i, j1) {
                i = i1;
            } else {
                j = j1;
            }
        }
    }
    let ends = (0..tail).rev().map(|back| {
        let from = back.saturating_add(1);
        (before.len().saturating_sub(from), now.len().saturating_sub(from))
    });
    pairs.extend(ends);
    pairs
}

/// The hunks of the file where its diff is not what it was, with what is new marked and what is gone put back as
/// `Undone`. Empty: it did not change since.
fn since(before: Option<&DiffFile>, now: &DiffFile) -> Vec<Line> {
    let of = |file: &DiffFile| {
        let mut all = lines(file);
        all.retain(|line| line.kind != Kind::Hunk);
        all
    };
    let was = before.map(of).unwrap_or_default();
    let is = of(now);
    let changes = |line: &Line| matches!(line.kind, Kind::Added | Kind::Removed);
    let gone = |from: usize, to: usize| {
        let gone = was.get(from..to).unwrap_or_default().iter().filter(|line| changes(line));
        gone.map(|line| Line { kind: Kind::Undone, number: 0, ..line.clone() }).collect::<Vec<_>>()
    };
    let pairs = common(&was, &is);
    let mut pairs = pairs.iter().peekable();
    let mut seen = 0usize;
    let mut at = 0usize;
    let mut hunks: Vec<Vec<Line>> = Vec::new();
    for line in lines(now) {
        if line.kind == Kind::Hunk {
            hunks.push(vec![line]);
            continue;
        }
        let Some(hunk) = hunks.last_mut() else { continue };
        let known = pairs.next_if(|(_, now)| *now == at);
        if let Some((then, _)) = known {
            hunk.extend(gone(seen, *then));
            seen = then.saturating_add(1);
        }
        let fresh = known.is_none() && changes(&line);
        hunk.push(Line { fresh, ..line });
        at = at.saturating_add(1);
    }
    let rest = gone(seen, was.len());
    match hunks.last_mut() {
        Some(last) => last.extend(rest),
        None => hunks.push(rest),
    }
    hunks.retain(|hunk| hunk.iter().any(|line| line.fresh || line.kind == Kind::Undone));
    hunks.into_iter().flatten().collect()
}

/// A file to show, with its lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub path: String,
    pub binary: bool,
    pub lines: Vec<Line>,
}

impl Shown {
    pub fn count(&self, kind: Kind) -> usize {
        self.lines.iter().filter(|line| line.kind == kind).count()
    }
}

/// The code of a file as it can be read for its colors: each hunk on its own, before the change and after it.
#[derive(Default)]
pub struct Passages {
    pub texts: Vec<String>,
    /// For each line of the file: which text it is in, and the byte it starts at.
    pub places: Vec<Option<(usize, usize)>>,
}

pub fn passages(lines: &[Line]) -> Passages {
    let mut read = Passages::default();
    // Where the hunk is written: its text after the change, then the one before.
    let (mut new, mut old) = (None, None);
    for line in lines {
        let mut write = |at: &mut Option<usize>| {
            let at = *at.get_or_insert_with(|| {
                read.texts.push(String::new());
                read.texts.len().saturating_sub(1)
            });
            let text = read.texts.get_mut(at)?;
            let start = text.len();
            text.push_str(&line.text);
            text.push('\n');
            Some((at, start))
        };
        let place = match line.kind {
            Kind::Hunk => {
                (new, old) = (None, None);
                None
            }
            Kind::Same => {
                write(&mut old);
                write(&mut new)
            }
            Kind::Added => write(&mut new),
            Kind::Removed => write(&mut old),
            Kind::Undone => None,
        };
        read.places.push(place);
    }
    read
}

pub fn whole(diff: &Diff) -> Vec<Shown> {
    let shown = |file: &DiffFile| Shown { path: file.path.clone(), binary: file.binary, lines: lines(file) };
    diff.files.iter().map(shown).collect()
}

/// The files that are not what they were, and how many are. A binary one cannot be compared: it is always there.
pub fn between(before: &Diff, now: &Diff) -> (Vec<Shown>, usize) {
    let find = |diff: &Diff, path: &str| diff.files.iter().position(|file| file.path == path);
    let mut shown = Vec::new();
    for file in &now.files {
        let was = find(before, &file.path).and_then(|at| before.files.get(at));
        let lines = since(was, file);
        // New to the merge request without a line, such as a rename.
        if file.binary || !lines.is_empty() || was.is_none() {
            shown.push(Shown { path: file.path.clone(), binary: file.binary, lines });
        }
    }
    let same = now.files.len().saturating_sub(shown.len());
    let gone = before.files.iter().filter(|file| find(now, &file.path).is_none());
    shown.extend(gone.map(|file| Shown {
        path: file.path.clone(),
        binary: file.binary,
        lines: since(Some(file), &DiffFile::default()),
    }));
    (shown, same)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::parse;

    fn drawn(files: &[Shown]) -> Vec<String> {
        let line = |line: &Line| {
            let sign = match line.kind {
                Kind::Hunk => return "@@".to_owned(),
                Kind::Same => ' ',
                Kind::Added => '+',
                Kind::Removed => '-',
                Kind::Undone => 'x',
            };
            format!("{sign}{}{}{}", line.number, if line.fresh { "*" } else { ":" }, line.text)
        };
        files.iter().flat_map(|file| std::iter::once(file.path.clone()).chain(file.lines.iter().map(line))).collect()
    }

    #[test]
    fn code_is_read_by_hunk_before_and_after_the_change() {
        let diff = parse("diff --git a/a b/a\n@@ -1,3 +1,3 @@\n é\n-old\n+new\n end\n@@ -50 +50 @@\n+c\n");
        let files = whole(&diff);
        let read = passages(&files[0].lines);
        let at = |place: Option<(usize, usize)>| place.map(|(text, start)| &read.texts[text][start..]);
        let places: Vec<_> = read.places.iter().map(|place| at(*place)).collect();
        let new = "é\nnew\nend\n";
        assert_eq!(places, [None, Some(new), Some("old\nend\n"), Some(&new[3..]), Some("end\n"), None, Some("c\n")]);
    }

    #[test]
    fn lines_have_the_number_of_their_side() {
        let diff = parse(
            "diff --git a/a b/a\n@@ -10,3 +20,3 @@ fn x()\n same\n-old\n+new\n end\n\\ No newline at end of file\n@@ -50 +60 @@\n-b\n+c\n",
        );
        assert_eq!(
            drawn(&whole(&diff)),
            [
                "a",
                "@@",
                " 20:same",
                "-11:old",
                "+21:new",
                " 22:end",
                " 0: No newline at end of file",
                "@@",
                "-50:b",
                "+60:c"
            ]
        );
        let sides: Vec<_> = lines(&diff.files[0]).iter().map(Line::side).collect();
        assert_eq!(sides[..4], [None, Some(Side::New), Some(Side::Old), Some(Side::New)]);
        assert_eq!(sides[5], None, "no line of the file");
    }

    #[test]
    fn only_what_changed_since_is_shown() {
        let one = "diff --git a/a b/a\n@@ -1,2 +1,3 @@\n x\n+first\n y\n@@ -30,2 +31,3 @@\n p\n+wrong\n q\n\
                   diff --git a/same b/same\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/oops b/oops\n@@ -0,0 +1 @@\n+oops\n";
        // Lines were added above the second hunk, which moves its numbers; `same` is as it was.
        let two = "diff --git a/a b/a\n@@ -1,2 +1,3 @@\n x\n+first\n y\n@@ -30,2 +41,4 @@\n p\n+right\n+more\n q\n\
                   diff --git a/same b/same\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/new b/new\n@@ -0,0 +1 @@\n+hello\n";
        let (files, same) = between(&parse(one), &parse(two));
        assert_eq!(same, 1);
        assert_eq!(
            drawn(&files),
            [
                "a",
                "@@",
                " 41:p",
                "+42*right",
                "+43*more",
                "x0:wrong",
                " 44:q",
                "new",
                "@@",
                "+1*hello",
                "oops",
                "x0:oops"
            ]
        );
        let (files, same) = between(&parse(two), &parse(two));
        assert_eq!((files.len(), same), (0, 3));
    }

    #[test]
    fn a_wider_context_is_not_a_change() {
        let one = "diff --git a/a b/a\n@@ -5,2 +5,3 @@\n x\n+first\n y\n";
        let two = "diff --git a/a b/a\n@@ -4,4 +4,5 @@\n w\n x\n+first\n y\n z\n";
        assert_eq!(between(&parse(one), &parse(two)), (vec![], 1));
    }

    #[test]
    fn a_large_rewrite_shows_all_of_it() {
        let file = |word: &str| {
            let lines: String = (0..2100).map(|n| format!("+{word} {n}\n")).collect();
            parse(&format!("diff --git a/a b/a\n@@ -0,0 +1,2100 @@\n{lines}"))
        };
        let (files, _) = between(&file("one"), &file("two"));
        assert_eq!((files[0].count(Kind::Added), files[0].count(Kind::Undone)), (2100, 2100));
    }

    #[test]
    fn files_that_deserve_a_look_are_marked() {
        for (path, of) in [
            ("crates/a/src/api/tests.rs", Some(Mark::Test)),
            ("src/cart.spec.ts", Some(Mark::Test)),
            ("db/migrations/0042_x.sql", Some(Mark::Migration)),
            ("sdk/Cargo.lock", Some(Mark::Dependencies)),
            ("src/contest.rs", None),
            ("src/latest.ts", None),
        ] {
            assert_eq!(mark(path), of, "{path}");
        }
    }
}
