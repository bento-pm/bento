# ADR-0022: An import finds its issues again by their external reference, and only fills in what its source says

- Date: 2026-12-26
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0009, ADR-0021

## Context

#241 brings backlogs from Linear, Jira, GitHub and CSV files. People run an import more than once: a first try, then
the real one, then again for what was added at the source before they switch. A second run must not duplicate.

## Decision

`bento-import` is a command outside the server (ADR-0021), on the Rust SDK, with a key that may write in the team.

- Each issue it makes gets an **external reference**, the one `bento-git` uses for forge issues: GitHub's own
  (`github`, `owner/name`, number), so that a repository synced later finds the same issues; for a CSV source,
  `other` with the source and the key's prefix as repository (`jira:OPS`, `linear:ENG`, or `csv`) and its number.
  The next run finds the issue by it, and updates it.
- An update only changes what the source says differently. A field the source leaves empty keeps its Bento value, and
  labels are only added: what the team wrote since the first run stays.
- A comment is copied with who wrote it where, and is not copied again while a comment with the same text is there.
- It prints what it would do; only `--apply` writes.

## Alternatives considered

- **An import table in the server**, from source id to issue: the same answer, with new code in the core that only
  this command would use. The external reference already exists and is unique per workspace.
- **Source wins every field**: a faithful mirror, but a second run would undo every change made in Bento in between.
- **Matching by title**: no new data, but two issues of the same title would merge.

## Consequences

- Two CSV files whose ids look the same (`12`, or `ENG-12` from two tools) are the same issues to it, unless one is
  imported as `linear` or `jira` and the other as `csv`.
- A comment edited at the source comes over again as a new one.
- An issue moved to the trash in Bento stays there: a later run leaves it alone instead of making it again.
