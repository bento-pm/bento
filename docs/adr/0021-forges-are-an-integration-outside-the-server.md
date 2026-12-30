# ADR-0021: Forges are an integration outside the server, written on the public API

- Date: 2026-12-25
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0009, ADR-0034, ADR-0020

## Context

Epic #184 ties merge requests, their CI and forge issues to Bento issues, for GitHub, GitLab and Forgejo. Each forge
has its own API, webhooks, signatures and limits, and they change on their own schedule. Many instances will never
connect one.

## Decision

`bento-git` is a service of its own, in this repository (`crates/bento-git`) but not in the server, with its own
binary and image (`<repository>-git`). It acts through the public Rust SDK as one API key, an agent of the workspace
(ADR-0009). Like `caffeine-runner` (ADR-0034), it needs no more of Bento than any other integration could use:

- The server only gains generic **external links** (#185) on issues and sessions, with a state and a CI status, and
  an issue's CI (the worst of its open merge requests) in the lists. The app shows them only where some exist, so an
  instance without `bento-git` looks and behaves as before.
- A `Forge` trait holds what differs: reading a merge request, its CI and its diff, listing the open ones, checking
  and reading a webhook; an `Issues` trait the issues and comments. One adapter per forge: Forgejo (and Gitea),
  tested end to end against a real one; GitHub and GitLab, tested on recorded answers, as no throwaway instance of
  them runs in CI.
- A merge request's diff is kept as a snapshot, the attachment of its link, taken again at each new head commit
  (#187): the app reads it without a forge token, and while the forge is down. Past 1 MiB or 300 files, only the
  names of its files are kept. Anyone who writes on the issue could attach a file of that name, so `bento-git` replaces
  one it did not attach itself. Another diff calls off the merge asked for, and an approval is good for the diff it was
  given on. Once an admin named the forge's agent (ADR-0040), the server refuses a diff from anyone else.
- A link says the commit it is at, with the CI and the diff of that one, and once merged the commits that landed on
  the target branch (#304). Bento keeps them because nobody can ask the forge later: it holds no token. A rebase gives
  commits other ids, so they are found again by their message and author date. Past 250, only the merged one is kept,
  and says so. To Bento a commit is an opaque text.
- Webhooks make it quick, and a pass over every open merge request every few minutes makes it right: a lost webhook,
  or a CI that sends none, is caught at the next pass.
- It merges what a person asks for in Bento (#309), only in the repositories whose configuration says so. The server
  still holds no token: it checks that a person asks, for a commit whose last review approves it and whose CI passed,
  and keeps the request on the link. `bento-git` hears it by webhook or at its next pass, reads the CI again, and tells
  the forge which commit it is, so that a push in between is refused there too. A refusal is kept in the forge's words
  and not tried again; an outage is. One merge request is handled at a time, so the webhook and the pass never both
  merge it.
- An issue key in a merge request's branch, title or description links it. "Closes KEY" in a merged one completes the
  issue. The run of an agent whose branch is the merge request's gets the link too.
- Two-way issue sync (#190) keeps only where its pass left off and a digest of what both sides last had in common of
  each issue, in its own schema (ADR-0033) or, without a database, in memory. The external reference of a Bento issue
  says which forge issue it is; a mirrored comment carries the forge comment's address, or a hidden mark of the Bento
  one. Anyone may write a reference on their issue, so only the issues of the synced project are followed: one moved out of
  it is no longer synced. What `bento-git` wrote itself, as its key or its forge account, is never read back, so nothing echoes.
- The side that no longer has the value both last had in common is the one that changed a field, so two people
  changing two fields on two sides both keep theirs, whether a webhook or the pass sees it first (#282: the pass used
  to compare whole issues by their `updated_at`, and undid one of the two when it ran before their webhooks). A webhook
  carries only the fields its event names (Bento's `before`/`after`, the forge's action). A forge edit of a description
  replaces it whole (ADR-0005).
- To hear Bento's events, it lives on the network the instance allows its webhooks to reach (ADR-0020).

## Alternatives considered

- **In the server**: one process less, but forge tokens, rate limits and three APIs inside the core. Every instance
  would carry it, and an outage of a forge would be the server's problem.
- **A repository of its own**: cleaner apart, but every SDK change would need a release before it could be used.
  Here it is built and tested with the SDK it uses.
- **The server merges**: a second quicker, at the price of forge tokens in the core.
- **Each member's own forge account**: the merge would carry the right name, but it takes an OAuth application per forge
  and tokens per person to keep. To look at again if teams ask.
- **The forge's auto-merge**: not the same on the three, and it does not know the approval given in Bento.
- **Polling only**: simpler, but minutes late on every change. **Webhooks only**: quick, but a lost delivery is lost
  for good.

## Consequences

- The same field changed on both sides before a sync keeps the value of the side the webhook is from; in the pass, of
  the issue written last, not of the later field. So does a field both sides never had in common.
- A mirrored comment is rewritten from its source each time the issue is synced, so an edit made to the copy itself
  is undone; deleting the source deletes the copy. A note deleted on GitLab sends no event: its copy stays until the
  next change to the issue.

- Where it may merge, a service that only read can change the main branch. The forge shows its account as the author, so
  the commit names the member who asked.
- No CI yet looks like no CI: the server refuses when another merge request of the repository had one. The first one of a
  repository can still be merged before its CI starts; the forge's required checks prevent it.
- One more thing to run, configure and upgrade for those who want it, and nothing for those who do not.
- It writes as an agent: its links and the issues it completes show under its name in the activity.
- A merge request merged or closed while its webhook was lost stays open in Bento until the next event on it: the
  pass reads open ones only.
