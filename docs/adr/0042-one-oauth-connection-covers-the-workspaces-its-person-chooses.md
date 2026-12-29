# ADR-0042: One OAuth connection covers the workspaces its person chooses

- Date: 2026-12-29
- Deciders: Sn0wAlice
- Replaces: —
- Related: ADR-0009, ADR-0012, ADR-0013 (amended), ADR-0031, ADR-0036, ADR-0041

## Context

A grant belonged to one membership (ADR-0013). A client keeps one connection per server address, so somebody who works
in three workspaces had an assistant that saw one of them, and had to sign in again to change it (#360).

## Decision

**The consent page asks which workspaces**, with a box for each and one for all. None is ticked beforehand. With a single
workspace, nothing changes. What the client may do is asked once, for all of them.

**A grant holds memberships**, one per workspace chosen, in `oauth_grant_members`. Leaving a workspace takes that one out;
the last one out, or a revocation from any of them, ends the grant. Coming back does not restore it. The set never grows:
to change it, connect again. A grant from before has one membership, and works as it did.

**A call names its workspace.** `/mcp` takes `workspace`, a URL key or an id, on every tool but `whoami`. It is read once,
before the tool, which then runs as that workspace's member with their role there. With several workspaces and no argument,
the call is refused with the list: never a default, which would write in the wrong place without a sound. A workspace
outside the grant gets the same refusal whether it exists or not. With one workspace, the tools are listed as before.
`whoami` lists each workspace with its member and role, and the `instructions` of `initialize` say there are several.
Over REST the path already names the workspace: the token works in those chosen, and gets 404 elsewhere. `GET /me` lists
them, with no `current_workspace` when there are several.

**What waits or searches does it in one workspace**: `needs_me`, `read_inbox`, `search_issues`, `wait_for_change`.

**An extension gets what was approved in every chosen workspace that has it** (ADR-0041). Removing it from one workspace
takes that one out of its grants.

**`bt` and the Discord bot keep one workspace per token** (ADR-0036, ADR-0031), and refuse a grant of several: a refresh
token works once, so two entries that shared one would revoke it.

API keys stay on one membership (ADR-0009).

## Alternatives considered

- **A current workspace that a tool switches**: `/mcp` keeps no state between calls (ADR-0012), and two conversations on
  the same connection would move each other.
- **One address per workspace** (`/mcp/acme`): one connection and one sign-in each, which is what people had.
- **Every workspace of the person, those joined later too**: nobody agreed to those.
- **A choice of rights per workspace**: a longer page to read, for something two connections already do.
- **Answers merged across workspaces**: one more way for the text of one to end in another, and cursors to merge.

## Consequences

- One stolen token opens every workspace chosen. The page ticks none, and Settings → Connected apps says, in each, that
  the grant works in others and that revoking ends it there too.
- Workspace names are text other people wrote, so the `instructions`, the tools and the refusals give URL keys only.
- Each workspace has the events of the grant in its own history, which do not mention the others.
- `OAuthConsent` takes `workspaces` in place of `workspace`.
