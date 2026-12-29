# ADR-0009: An API key acts as a member, in one workspace, on its content only

- Date: 2026-12-21
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0003, ADR-0006

## Context

Scripts, integrations and agents call the API without a browser. A key lives in a file or a CI for months, and leaks
more often than a session.

## Decision

A key belongs to a membership: it does what that member may do at the time of the request, in that workspace, and stops
when they leave. It only reads, or reads and writes. It never manages members, invitations, API keys, the workspace, the
account or the instance.

Keys are refused by default. `own_workspace` is the one check that lets them in, and a test asks every route without a
body with a key and compares with `openapi.json`.

A key is `bento_` and 244 random bits, shown once. Only its SHA-256 is stored.

A third scope, `errors`, neither reads nor writes: the key sits in a worker and only says that something is broken, on
`POST /api/v1/errors`. Whoever makes the key chooses the team and the project. It makes issues there as its member, with
the label `external-error`, once per title while the issue is open, and 30 an hour at most. Its token starts with
`bento_err_`, and `auth::caller` knows no one by it, so every other route refuses it.

## Alternatives considered

- **A key of the account, for all its workspaces**: one leak reaches every tenant.
- **A key that does all its member may**: a stolen one could make another key, or invite someone, and outlive its
  revocation.
- **One scope for each kind of object**: nobody asked for it yet. `scopes` is a list in the database, so finer ones can
  be added.
- **Argon2, as for passwords**: slows guessing down, but 244 random bits cannot be guessed, and it would cost each
  request.

## Consequences

- What a key writes shows under the name of its member. An agent is a member of its own, with no account: an admin
  makes its key in Settings → Agents, and only that key acts as it.
- The live WebSocket takes people and keys that write: it writes in documents. A program edits a description there,
  as the TypeScript SDK does.
- Browsers of other sites cannot use a key: CORS is never granted.
