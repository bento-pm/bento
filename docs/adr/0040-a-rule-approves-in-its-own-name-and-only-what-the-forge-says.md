# ADR-0040: A rule approves in its own name, and believes only the forge

- Date: 2026-12-28
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0015, ADR-0021, ADR-0035, ADR-0039

## Context

#319: the tenth green patch bump of the week teaches nobody anything, and approving without reading becomes a habit that
spreads to the changes that matter. Some of it may merge without a person. But an agent has a Bento key that writes: it can
link a merge request, call its CI green, attach a file named as a diff, add a label, or write an issue with easy criteria.

## Decision

1. **A rule names all of**: agents, labels, paths, the most lines. It also wants a CI that succeeded and, for each criterion,
   a proof at that very commit, its id in full. At the least doubt, a person decides, and the review page says which doubt
   it was.
2. **Only one account is believed** about the link, the CI and the diff: the agent `bento-git` writes as, which an admin
   names and which no rule may name. The diff must be one that it attached, for that commit.
3. **Labels and criteria count when a person signed in wrote them**, not an agent, nor a key or an assistant in their name.
   Bento keeps that with each. What a recurring task brings counts until anything else changes the task, and from then on
   never.
4. **The diff is read whole or not at all.** Both names of a rename count. A symbolic link, a submodule, a binary file, a
   file moved without a change, a cut diff, a quoted name or a hunk that does not add up go to a person.
5. **Paths that need a person win over every rule**, whatever the case of their letters. Lock files too, unless the rule
   says it is about them.
6. **The rule signs**, with its name and who wrote it. A review and a merge have either a person or a rule, never both. Its
   approval is good for its own merge only: a person who presses Merge approves first.
7. **A person wins.** One who asked for changes, at any commit, is the one to say they are done, in the next merge request
   of the issue or of the commit too.
8. **It is judged again each time `bento-git` writes the link**, which is just before each merge, in one transaction that
   holds the rules and the issue. What no longer holds calls the merge off. Then `bento-git` reads the CI, the diff and
   the state on the forge once more. The diff is the one of the commit **against the default branch**, never the one the
   merge request shows, and must have the SHA-256 the rule read: who made the merge request can aim it at a branch of
   theirs, then at the main one, and the commit stays the same. Forgejo gives no such diff, so there a merge request that
   ever changed target goes to a person.
9. **Dry run first.** A rule says what it would do beside 20 decisions of people before the server lets an admin turn it on.
   Only those it would have approved count. Writing it again starts it again. Off, or all stopped, counts at once.
10. **Only an admin signed in writes them**, never a key or an application, and each change is an event with its before
    and after.

## Alternatives considered

- **Let a model judge the risk**: the very code it reads can talk it into it.
- **The forge's own rules** (CODEOWNERS, auto-merge): they stay in force, and win. They know neither the agent nor the
  criteria.
- **Trust levels for agents**: they do not answer "may *this* merge?".
- **Believe any key of an admin**: people give theirs to their agents.
- **Let the rule turn itself on after enough agreement**: a run of easy ones would open the door with nobody there.

## Consequences

- `bento-git` needs an agent of its own, and one that is not up to date fails on a merge without a person rather than do it.
- Who holds the key of that agent, or the account of `bento-git` on the forge, holds the door.
- A CI that starts its checks one after the other can look green for a moment. The required checks of the forge are what
  stops that, as an agent whose forge token may write statuses.
- Between the last reading and the merge, some milliseconds stay: retargeted then, it lands in another branch.
- A CI can be made to succeed by who may push, such as a pipeline started by hand with variables that skip jobs.
- What was there before counts as written by no person: a recurring task has to be made again.
- Rules merge in the default branch of every repository `bento-git` may merge in, and count lines, not their length.
- The 20 decisions may be of one person: the admin who turns the rule on is who judges them.
- A merge request that names several issues always needs a person.
