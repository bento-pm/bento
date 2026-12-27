# bento

Self-hosted issue tracker, Linear-style. Rust (actix-web) + Postgres, with one [Rune](https://github.com/anomalyco/rune)
client for the desktop, phones and the browser.

## Self-host

```bash
POSTGRES_PASSWORD=change-me docker compose up -d --build
```

That builds the image from the source. CI publishes it too, as `ghcr.io/bento-pm/bento`: `edge` follows
`main`, `X.Y.Z` and `X.Y` follow the version tags, each scanned for known flaws and signed. To check one:

```bash
cosign verify ghcr.io/bento-pm/bento:edge \
  --certificate-identity-regexp '^https://github.com/bento-pm/bento/\.github/workflows/image\.yaml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

Open http://localhost:8080. On first boot an admin is created from `ADMIN_EMAIL` / `ADMIN_PASSWORD`
(empty password = a random one printed once in `docker compose logs app`). Sign-up is closed until an admin opens it.

| Variable | Default | |
|---|---|---|
| `POSTGRES_PASSWORD` | `bento` | Set it for any real install. |
| `ADMIN_EMAIL` | `admin@bento.local` | First boot only. |
| `ADMIN_PASSWORD` | random | First boot only. |
| `PUBLIC_URL` | `http://localhost:8080` | `https://…` turns on Secure cookies. |
| `BENTO_PORT` | `8080` | Host port. |
| `STORAGE_BACKEND` | `fs` | Where uploads go: `fs` (local folder) or `s3`. |
| `STORAGE_FS_PATH` | `/data/uploads` | `fs` only. The `bento-uploads` volume in Docker. |
| `S3_ENDPOINT` | AWS | `s3` only. Any S3-compatible URL (Silo, MinIO, Garage, R2…). |
| `S3_REGION` | `us-east-1` | `s3` only. |
| `S3_BUCKET` | | `s3` only. The bucket must exist. |
| `S3_ACCESS_KEY_ID`, `S3_SECRET_ACCESS_KEY` | | `s3` only. |
| `SMTP_HOST` | | Email, for password resets and notifications. Off while empty. |
| `SMTP_PORT` | `587` | |
| `SMTP_SECURITY` | `starttls` | `starttls`, `tls` (port 465), or `none` on a network you trust. |
| `SMTP_USERNAME`, `SMTP_PASSWORD` | | When the server asks for an account. |
| `SMTP_FROM` | | Who the email is from, such as `Bento <bento@example.com>`. |
| `METRICS_TOKEN` | | Turns on `/metrics`, for Prometheus, behind this bearer token. |
| `S3_DIRECT_DOWNLOADS` | `off` | `s3` only. `on`: attachments are downloaded straight from the bucket, by a link signed for 5 minutes, so their bytes skip Bento. The endpoint must be reachable from people's browsers, not only from the server. |

Storage can also be set by an instance admin in **Settings → Storage**; a variable set in the environment wins and is locked there. Saving tests the storage first and copies the files already uploaded, so switching never loses a logo or photo. For a local S3 to try it: `docker compose --profile s3 up -d silo silo-bucket` (endpoint `http://localhost:9000`, bucket `bento`, keys `bento` / `bento-secret`).

Email can also be set in **Settings → Email**, the same way: saving signs in to the server first. With email, the
login screen offers **Forgot password?**, which sends a link that works once, for 30 minutes; the answer never says
whether an email has an account. Wrong passwords are limited to 10 per account and 50 per address in 15 minutes, and
reset links to 3 per account in an hour. What lands in someone's inbox and stays unread is also mailed to them, as they
choose in **Settings → Preferences**: each notification, an hourly digest (the default), a daily one, or none; each
email has a one-click unsubscribe. Without email, an instance admin prints such a link on the server and
hands it over:

```bash
docker compose exec app ./bento reset-password ann@example.com
```

An instance admin adds OpenID Connect providers (Keycloak, Authentik, Google…) in **Settings → Sign-in**. Register Bento at the provider with the redirect URI shown there, `<PUBLIC_URL>/auth/callback`: `PUBLIC_URL` must be the address people type. By default a provider only signs in accounts it already knows; linking by verified email and creating accounts are turned on there. The desktop app does the same through the system's browser.

Sign-up is closed by default: accounts come from invitations, providers and the first admin. With email set up, an
instance admin opens it in **Settings → Sign-in**, to anyone or to some email domains. Sign-up asks for a name, an
email and a password, and the account is made once the link sent to that email is opened, within 24 hours; the answer
never says whether the email has an account. Sign-ups are limited to 3 per email and 10 per address in an hour. A new
account joins no workspace, unless a workspace lists its domain under **Email domains** in its settings.

The app speaks English and French. It follows the system or browser, unless someone picks a language in
**Settings → Preferences**; the emails they get then speak it too. A new language is a file with the keys of `en.json`
in `crates/bento-app/i18n/app/` (listed in `i18n/locales.json`) and one in `crates/bento-server/i18n/` (listed in
`LANGUAGES`, `src/words.rs`).

[bento.example.toml](bento.example.toml) lists the other settings: use it as `bento.toml`, or set
`BENTO__<SECTION>__<NAME>` variables.

To back it up and restore it, see [docs/backup.md](docs/backup.md): the database, then the files.

Put it behind a TLS reverse proxy for anything outside localhost. The proxy must let WebSockets through
(`/api/v1/workspaces/*/live`), and either keep the `Host` header or have `PUBLIC_URL` set to the address people type.

`GET /health` answers 204 while the process runs: no database, no sign-in. The image's `HEALTHCHECK` asks it with
`./bento health`. `GET /ready` answers 200 once Postgres has every migration of this version and the file storage
answers a read (nothing is written), 503 otherwise, with `{"database": "ok", "storage": "failed"}` saying which part
failed; the server's log says why. Point liveness probes at `/health` and readiness probes or load balancers at
`/ready` (it can take up to 5 seconds when the database or the storage hangs).

`GET /metrics` gives Prometheus the requests by route template and status with their seconds, the live connections,
the recurring task runs, the webhook deliveries and agent sessions by status, and the database pool. It is off until
`server.metrics_token` is set (`METRICS_TOKEN` in compose), then answers only to `Authorization: Bearer <token>`:

```yaml
scrape_configs:
  - job_name: bento
    authorization: { credentials_file: /etc/prometheus/bento-token }
    static_configs: [{ targets: ["bento:8080"] }]
```

### On Kubernetes

The Helm chart in [charts/bento](charts/bento) is published with each version, next to the image and signed the same
way. Postgres runs outside it:

```bash
helm install bento oci://ghcr.io/bento-pm/charts/bento --version 0.1.0-beta.1 \
  --set publicUrl=https://bento.example.com --set database.existingSecret=bento-db \
  --set ingress.enabled=true --set ingress.host=bento.example.com --set ingress.tlsSecret=bento-tls
cosign verify ghcr.io/bento-pm/charts/bento:0.1.0-beta.1 \
  --certificate-identity-regexp '^https://github.com/bento-pm/bento/\.github/workflows/image\.yaml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

[values.yaml](charts/bento/values.yaml) lists the rest: uploads on a volume (`storage.backend: fs`, one replica) or in
a bucket (`s3`, as many as you like), any setting as `env` or `envFrom`, an Ingress or a Gateway API `httpRoute`, and
a `ServiceMonitor` once `metrics.token` is set. Probes use `/health` and `/ready`.

## API

Bento's client uses the same REST API as everyone. Each server documents it at `/api`, and `openapi.json` describes it.
Make a key in **Settings → API keys**. It acts as you, in one workspace, and only reads unless you say otherwise:

```bash
curl -H "Authorization: Bearer bento_…" https://bento.example.com/api/v1/me
```

From Rust, `crates/bento-sdk` has a method for each route a key may use, written from `openapi.json`, with the types
the server uses:

```rust
let bento = bento_sdk::Client::new("https://bento.example.com", "bento_…")?;
let workspace = bento.read_account().await?.current_workspace.unwrap_or_default();
let teams = bento.read_teams(&workspace).await?;
```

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

An admin of a workspace sends its events to other services in **Settings → Webhooks**: Bento posts each one as JSON,
signed with HMAC-SHA256 in `Bento-Signature`, and tries again for an hour. Webhooks need `server.instance_key` in
`bento.toml` (`openssl rand -base64 32`), which seals their secrets. Bento never sends to a private address. To reach a service
next to it, such as `bento-git`, whoever runs the server lists its range in `server.webhook_private_networks`
(`["10.0.0.0/24"]`, or `BENTO__SERVER__WEBHOOK_PRIVATE_NETWORKS=10.0.0.0/24,fd00::/64`). List the narrowest one:
every admin of a workspace can then send there (ADR-0020).

An admin also makes **agents** in **Settings → Agents**: members that are programs, for coding agents and other
runners. Each one has a key that reads and writes as it, shown once, and settings handed to its runners as they are
(`runs_on` picks the machines). Add an agent to a team to assign it that team's issues.

Assigning an issue to an agent opens a **session** for one of its runners. A runner calls with the agent's key:
`POST …/agent-sessions/claim` takes a session (waiting up to 30 s), and each later call (`heartbeat`, `steps`, `PATCH`,
`finish`), with the `claim` it got (`?claim=`), holds it a minute more, or says it was canceled. A runner whose claim is
no longer the one holding the session gets 409, and stops. `runAgent` in the TypeScript SDK is that loop
([ADR-0011](docs/adr/0011-runners-pull-agent-sessions-with-a-lease.md)). The runners seen are listed by
`GET …/runners`. `GET …/agent-sessions` lists the agent's own open sessions with their issues, for a runner where a
person picks the one to run, and claims it with `session`; such a runner stays listed with `POST …/runners/presence`.
A session `waiting` for a person, with its `choices`, is answered on the issue by who started it or an admin, and its
runner gets the answer with its next call (`ask` in `runAgent`).

### From Claude Code, Cursor or Claude Desktop, over MCP

Each server is an MCP server at `/mcp` ([ADR-0012](docs/adr/0012-mcp-hand-written-over-streamable-http.md)): its tools
search, read and change issues, comments, descriptions, projects and cycles, as you, in one workspace. A client signs in
with OAuth: it opens Bento, you pick the workspace and *Read only* or *Read and write*, and it shows in **Settings →
Connected apps**, where you revoke it ([ADR-0013](docs/adr/0013-bento-is-the-authorization-server-of-its-mcp.md)).
Or it sends an API key, which only reads unless you made it read and write.

**Claude Code**:

```bash
claude mcp add --transport http bento https://bento.example.com/mcp
```

then `/mcp` → *bento* → *Authenticate*. With a key instead, add `--header "Authorization: Bearer bento_…"`.

**Cursor**, in `~/.cursor/mcp.json`, or `.cursor/mcp.json` in a project: Cursor signs in when it first connects. With
a key instead, add `"headers": { "Authorization": "Bearer bento_…" }` beside `url`.

```json
{ "mcpServers": { "bento": { "url": "https://bento.example.com/mcp" } } }
```

**Claude Desktop** and claude.ai: in **Connectors**, *Add custom connector*, the URL
`https://bento.example.com/mcp`, and *OAuth* (or *API key*, with the key, as `Authorization: Bearer`). Claude
connects from Anthropic's cloud: the server must be reachable from the internet, over HTTPS on port 443.

### An agent with hooked

[hooked](https://github.com/batleforc/hooked) runs an agent's sessions as sessions a person drives: its Bento extension
lists the agent's sessions, and *Start* claims one and opens it in hooked, on the issue, in a worktree named after it.
hooked reports each turn, when it waits for the person, and the end, with the branch and the pull request; a cancel in
Bento stops the session there.

**Alone**, on one machine:

1. In Bento, **Settings → Agents**: make an agent, `interactive`, and copy its key. Add it to the teams whose issues it
   takes (it reads and comments on them as a member).
2. In hooked, **Settings → Extensions**: switch **Bento** on, and set **Bento URL** to this server, such as
   `https://bento.example.com`. The machine must reach it.
3. On hooked's **Bento** page: **Add an agent** with its key, the default machine (this one) and the project, the
   repository its sessions run in.
4. Assign an issue to the agent, or launch it on an issue. The session shows on the Bento page of hooked: **Start**.
   *Open* on the issue in Bento then goes to the session in hooked.

Each machine is a runner named after it (its host name, lowercased) with the label `hooked`, shown online while hooked
runs: `runs_on: ["<machine>"]` sends a session to it, `runs_on: ["hooked"]` to any hooked.

**With the hub**, for several machines (hooked's Machines extension, the machines joined to it):

1. Do the steps above on the hub only: the hub holds the agents' keys and claims for its machines, under each one's
   name. Turn the hub's `multiMachineDrive` flag on.
2. On each machine that runs sessions: switch the Bento extension on (no URL nor agent there), and join the hub with
   `mise run hub-join <hub> --code … --allow launch --drive`. The machine must reach Bento too: it reports the sessions
   it runs itself, with the key the hub hands it with the session.
3. *Start* on the hub picks the machine: the one `runs_on` names, else the agent's default, among those online that
   match. *Open* in Bento goes to the session on the hub.

### How to set up an agent with caffeine

[caffeine](https://getcaffeine.dev) runs pipelines of scripts and coding agents. Its `caffeine-runner`, shipped with
it, is a runner: each session becomes a caffeine run on the machine that claimed it, and the issue shows the run's
steps, tokens, cost and pull request.

1. In **Settings → Agents**, make an agent (`headless`), copy its key, and add it to the teams whose issues it takes.
   To pick machines, give it settings such as `{"runs_on": ["linux"]}`; `pipeline` and `targets` there override the
   runner's.
2. On the machine, with caffeine installed and a pipeline that reads `.agent/EVENT.json` (the issue, as
   `kind: bento.session`), write `~/.caffeine/runner.yaml`:

   ```yaml
   bento: https://bento.example.com
   labels: [linux]               # matched against the agent's runs_on; the name (default: the hostname) too
   agents:
     - key_env: BENTO_AGENT_FIXER  # the variable that holds the agent's key
       pipeline: fix
       targets: { Website: site }  # a Bento project → a caffeine target, or a list of targets
   ```

3. Put the key in `~/.caffeine/runner.env` (`BENTO_AGENT_FIXER=bento_…`, Linux) or the keychain
   (`caffeine secret set BENTO_AGENT_FIXER`, macOS), then `caffeine-runner check` and `caffeine-runner install`.
4. Assign an issue to the agent. The machine shows up in `GET …/runners`; **Cancel** on the issue stops the run.

A question the run asks makes the session `waiting`, with the question. caffeine's docs (*Bento sessions*,
`docs/runner.md`) have the rest: the event, what each step becomes, and what happens while Bento is down.

### How to set up maintenance with caffeine

A recurring task opens an issue on each of its projects, assigned to an agent; the runner turns each one into a
caffeine run. A run that ends with a pull request moves its issue to *In Review*; one that succeeds with nothing to
change closes it, with a comment and a notification to the task's followers.

1. Make one agent per kind of maintenance (`deps`, `docs`…), with the pipeline in its settings:
   `{"pipeline": "deps", "runs_on": ["linux"]}`. Add it to the team.
2. In `runner.yaml`, map each of the team's projects to a caffeine target, which names the repo:

   ```yaml
   agents:
     - key_env: BENTO_AGENT_DEPS
       targets: { Website: site, API: api }   # an issue whose project is not here fails its session
   ```

3. Start the pipeline with a gate, so that a project with nothing to do costs nothing and ends without a pull request:

   ```yaml
   steps:
     - name: 01-gate
       run: caffeine gate cargo        # exits 78 when cargo update changes nothing and cargo audit finds nothing
     - name: 02-update
       prompt: prompts/deps/update.md
       allowed_tools: [Read, Edit, "Bash(cargo update*)", "Bash(cargo build*)", "Bash(cargo test*)", "Bash(git status*)"]
       verify: cargo build -q && cargo test -q
     - name: 99-pr
       run: caffeine pr
   ```

   Name the allowed commands in the prompt too, and ask for one per call: a cheap model whose first command is
   refused (`git status && ls`) may give up and change nothing, and the run then succeeds and closes the issue.
4. In **Settings → Teams → Recurring tasks**, make the task: the agent as assignee, the projects (none: all of them),
   a schedule such as every Monday at 9:00. **Run now** fires it at once, to try it.
5. Each follower picks what they hear of: the auto-closes only, or every occurrence too. On the team's issues, filter
   on **Recurring task → Any** and save the view as *Maintenance*, shared with the team: the open issues there are
   the pull requests to review.

### An agent that reports over MCP

Instead of mapping the agent's events, a runner can claim a session, then start Claude Code with Bento's `/mcp` and the
agent's key in its config (`claude mcp add --transport http bento https://bento.example.com/mcp --header
"Authorization: Bearer bento_…"`), and the session id and the `claim` in its prompt. The agent then calls
`get_session`, `report_step`, `ask`, `get_answer` and `finish` itself, each one a runner call of above with that claim.
The runner still holds the lease with `heartbeat` while the agent thinks.

What it publishes elsewhere, such as a page on Vitrine, it links to the issue with `link_issue`, and with the session
and claim the link shows on the session too. The capture of the page is uploaded first, as an attachment of the issue,
with the same key: the tool's description says how. The agent must be in the issue's team, as for any write. An
assistant signed in over OAuth has no key to upload with: it links the page without a capture.

The pages show under **Pages**, on the issue and on the session's card, each with its capture and when it was taken:
a press opens the page, where its own rights apply. Whoever sees the issue sees the capture, even without access to
the page, and the capture is as old as its last upload.

To set it up with [Vitrine](https://github.com/qjoly/vitrine), and what to tell the agent: [docs/vitrine.md](docs/vitrine.md).

## Forges: bento-git

`bento-git` ties the merge requests of your repositories to Bento issues. It is a service of its own, next to Bento:
Bento runs the same without it, and shows nothing of code until an integration writes some. A merge request whose
branch, title or description names an issue (`ENG-12`) is linked to it, with its state and its CI. It shows in the
issue's **Code** section, as a dot in the lists, and on the run of the agent that pushed the branch. Once merged,
"Closes ENG-12" (or *fixes*, *resolves*) moves the issue to its team's done state.

1. In **Settings → Agents**, make an agent for it and add it to the teams whose issues it links. Keep its key.
2. Write `bento-git.toml` from [the example](crates/bento-git/bento-git.example.toml): Bento's URL and the key, then
   each repository with a forge token (`read:repository`) and a webhook secret. With `[database]`, Bento's database
   URL, it keeps where each pass left off in a schema of its own, `git` (ADR-0033), and a restart reads only what
   changed since.
3. Run it: `ghcr.io/bento-pm/bento-git`, with the file at `/etc/bento-git/bento-git.toml`, or `cargo run -p
   bento-git`. Everything it serves is under `/git` (ADR-0032), so it can share Bento's address.
4. On each repository, add a webhook to `http://<bento-git>:8090/git/webhooks`, as JSON, with the secret (see below).

| Forge | `forge` | Token | Webhook events |
|---|---|---|---|
| Forgejo, Gitea | `forgejo` | `read:repository` (`write:issue` to sync issues) | Pull requests, commit statuses; issues, their comments, labels, assignees to sync them. A forge on your network may need to allow the host (`[webhook] ALLOWED_HOST_LIST`) |
| GitHub | `github` | fine-grained: Pull requests and Commit statuses, Checks read (Issues write to sync them) | Pull requests, statuses, check suites; issues and issue comments to sync them. `url` is `https://github.com` or your Enterprise server |
| GitLab | `gitlab` | `read_api` (`api` to sync issues) | Merge request, pipeline events; issue and comment events to sync them. GitLab sends the secret as is, in `X-Gitlab-Token` |

Each merge request's diff at its last push is kept in Bento, under its link: **Changes** shows it file by file,
without asking the forge. Past 1 MiB or 300 files, only the list of its files is kept.

With `[repository.issues]`, it also keeps the repository's issues and a project's in sync, both ways: title,
description, open or closed, labels, assignees (for the logins you map) and comments. An issue opened on either side
appears on the other; a comment edited or deleted on one side is edited or deleted on the other (GitLab sends no event
for a deleted note: its copy goes at the next change to the issue). A copy names where its original is: edit that one, as a change made to a copy is undone. Changes made in Bento reach it through a Bento webhook to `http://<bento-git>:8090/bento`, with
its secret in `[bento] webhook_secret`; for Bento to send there, list its network in `server.webhook_private_networks`.
Removing the section stops the sync and keeps every issue. Give `bento-git` a forge account of its own (a bot user,
or a GitHub App's token): what that account writes is never read back, so with a person's token, their own
comments and edits would not reach Bento.

`task test:forge` runs it all against a real Forgejo in a container; GitHub and GitLab are tested on recorded
answers of their APIs.

## Import: bento-import

`bento-import` brings a backlog into a Bento team, from Linear, Jira, a GitHub repository, any CSV file or a Bento
export. Like
`bento-git`, it is outside the server and writes through the API with a key. It only prints what it would do until
given `--apply`, and a second run updates the issues the first one made instead of making them again.

```sh
export BENTO_URL=https://bento.example.com BENTO_API_KEY=bento_…   # a key of a member or an agent of the team
cargo run -p bento-import -- jira export.csv --team ENG --url 'https://acme.atlassian.net/browse/{id}'
cargo run -p bento-import -- jira export.csv --team ENG --url 'https://acme.atlassian.net/browse/{id}' --apply
```

| Source | `<from>` | What it reads |
|---|---|---|
| `linear` | the CSV of Settings → Import / Export | ID, title, description, status, priority, labels, estimate, due date, assignee |
| `jira` | the CSV of a search, all fields | Issue key, summary, description, status and its category, priority, labels, story points, due date, assignee, comments |
| `github` | `owner/name` | every issue, open or closed, with its labels, assignee and comments (pull requests are left out). `GITHUB_TOKEN` for a private repository or a higher rate limit |
| `csv` | any CSV | the columns you name: `--column id=Number --column title=Name …`, with `id` and `title` needed |

A state goes to the team's state of the same name, or else to its first state of the same kind (done, started…). A
label is found by its name, or made in the team. An assignee is the member with that email, or the only one with that
name. Comments are copied with who wrote them where. The issue keeps where it comes from as its external reference,
and its address (from GitHub, a `url` column, or `--url`) as a link. A second run changes only what the source says
differently: a field the source leaves empty keeps its Bento value, and labels are only added.

Jira writes descriptions in its own markup, not Markdown: they come over as they are.

`bento-import bento export.tar.gz --team NEW --from-team ENG` reads a Bento export (below) back: the issues of one of
its teams, with their states, labels, assignees and comments. Attached files are not read back.

## Export

An admin downloads the whole workspace from **Settings → Workspace → Export**: one `.tar.gz` with a JSON file per kind
of thing, the docs as Markdown and the attached files. The server makes it in the background, one at a time per
workspace, into the file storage; it is deleted 7 days later. The format is in [docs/export.md](docs/export.md).

## Slack: bento-slack

`bento-slack` posts to a Slack channel when an issue is created, moves to another state or gets a comment, and files
an issue from `/bento ENG Fix the login page`. Like `bento-git`, it is a service of its own, on the public API, and
checks the signatures of both Slack and Bento. To set it up: [docs/slack.md](docs/slack.md).

## Discord: bento-discord

`bento-discord` brings a team's issues into a Discord channel, files, shows and searches issues with `/bento`, and
moves them with buttons under their messages. A member who links their account acts as themselves, with their rights
in Bento. A service of its own, on the public API, reached by Discord over signed HTTP interactions (ADR-0030,
ADR-0031). To set it up: [docs/discord.md](docs/discord.md).

## Desktop app

Each version tag publishes the app on the [releases page](https://github.com/bento-pm/bento/releases): a `.dmg` for
macOS (Apple silicon `aarch64`, Intel `x64`), an installer for Windows (`x64-setup.exe`), and a `.deb` and an
AppImage for Linux. The app looks for a newer release at launch and offers it at the bottom of the sidebar: it
downloads the package, checks its signature against the key built into it, then opens the installer (an AppImage
is replaced in place).

To check a download by hand, against the checksums signed by the release workflow:

```bash
cosign verify-blob SHA256SUMS --bundle SHA256SUMS.sigstore.json \
  --certificate-identity-regexp '^https://github.com/bento-pm/bento/\.github/workflows/desktop\.yaml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
sha256sum --check --ignore-missing SHA256SUMS
```

`task app:package` builds the package for your own system (`-- deb,appimage` on Linux, `-- nsis` on Windows).

**For maintainers**: [desktop.yaml](.github/workflows/desktop.yaml) signs what it has the secrets for and
publishes the rest unsigned. Settings → Secrets and variables → Actions:

| Name | Kind | |
|---|---|---|
| `APPLE_CERTIFICATE` | secret | A *Developer ID Application* certificate with its key, exported as `.p12`, in base64. |
| `APPLE_CERTIFICATE_PASSWORD` | secret | The password of that `.p12`. |
| `APPLE_SIGNING_IDENTITY` | secret | Its name, `Developer ID Application: Name (TEAMID)`. |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | secrets | For notarization: the Apple ID of the developer account, an [app-specific password](https://support.apple.com/102654), the team ID. |
| `WINDOWS_CERTIFICATE` | secret | An Authenticode code-signing certificate with its key, as `.pfx`, in base64. |
| `WINDOWS_CERTIFICATE_PASSWORD` | secret | The password of that `.pfx`. |
| `UPDATE_PRIVATE_KEY`, `UPDATE_PRIVATE_KEY_PASSWORD` | secrets | The key that signs updates, from `cargo packager signer generate`: the content of the key file, and its password. |
| `BENTO_UPDATE_KEY` | variable | The public half of it (the `.pub` file). Built into the app: without it, the app opens the release page instead of installing. |

Unsigned, macOS says the app is damaged (`xattr -dr com.apple.quarantine /Applications/Bento.app` lets it open) and
Windows SmartScreen warns before the installer runs.

## Phone apps

The same client runs on Android and iOS. Under 600 points wide, the page takes the whole screen and the sidebar opens
over it from the button at the top. The [Mobile workflow](.github/workflows/mobile.yaml) builds them as the run's
artifacts: Android on each pull request, iOS on each version tag or when run by hand (*Actions → Mobile → Run
workflow*):

- **Android**: `android-arm64-v8a` holds an APK for phones from Android 8. It is signed with a key made for the build,
  so it installs from a file (allow it in the phone's settings), but not over an APK of another run: uninstall that
  one first. `task app:android` builds it locally, with `ANDROID_HOME` (platform and build-tools 35 or newer), an NDK
  and `kotlinc`; `-- --abi x86_64` for the emulator.
- **iOS**: `ios-simulator` holds `Bento.app` for the simulator. `task app:ios -- --install` builds it on a Mac with
  Xcode and opens it in the booted simulator. Running it on an iPhone needs an Apple developer certificate and a
  provisioning profile, which Rune's `scripts/ios-app` takes (`--target device --sign …`).

Neither is in a store yet. Phones do not check for updates: the next version comes the same way as the first one.

**Offline**, the desktop and phone apps show what they last read: each page seen is kept on the device, and shown when
the server cannot be reached, with *Offline* in the sidebar. Nothing can be changed until it is back. Signing out
deletes what was kept. The browser keeps nothing.

## Dev

Needs [mise](https://mise.jdx.dev), rustup, and docker or podman.

```bash
mise trust && mise install && task init
task db            # Postgres
task app:web       # the client for the browser, served by the server
task dev           # the server, http://localhost:8080
task app           # the native client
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

Why it is built this way: [docs/adr](docs/adr/README.md). Schema:
[0004_core.sql](crates/bento-postgres/migrations/0004_core.sql). Design spec:
[docs/design/linear-style.md](docs/design/linear-style.md), tokens in
[theme.rs](crates/bento-app/src/theme.rs).

## Releasing

Versions follow [SemVer](https://semver.org), from the conventional commits; the first is `0.1.0-beta.1`.

1. In a pull request, set `version` in [Cargo.toml](Cargo.toml) (`cargo check` follows in `Cargo.lock`) and
   `version` and `appVersion` in [Chart.yaml](charts/bento/Chart.yaml) (`task chart:lint` checks them), then run
   `task changelog`: it writes [CHANGELOG.md](CHANGELOG.md) with what is not tagged yet under that version.
2. Once it is merged, tag that commit of `main` and push the tag:

   ```bash
   git switch main && git pull
   git tag -a v0.1.0-beta.1 -m "v0.1.0-beta.1"
   git push origin v0.1.0-beta.1
   ```

The [Image](.github/workflows/image.yaml) workflow then checks that the tag is the version in `Cargo.toml`, and
publishes `ghcr.io/bento-pm/bento:0.1.0-beta.1`, scanned and signed: check it with the `cosign verify` above. A
pre-release gets only its full version; `X.Y.Z` also moves `X.Y`. It also pushes the chart to
`oci://ghcr.io/bento-pm/charts/bento`, at the same version, signed.

## License

- `crates/bento-api` (the API types, and the SDKs to come): [MIT](LICENSE-MIT). Integrating with Bento carries no obligation.
- Everything else, the server and the client included: [AGPL-3.0-only](LICENSE). Whoever hosts a modified Bento publishes
  the changes.
