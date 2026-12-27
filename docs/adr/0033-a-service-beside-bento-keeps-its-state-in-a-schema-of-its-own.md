# ADR-0033: A service beside Bento keeps its state in a schema of its own of Bento's database

- Date: 2026-12-27
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0021, ADR-0030, ADR-0031, ADR-0032

## Context

`bento-discord` must remember which team goes to which channel, the OAuth client it registered and the linked
members' tokens (ADR-0031). It kept them in JSON files on a volume: a `ReadWriteOnce` volume to provision and back up
apart, tokens in clear on it, and one more thing an operator must not lose. `bento-git` kept where each pass left off
in memory, so the first pass after a start read every issue of both sides again. Every install of Bento already has a
PostgreSQL database, backed up (wiki/Backup.md). #277.

## Decision

- A service with something to remember keeps it in a **schema of its own of Bento's database**: `discord` for
  `bento-discord`, `git` for `bento-git`. Its connection's `search_path` is that schema, so its tables and its `_sqlx_migrations` are there,
  and its migrations (`crates/<service>/migrations`) run at its start.
- It never reads Bento's tables: Bento's data still comes only from the public API (ADR-0021, ADR-0030). The schema is
  storage, not a way in.
- It makes the schema at start if it is missing and it may. An operator can instead give it a role of its own and a
  schema made for it (`CREATE SCHEMA discord AUTHORIZATION bento_discord`), so that it can touch nothing of Bento's.
  The chart and docker-compose use Bento's own URL by default.
- What would let someone act in Bento (the members' tokens) is sealed with AES-256-GCM and a key of the service's own
  (`database.key`), as Bento seals its secrets (`server.instance_key`).
- The JSON files are gone without an import: no version with them was released. For `bento-git` the database is
  optional: without it, it starts from nothing as before.

## Alternatives

- **Files on a volume**: what it was; see Context.
- **A database of its own**: as clean, but one more database to create, back up and restore with Bento's.
- **In Bento, through its API** (a key-value store per agent): new API for one client, and the server would hold the
  service's secrets.

## Consequences

- A backup of Bento's database holds the services' schemas too; a restore brings them back with it.
- It still runs as one replica (`Recreate`): two would need a lock across them around a token refresh, since a refresh
  token used twice revokes the grant. The last message of an issue, edited for five minutes, stays in memory.
- A lost `database.key` loses no subscription: the members link again.
