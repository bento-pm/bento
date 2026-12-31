# ADR-0049: GitHub issues come in through an app of the workspace, read by the server

- Date: 2026-12-31
- Deciders: Alice Snow
- Replaces: ADR-0021, for reading the issues of GitHub
- Related: ADR-0020, ADR-0021, ADR-0022, ADR-0046

## Context

Issues of GitHub came into Bento through `bento-import`, a command, or `bento-git`, a service with a file and a token
(ADR-0021). Both ask for someone who runs programs. An admin who pastes the address of a repository in a project expects
Bento to offer its issues, once or for good, without leaving the app.

## Decision

**A workspace connects its own GitHub App**, made through GitHub's manifest: Bento fills in the form, an admin confirms on
GitHub, and GitHub gives the keys to the server. No one copies one. The private key and the webhook secret are sealed
with `server.instance_key`, as webhook secrets are (ADR-0020), and no answer, event or log shows them.

**The server reads GitHub itself**, for issues only. What `bento-git` does with merge requests, their checks and merges
stays there.

**One way: from GitHub to Bento.** The app may read issues and metadata, and nothing else. What someone changes in Bento
stays, until the same field changes on GitHub.

**The settings show what GitHub says now**, not what was saved: the app, where it is installed, its permissions, its
repositories and its last webhook are asked again each time, and each step says what is wrong.

**A server GitHub cannot reach works too.** It is asked for changes on a schedule; webhooks only make it faster. The app
of such a server is made without a webhook.

## Alternatives considered

- **One app for every Bento**, held by the project: whoever holds its key could read the repositories of every instance,
  and an instance would need the project to be up.
- **A personal access token**: it is copied by hand, reads as one person, and ends when they leave.
- **Starting `bento-git` from the server**: it needs a file, a key of its own and write access, for work this does not do.
- **Both ways**: it needs write access to every repository, and two sides that answer each other.

## Consequences

- An instance without `server.instance_key` cannot connect GitHub: the settings say so.
- A lost or changed instance key means connecting again.
- Disconnecting forgets the keys. The app stays on GitHub, where only its owner can delete it.
- GitHub.com only, not GitHub Enterprise Server.
- An app belongs to one GitHub account, and reads the repositories of that account.
