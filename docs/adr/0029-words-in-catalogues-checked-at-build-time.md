# ADR-0029: The app's words are in one catalogue per language, checked at build time

- Date: 2026-12-26
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0001, ADR-0027, ADR-0028

## Context

The app speaks English only (#250). French comes first, other languages later, from people who know them and not
Rust. The web bundle has a size gate. Emails must reach someone in their language, even when they are not in the app.

## Decision

The app uses Rune's own `rune-i18n`: `crates/bento-app/i18n/app/<language>.json`, one flat file per language, turned
into Rust by `build.rs`. `t!("key")` and `tn!("key", n)` look a message up; a key missing from English, the
reference, fails the build. A test fails when another language lacks a key or a placeholder. Plurals follow CLDR.
Every language is compiled in: French adds a few kilobytes, and fetching it at launch would show English first.

The language follows the system (the browser's on the web) unless the person picks one in Settings → Preferences. The
choice is kept on the server (`users.language`), so it follows them to another device and to their emails. The server
has its own small catalogue for the emails, `crates/bento-server/i18n/`, with the same files and placeholders. A
sign-up's emails speak the language its app was in, and its account keeps it.

## Alternatives considered

- **A hand-written lookup.** No dependency, but plurals, fallbacks and compile-time keys would be ours to write;
  `rune-i18n` is already in the tree of Rune and adds no crate.
- **Fluent.** Richer grammar, but a new dependency on the client and the server, and a runtime parser in the bundle.
- **Load the other languages at run time.** A smaller first download, but a flash of English and one more request.

## Consequences

The server's validation messages (`bento_api::rules`) are still English: they are shared with the server and its API,
and a later change can give them keys. Tests always see English: the language is the whole process's.
