# ADR-0001: One Rune client serves the desktop and the browser

- Date: 2026-12-20
- Deciders: Max Batleforc
- Replaces: —
- Related: [qjoly/hooked](https://github.com/qjoly/hooked), built the same way

## Context

Bento needs a desktop client and a web client. Two code bases mean every screen is written twice. Rune draws the
same Rust views natively and, compiled to wasm, on a canvas in the browser. It is a pre-release, its web target is
called experimental, and it does not take pull requests.

## Decision

`bento-app` is the only client. Every Rune crate is pinned to one `rev` in the workspace `Cargo.toml`. The server
serves the wasm build under `/app`; the HTML pages on `/` go away once the client can sign in.

## Alternatives considered

- **HTML for the web, Rune for the desktop**: mature browser support and accessibility, but every screen twice.
- **A web app in a desktop shell (Tauri, Electron)**: one code base, but the desktop client is then a browser.

## Consequences

- CSS does not apply to a canvas: the design tokens are translated into a Rust theme.
- Accessibility on the web relies on the DOM mirror Rune keeps beside the canvas, to be checked screen by screen.
- The first load is heavy. CI fails over 5 MB of wasm compressed with brotli.
- Revisit if Rune stops being maintained, or if that limit cannot be held.
