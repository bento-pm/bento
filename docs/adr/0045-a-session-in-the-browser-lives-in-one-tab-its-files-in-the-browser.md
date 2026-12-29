# ADR-0045: A session in the browser lives in one tab, its files in the browser

- Date: 2026-12-29
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0011, ADR-0013, ADR-0041, ADR-0043, ADR-0044

## Context

The page of `bento-shell` (#294) runs an agent session in a tab: it is the runner, and holds the session while its Linux
works. A tab is closed, reloaded, opened twice, or left behind another one for hours, and it shares Bento's address.

## Decision

- **One disk for each person and workspace**, in the browser's private files, under the id of their membership: clones,
  sign-ins and tools stay from one session to the next. A Web Lock gives it to one tab at a time. Another tab says for
  which issue it is open, and claims nothing until it is free.
- **The claim is kept beside the disk**. The tab that gets the disk goes on with it, since no other one here can be using
  it; without that, a page opened again would wait a minute for its own lease.
- **Heartbeats are timed by a worker**: browsers slow the timers of a hidden page to one a minute, the length of a lease.
  When the computer slept past it, the page claims again, and Linux never stopped.
- **The disk is written before a session is said to be over**, and every 20 seconds: Linux alone waits up to 30, and a tab
  closed before that loses files. The browser asks before it closes a session that runs, which leaves the time to write.
- **The refresh token is in the browser's storage, the access token in memory.** Tabs take turns to renew, since a refresh
  token used twice revokes the grant. Calls go without Bento's cookie: the page has only what the scope `sessions` gives.
- **The guest speaks to Bento through one command, `bento`**, that the page runs: `issue`, `step`, `wait`, `finish`. It gets
  no token.
- **A canceled session stops Linux.** A finished one leaves its terminals open to be read, without a network.

## Alternatives considered

- **A disk for each session**: nothing shared between two agents, but a sign-in to the model and the forge each time.
- **The TypeScript SDK**: its loop is for a process that takes sessions one after the other. The page needs to say who holds
  the session, and to take it back. It takes only the types, from `openapi.json`.
- **A service worker** to hold the session without the page: it cannot run Linux, and would say that it runs when it does not.

## Consequences

- All the sessions of a person in a workspace share what is on their disk: an agent's settings, written by whoever owns it,
  run beside the credentials that another one left. As on their own computer, start the agents you trust.
- Two sessions at once take two browsers, or two profiles.
- The browser may delete the files if the disk of the computer is full, and clearing the data of the site does it too. What
  counts is pushed.
- Ctrl+Shift+T belongs to the browser: a new terminal is Ctrl+Shift+Enter.
