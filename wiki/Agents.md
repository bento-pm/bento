# Agents and runners

An admin makes **agents** in **Settings → Agents**: members that are programs, for coding agents and other
runners. Each one has a key that reads and writes as it, shown once, and settings handed to its runners as they are
(`runs_on` picks the machines). Add an agent to a team to assign it that team's issues.

## Runners

An admin registers the machines in **Settings → Runners**: a unique name, labels such as `gpu`, and the agents each one
runs. Its key is shown once, for that machine only. The machine decides nothing: it only sees the pending sessions of
its agents whose `runs_on` its name and labels cover, and for those it runs, it reports, reads the issue
(`GET …/agent-sessions/{session}/issue`) and comments on it (`POST …/agent-sessions/{session}/comments`).
`GET /api/v1/runner` tells it what it was registered as. Launch an agent on any runner, on a label or on one machine.

Once an agent has a registered runner, only registered runners take its sessions, and its own key no longer does. An
agent without one is run with its own key, by a runner that says its own name and labels.

To move an agent to registered runners, register all its machines at once and give each its key: from the first one on,
a machine that still calls with the agent's key gets 403. Removing the last one lets the agent's key take sessions again.
[caffeine](Caffeine) claims with the agent's key: keep an agent without registered runners for it.

## Sessions

Assigning an issue to an agent opens a **session** for one of its runners. A runner calls with its key, or the agent's:
`POST …/agent-sessions/claim` takes a session (waiting up to 30 s), and each later call (`heartbeat`, `steps`, `PATCH`,
`finish`), with the `claim` it got (`?claim=`), holds it a minute more, or says it was canceled. A runner whose claim is
no longer the one holding the session gets 409, and stops. `runAgent` in the TypeScript SDK is that loop
([ADR-0034](https://github.com/bento-pm/bento/blob/main/docs/adr/0034-runners-an-admin-registers-pull-agent-sessions.md)). The runners seen are listed by
`GET …/runners`. `GET …/agent-sessions` lists the open sessions the key may see, with their issues, for a runner where a
person picks the one to run, and claims it with `session`; such a runner stays listed with `POST …/runners/presence`,
and a registered one with any call.
A session `waiting` for a person, with its `choices`, is answered on the issue by who started it or an admin, and its
runner gets the answer with its next call (`ask` in `runAgent`).

## Criteria

Under **Done when**, an issue says what must be true for it to be done: up to 20 lines, each one checkable. Agents read
them with the issue (`GET …/issues/{issue}/criteria`, or `get_issue` and `get_session` over [MCP](MCP)). An agent may
give some to an issue it creates, but only people change them afterwards: it would edit what it is judged by. A task
list in the description turns into criteria with one press, and a recurring task gives its own to each issue it makes.

## Ways to run one

- [caffeine](Caffeine): each session becomes a run of a pipeline, without anyone in front of it.
- [hooked](Hooked): a person starts each session and drives it.
- [Over MCP](MCP#an-agent-that-reports-over-mcp): the coding agent reports by itself.
- [Recurring maintenance](Recurring-Maintenance): a schedule opens the issues.
- [Vitrine](Vitrine): the pages an agent publishes, on its issues.
