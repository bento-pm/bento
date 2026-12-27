# MCP

Each server is an MCP server at `/mcp` ([ADR-0012](https://github.com/bento-pm/bento/blob/main/docs/adr/0012-mcp-hand-written-over-streamable-http.md)): its tools
search, read and change issues, comments, descriptions, projects and cycles, as you, in one workspace. A client signs in
with OAuth: it opens Bento, you pick the workspace and *Read only* or *Read and write*, and it shows in **Settings →
Connected apps**, where you revoke it ([ADR-0013](https://github.com/bento-pm/bento/blob/main/docs/adr/0013-bento-is-the-authorization-server-of-its-mcp.md)).
Or it sends an API key, which only reads unless you made it read and write.

## Claude Code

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
