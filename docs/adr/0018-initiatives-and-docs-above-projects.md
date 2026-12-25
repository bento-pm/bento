# ADR-0018: Initiatives and docs sit above projects, and a doc is seen as what it belongs to

- Date: 2026-12-25
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0003, ADR-0004, ADR-0005

## Context

Epic #167 asks for goals that group projects (#62) and for pages that live in the workspace, not in an issue or a
project (#63). Projects are seen through their teams, and a team may be private: whatever hangs off a project must not
show to those who do not see it.

## Decision

- **An initiative** has a name, a description written together (ADR-0005), a status (planned, active, completed,
  canceled), an owner and a target date. A project is in **one initiative at most**, through `projects.initiative_id`.
  Every member sees every initiative. Its progress and its list of projects only count the projects the reader sees:
  the server works them out for each reader, from the projects that reader sees.
- **A doc** is a title and a text written together, in `docs`. It belongs to the whole workspace, or to one project, or
  to one initiative. A doc of a project is seen by whoever sees the project, and its change in the log names the
  project's teams, before and after, as a project's change does. The other docs are seen by every member. Guests only
  read, as with projects.
- **Deleting** an initiative leaves its projects and docs in none. Deleting a project deletes its docs with it. Out of
  the project, they would show to members who never saw them.
- The live connection opens their texts as `initiative:<id>` and `doc:<id>`, beside `project:<id>`.

## Alternatives considered

- **A project in several initiatives**: progress would count a project once in each, and the project page would need a
  list where one chip does. Nobody asked for it.
- **A tree of docs**: sub-pages need moves, cycles and a sidebar tree. A flat list, filtered by what each doc belongs to,
  covers the ticket.
- **Docs by team**: a second rule of visibility beside the project's. A doc of a private team's project is already
  private through the project.
- **Keep the docs of a deleted project, in the workspace**: they would leak the content of private teams.

## Consequences

- Reading one initiative also lists the projects the reader sees, so it costs one query more than a project does.
- The MCP tools read initiatives and docs, and write their texts, by the same names as the live connection.
