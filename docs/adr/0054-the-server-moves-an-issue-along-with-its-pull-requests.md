# ADR-0054: The server moves an issue along with its pull requests, and never back

- Date: 2027-01-01
- Deciders: Alice Snow
- Replaces: ADR-0021, for completing the issue a merge closes
- Related: ADR-0004, ADR-0021, ADR-0034

## Context

`bento-git` completed an issue once a merge said it closed it, and nothing moved before that (#406). A team wants to
choose where its issues go when a pull request is a draft, is open and is merged. `bento-git` reads every open pull
request again every few minutes: if it moved the issues itself, each pass would undo what a person moved by hand.

## Decision

**The server moves the issue, in the transaction that writes the link.** It alone sees the state the link had before, so
a pull request moves its issue when it changes state, once, and a pass that reads the same state again moves nothing.
The three forges go through the same code. The event of the issue keeps the pull request, and its activity names it.

**The integration says what the forge's text means.** `closes`, on a link: whether the pull request says it closes the
issue. Left out, the issue stays where it is: `backfill` leaves it out, as does any client that knows nothing of this.

**A team chooses a state for each step, or nothing.** Without a choice, what happened before happens: a merge that closes
the issue moves it to the done state of the team (ADR-0051), whatever its other pull requests are.

**A chosen state for *merged* counts all the pull requests of the issue.** The issue moves when the last of them is over,
if one was merged, and a merge needs no word such as "Closes". One merged while others are open waits for them, even if
they are closed without a merge.

**Never back.** An issue moves only to a state after its own: by category first, then by the order of the team. A
completed or canceled one stays.

**A deleted state leaves "do nothing"**: the database empties the choice.

## Alternatives considered

- **`bento-git` reads the choice and changes the issue**: see the context; a move could also be lost between its two
  requests.
- **The last merge counts alone**: an issue in several parts would look done after the first.
- **Only merges that close the issue count for a chosen state**: a team that names its issues in its branches, and never
  writes "Closes", would see nothing move.

## Consequences

- `bento-git` must be of the same version as the server: an older one moves nothing before the merge, and completes what
  a merge closes whatever the team chose. A newer one than the server completes nothing.
- An agent's session that succeeds with a pull request still moves its issue to the review state (ADR-0034). The choice
  of the team for *open* applies after it, and only takes the issue further.
- A choice counts for the pull requests that change from then.
- A reverted merge does not count, and does not bring the issue back.
