# ADR-0048: The configuration file makes workspaces, and does not manage them

- Date: 2026-12-31
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0047

## Context

The groups of a provider give roles in workspaces (ADR-0047), which had to be made by hand first. A new instance could not
be set up from its files alone, and someone could take the key before.

## Decision

At start, each `[[workspace]]` of `bento.toml` whose key is free is made, with one team, as in the app. One that exists is
not touched: its name, members and settings belong to the people in it.

A workspace always has an owner, and a group never makes one. The first instance admin owns it, the one made by hand
before one made by a group, and can pass it on in the app.

## Alternatives considered

- **The file as the source of truth.** A name changed in the app would come back at the next start, and a line removed by
  mistake would delete a workspace with all its issues.
- **Making the ones `[[provider.roles]]` names.** A typing mistake would make a workspace, and they have no name there.
- **An `owner` in the file.** The account must exist first, which it does not on a new instance.

## Consequences

- One deleted in the app comes back empty at the next start, until its lines are removed. One whose URL changed in the app
  does too: change the key in the file as well.
- The first instance admin is in every workspace made this way.
