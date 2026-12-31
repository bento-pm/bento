# Development

Needs [mise](https://mise.jdx.dev), rustup, and docker or podman.

```bash
mise trust && mise install && task init
task db            # Postgres
task app:web       # the client for the browser, served by the server
task dev           # the server, http://localhost:8080
task app           # the native client
task up            # or all of it in containers, built from this source
task test lint audit # what CI runs; `task --list` has the rest
```

| Crate | Holds |
|---|---|
| `bento-domain` | Entities, rules, and the ports: what the application needs from the outside |
| `bento-postgres`, `bento-blob` | Adapters: Postgres, and files on disk or S3 |
| `bento-server` | The HTTP API, the files of the browser client, wiring |
| `bento-api` | What the server and its clients exchange |
| `bento-collab` | Text edited by several people at once, on both sides |
| `bento-app` | The client, native and wasm |

Why it is built this way: [docs/adr](https://github.com/bento-pm/bento/blob/main/docs/adr/README.md). Schema:
[0004_core.sql](https://github.com/bento-pm/bento/blob/main/crates/bento-postgres/migrations/0004_core.sql). Design spec:
[docs/design/linear-style.md](https://github.com/bento-pm/bento/blob/main/docs/design/linear-style.md), tokens in
[theme.rs](https://github.com/bento-pm/bento/blob/main/crates/bento-app/src/theme.rs).

**A new table with a `workspace_id`** gets its policy in its migration, and the role its rights
([ADR-0046](https://github.com/bento-pm/bento/blob/main/docs/adr/0046-the-database-refuses-the-rows-of-another-workspace.md)). The tests refuse it without the policy:

```sql
ALTER TABLE things ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON things USING (workspace_id = bento_workspace());
SELECT bento_guard();
```

To publish a version: [Releasing](Releasing).
