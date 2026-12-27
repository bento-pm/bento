# ADR-0012: MCP is a hand-written JSON-RPC route of the server, over Streamable HTTP

- Date: 2026-12-24
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0006, ADR-0009

## Context

Assistants (Claude Code, Cursor, Claude Desktop) and agents in a session should work in Bento over MCP (#164). The
server is actix-web; MCP's Streamable HTTP transport is JSON-RPC in a POST, answered either as JSON or as an SSE
stream. Bento only offers tools, and none of them needs to send anything before it answers.

## Decision

`bento-server` answers `POST /mcp` itself: `initialize`, `ping`, `tools/list`, `tools/call`, one message per request,
answered as `application/json`. Notifications get `202`. `GET` (the server's own stream) gets `405`: Bento never sends
a request nor a notification first. No `Mcp-Session-Id`: every request carries its key, so nothing is kept between
them. The newest spec version it knows is answered to a client that asks for one it does not.

A tool is a name, a JSON schema, whether it writes, and a function over the same stores and checks as its REST route.
It runs as the member of the key (ADR-0009): a key that only reads sees the tools that write, and is refused when it
calls one. A refusal is the tool's result (`isError`), for the model to read; JSON-RPC errors are for a broken call.
A session cookie is not enough, and an `Origin` of another site is refused (DNS rebinding).

To follow something, a client calls a tool that waits (`wait_for_change`, #310): up to 30 seconds, without a connection
to the database, a few at once per member. It sends the cursor of the last answer, a sign of the state it knows, so
nothing is kept here and what moved between two calls is not missed. What an agent wrote is marked in every answer to a
person: their assistant must be able to tell it from its own instructions.

## Alternatives considered

- **rmcp, the official Rust SDK**: its Streamable HTTP server is built on axum and tower, and would need an adapter in
  front of actix, or a second HTTP server. Most of what it brings (sessions, SSE, server requests, resources, prompts)
  is what Bento does not use; the part used is about 200 lines.
- **A stdio binary**: one more thing to install and keep at the server's version. A client that only speaks stdio
  uses `mcp-remote`.
- **Tools described in openapi.json and generated**: MCP is not REST, and a tool is meant for a model, with its own
  words; generating them would give one tool per route.
- **Notifications from the server, to follow a run**: they need streams and sessions kept here, and clients show them
  unevenly; a call that waits works in all of them.

## Consequences

- A new spec version is a new entry in `VERSIONS`, once what changed is read; streaming answers or server requests,
  if a tool ever needs them, mean taking rmcp up again.
- Tools live next to the REST handlers (`api/mcp/`), so the checks are the same functions; a test asks them with a
  key that only reads and one that writes (#158).
- OAuth tokens (#161) arrive as one more kind of bearer of a membership: the 401's `WWW-Authenticate` then points at
  the resource metadata.
