# ADR-0021: Forges are an integration outside the server, written on the public API

- Date: 2026-12-25
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0009, ADR-0011, ADR-0020

## Context

Epic #184 ties merge requests, their CI and forge issues to Bento issues, for GitHub, GitLab and Forgejo. Each forge
has its own API, webhooks, signatures and limits, and they change on their own schedule. Many instances will never
connect one.

## Decision

`bento-git` is a service of its own, in this repository (`crates/bento-git`) but not in the server, with its own
binary and image (`<repository>-git`). It acts through the public Rust SDK as one API key, an agent of the workspace
(ADR-0009). Like `caffeine-runner` (ADR-0011), it needs no more of Bento than any other integration could use:

- The server only gains generic **external links** (#185) on issues and sessions, with a state and a CI status, and
  an issue's CI (the worst of its open merge requests) in the lists. The app shows them only where some exist, so an
  instance without `bento-git` looks and behaves as before.
- A `Forge` trait holds what differs: reading a merge request, its CI and its diff, listing the open ones, checking
  and reading a webhook; an `Issues` trait the issues and comments. One adapter per forge: Forgejo (and Gitea),
  tested end to end against a real one; GitHub and GitLab, tested on recorded answers, as no throwaway instance of
  them runs in CI.
- A merge request's diff is kept as a snapshot, the attachment of its link, taken again at each new head commit
  (#187): the app reads it without a forge token, and while the forge is down. Past 1 MiB or 300 files, only the
  names of its files are kept.
- Webhooks make it quick, and a pass over every open merge request every few minutes makes it right: a lost webhook,
  or a CI that sends none, is caught at the next pass.
- An issue key in a merge request's branch, title or description links it. "Closes KEY" in a merged one completes the
  issue. The run of an agent whose branch is the merge request's gets the link too.
- Two-way issue sync (#190) keeps no store either. The external reference of a Bento issue says which forge issue it
  is; a mirrored comment carries the forge comment's address, or a hidden mark of the Bento one. What `bento-git`
  wrote itself, as its key or its forge account, is never read back, so nothing echoes.
- A webhook carries only the fields its event names (Bento's `before`/`after`, the forge's action), so two people
  changing two fields on two sides both keep theirs. The pass, for what a lost webhook dropped, compares whole issues
  by their `updated_at`: the side written last wins every field that differs. A forge edit of a description replaces
  it whole (ADR-0005).
- To hear Bento's events, it lives on the network the instance allows its webhooks to reach (ADR-0020).

## Alternatives considered

- **In the server**: one process less, but forge tokens, rate limits and three APIs inside the core. Every instance
  would carry it, and an outage of a forge would be the server's problem.
- **A repository of its own**: cleaner apart, but every SDK change would need a release before it could be used.
  Here it is built and tested with the SDK it uses.
- **Polling only**: simpler, but minutes late on every change. **Webhooks only**: quick, but a lost delivery is lost
  for good.

## Consequences

- Within one pass, a field changed on both sides while webhooks were lost keeps the later issue's value, not the
  later field's.
- A mirrored comment is rewritten from its source each time the issue is synced, so an edit made to the copy itself
  is undone; deleting the source deletes the copy. A note deleted on GitLab sends no event: its copy stays until the
  next change to the issue.

- One more thing to run, configure and upgrade for those who want it, and nothing for those who do not.
- It writes as an agent: its links and the issues it completes show under its name in the activity.
- A merge request merged or closed while its webhook was lost stays open in Bento until the next event on it: the
  pass reads open ones only.
