# ADR-0039: Agents stop at a budget their runners report

- Date: 2026-12-28
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0016, ADR-0034, ADR-0038

## Context

#319: what keeps a team from handing more to agents is one that loops all night, and its bill. Bento does not run agents
nor pay for them: it only knows the cost their runners report.

## Decision

1. **Limits on what is reported**: by session, by month, and how many run at once, for a team and for the workspace. The
   workspace's hold for every team, so the lowest counts.
2. **A session past its limit is canceled**, in the transaction that adds the cost. The runner learns it as any cancel
   (ADR-0034). The cost that comes with a session's end cancels nothing: the work is done, and kept.
3. **A spent month opens nothing**, whoever asks: a launch, an assignment, a review that sends back, a suggestion. It also
   holds the sessions that were opened before and that no runner took. Those that run go on, each under its own limit.
4. **A recurring task makes its issue all the same**, without a session: no one is there to read a refusal.
5. **Claims take turns** on the budget row where the number at once is limited, or two would take the last place.
6. **Only an admin signed in sets it**, never a key, and each change is an event with its before and after.

## Alternatives considered

- **Cancel everything when the month is spent**: it throws away work that was paid for. The limit by session bounds it.
- **Refuse to end a session that says no cost**: its runner would lose the session, and two others would run it again.
- **An estimate from the tokens**: prices change, and Bento would have to know them all.

## Consequences

- It stops accidents, not a runner that lies. A month can end past its limit, by what ran when it was reached.
- A session counts whole in the month it was opened, in the team its issue is in now.
- An agent refused for its last session without a cost cannot prove it says one now: an admin turns that off for a run.
- A pending session that waits for its turn looks like one that waits for a runner.
