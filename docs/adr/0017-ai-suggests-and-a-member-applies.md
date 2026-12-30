# ADR-0017: AI only suggests, through an agent or a model the workspace names, and a member applies

- Date: 2026-12-25
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0004, ADR-0034, ADR-0015, ADR-0016, ADR-0038, ADR-0039, ADR-0040

## Context

Epic #166 asks for triage, deadlines by priority, and AI help to sort issues: possible duplicates, a summary, a
priority, labels, an assignee. Some workspaces already run agents (ADR-0034); others want Bento to call a model
directly, with no runner. Each workspace and each team chooses.

## Decision

- **One suggestion per issue**, in `issue_suggestions`. It is pending, ready or failed. Asking again replaces it. It
  never changes the issue: a member applies it from the issue's page (priority, labels added, assignee if there is
  none, a duplicate relation) or dismisses it. It may also suggest what must be true for the issue to be done. Those
  criteria have a button of their own: agents are judged by them (ADR-0040 counts them as the member's).
- **How it runs** is `off`, `agent` or `llm`. The workspace sets it in `workspace_ai`, and a team may override it in
  `teams.ai_mode`. In `agent` mode, the suggestion opens an agent session with `purpose = 'suggest'`. Its runner answers
  with `PUT …/suggestion`. Who asks needs no grant of ADR-0016: who named the agent chose it for
  everyone. An admin names it for the workspace; for a team, a member may too, if they may start that agent.
  In `llm` mode, a server loop calls a model with the issue, the team's labels and people, and the titles of its open
  issues. Before saving, it keeps only the ids it was shown.
- **The URL says the format** (#370): Anthropic's Messages API when it ends in `/messages`, OpenAI-compatible chat
  completions otherwise. The catalogue of providers is only in the app, which fills the URL: the server knows none, and
  keeps no provider beside the URL. JSON mode is asked for, and left out when the provider refuses it.
- **A model is tried before it is saved**: the settings page makes one short call, and shows the provider's own reason
  when it fails. The API saves without trying, so that a script can set it up while the provider is down.
- **The model's key** is sealed with the instance key, as webhook secrets are. It is never read back: the API only says
  whether one is set. It stays with the host it was given for: a URL on another host takes it away, so that an admin
  cannot have it sent elsewhere. The call goes through the client that refuses private networks.
- **Drafts, on demand** (`POST …/ai/drafts`): a text said better (an issue being written, a block, a comment), the
  instructions of an agent's next run, the summary of a discussion or of a team's charts, sub-issues to choose from, a
  progress update of a project or a cycle, and where to start a review. The server keeps nothing and writes no event: the
  draft shows beside what it is about, and the member takes it, copies it or dismisses it. Only in `llm` mode: a runner
  takes minutes to do what one waits for. Only for people signed in, 60 an hour each.
- **A draft reads what its reader may see**: the issue's team must be theirs, and its choice of AI counts. A text that is
  of no issue goes by the workspace's choice. The update of a project becomes a doc that everyone who sees the project
  reads, so the issues of a private team are left out of it when the project has other teams, as are those of a team
  that turned AI off. The update says that some are missing.
- **What a draft must not do**: say whether to approve a merge request, or judge people or agents by their numbers
  (ADR-0038). The charts are sent without the results of agents.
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
- **AWS Bedrock**: its requests are signed, which is code to keep for one provider. OpenRouter or a proxy reaches the same
  models.
- **Keep the drafts, or write them in place**: a block is shared as it is typed (ADR-0005), so everyone would see a text
  that nobody has read.
- **Business-hours deadlines**: calendars and time zones per team, for a first version that counts plain time.

## Consequences

- A model on a private address (a local Ollama) is refused by the guarded client, as webhooks are (#208).
- When a member answers for the agent, the agent's session is left open. The runner is what ends it.
- What the model reads leaves the instance. The settings page says so.
- A draft may send comments, or the code of a merge request, to the model. The settings page says that too.
- The budgets of ADR-0039 count agent runs only. What the model costs is seen at its provider; the hourly limit is all
  that holds it back here.
