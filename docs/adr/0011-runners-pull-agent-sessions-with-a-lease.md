# ADR-0011: Runners pull agent sessions with a lease, with the agent's key

- Date: 2026-12-23
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0002, ADR-0004, ADR-0009, ADR-0020

## Context

An agent is a member of a workspace (ADR-0009) that runs elsewhere: a `caffeine-runner` on a server, a hooked hub in
front of a few machines, a laptop. Bento must hand it the issues it is given, know whether it still runs them, and show
what it does. Runners are often behind NAT or on a machine that sleeps, with no address Bento could call.

## Decision

Bento is the control plane and runners are adapters of one port, the runner protocol: any program that speaks it runs
sessions, headless or interactive. A runner calls Bento with the agent's API key, and with nothing more:

- `POST /agent-sessions/claim` takes the oldest pending session of the agent whose `runs_on` the runner matches (its
  labels, or its name), waiting up to 30 seconds for one, woken by Postgres when one is opened. The session is held for a 60-second lease.
- Every later call (`heartbeat`, `steps`, `PATCH`, `finish`) holds it one more lease, and answers its status:
  `canceled` tells the runner to stop.
- Each claim gets a token, and every later call sends it (`?claim=`). Bento only takes the calls of the claim that
  holds the session: a runner whose lease ran out gets 409 and stops, even once another runner took the session, and
  can no longer hold it for that one. Without the token, two machines would run the same session.
- A job takes back every 15 seconds the sessions whose lease ran out: back to pending, its token cleared, failed after
  the third claim.
- A runner that waits for a person says so (`PATCH`, `waiting`, with what for and the `choices` they may pick). Who
  started the session, or an admin, answers on the issue; the answer comes back in the next call's state, and the
  runner takes it up by saying where the session is. The answer is a field of the session, not a call to the runner:
  the runner still only pulls.
- A runner that waits for a person to pick a session, rather than claiming, says it is there with
  `POST /runners/presence`, so it stays listed online.
- A session that finishes `succeeded` with a pull request moves its issue to its team's review state, the last
  `started` one, as a change by the agent in the same transaction, unless it is there already or closed: what is left
  is a review.

Claims use `FOR UPDATE SKIP LOCKED`, so runners of the same agent never take the same session. Steps are
`agent_session.step` events of the session, in the transaction that keeps them (ADR-0004). They are many, so they go
only to the webhooks that name them (ADR-0020). Bento keeps every runner that claimed, with its labels and when it was
last seen, so people pick a machine that is online.

## Alternatives considered

- **Bento pushes sessions to runners** (a webhook per runner): no wait, but every runner needs an address Bento
  reaches, and Bento must never call a private network (ADR-0020).
- **A WebSocket per runner**: sessions arrive at once and a cancel too, but a connection per runner on every server,
  and the same long poll is needed behind proxies that drop them.
- **A runner key of its own**, for a machine shared by several agents: one less key per agent, but a key that acts as
  no member, and is not stopped when the agent is deactivated. A hooked hub holds the keys of the agents it serves.

## Consequences

- The token is a fence, not a secret: the agent's key is still what lets a runner in. It only tells two claims of the
  same session apart.
- A waiting claim holds no database connection: opening a session, or taking one back, sends
  `pg_notify('bento_pending_sessions', agent)` at the commit, and the one listener of each server wakes only the
  claims of that agent. Hundreds of idle runners cost one claim each per 30 seconds.
- Every waiting runner of an agent wakes for its new session, and one takes it. An agent with hundreds of runners
  would rather wake one at a time.
- A runner that loses the network for more than a lease loses its session: its next call gets 409 and it must stop.
- Revoking the agent's key, or deactivating it, stops its runners at their next call.
- Anything that holds the agent's key can claim its sessions: the key is the runner's whole secret.
