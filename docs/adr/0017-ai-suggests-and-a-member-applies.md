# ADR-0017: AI only suggests, through an agent or a model the workspace names, and a member applies

- Date: 2026-12-25
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0004, ADR-0011, ADR-0015, ADR-0016

## Context

Epic #166 asks for triage, deadlines by priority, and AI help to sort issues: possible duplicates, a summary, a
priority, labels, an assignee. Some workspaces already run agents (ADR-0011); others want Bento to call a model
directly, with no runner. Each workspace and each team chooses.

## Decision

- **One suggestion per issue**, in `issue_suggestions`. It is pending, ready or failed. Asking again replaces it. It
  never changes the issue: a member applies it from the issue's page (priority, labels added, assignee if there is
  none, a duplicate relation) or dismisses it.
- **How it runs** is `off`, `agent` or `llm`. The workspace sets it in `workspace_ai`, and a team may override it in
  `teams.ai_mode`. In `agent` mode, the suggestion opens an agent session with `purpose = 'suggest'`. Its runner answers
  with `PUT …/suggestion`. The grant check of ADR-0016 is skipped: the admin who named the agent chose it for everyone.
  In `llm` mode, a server loop calls an OpenAI-compatible chat completions URL with the issue, the team's labels and
  people, and the titles of its open issues. Before saving, it keeps only the ids it was shown.
- **The model's key** is sealed with the instance key, as webhook secrets are. It is never read back: the API only says
  whether one is set. The call goes through the client that refuses private networks.
- **Triage** is a team setting. An issue whose creator is not in the team waits in triage. While it waits, its outsider
  creator cannot set a state, an assignee or a cycle. An issue arriving in triage asks for a suggestion when AI is on.
  A recurring task's issue belongs to its team (ADR-0015), so it is not triaged.
- **Deadlines** are minutes by priority, per team. The clock starts at creation, or when the issue leaves triage. A
  one-minute job writes `sla_near` once a quarter of the time is left, and `sla_missed` once it is past. They go to the
  assignee, or to the team's people when there is none, in the same transaction (ADR-0007).

## Alternatives considered

- **Apply the suggestion at once**: a wrong label or assignee would notify people and fill the activity before anyone
  read it. Suggesting costs one click.
- **Only agents**: a workspace with no runner would get no help. **Only a model**: the workspaces that run agents
  already have their own tools and prompts.
- **Store the key in clear, like the other settings**: a database dump would hand out a paid key.
- **Business-hours deadlines**: calendars and time zones per team, for a first version that counts plain time.

## Consequences

- A model on a private address (a local Ollama) is refused by the guarded client, as webhooks are (#208).
- When a member answers for the agent, the agent's session is left open. The runner is what ends it.
- What the model reads leaves the instance. The settings page says so.
