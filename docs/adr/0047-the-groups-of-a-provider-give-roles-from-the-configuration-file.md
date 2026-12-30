# ADR-0047: The groups of a provider give roles, from the configuration file

- Date: 2026-12-30
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0003, ADR-0008

## Context

A company already says who is in which team at its identity provider. Inviting the same people again in Bento, and taking
them out one by one, is work that gets forgotten. Whoever runs the server also wants to say who administers it without
going through the database.

## Decision

`bento.toml` ties a group of a provider to a role in a workspace, and names the groups that administer the instance. The
groups are read in the ID token at each sign-in, once its signature is checked.

What a group gave is marked with the issuer it came from (`role_from`, `admin_from`), and goes with the group. What was
given by hand has no mark: a group raises it, never lowers it, and `role_before` brings it back. A group never makes an
owner, and never changes one: a workspace always has one, and only people decide who.

A claim that is missing counts as no group. Providers leave an empty list out, so keeping the last roles would leave
their access to people who lost all their groups.

## Alternatives considered

- **In Settings → Sign-in.** An instance admin could then make themselves an admin of any workspace, and read it. The file
  is only written by who runs the server, who can read the database anyway.
- **The file as the only source of roles.** Turning it on would take people out of workspaces they were invited to.
- **SCIM.** It tells at once when someone leaves, but needs an API that providers call, and many small ones have none.
- **Closing the sessions of someone whose groups changed.** Bento only learns of it at a sign-in, when they are there.

## Consequences

- Leaving a group counts at the next sign-in. A session lives for 30 days.
- A provider that wrongly sends no groups takes away, one sign-in after the other, what the groups gave, and nothing else.
- Removing the lines of the file does the same.
