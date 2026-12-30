# ADR-0003: A tenant is a workspace, isolated by composite foreign keys

- Date: 2026-12-20
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0046

## Context

One instance hosts several tenants. A query that forgets its tenant filter leaks data between customers, and adding
tenancy later means migrating every table.

## Decision

A tenant is a workspace. Accounts belong to the instance and join any number of workspaces as members; agents and
integrations are members too. Every business table has `workspace_id`, foreign keys between them include it, and
every port method that touches a tenant's data takes a `WorkspaceId`.

## Alternatives considered

- **One schema or database per tenant**: stronger isolation, but migrations and connections multiply with tenants.
- **An organization holding several workspaces**: a level nobody asked for.
- **Row-Level Security now**: guards reads as well, but needs a session variable in every transaction. It can be
  added without changing the schema.

## Consequences

- The database refuses a link between two tenants, whatever the code does.
- It does not refuse a read without the filter: that rests on the ports, until Row-Level Security is added. ADR-0046 adds it, a few tables at a time.
