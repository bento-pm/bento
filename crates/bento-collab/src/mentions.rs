//! Who a Markdown text names with `@Ada Lovelace`. The client shows these as links and the server tells these people:
//! both read them here, so that whoever looks mentioned is.

/// Who can be named: a member's id and name.
pub type Names<'a> = [(&'a str, &'a str)];

/// The ids of those `text` mentions, each once. People who share a name are all named by it.
pub fn mentioned<'a>(text: &str, names: &Names<'a>) -> Vec<&'a str> {
    let mut found = Vec::new();
    if !text.contains('@') {
        return found;
    }
    replace(text, |rest| {
        let (_, name) = mention(rest, names)?;
        for (id, _) in names.iter().filter(|(_, other)| *other == name) {
            if !found.contains(id) {
                found.push(id);
            }
        }
        Some((name.len().saturating_add(1), String::new()))
    });
    found
}

/// The member whose name follows `@` at the start of `rest`, the longest if several do.
pub fn mention<'a>(rest: &str, names: &Names<'a>) -> Option<(&'a str, &'a str)> {
    let after = rest.strip_prefix('@')?;
    let ends =
        |name: &str| after.get(name.len()..).and_then(|tail| tail.chars().next()).is_none_or(|c| !c.is_alphanumeric());
    let fits = names.iter().filter(|(_, name)| !name.is_empty() && after.starts_with(name) && ends(name));
    fits.max_by_key(|(_, name)| name.len()).copied()
}

/// `text` with what `find` recognizes at the start of a word, outside code and links, replaced. `find` gets the rest of
/// the line, and answers how many bytes it takes and what goes there.
pub fn replace(text: &str, mut find: impl FnMut(&str) -> Option<(usize, String)>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let marker = line.trim_start().get(..3).filter(|start| matches!(*start, "```" | "~~~"));
        match (fence, marker) {
            (None, Some(start)) => fence = Some(start),
            (Some(open), Some(start)) if open == start => fence = None,
            _ if fence.is_none() => {
                replace_line(line, &mut find, &mut out);
                continue;
            }
            _ => {}
        }
        out.push_str(line);
    }
    out
}

fn replace_line(line: &str, find: &mut impl FnMut(&str) -> Option<(usize, String)>, out: &mut String) {
    let (mut code, mut at) = (false, 0);
    while let Some(c) = line.get(at..).and_then(|rest| rest.chars().next()) {
        if c == '`' {
            code = !code;
        }
        let before = line.get(..at).and_then(|done| done.chars().next_back());
        let starts = !code && before.is_none_or(|b| !(b.is_alphanumeric() || matches!(b, '-' | '/' | '[' | '_' | '@')));
        if starts && let Some((taken, new)) = find(line.get(at..).unwrap_or_default()) {
            out.push_str(&new);
            at = at.saturating_add(taken);
            continue;
        }
        out.push(c);
        at = at.saturating_add(c.len_utf8());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn those_named_outside_code_and_links_are_mentioned_once() {
        let names = [("1", "Ann"), ("2", "Ann Lee"), ("3", "Zoé"), ("4", "Zoé")];
        let of = |text: &str| mentioned(text, &names);
        assert_eq!(of("@Ann Lee, see @Ann. @Ann!"), ["2", "1"]);
        assert_eq!(of("(@Ann)\n> @Ann Lee"), ["1", "2"]);
        assert_eq!(of("@Zoé"), ["3", "4"], "nothing tells them apart");
        for no_one in ["Ann", "@Anna", "@ann", "me@Ann", "`@Ann`", "[@Ann](x)", "```\n@Ann\n```", "@", ""] {
            assert!(of(no_one).is_empty(), "{no_one}");
        }
    }
}
