# ADR-0046: The database refuses the rows of another workspace, through a role taken by each transaction

- Date: 2026-12-30
- Deciders: Alice Snow
- Replaces: —
- Related: ADR-0003, ADR-0004, ADR-0033

## Context

Composite foreign keys refuse a link between two workspaces, but not a read that forgets its filter: that rests on the
ports alone (ADR-0003). Row-Level Security closes this. Two things make it less simple than turning it on. Postgres never
applies it to a superuser, even with `FORCE`, and the user of our `docker-compose.yml` is one: policies alone would look
right and hold nothing. And some work belongs to no workspace: finding whose token this is, the jobs, the purges.

## Decision

- **A role, `bento_tenant`**, that cannot sign in and owns nothing. A transaction for one workspace starts with
  `Postgres::tenant(workspace)`, which takes the role and sets `bento.workspace`, both with the scope of the transaction:
  nothing stays on a connection that goes back to the pool.
- **One policy for each table, for reads and writes**: `workspace_id = bento_workspace()`. No workspace set, no row.
- **What crosses workspaces keeps the role of the connection**, the owner of the tables, which no policy holds.
- **The role is given what belongs to workspaces, and nothing else.** Sessions, OAuth tokens, the settings of the instance and
  the passwords are out of its reach. A new table is too, until a migration calls `bento_guard()`.
- **`bento_guard()` runs at each start as well**, since a dump holds neither roles nor, with `--no-privileges`, their rights.
  One server at a time, under an advisory lock: replicas that start together would refuse each other's `GRANT`.
- **A database user that may not make the role gets a warning, and Bento runs without the guard**, as it did before. The wiki
  gives the two lines an administrator runs.

Every table in reach of the role has its policy. Four name their workspace another way: `workspaces` by its `id`,
`review_notes` and `webhook_deliveries` through their review and their webhook, and `users` through its members, those who
left included, since what they wrote keeps their name. Every store goes through one of two doors: `tenant`, or `everywhere`
for what belongs to no workspace or to several, which stays the owner. Tests refuse a query straight on the pool, and a
table in reach without its policy.

## What it costs

Reading the 50 comments of an issue, 2000 times each, in turn, on Postgres 17 in Docker on a laptop with other work running:

| | Median, run 1 | Median, run 2 |
|---|---|---|
| `SELECT 1`, one round trip | 0.88 ms | 0.91 ms |
| The query, straight on the pool, as before | 1.04 ms | 1.01 ms |
| The query in a plain transaction | 1.39 ms | 1.51 ms |
| The query in `tenant` | 1.59 ms | 1.63 ms |

About 0.6 ms more for each read, mostly the round trip of `BEGIN`: the role and the workspace go in the same message. An
operation that already had a transaction only pays the last part, about 0.2 ms. The policy becomes one check for the whole
query, which keeps its index, and a read of every comment of a workspace was no slower. A database further away costs one
more of its round trips per read. `what_it_costs`, in `tenant_tests.rs`, measures it again.

The policies of `users` and `webhook_deliveries` look at another table. Reading 2000 members went from 0.8 to 2.6 ms, and the
last 50 deliveries of a webhook that has 20,000 from 4.7 to 6.0 ms.

## Alternatives considered

- **`FORCE ROW LEVEL SECURITY` without a role**: does nothing for a superuser, and holds the jobs too.
- **A second connection pool, signed in as the restricted role**: a second password to give, and more connections, for the
  same guard.
- **One role per workspace**: roles are shared by the whole server, and would be made and dropped with workspaces.
- **Refusing to start without the role**: stops a working instance on an update, for a second guard.

## Consequences

- A forgotten filter returns nothing from other workspaces, and a write to one is refused, in what goes through `tenant`.
- It guards against our mistakes, not against someone who runs SQL of their own: they can leave the role.
- The role is shared by the databases of a server. Two instances on one server share it, each with rights in its own.
- Restoring takes `--no-privileges` (wiki/Backup.md).
- Any other user of the database, for reports or backups, reads no row without `BYPASSRLS`, and `pg_dump` refuses to run.
- A migration that adds a table with a `workspace_id` gives it its policy, and calls `bento_guard()`. The next start gives the
  role its rights even if the migration forgot, so a test calls it too, then refuses a table without its policy.
