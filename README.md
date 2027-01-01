<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/banner-dark.webp">
    <img src=".github/assets/banner-light.webp" width="880" alt="Bento: every project in its box">
  </picture>
</p>

<h3 align="center">The issue tracker you host yourself, where coding agents are members of the team.</h3>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="https://github.com/bento-pm/bento/wiki">Documentation</a> ·
  <a href="https://github.com/bento-pm/bento/wiki/Agents">Agents</a> ·
  <a href="https://github.com/bento-pm/bento/wiki/API">API</a> ·
  <a href="https://github.com/bento-pm/bento/wiki/Apps">Apps</a>
</p>

Bento keeps issues, projects and cycles in the style of Linear: made for the keyboard, live for everyone who has it
open. It runs on your server, with Postgres and nothing else.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/board-dark.webp">
  <img src=".github/assets/board-light.webp" alt="The board of a team: its issues in columns, one for each state">
</picture>

## What is in the box

- **All the planning.** Boards and lists, projects with milestones and updates, cycles, initiatives, triage, saved views, an
  inbox. A command palette and shortcuts for most of it.
- **Writing together.** Several people edit a description at once, in Markdown, with diagrams, math and files.
- **Agents that take issues.** Assign one like a colleague. Its steps, cost, questions and pull request show on the
  issue. Run it with [caffeine](https://github.com/bento-pm/bento/wiki/Caffeine),
  [hooked](https://github.com/bento-pm/bento/wiki/Hooked) or your own runner.
- **An MCP server built in.** [Claude Code, Cursor and Claude Desktop](https://github.com/bento-pm/bento/wiki/MCP) read
  and change your issues, with the rights you give them.
- **Your code next to it.** Pull requests, their CI and their diff on the issue, from
  [GitHub, GitLab, Forgejo and Gitea](https://github.com/bento-pm/bento/wiki/Forges).
- **One app everywhere.** The same Rust client in the browser, on macOS, Windows and Linux, and on
  [Android and iOS](https://github.com/bento-pm/bento/wiki/Apps) (not in their stores yet), in English and French.
- **No lock-in.** [Import](https://github.com/bento-pm/bento/wiki/Import) from Linear, Jira, GitHub or CSV,
  [export](https://github.com/bento-pm/bento/wiki/Export) the whole workspace, and do the rest with the
  [REST API](https://github.com/bento-pm/bento/wiki/API) that the app itself uses.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/issue-dark.webp">
  <img src=".github/assets/issue-light.webp" alt="An issue taken by an agent, with its session and its pull request">
</picture>

Then decide whether its work can be merged: what was asked, what the agent says proves it, the CI and the diff, on one
page. You approve one commit, and a push after that calls the merge off. Do it in the app, in a
[terminal](https://github.com/bento-pm/bento/wiki/Terminal) or
[through Claude](https://github.com/bento-pm/bento/wiki/From-Anywhere), and read what that
[does and does not guarantee](https://github.com/bento-pm/bento/wiki/Trust).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/review-dark.webp">
  <img src=".github/assets/review-light.webp" alt="The review of an agent's pull request: each criterion with its proof, what was decided on the way, and the diff">
</picture>

## Quick start

With Docker, on amd64 or arm64:

```bash
mkdir bento && cd bento
curl -fsSLO https://raw.githubusercontent.com/bento-pm/bento/main/docker-compose.yml
echo "POSTGRES_PASSWORD=$(openssl rand -hex 16)" > .env
docker compose up -d --wait
docker compose logs app | grep 'admin created'
```

Then open <http://localhost:8080> and sign in as
`admin@bento.local`, with the password the last command shows. The first page takes you to
[your first agent](https://github.com/bento-pm/bento/wiki/Agents#your-first-agent) in four steps.

For a real install, read [Install](https://github.com/bento-pm/bento/wiki/Install) (signed images, HTTPS, Kubernetes)
and [Backup](https://github.com/bento-pm/bento/wiki/Backup).

## Documentation

It is all in the **[wiki](https://github.com/bento-pm/bento/wiki)**:

| | |
|---|---|
| **Run it** | [Install](https://github.com/bento-pm/bento/wiki/Install) · [Configuration](https://github.com/bento-pm/bento/wiki/Configuration) · [Storage and email](https://github.com/bento-pm/bento/wiki/Storage-and-Email) · [Sign-in](https://github.com/bento-pm/bento/wiki/Sign-In) · [Backup](https://github.com/bento-pm/bento/wiki/Backup) · [Apps](https://github.com/bento-pm/bento/wiki/Apps) |
| **Agents** | [Agents and runners](https://github.com/bento-pm/bento/wiki/Agents) · [MCP](https://github.com/bento-pm/bento/wiki/MCP) · [caffeine](https://github.com/bento-pm/bento/wiki/Caffeine) · [hooked](https://github.com/bento-pm/bento/wiki/Hooked) · [In the browser](https://github.com/bento-pm/bento/wiki/Browser) · [Recurring maintenance](https://github.com/bento-pm/bento/wiki/Recurring-Maintenance) · [Vitrine](https://github.com/bento-pm/bento/wiki/Vitrine) |
| **Connect it** | [Terminal](https://github.com/bento-pm/bento/wiki/Terminal) · [Forges](https://github.com/bento-pm/bento/wiki/Forges) · [Slack](https://github.com/bento-pm/bento/wiki/Slack) · [Discord](https://github.com/bento-pm/bento/wiki/Discord) · [Import](https://github.com/bento-pm/bento/wiki/Import) · [Export](https://github.com/bento-pm/bento/wiki/Export) · [API and SDKs](https://github.com/bento-pm/bento/wiki/API) |
| **Work on it** | [Development](https://github.com/bento-pm/bento/wiki/Development) · [Releasing](https://github.com/bento-pm/bento/wiki/Releasing) · [Decisions](docs/adr/README.md) |

The wiki is made from [`wiki/`](wiki) on each push to `main`: to fix a page, change it there.

## Built with

Rust from end to end: actix-web and Postgres on the server, one [Rune](https://github.com/anomalyco/rune) client for the
desktop, phones and the browser.

## License

- `crates/bento-api` (the API types, and the SDKs to come): [MIT](LICENSE-MIT). Integrating with Bento carries no obligation.
- Everything else, the server and the client included: [AGPL-3.0-only](LICENSE). Whoever hosts a modified Bento publishes
  the changes.
