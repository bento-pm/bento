# ADR-0026: Slack is reached through an incoming webhook and a slash command, from a service outside the server

- Date: 2026-12-26
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0009, ADR-0020, ADR-0021

## Context

#65 asks for Slack: a team wants to see in a channel what happens to its issues, and to file one without leaving
Slack. Most instances will never connect it, and Slack's API changes on its own schedule.

## Decision

`bento-slack` is a service of its own (`crates/bento-slack`, image `<repository>-slack`), built like `bento-git`
(ADR-0021): it acts through the public Rust SDK as one agent's key (ADR-0009) and hears Bento's events from a Bento
webhook (ADR-0020).

- It posts to one channel through a Slack **incoming webhook**: a URL that only posts there. It keeps no Slack token.
- `/bento TEAM title` is a Slack **slash command** sent to it. Each one is checked against the app's signing secret and
  refused past five minutes, before Bento is called; the answer is the command's reply, so no token is needed either.
- Only issues created, moved to another state, and commented make a message; the rest is ignored.

## Alternatives considered

- **In the server**: one process less, but Slack's secrets and API in the core of every instance.
- **A Slack app installed over OAuth, with a bot token**: several channels and threads become possible, but Bento would
  keep tokens per Slack workspace, and need a public install flow. Worth it when one instance serves teams in
  several channels.
- **Slack's Events API** for two-way sync of threads and comments: much more to keep right, for little asked so far.

## Consequences

- One channel per `bento-slack`: a second channel means a second one, with its own webhook and key.
- Slack must reach `/slack/command` over HTTPS, so that one route is public; the Bento webhook route need not be.
- The issues it files are created by its agent; their description names the Slack user.
