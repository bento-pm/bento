# ADR-0041: An extension runs beside Bento, known by a manifest, and shows as links

- Date: 2026-12-28
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0001, ADR-0009, ADR-0013, ADR-0016, ADR-0031, ADR-0032, ADR-0034

## Context

Services already ran beside Bento, on its public API (ADR-0021, ADR-0026, ADR-0030), but the app could show none of
them, and an admin had no say in what they asked members for. A terminal in the browser (#283) needs a button on a
session, and a token that runs that person's sessions and nothing else (#70).

## Decision

**It runs beside Bento, never inside it**: a process of its own, or a page. Bento knows it by a manifest at
`<its address>/.well-known/bento-extension.json`: the metadata document of an OAuth client (ADR-0013), whose URL is its
`client_id`, with Bento's fields under `bento`. Bento reads it at a public `https://` address, or under a path of its own
address (ADR-0032), which may be private since whoever runs Bento put it there.

**An admin adds it to a workspace**, after seeing what it asks for and which sites its links open. Bento reads the
manifest again each day. A new name, new links and a higher version are taken; an older version is not, unless an admin
refreshes; a new scope waits for an admin. A manifest that cannot be read or taken changes nothing.

**Adding gives no right.** Each member allows it on the consent page, and gets it no more than what the admin approved.
Applications that no admin added still ask members, as MCP clients do. Removing an extension revokes the grants made to it
in the workspace.

**A `sessions` grant acts as the agent, on behalf of a person.** It makes the runner calls of ADR-0034 for the interactive
sessions its member started: what it writes is the agent's, as from the agent's own key (ADR-0009). The session says who
started it, and the grant who drives it. Each call checks again that they may start this agent (ADR-0016) and see the
issue.

**In the app it is links**: a label and an address on an issue, a session or a project, with a filter that the server
checks. The address gets ids and the identifier of the issue, never a title: the rest is behind a scope. The client hands
over no token.

## Alternatives considered

- **Third-party wasm in the server**: a sandbox, a host API, limits on memory and time, and their versions to keep, for no
  extension that needs them. All of them call out (a forge, Discord, a browser), which a sandbox forbids or must proxy.
- **An iframe or a web view inside a screen**: Rune draws on a canvas (ADR-0001), the desktop has no web view on Linux, and
  the first download is a few KB under its limit. A dock beside the canvas (#297) stays outside Rune.
- **A token minted by Bento for each use**, handed to the page: it serves one case, and the next would mint its own.
- **A public catalogue**: someone would have to vouch for what is in it.

## Consequences

- **An extension on Bento's own address is trusted as Bento is.** Its page shares Bento's origin: a script there can call
  the API with the session of whoever opens it, whatever its scopes say. Only whoever runs the instance can put one there,
  through the proxy. Third-party code belongs on another address.
- Another address means a server: Bento answers no cross-origin call from a browser, so a page alone cannot trade its code.
- Bento must reach the manifest each time someone allows the extension: down, or behind an address Bento cannot reach, it
  signs no one in.
- A scope an extension no longer asks for stays in the grants already given, until revoked.
- Approving limits the extensions in the list, not the other applications a member may allow.
