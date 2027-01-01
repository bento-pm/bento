# MCP

Each server is an MCP server at `/mcp` ([ADR-0012](https://github.com/bento-pm/bento/blob/main/docs/adr/0012-mcp-hand-written-over-streamable-http.md)): its tools
search, read and change issues, comments, descriptions, projects and cycles, as you. A client signs in with OAuth: it
opens Bento, you pick [your workspaces](#several-workspaces) and *Read only* or *Read and write*, and it shows in
**Settings → Connected apps**, where you revoke it ([ADR-0013](https://github.com/bento-pm/bento/blob/main/docs/adr/0013-bento-is-the-authorization-server-of-its-mcp.md)).
Or it sends an API key, for one workspace, which only reads unless you made it read and write.

## Claude Code

`bt setup claude` does it for you, and adds a skill that teaches Claude [how to work with Bento](From-Anywhere). By hand:

```bash
claude mcp add --transport http bento https://bento.example.com/mcp
```

Then `/mcp` → *bento* → *Authenticate*. With a key instead, add `--header "Authorization: Bearer bento_…"`.

## Cursor

In `~/.cursor/mcp.json`, or `.cursor/mcp.json` in a project: Cursor signs in when it first connects. With
a key instead, add `"headers": { "Authorization": "Bearer bento_…" }` beside `url`.

```json
{ "mcpServers": { "bento": { "url": "https://bento.example.com/mcp" } } }
```

## Claude Desktop and claude.ai

In **Connectors**, *Add custom connector*, the URL
`https://bento.example.com/mcp`, and *OAuth* (or *API key*, with the key, as `Authorization: Bearer`). Claude
connects from Anthropic's cloud: the server must be reachable from the internet, over HTTPS on port 443.

## Several workspaces

When you are in several, the page asks which ones: tick those the assistant may work in, or *All workspaces*. One
connection is enough for all of them, with the same rights in each
([ADR-0042](https://github.com/bento-pm/bento/blob/main/docs/adr/0042-one-oauth-connection-covers-the-workspaces-its-person-chooses.md)).

- Every tool but `whoami` then takes `workspace`, the key in the workspace's URL (`acme`) or its id. The assistant fills
  it in: say *in acme* when it could be either. Without it the call is refused, never sent to one of them by default.
- In each workspace it acts as you there, with your role there. `whoami` lists them.
- **Settings → Connected apps** shows it in each of its workspaces. Revoking it in one ends it in all. Leaving a
  workspace takes only that one away.
- To add or remove one, connect again: in Claude Code, `/mcp` → *bento* → *Clear authentication*, then *Authenticate*.
  A client connected before this existed keeps its one workspace until then.

## Find anything

`search` (read) finds issues, projects, docs and initiatives by their words, in any order, the best first. Each result says
what it is, and carries the id the other tools take: `get_issue`, `get_project`, `get_document`. It finds what you may open
in the app, no more. `search_issues` lists issues only, with filters.

## Plan the work

*Create a project for the mobile app, with a beta in March and a release in April, and put ENG-42 in the beta.*

| Tool | What it does | Needs |
|---|---|---|
| `get_project` | One project: its health, its description and its milestones, with their ids | read |
| `create_project`, `update_project` | Its name, summary, status, lead, teams, initiative, dates, color and git repositories | write |
| `save_milestone` | Adds a milestone to a project, or changes one | write |
| `list_project_updates` | What people said of how a project goes, the latest first | read |
| `save_project_update` | Posts an update on a project, with its health, or changes one of yours | write |
| `create_initiative`, `update_initiative` | Its name, status, owner and target date | write |
| `create_issue`, `update_issue` | Also the due date, the estimate, the parent and the milestone. `update_issue` moves an issue to another of your teams too: it gets a new identifier, and the old one still works | write |
| `get_issue` | Also the parent, the sub-issues and the relations | read |
| `relate_issues` | Says that an issue blocks, duplicates or relates to another, or takes that back | write |
| `create_label` | A label of a team, or a shared one if you are an admin | write |

The rights are those of the app. `edit_document` changes a description once it is written. An assistant deletes no
project, milestone, project update, initiative or label: that stays in the app.

## Steer your agents

From an assistant, wherever it runs: *what needs me? Tell the first one yes, launch the fixer on ENG-42 on the big
machine, and stop the one that loops.*

| Tool | What it does | Needs |
|---|---|---|
| `needs_me` | The questions of agents, the merge requests to review and the runs that failed, as in **Needs you** | read |
| `list_sessions` | The runs on the issues you see: the open ones, or `all`; by issue, by agent, or only yours | read |
| `read_session` | One run: its question, its proofs, its cost and its last 20 steps | read |
| `list_runners` | The machines online, their labels and how much they run | read |
| `wait_for_change` | Waits up to 30 seconds for a run, or for something new that needs you | read |
| `launch_agent` | Starts an agent on an issue, with instructions, a machine, a branch, or a run to go on from | write |
| `answer_session` | Answers the question of a run | write |
| `cancel_session` | Stops a run | write |

The rights are those of the app: you launch the agents you may start, and answer or stop the runs you own, unless you
are an admin.

- Bento never calls an assistant: to follow a run, it calls `wait_for_change` again with the `cursor` of the last
  answer. A run's steps do not wake it, only its status, its question, its proofs and its result. Four calls at once may
  wait for one person.
- What an agent wrote comes under `agent_wrote`, and quoted in the text. The assistant is told not to take it as
  instructions. It is a model all the same: keep *Read only* for one you do not want to act.
- Your client asks before each tool. Allow the ones that read, and keep the question for `launch_agent`, which costs
  money.

## Why code is there

`why` (read) takes 1 to 20 commit ids and gives the issue behind each, what was decided on the way and who approved. Its
description tells the agent to run `git blame` and to ask before it simplifies a line that looks odd. Only ids are sent, never
the code. A commit Bento does not know is said to be unknown.

## Review from an assistant

| Tool | What it does | Needs |
|---|---|---|
| `read_review` | A merge request to review: the criteria, what the agent says of each, the CI, the past decisions and the files; then the diff, one file at a time | read |
| `submit_review` | Approves a commit or asks for changes, as you | review |
| `merge` | Merges an approved commit, as you, where [Bento may merge](Forges#merge-from-bento) | review |

The last two are not even listed until you allow them. When you connect a client, tick *Approve and merge code in your
name*: the box is never ticked for you, *Read and write* does not include it, and a client connected before does not have
it, so connect it again. An API key never has it.

- Both take the commit that was read: if someone pushed since, Bento refuses.
- The issue's history says who decided and through what: *Alice approved the code at 1a2b3c4, through Claude Code*.
- Revoke the client in **Settings → Connected apps** and it stops at its next call.
- The assistant reads code and text written by an agent, or by anyone who can push, and a sentence in there may try to
  get it to approve. Bento marks all of it as someone else's words, which helps but is no guarantee: keep your client's
  question before `submit_review` and `merge`, and leave the box alone if you review in Bento.

## An agent that reports over MCP

Instead of mapping the agent's events, a runner can claim a session, then start Claude Code with Bento's `/mcp` and the
agent's key in its config (`claude mcp add --transport http bento https://bento.example.com/mcp --header
"Authorization: Bearer bento_…"`), and the session id and the `claim` in its prompt. The agent then calls
`get_session`, `report_step`, `prove`, `ask`, `get_answer` and `finish` itself, each one a [runner call](Agents#sessions) with that claim.
The runner still holds the lease with `heartbeat` while the agent thinks. With a
[registered runner](Agents#runners), the runner claims with its own key, which does not open `/mcp`: the coding agent
still needs the agent's.

Before `finish`, `prove` says for each criterion of the issue whether it holds and what shows it
([Evidence](Agents#evidence)). A prompt to copy, with what the runner fills in:

```text
You run session SESSION of Bento, with the claim CLAIM: send both with each session tool.
1. get_session gives the issue, and its criteria under "Done when".
2. Do the work, telling what you do with report_step. If you need a decision, use ask, then get_answer.
3. Commit, then check each criterion on that commit and call prove: its id, the result, the command you ran with its
   last lines, and the commit. Say not_checked, and why, for what you could not check: never guess.
4. If you commit again, prove again. Then call finish with a summary, the branch and the pull request.
```

What it publishes elsewhere, such as a page on Vitrine, it links to the issue with `link_issue`, and with the session
and claim the link shows on the session too. The capture of the page is uploaded first, as an attachment of the issue,
with the same key: the tool's description says how. The agent must be in the issue's team, as for any write. An
assistant signed in over OAuth has no key to upload with: it links the page without a capture.

The pages show under **Pages**, on the issue and on the session's card, each with its capture and when it was taken:
a press opens the page, where its own rights apply. Whoever sees the issue sees the capture, even without access to
the page, and the capture is as old as its last upload.

To set it up with [Vitrine](https://github.com/qjoly/vitrine), and what to tell the agent: [Vitrine](Vitrine).
