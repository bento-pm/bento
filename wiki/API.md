# API and SDKs

Bento's client uses the same REST API as everyone. Each server documents it at `/api`, and `openapi.json` describes it.
Make a key in **Settings → API keys**. It acts as you, in one workspace, and only reads unless you say otherwise:

```bash
curl -H "Authorization: Bearer bento_…" https://bento.example.com/api/v1/me
```

Bento is an [MCP server](MCP) too.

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
