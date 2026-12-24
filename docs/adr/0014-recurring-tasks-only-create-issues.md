# ADR-0014: A recurring task only creates issues, once per tick, claimed like a webhook delivery

- Date: 2026-12-24
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0004, ADR-0010, ADR-0011

## Context

Maintenance (dependency bumps, audits, CVE triage…) comes back on a schedule. A recurring task holds an issue template,
a cron with a time zone, and the projects of a team it covers. Several servers may run at once, and any of them may be
down when a tick comes.

## Decision

A tick only **creates issues**, one per project, from the template. Bento never runs the work: an issue assigned to an
agent opens a session, which a runner claims and runs, as for any assignment (ADR-0011).

A project whose last occurrence is still **open is skipped**, and the `recurring_task.fired` event says so.

Every server runs a job that, every 30 seconds, takes the due tasks with `FOR UPDATE SKIP LOCKED` and a 60-second
lease, as webhook deliveries are (ADR-0010), and fires each in one transaction: its issues, its next run and the event
(ADR-0004). The fire locks the task again and refuses one that is no longer due, so two servers never fire the same
tick. A task that fails (a label gone, say) stays due: it is taken again when its lease ends, a minute later, and the
others go on.

The next run is the first **after now**, not after the missed tick: after a downtime, a task fires once. A schedule
that has no run left, or no longer reads, is paused, as its creator.

## Alternatives considered

- **Bento running the work itself**: a second executor beside the runners, with its own machines and secrets.
- **One issue per tick, piling up**: a week of a stuck daily task leaves seven issues saying the same thing, and seven
  agent sessions doing the same work. The open one already says it is to be done.
- **Catching up every missed tick**: the same pile, at once, at restart.
- **A single scheduler, elected**: one more moving part; the lease and the row lock already make any number safe.

## Consequences

- A tick fires up to 30 seconds late.
- A task that keeps failing is retried every minute, logged each time, until someone fixes it or pauses it.
- A paused-on-its-own task shows in the change log as a change by its creator.
