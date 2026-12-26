# ADR-0025: Insights are replayed from the events when they are asked for

- Date: 2026-12-26
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0004

## Context

#249 asks for a burn-up of each cycle, and for a team's velocity, cycle time, lead time and issues created and closed
by week. All of them need what issues were at past moments, not only what they are now: an issue that left a cycle
still counts in its scope until it left. The `events` table already keeps every change of an issue with its time, for
a year by default.

## Decision

Each chart is one endpoint. It reads the events of the issues that were ever in the team or the cycle, replays them
in the domain (`bento_domain::History`) into what each issue was after each event, and counts at the moments the
chart needs: the end of each day of a cycle, the end of each cycle, each week. Nothing is stored for it.

- An issue's team, cycle, state and estimate come from the fields its events carry; a state counts by its category,
  read from the team's states. Canceled issues leave the scope, as in a cycle's progress.
- Velocity is the last 6 cycles that started; the weekly charts go back 12 weeks; cycle time and lead time are the
  medians of the issues closed in a week.
- Whoever sees the team reads them. The app draws them with Rune's canvas: lines and bars, no chart library.

## Alternatives considered

- **Counters kept by the operations** (a row per team and day): quick to read, but a new chart or a fix to a count
  would only be right from the day it ships, and every operation that moves an issue would have to keep them.
- **SQL that does the counting**: less sent to the server, but the replay of before and after values in JSON is hard
  to read and to test there; in Rust it is a plain function with unit tests.
- **The issues table alone**: it has `started_at` and `completed_at`, but not what a cycle held on a given day.

## Consequences

- Each chart reads all the issue events of the workspace that name the team or the cycle. Fine for thousands of
  issues; past that, an index on those fields or the move of the statistics to ClickHouse (ADR-0004).
- Charts reach back no further than the events are kept (`[retention] events_days`). An issue older than that starts
  with what its later events say.
- A state deleted since an issue was in it counts as not started.
