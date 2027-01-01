# ADR-0050: A mention in a description is told once its writer stops

- Date: 2027-01-01
- Deciders: Alice Snow
- Replaces: —
- Related: ADR-0005, ADR-0007

## Context

`@Ada Lovelace` names a member in Markdown, kept as typed. People must hear of it once. A comment is written in one go,
but a description is saved every few letters by several people: `@Ann` is there for a moment on the way to `@Ann Lee`,
and a paragraph cut to be pasted elsewhere takes its mentions away and brings them back.

## Decision

Whoever a text names and did not name before is told, `mentioned`, and follows the issue, if they may see it. The
client's links and the server's notifications come from the same code, in `bento-collab`.

- **A comment, a new issue, a description written through the API**: in their transaction, as ADR-0007 asks. Someone
  told of being mentioned in a comment is not also told of the comment.
- **A description written live**: each edit notes in `issue_mention_drafts` who came or went, with who wrote it. The
  first note on someone says whether the text named them before. When the writer leaves, and every 30 seconds
  (`IssueStore::settle`), those who came and are still there are told, and the notes deleted.

## Alternatives considered

- **Telling at each edit.** Calls Ann for `@Ann Lee`, and everyone again when a paragraph moves.
- **Never telling twice of the same issue.** Needs no table, but someone mentioned again in new words would not hear.
- **Storing mentions by id in the text.** Exact, but the source stops being what people typed, and agents write names.

## Consequences

Two members with the same name are both told. A mention typed live reaches the inbox up to 30 seconds later, and a name
half typed at that very moment may still call the wrong person. If a server dies meanwhile, the notes wait for the next
one who writes. What comes from GitHub calls no one: a name after `@` is an account there. The descriptions of
projects, initiatives and docs call no one either: a notification is about an issue.
