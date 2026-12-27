# Agents and runners

An admin makes **agents** in **Settings → Agents**: members that are programs, for coding agents and other
runners. Each one has a key that reads and writes as it, shown once, and settings handed to its runners as they are
(`runs_on` picks the machines). Add an agent to a team to assign it that team's issues.

## Sessions

Assigning an issue to an agent opens a **session** for one of its runners. A runner calls with the agent's key:
`POST …/agent-sessions/claim` takes a session (waiting up to 30 s), and each later call (`heartbeat`, `steps`, `PATCH`,
`finish`), with the `claim` it got (`?claim=`), holds it a minute more, or says it was canceled. A runner whose claim is
no longer the one holding the session gets 409, and stops. `runAgent` in the TypeScript SDK is that loop
([ADR-0011](https://github.com/bento-pm/bento/blob/main/docs/adr/0011-runners-pull-agent-sessions-with-a-lease.md)). The runners seen are listed by
`GET …/runners`. `GET …/agent-sessions` lists the agent's own open sessions with their issues, for a runner where a
person picks the one to run, and claims it with `session`; such a runner stays listed with `POST …/runners/presence`.
A session `waiting` for a person, with its `choices`, is answered on the issue by who started it or an admin, and its
runner gets the answer with its next call (`ask` in `runAgent`).

## Ways to run one

- [caffeine](Caffeine): each session becomes a run of a pipeline, without anyone in front of it.
- [hooked](Hooked): a person starts each session and drives it.
- [Over MCP](MCP#an-agent-that-reports-over-mcp): the coding agent reports by itself.
- [Recurring maintenance](Recurring-Maintenance): a schedule opens the issues.
- [Vitrine](Vitrine): the pages an agent publishes, on its issues.
