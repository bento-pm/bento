# ADR-0038: Results by agent are counted when asked, and judge no one

- Date: 2026-12-28
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0025, ADR-0034, ADR-0035

## Context

#318: a team that has several agents wants to know which one to give a kind of work to. Bento has the sessions, their
cost, the merge requests and the reviews. The same figures can be read as a ranking, or turned on the people who review.

## Decision

1. **Counted when asked, from the rows there are**, as the other insights (ADR-0025). Only two facts were missing and are
   kept: the model a runner says it runs, and that a merged merge request was reverted.
2. **By issue, and only the finished ones are judged**: no open session of that agent, and no open merge request. What a
   failed session cost is in the cost of the merged ones.
3. **A merge request counts for every agent with a session behind it.** The lines add up to more than the team's total.
4. **A round is a commit that was reviewed**, with the last verdict on it: a second opinion on one commit is no new round.
5. **Under 10 finished issues, counts and no percentage.** A session without a cost is counted apart, and its issue is
   left out of the cost: it is not free.
6. **No score, no order by "best", and nothing about the people who review**, in the endpoint and not only on the page.

## Alternatives considered

- **One score by agent**: agents do not get the same issues, so it would compare the issues.
- **Credit the last agent only**: an agent whose work another one finished would show as a failure.
- **Find reverts in the diffs**: a change that undoes another is often a new choice. The text the forges and git write says
  it without guessing.

## Consequences

- An agent that starts on an issue before the period is left out of it for that issue, rather than half counted.
- The time waited for a person is read from the events: a session older than their retention shows none.
- A revert is seen by `bento-git` only, from `Reverts #3`, `This reverts merge request !3` or `This reverts commit …`.
  Reverting one commit of a merge request marks it whole, and reverting the revert does not clear it.
- The cost and the model are the runner's word. A session that ends before saying its model is on a line without one.
