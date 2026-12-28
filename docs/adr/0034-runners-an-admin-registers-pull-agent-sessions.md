# ADR-0034: Runners an admin registers pull agent sessions with a lease

- Date: 2026-12-27
- Deciders: Max Batleforc
- Replaces: ADR-0011
- Related: ADR-0002, ADR-0004, ADR-0009, ADR-0016, ADR-0020, #299

## Context

An agent is a member of a workspace (ADR-0009) that runs elsewhere: a `caffeine-runner` on a server, a hooked hub in
front of a few machines, a laptop. Bento must hand it the issues it is given, know whether it still runs them, and show
what it does. Runners are often behind NAT or on a machine that sleeps, with no address Bento could call.

Which machine may run what is the admin's to say. A machine that names and labels itself can claim any session of the
agent, and with the agent's key it reads all of them, and all that agent sees.

## Decision

Bento is the control plane and runners are adapters of one port, the runner protocol: any program that speaks it runs
sessions, headless or interactive.

An admin registers each machine: a unique name, its labels, the agents it runs. It gets a key of its own, shown once.

- That key acts as no member. It lists and claims the pending sessions of its agents whose `runs_on` its registered name
  and labels cover; what the machine says of itself is not read. For a session it holds, it reports, reads the issue and
  comments on it as the agent. Every other route refuses it.
- Its agents, name and labels are read again at each try of a claim, and its agents at each call on a session: a change
  or a removal by the admin counts at once.
- Once an agent has a registered runner, only registered runners claim its sessions: the agent's own key gets 403. An
  agent without one is run with its own key, by a runner that names and labels itself, as before.

How a runner works, whichever key it has:

- `POST /agent-sessions/claim` takes the oldest pending session whose `runs_on` the runner matches (its labels, or its
  name), waiting up to 30 seconds for one, woken by Postgres when one is opened. The session is held for a 60-second lease.
- Every later call (`heartbeat`, `steps`, `PATCH`, `evidence`, `finish`) holds it one more lease, and answers its status:
  `canceled` tells the runner to stop.
- Each claim gets a token, and every later call sends it (`?claim=`). Bento only takes the calls of the claim that
  holds the session: a runner whose lease ran out gets 409 and stops, even once another runner took the session, and
  can no longer hold it for that one. Without the token, two machines would run the same session.
- A job takes back every 15 seconds the sessions whose lease ran out: back to pending, its token cleared, failed after
  the third claim. A claim with a person's token does not count: a tab that closes is not a runner that died.
- A runner that waits for a person says so (`PATCH`, `waiting`, with what for and the `choices` they may pick). Who
  started the session, or an admin, answers on the issue; the answer comes back in the next call's state, and the
  runner takes it up by saying where the session is. The answer is a field of the session, not a call to the runner:
  the runner still only pulls.
- A runner that waits for a person to pick a session, rather than claiming, says it is there with
  `POST /runners/presence`, so it stays listed online. A registered runner need not: any of its calls says so.
- A session that finishes `succeeded` with a pull request moves its issue to its team's review state, the last
  `started` one, as a change by the agent in the same transaction, unless it is there already or closed: what is left
  is a review.

- A runner says of each criterion of the issue whether it holds and what shows it (`PUT …/evidence`). It is a claim by
  the agent, kept with the commit and the wording it is about, and never shown as checked. A session may succeed without
  any.

Claims use `FOR UPDATE SKIP LOCKED`, so runners of the same agent never take the same session. Steps are
`agent_session.step` events of the session, in the transaction that keeps them (ADR-0004). They are many, so they go
only to the webhooks that name them (ADR-0020). Bento keeps every runner that claimed, with its labels and when it was
last seen, so people pick a machine that is online.

## Alternatives considered

- **Bento pushes sessions to runners** (a webhook per runner): no wait, but every runner needs an address Bento
  reaches, and Bento must never call a private network (ADR-0020).
- **A WebSocket per runner**: sessions arrive at once and a cancel too, but a connection per runner on every server,
  and the same long poll is needed behind proxies that drop them.
- **The agent's key only** (ADR-0011): one key to hand out, and stopping the agent stops its runners. But every machine
  with it reads all that the agent sees and takes any of its sessions, and revoking one machine revokes them all.
- **Labels set by an admin, on runners that still call with the agent's key**: a machine would only have to say another
  name.
- **A session that succeeds only with evidence**: every runner in use would break on the day of the upgrade, and agents
  would write anything to get through.
- **Bento runs the checks itself**: no word to take, but Bento becomes a CI, with machines and secrets (ADR-0015).
- **Agent keys refused at once**: one rule instead of two, but every runner in use would stop until it is registered.

## Consequences

- The token is a fence, not a secret: the key is what lets a runner in. It only tells two claims of the
  same session apart.
- A waiting claim holds no database connection: opening a session, or taking one back, sends
  `pg_notify('bento_pending_sessions', agent)` at the commit, and the one listener of each server wakes only the
  claims of that agent. Hundreds of idle runners cost one claim each per 30 seconds.
- Every waiting runner of an agent wakes for its new session, and one takes it. An agent with hundreds of runners
  would rather wake one at a time.
- A runner that loses the network for more than a lease loses its session: its next call gets 409 and it must stop.
- Removing a runner stops it at its next call, and its sessions go back to pending once their lease runs out.
  Deactivating an agent stops its sessions, whoever runs them.
- Removing the last registered runner of an agent lets the agent's key claim again.
- The agent's settings go to the runner with each session, as before: they are no place for a secret.
- A person's application claims with their grant (ADR-0013, the `sessions` scope) only a session they started, of an
  interactive agent, by its id. It is refused for an agent that has registered runners, until it gets a
  rule of its own.
