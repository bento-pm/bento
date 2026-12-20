# ADR-0005: Descriptions are Markdown text in a yrs document

- Date: 2026-12-20
- Deciders: Max Batleforc
- Replaces: —
- Related: —

## Context

Several people and agents edit an issue's description at once, including through the API. Rune draws Markdown,
diagrams and math, and can show remote cursors, but has no engine to merge concurrent edits.

## Decision

Issue and project descriptions are yrs documents holding Markdown source as plain text. `bento-collab` wraps yrs and
runs on both sides. Comments have one author and stay plain text. Other fields: the last write wins.

## Alternatives considered

- **Refusing a write made on an old version**: simple, but someone loses their text.
- **Loro**: richer history, but younger, and not compatible with Yjs.
- **Automerge**: less used than yrs, and not compatible with Yjs either.
- **A rich-text tree instead of Markdown source**: Markdown add-ons, the API and agents all want the source.

## Consequences

- The TypeScript SDK can use Yjs itself.
- The bridge between Rune's text field and yrs is ours to write.
- A document keeps traces of deleted text, so it outgrows its visible size.
