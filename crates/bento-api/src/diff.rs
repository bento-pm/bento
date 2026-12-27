//! The diff of a merge request, as `bento-git` attaches it to its link (#187).

/// The first line `bento-git` writes in a diff it kept the files of only.
const TOO_LARGE: &str = "bento: too large";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Diff {
    /// Only its files were kept.
    pub too_large: bool,
    pub files: Vec<DiffFile>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct DiffFile {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
    /// Its hunks, from the first `@@`.
    pub hunks: String,
}

/// Reads a unified diff in git's format, file by file.
pub fn parse(text: &str) -> Diff {
    let mut diff = Diff { too_large: text.starts_with(TOO_LARGE), files: Vec::new() };
    for line in text.lines() {
        if let Some(names) = line.strip_prefix("diff --git ") {
            // `a/old b/new`: the new name, which a rename gives.
            let path = names.rsplit_once(" b/").map_or(names, |(_, new)| new);
            diff.files.push(DiffFile { path: path.to_owned(), ..DiffFile::default() });
            continue;
        }
        let Some(file) = diff.files.last_mut() else { continue };
        if line.starts_with("Binary files ") {
            file.binary = true;
        } else if line.starts_with("@@") || !file.hunks.is_empty() {
            if line.starts_with('+') {
                file.added = file.added.saturating_add(1);
            } else if line.starts_with('-') {
                file.removed = file.removed.saturating_add(1);
            }
            file.hunks.push_str(line);
            file.hunks.push('\n');
        }
    }
    diff
}

/// The commit a diff was taken at, from the name `bento-git` gives its file: `diff-<sha>.diff`.
pub fn commit(name: &str) -> Option<&str> {
    let sha = name.strip_prefix("diff-")?.strip_suffix(".diff")?;
    (sha.len() >= 7 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then_some(sha)
}
