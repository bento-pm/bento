# ADR-0035: A person reviews one commit, and a review is never changed

- Date: 2026-12-27
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0004, ADR-0007, ADR-0009, ADR-0016, ADR-0021, ADR-0034

## Context

An agent's merge request moves its issue to review, and there Bento stopped: who said yes, and to what, was nowhere.
It is the one step of the work that cannot be delegated, so it must be quick and leave a trace (#306).

## Decision

1. **An approval is for a commit.** A review names the commit that was read. It is refused if the link is at another one,
   checked while its issue is locked. After a push it is outdated, which is worked out when it is read, not stored.
2. **Only people review.** The route takes a signed-in person and no API key, not even a person's own: an agent that holds
   one would review itself. An application may do it for them with the OAuth scope `review` (ADR-0013), which they give
   apart from writing (#311). The review and the merge then keep the application's name as it was, and the issue's
   history shows it: *approved the code at 1a2b3c4, through Claude Code*.
3. **Whoever launched the agent may approve its work.**
4. **Asking for changes sends the work back**, in the same transaction: a session that follows the one behind the merge
   request, told the review, and the issue in its team's first started state. If the agent cannot start, the review is
   kept and the answer says why.
5. **Approving does not merge.** Merging is asked for apart, by a person too, and only of an approved commit (ADR-0021).

A review is only ever added. The last one of a commit counts, whoever wrote it.

## Alternatives considered

- **The forge's reviews**: they know nothing of criteria, evidence or sessions, cannot send an agent back, and differ too
  much from one forge to the next.
- **A comment with a flag**: a comment is edited and deleted, an approval must not be.
- **An `Approved` state**: states belong to the teams, and say nothing of the commit.
- **Refusing whoever launched the agent**: it would stop everyone who works alone. The forge's branch protection still
  asks for a second person where a team wants one.
- **One verdict per person, all needed**: a rule about who must approve, which the forges already have.

## Consequences

- Without a commit on the link there is no review: `bento-git`, or whatever writes the links, must send `head`.
- The reviews outlive the link and the purge of the events, and go in the exports.
- A member who wrote a review cannot be deleted from the database, only deactivated, as everywhere else.
