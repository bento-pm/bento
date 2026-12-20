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
runs on both sides. It cuts the text in blocks (what blank lines separate, fenced code in one piece, indented lines with
what they follow) to compare two versions: a text written through the API only touches the blocks it changes. The
issue page edits one block at a time. People writing at once exchange updates over the WebSocket of the workspace;
the server saves each one before anyone gets it. The open block is a range of the document whose ends follow the
characters beside them; undoing belongs to the document, so that it only takes back one's own edits. Comments have one
author and stay plain text. Other fields: the last write wins.

## Alternatives considered

- **Refusing a write made on an old version**: simple, but someone loses their text.
- **Loro**: richer history, but younger, and not compatible with Yjs.
- **Automerge**: less used than yrs, and not compatible with Yjs either.
- **Storing each block on its own**: splitting or joining a paragraph while someone types in it loses text, and the
  source would have to be put together again for search, the API and agents. Cutting when reading needs no migration.
- **A rich-text tree instead of Markdown source**: Markdown add-ons, the API and agents all want the source.

## Consequences

- The TypeScript SDK can use Yjs itself.
- The bridge between Rune's text field and yrs is ours to write. In a browser, Rune refuses a letter typed on a text that
  changed since its last frame: what others write is applied in a frame, and after the word an input method composes.
- The issue page writes descriptions only over the WebSocket. Where a proxy
  blocks it, they can be read and not changed.
- Closing a block keeps what was typed: Escape no longer cancels, undoing does.
- Who has a description open, and where they write, is never stored: each server tells the others through Postgres'
  `NOTIFY`, which only those who have the document open hear. A newcomer asks the others where they are; whoever is
  not heard from for 75 seconds is forgotten, should their server stop without a word.
- A text can be merged if it was written from one of the last 100 versions; from an older one, it is refused.
- A document keeps traces of deleted text, so it outgrows its visible size. Past 4 MiB, nobody writes in it live.
- The server reads the whole document to merge an update. Keep the documents people write in in memory if that shows.
