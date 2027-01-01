# ADR-0051: Teams edit their states, and mark the two that Bento uses

- Date: 2027-01-01
- Deciders: Alice Snow
- Related: ADR-0004, ADR-0034, ADR-0035, ADR-0046

## Context

A team was born with six workflow states and kept them. Bento found two of them by their place: a review went to the last
`started` state, and a merge completed an issue with the first `completed` one. Once a team orders its states, a
drag that only means to tidy a board would change where its agents send their work.

States are also named, or held by id, in places that outlive them: saved views, issues, events.

## Decision

**A state may have a role**: `review`, where an issue goes when an agent opens a merge request for it, or `done`, where
it goes when its merge request is merged or its run had nothing to do. One state of a team at most has each, `review` a
`started` one and `done` a `completed` one; the database refuses anything else. The migration gives them to the states
that had them by place, so nothing moves for a team that changes nothing. An order never changes a role.

**Where work starts has no role.** It is the first `started` state that is not the one of reviews: where `bt` puts an
issue someone takes, and where one goes back when a review asks for changes. A new issue still goes to the first state.

**The five categories stay fixed**, and each keeps at least one state. Positions are written category by category, so
what reads the states by position finds those of a category together. A state does not change category: what its issues
and the charts say of it would change for the past too.

**Deleting a state asks where its issues go**, always, and moves them in the same transaction, those of the trash too:
none is ever without a state. Its role goes with them, or else, when they leave its category, to the state that had it by
place. The row is really deleted: whatever points to a state must say, with a foreign key on `(team_id, id)`, whether it
refuses the deletion or forgets the state.

**Saved views name states by their id** (ADR-0052), so a rename leaves them as they are. A deletion rewrites those of the
team that name the state, in the same transaction: they name the one that took its issues. Names are unique in a team whatever their case.

**The event of a deletion keeps the category of the state.** Charts are replayed from events: an issue that was done in a
state deleted since still counts as done then. It is newer than any event that names the state, so it is purged last.

**Members of the team and admins edit its states**, as its other settings. Guests do not.

## Alternatives considered

- **Keep finding them by place**, and say so in the settings: ordering a board would silently change what agents and
  merges do.
- **Two columns on the team**, naming its review and its done states: the two tables would point at each other, and a
  deletion could not hand the role over in one write.
- **Hide a deleted state rather than delete it**: every reader of states would have to leave the hidden ones out.
- **Saved views by the category and the name of the state**: each rename would rewrite them.

## Consequences

- An issue moved by a deletion has it in its activity, as from "another status", and webhooks hear each one. No inbox
  does.
- Clients read a whole workspace again after a deletion that moved issues, rather than one change per issue.
- A program that looks for the review or done state reads `role`, and falls back on the order for an older server.
