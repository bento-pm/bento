# ADR-0016: An agent has an owner and grants, checked where every session opens

- Date: 2026-12-25
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0009, ADR-0011, ADR-0015

## Context

Any member who saw an issue could start any agent on it, by hand or by assigning it the issue. An agent spends its
owner's money and runs their pipelines: who starts it should be theirs to say (#193).

## Decision

An agent has an owner, who made it and manages it as an admin does, or none: it is then the workspace's, managed by its
admins. Grants say who else may start it: a member, a team, or the whole workspace.

Who may start it: its owner, the admins and owners of the workspace, and whoever a grant covers (themselves, a team they
are in, the workspace). A scheduled tick acts as no one (ADR-0015), so it is checked as its team: a grant to that team
or to the workspace.

`open()` in `bento-postgres/src/agent_sessions.rs` is the one check, as every session goes through it: a launch, an
assignment, a recurring tick, the MCP. A refusal is a 403; a tick that would be refused pauses its task and says why.
`GET …/agents` tells the caller which they may start, for the pickers.

## Alternatives considered

- **A grant is the agent's team membership**: being in a team lets its key read the team's private issues. Who starts
  it and what it reads are not the same question, and one would widen the other.
- **A check in each route**: the MCP, the app and the ticks would each need it, and one would be forgotten.
- **Accept the assignment and open no session**: the issue would look taken by an agent that never runs.

## Consequences

- The key is still the runner's whole secret (ADR-0011): ownership guards who starts a session, not who claims one.
- Agents made before this have no owner and a grant to the workspace, so nothing stopped working. A new one is granted
  to no one: its owner grants it.
- Listing agents is open to every member, with their settings only for who manages them.
- Making agents is a permission of its own, `create_agents`, that admins give; admins and owners always have it. A
  minimum role would have let every member, or no member, spend on agents.
