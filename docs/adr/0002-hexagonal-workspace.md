# ADR-0002: The domain owns the ports, adapters are separate crates

- Date: 2026-12-20
- Deciders: Max Batleforc
- Replaces: —
- Related: —

## Context

Files must be able to live on a disk or in S3, and some data may leave Postgres for ClickHouse. SQL in the HTTP
handlers, as in the first version, makes both a rewrite.

## Decision

`bento-domain` holds entities, rules and port traits, and depends on neither sqlx, actix nor object_store. Each
technology is an adapter crate implementing those ports. `bento-server` picks the adapters from the settings.

File storage is the exception: the `ObjectStore` trait of object_store already covers a disk and S3, so it is the port.

## Alternatives considered

- **Modules in one crate**: less ceremony, but nothing stops a handler from calling sqlx.
- **A generic repository per table**: ports would mirror the tables, and an operation touching three of them would
  have no owner for its transaction.

## Consequences

- The compiler refuses a forbidden dependency between layers.
- A new technology is a new crate and a line in the settings.
- The accounts, workspace and storage pages came first and still run their SQL from `bento-server`, through
  `Postgres::pool`. They move behind ports as they change; nothing new uses it.
- Reading a feature from the handler to its SQL crosses three crates.
