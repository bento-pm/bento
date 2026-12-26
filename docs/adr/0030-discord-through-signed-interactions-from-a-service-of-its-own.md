# ADR-0030: Discord is reached through signed HTTP interactions, from a service of its own

- Date: 2026-12-26
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0009, ADR-0020, ADR-0021, ADR-0026

## Context

#263 asks for a Discord bot: a team's work in its channel, and issues filed, found and moved from Discord. Slack is
already there (ADR-0026), as `bento-slack`. Discord offers two ways in: the **Gateway**, a WebSocket kept open that
receives every event of the servers the bot is in, and **interactions over HTTP**, where Discord posts each command,
button and modal to one URL, signed with the application's Ed25519 key.

## Decision

`bento-discord` is a service of its own (`crates/bento-discord`), built like `bento-slack`: the public Rust SDK as one
agent's key (ADR-0009), Bento's events from a Bento webhook (ADR-0020), nothing new in the server.

- Discord's interactions come to `POST /discord/interactions`. The signature (`X-Signature-Ed25519` over
  `X-Signature-Timestamp` and the body) is checked against the application's public key before anything is read, and
  anything older than five minutes is refused. A `PING` is answered with a `PONG`.
- It writes in Discord only through the REST API, with its bot token: no Gateway, so nothing to keep connected, no
  message content read, no privileged intent.
- At each start it overwrites its commands in each configured server (bulk overwrite, per guild), so a new version
  brings its commands and drops the ones it no longer has. Per guild, not global, because a guild's commands change at
  once, where global ones take up to an hour.
- Settings come from `bento-discord.toml` and `BENTO_DISCORD__<SECTION>__<NAME>` variables, as the server's do.

## Alternatives considered

- **One chat service for Slack and Discord**: signatures, payloads, answers and messages differ at every step; the
  shared layer would be written for two cases and fit neither. What they both format (an issue as a message) can be
  shared once a third chat comes.
- **The Gateway**: needed to read or unfurl messages, but it means a connection to keep alive and resume, sharding past
  2,500 servers, and the *Message Content* privileged intent. Nothing asked so far needs it.
- **Global commands**: one registration for every server, but each change takes up to an hour to show.

## Consequences

- Discord must reach `/discord/interactions` over HTTPS, and answer within three seconds: slower work is a deferred
  answer, edited afterwards.
- Adding a server means adding its id to `guilds` and restarting, until the bot is installed in many.
- Unfurling Bento links pasted in Discord waits for a reason to open the Gateway.
