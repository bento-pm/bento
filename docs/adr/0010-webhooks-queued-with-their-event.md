# ADR-0010: A webhook delivery is queued in the transaction of its event

- Date: 2026-12-23
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0004, ADR-0007, ADR-0009

## Context

Integrations want to hear of what happens in a workspace without asking every few seconds. A delivery goes to a server
Bento does not control, which may be slow, down, or a trap pointed at Bento's own network.

## Decision

Webhooks send `events` (ADR-0004). `log::event` writes the event and, in the same statement, one row of
`webhook_deliveries` per webhook of the workspace that wants it, with the body as it is sent. What changes in someone's
inbox (`notification.*`) is personal and is not sent. Only admins of the workspace, signed in, manage webhooks: a key
cannot (ADR-0009).

Every server runs a job that takes due deliveries with `FOR UPDATE SKIP LOCKED` and a 60-second lease, sends them, and
records how it went. A 2xx within 10 seconds is a delivery; anything else is tried again after 30 seconds, then twice
as long each time, 8 tries in about an hour. Redirects are not followed. Deliveries are kept 30 days.

Each body is signed: `Bento-Signature: t=<unix seconds>,v1=<hex of HMAC-SHA256(secret, "<t>.<body>")>`. The secret is
needed in clear to sign, so it is sealed with AES-256-GCM under `server.instance_key`, not hashed. It is shown once.

No delivery goes to a private network: the URL is checked when it is given, and again when it is sent, by a resolver
that only keeps public addresses, without any proxy.

## Alternatives considered

- **A job reading `events` afterwards**: no write in each operation, but it needs a cursor per webhook, and a webhook
  made later would get the past.
- **Sending from the operation itself**: a slow receiver would slow every write, and a rollback would already be sent.
- **A secret derived from the instance key and the webhook id**: nothing to store, but it could never be changed.
- **Letting self-hosted instances send to their own network**: often wanted, but a member who becomes an admin of a
  workspace could then read the cloud's metadata service or the database. Revisit with a setting of the instance.

## Consequences

- Each event costs one more insert-select, which finds nothing in a workspace without webhooks.
- Losing `server.instance_key` loses the secrets: webhooks must be made again. Changing it does the same.
- A receiver may get a delivery twice, when a server stops between sending and recording it: `Bento-Delivery` lets it
  tell.
- The first delivery of a webhook is its own `webhook.created`, which shows whether it is reached.
