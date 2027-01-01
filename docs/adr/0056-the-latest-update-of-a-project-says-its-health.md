# ADR-0056: The latest update of a project says its health

- Date: 2027-01-01
- Deciders: Alice Snow
- Related: ADR-0013, ADR-0017

## Context

The progress of a project counts its issues. It does not say whether the project goes well: that is what its people
think, and why (#408). An AI draft of an update became a doc, which the list of projects could not show.

## Decision

**An update is a health and a text, by someone, on a day.** The health is one of three: on track, at risk, off track.
The text is Markdown, and is not empty: a health alone does not say why.

**The health of a project is that of its latest update.** Nobody sets it elsewhere, so it always comes with its reason.
A project without an update has none. Deleting the latest gives back the health of the one before.

**Who may change the project posts, and so does its lead, even as a guest.** The lead answers for the project. Everyone
who sees the project reads.

**Only the author edits or deletes an update**, an administrator included: it is their word. A deleted one is gone, as
there is nothing under it to keep, and the updates of a deleted project go with it.

**The model fills the text, and never posts.** The draft goes in the field once they take it, and they press Post
(ADR-0017). It proposes no health.

**An update publishes an event of its project**: `project_update.created`, `.edited` and `.deleted`, with its id and its
health. Webhooks carry it without the text, as they do for a comment.

## Alternatives considered

- **A health on the project, set on its own**: it grows old, and nobody knows since when or why.
- **Comments on a project**: a thread has no health and no latest word.
- **The model posts an update each week**: nobody would answer for it.

## Consequences

- Nobody is notified of an update, and nobody is reminded to post one.
- An assistant reads and posts updates through the MCP server, and deletes none.
- The export of the workspace has the updates within their project, in `projects.json`.
