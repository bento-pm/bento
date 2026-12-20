# ADR-0004: One port method is one transaction, and writes two logs

- Date: 2026-12-20
- Deciders: Max Batleforc
- Replaces: —
- Related: —

## Context

Creating an issue also has to tell connected clients and leave a trace for activity and audit. If one of the three
is missing, clients drift or the history lies. The history is also what may move to ClickHouse one day.

## Decision

A port method is a whole business operation and commits once. In that transaction it writes to two tables:

- `change_log`, numbered per workspace without gaps, which clients replay to catch up, purged after 30 days;
- `events`, append-only, for activity, audit, agent steps and statistics, read through the `EventStore` port.

Connected clients follow `change_log` over a WebSocket. The commit itself wakes the servers, with a Postgres `NOTIFY`
that only names the workspace: each connection then reads the log, and leaves out what its person may not see.

Writing a description with others saves an update every few letters. Each one is committed and announced the same way,
by the name of its document, but is not worth a line in the logs: `change_log` gets one at most every 10 seconds and
one when the person stops, `events` one per person every 10 minutes.

ClickHouse will be fed from `events`, never written to by an operation.

## Alternatives considered

- **A transaction handle passed between ports**: flexible, but shows sqlx to the domain.
- **One log for both**: the two have different readers, contents and lifetimes.
- **Writing to Postgres and ClickHouse at once**: no transaction covers both, so they end up disagreeing.
- **Sending changes from the memory of the server that made them**: a second server would not hear of them, and a lost
  message would stay lost.

## Consequences

- Writers of one workspace wait for each other while the number is taken, so it is taken last.
- A client absent for longer than the retention loads its workspace again.
- Each change costs a few reads per person connected. Share them per workspace if hundreds are connected at once.
- Revisit if a single workspace needs more than a few hundred writes per second.
