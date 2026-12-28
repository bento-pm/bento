# ADR-0037: What was decided in a session is kept for good, and a commit leads to it

- Date: 2026-12-28
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0004, ADR-0021, ADR-0034, ADR-0035

## Context

An agent's reasons go with its context, and the steps of its session, with the questions it asked, are events purged after
a year. The code stays, and the next agent simplifies the odd line that was there for a good reason (#316).

## Decision

1. **A session's decisions are rows of their own**, outside the retention of the events, and in the exports. The agent gives
   10 at most when it finishes, each with what, why, and what a reader would have expected.
2. **A person's answer is one too**, written in the transaction of the answer, with the question and who answered: often the
   most important one, and no one has to think of keeping it.
3. **`GET …/why` goes from commits to reasons**, through the commits of the links (ADR-0021), and never asks the forge. It
   answers per merge request, with the decisions of every round behind it.
4. **A commit it cannot tell of is left out of the answer**, the same for one that is unknown and one that leads to an issue
   the caller does not see. An empty entry with a reason would say that the issue exists.

## Alternatives considered

- **Keep every event for good**: most are noise ("read file X"). The ten sentences that matter cost nothing.
- **An ADR each time**: right for large choices. Nobody writes one for a retry on 503.
- **Have a model reconstruct the reasons from the diff**: it gives a plausible reason, not the real one.
- **A field for them in the summary**: free text cannot be shown beside a line of code, nor told from the rest.

## Consequences

- A decision is the agent's word, as evidence is: nothing checks it.
- They go with their issue when it is deleted for good.
- Answers given before this are not taken over: they are purged with their events.
- Of a merge request with too many commits, some do not lead to it: `partial` says so.
