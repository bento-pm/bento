# ADR-0013: Bento is the OAuth authorization server of its own `/mcp`

- Date: 2026-12-24
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0008, ADR-0009, ADR-0012, ADR-0042 (a grant covers several workspaces)

## Context

The MCP authorization spec asks a client (Claude Code, Cursor, Claude Desktop) to find the authorization server of a
server from its 401, then to go through OAuth 2.1 with PKCE, and to get a token for that server only (RFC 8707). People
should connect an assistant without making a key and pasting it in a file (#164). What a token may do must be what a
key may (ADR-0009): one membership, its content only.

## Decision

`bento-server` is the authorization server of its `/mcp`: its issuer is the public URL. It publishes both metadata
documents (RFC 9728, RFC 8414), and the 401 of `/mcp` points at the first. It knows clients by their metadata document
(an https `client_id`, read only from a public address, as webhooks are sent), or by dynamic registration (RFC 7591).
Only public clients: authorization code with PKCE S256, the redirect URI checked exactly, but for the port of a loopback
one (RFC 8252).

People sign in as they do in the app (ADR-0008), then the consent page lets them pick one workspace, and read or
read-write. A grant belongs to that membership; its access token lasts an hour, its refresh token is replaced at each use,
and one used twice revokes the grant. Tokens are random, `bento_at_` or `bento_rt_`, and only their SHA-256 is kept.
`auth::caller` reads an access token as a key: `own_workspace` and `/mcp` cannot tell them apart. Settings → Connected
apps lists a member's grants, with their last use, and revokes them.

A grant is a list of scopes, one per need, none a wildcard (#285). `read` and `write` mean what they mean for a key. The
others are given only when the client asks for them and the person agrees, never by an older grant, never to a key:

- `sessions` runs the interactive agent sessions its member started, as their agent: the runner calls of ADR-0034, and
  reading such a session with its issue. Each call checks again that they may still start the agent (ADR-0016) and see
  the issue. A token with this scope alone is a caller of its own kind (`Caller::Sessions`), so that each place that asks
  who calls has to say no: every other route answers 403.

- `review` approves and merges code in the member's name (#311, ADR-0035). It is no part of `write`, and it comes with
  `read`. The consent page shows it as a box of its own, never ticked beforehand, even when the client asks for it.

`/mcp` announces `read`, `write` and `review`: its clients ask for every scope they find there, and one that never asked
for `review` could not be given it. Asking costs nothing, since only the person ticks the box. It does not announce
`sessions`, which its tools do not use.

## Alternatives considered

- **Delegating to the OpenID Connect provider**: Bento would check the provider's tokens. Few providers register MCP
  clients dynamically or take a resource indicator, an instance may have several or none, and their token says who
  someone is, not which workspace nor whether it writes: Bento would still need its own grant.
- **API keys only**: works today and stays for CI and runners, but the MCP clients' sign-in, the one people expect, would
  not work, and a key lives in a file for months.
- **A library (oxide-auth, a hosted server)**: most of the flow is the checks around it, which are Bento's anyway; the
  part left is a few hundred lines.
- **A token per use**, such as one Bento mints for a session: it serves one case, and the next one would mint its own.
  Scopes keep one consent page, one list to revoke from.

## Consequences

- An access token works on the REST API as a key would: `/mcp` and the API are one server, with the same checks.
- Pending requests and codes wait in Postgres, ten minutes at most, limited per address; registered clients stay for
  good, limited per address too. Metadata documents are read at each authorization, not kept.
- The consent page is the app's (#162): `/oauth/authorize` sends there, through `/login?next=` when nobody is signed in.
- A member who leaves loses their grants, as their keys.
