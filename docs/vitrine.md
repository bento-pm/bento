# Pages from Vitrine on Bento issues

An agent at work on an issue makes things that are not code: a dashboard, a document, a mock-up. It publishes them on
[Vitrine](https://github.com/qjoly/vitrine), and Bento shows them on the issue and on the agent's session, under
**Pages**, each with a capture of what it shows. A press opens the page in Vitrine.

Nothing runs between the two: the agent uses both MCP servers, and Bento never calls Vitrine.

## Set it up

1. **One OpenID Connect provider for both.** Add it to Bento in **Settings → Sign-in**, and to Vitrine with
   `VITRINE_OIDC_ISSUER`, `VITRINE_OIDC_CLIENT_ID` and `VITRINE_OIDC_CLIENT_SECRET`. A person who opens a page from
   Bento is then already signed in to Vitrine, with the same account.
2. **A Vitrine token for the agent**: in Vitrine, **Settings → API tokens**, or `vitrine token create --email <the
   agent's account>`. The agent publishes as that account.
3. **A Bento key that writes**: the agent's own key (**Settings → Agents**), or an API key made read and write. Put the
   agent in the team of the issues it works on: like any write, a link needs it.
4. **Both MCP servers in the agent's configuration.** With Claude Code:

   ```bash
   claude mcp add --transport http bento https://bento.example.com/mcp --header "Authorization: Bearer bento_…"
   claude mcp add --transport http vitrine https://vitrine.example.com/mcp --header "Authorization: Bearer vt_…"
   ```

   The capture is uploaded with the same Bento key, from the agent's shell: give it as `BENTO_KEY` in its environment.
   An assistant signed in to Bento over OAuth keeps its token to itself: it links pages without a capture, and Bento
   shows a card instead.

## Who sees what

- **Linking a page does not share it.** Vitrine decides who opens it: share it with the team in Vitrine.
- **The capture is Bento's.** Whoever sees the issue sees it, even without access to the page. Do not capture a page
  more private than its issue.
- **The capture is as old as its last upload.** A page changed in Vitrine keeps its old capture until the agent uploads
  a new one, hence the date shown with it.

## Instructions for the agent

Put this in its prompt or its `CLAUDE.md`, with the issue it works on:

```markdown
When you publish a page on Vitrine for an issue:

1. Publish it with Vitrine's `publish_artifact`, then share it with the team with `share_artifact`.
2. Capture it as a person sees it: a browser such as Playwright, 1200 px wide, as WebP or PNG of 4 MB at most.
   `npx playwright@1.64.0 screenshot --viewport-size=1200,750 --wait-for-timeout=4000 <url> capture.png`
3. Upload it to the issue: `curl -H "Authorization: Bearer $BENTO_KEY" -H 'content-type: image/png' --data-binary
   @capture.png "<bento>/api/v1/workspaces/<workspace>/issues/<issue>/attachments?name=capture.png"`. The workspace's
   id comes from Bento's `whoami`. Keep the `id` it answers.
4. Link it with Bento's `link_issue`: the issue, the page's URL, its title, `provider: vitrine`, and the id as
   `attachment`. In a session, add its `session` and `claim`.

After a new version of the page: the same URL, a new capture. `get_issue` lists the pages already linked: publish a new
version of one rather than a second page. Without a browser, link the page without a capture.
```

## Tested

`task test:vitrine` runs it all against a real Vitrine in a container: a page is published over Vitrine's MCP,
captured, uploaded and linked over Bento's MCP in a session, then read back on the issue with its preview; a second
version replaces the capture.
