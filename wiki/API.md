# API and SDKs

Bento's client uses the same REST API as everyone. Each server documents it at `/api`, and `openapi.json` describes it.
Make a key in **Settings → API keys**. It acts as you, in one workspace, and only reads unless you say otherwise:

```bash
curl -H "Authorization: Bearer bento_…" https://bento.example.com/api/v1/me
```

Bento is an [MCP server](MCP) too.

## Search

`GET /api/v1/workspaces/{id}/search/all?q=login+error` finds the issues, projects, docs and initiatives you may open that
hold every word, in any order, in their title or their text. The comments of an issue count too. A word may be the start of
one. An issue is found by its identifier, an old one too.

```bash
curl -H "Authorization: Bearer bento_…" \
  "https://bento.example.com/api/v1/workspaces/$WORKSPACE/search/all?q=login+error"
```

```json
{
  "results": [
    { "kind": "issue", "id": "0199…", "identifier": "ENG-12", "title": "Error at login",
      "state": { "name": "Todo", "category": "unstarted", "color": "#e2e2e2" } },
    { "kind": "doc", "id": "0199…", "title": "Login errors", "identifier": null, "state": null }
  ],
  "next": null
}
```

The best come first: an identifier, then a title, then a text, and in each what is open before what is closed. A page holds
50: give its `next` as `before` to read the one that follows. `/search?q=` answers issues only, the last created first.

## Filter issues

Each list of issues takes `filter`: groups of conditions, in JSON, the same as the `conditions` of a saved view. This one
finds the issues of a project that are not Ann's and are due before the new year, and, whatever those say, the urgent
ones:

```bash
curl -G -H "Authorization: Bearer bento_…" "https://bento.example.com/api/v1/workspaces/$WORKSPACE/teams/$TEAM/issues" \
  --data-urlencode 'filter={"join": "or", "groups": [
    {"conditions": [
      {"property": "project", "op": "is", "values": ["'$PROJECT'"]},
      {"property": "assignee", "op": "is_not", "values": ["'$ANN'"]},
      {"property": "due_date", "op": "before", "values": ["2027-01-01"]}]},
    {"conditions": [{"property": "priority", "op": "is", "values": ["urgent"]}]}]}'
```

Conditions are joined by `and` unless their group says `"join": "or"`, and so are the groups. The operators are `is`,
`is_not`, `any_of`, `none_of`, `before`, `after`, `empty` and `not_empty`. The value `null` stands for the issues that have
none. `openapi.json` lists the properties, under `Conditions`. A filter shows only what you may see.

## Create an issue from a template

`GET /api/v1/workspaces/{id}/issue-templates` lists the templates you see. Give the id of one as the `template` of a new
issue: it fills what the request leaves out, the title too.

```bash
curl -H "Authorization: Bearer bento_…" -H "Content-Type: application/json" \
  -d '{"title": "The export fails", "template": "0199…"}' \
  https://bento.example.com/api/v1/workspaces/$WORKSPACE/teams/$TEAM/issues
```

The default template of a team fills the form of the app only: a request without `template` starts from nothing.

## Report errors from a program

A worker or an app can open an issue when something breaks. In **Settings → API keys**, make a key with the access
**Report errors only** and choose its project. The key can do nothing else: it does not even read.

```ts
// A Cloudflare Worker, with the key set by `wrangler secret put BENTO_ERRORS_KEY`.
const report = (env: Env, error: unknown) =>
  fetch("https://bento.example.com/api/v1/errors", {
    method: "POST",
    headers: { "Authorization": `Bearer ${env.BENTO_ERRORS_KEY}`, "Content-Type": "application/json" },
    body: JSON.stringify({
      title: String(error),
      description: "```\n" + ((error as Error)?.stack ?? "") + "\n```",
    }),
  }).catch(() => {});

export default {
  async fetch(request, env, ctx) {
    try {
      return await handle(request, env);
    } catch (error) {
      ctx.waitUntil(report(env, error));
      return new Response("Internal error", { status: 500 });
    }
  },
};
```

The issue gets the label `external-error` and the name of the key: `[my-worker] TypeError: …`. While it is open, the
same title opens no other, so leave ids and dates out of it. The answer says which issue it is, and whether it is new:
`{"issue": "OPS-12", "created": true}`. A key opens 30 issues an hour at most. It is called from a server, not from a
page: browsers of other sites are refused, and the key would be public.

## Rust

From Rust, `crates/bento-sdk` has a method for each route a key may use, written from `openapi.json`, with the types
the server uses:

```rust
let bento = bento_sdk::Client::new("https://bento.example.com", "bento_…")?;
let workspace = bento.read_account().await?.current_workspace.unwrap_or_default();
let teams = bento.read_teams(&workspace).await?;
```

## TypeScript

From TypeScript, `sdk/typescript` has the same functions, written by HeyApi from `openapi.json`, and `openDocument` to
write the description of an issue with others, in Yjs, from Node:

```ts
import { createBento, openDocument, readTeams } from "@bento-pm/sdk";

const client = createBento({ baseUrl: "https://bento.example.com", token: "bento_…" });
const { data: teams } = await readTeams({ client, path: { id: workspace } });

const plan = openDocument({ baseUrl: "https://bento.example.com", token: "bento_…", workspace, issue: "ENG-123" });
await plan.ready;
plan.text.insert(plan.text.length, "Done by a script.\n");
await plan.saved();
plan.close();
```

Writing a description takes a key that reads and writes.

## Webhooks

An admin of a workspace sends its events to other services in **Settings → Webhooks**: Bento posts each one as JSON,
signed with HMAC-SHA256 in `Bento-Signature`, and tries again for an hour. Webhooks need `server.instance_key` in
`bento.toml` (`openssl rand -base64 32`), which seals their secrets. Bento never sends to a private address. To reach a service
next to it, such as `bento-git`, whoever runs the server lists its range in `server.webhook_private_networks`
(`["10.0.0.0/24"]`, or `BENTO__SERVER__WEBHOOK_PRIVATE_NETWORKS=10.0.0.0/24,fd00::/64`). List the narrowest one:
every admin of a workspace can then send there ([ADR-0020](https://github.com/bento-pm/bento/blob/main/docs/adr/0020-webhooks-queued-with-their-event.md)).

`merge.asked` says that a person asked for a merge, with its `url` and the `head` to merge; `merge.refused` that the forge
said no, with its `reason`. The integration that writes the links does the merge: it sends `mergeable: true` with each
link it can merge, reads `merge` in the answer, and says a refusal with `POST …/external_links/merge/refusal`.

`review.submitted` tells of each review of a merge request: its `url`, `head` and `verdict`, and `next_session` when an
agent was sent back to work.
