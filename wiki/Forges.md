# Forges: bento-git

`bento-git` ties the merge requests of your repositories to Bento issues. It is a service of its own, next to Bento:
Bento runs the same without it, and shows nothing of code until an integration writes some. A merge request whose
branch, title or description names an issue (`ENG-12`) is linked to it, with its state and its CI. It shows in the
issue's **Code** section, as a dot in the lists, and on the run of the agent that pushed the branch. Once merged,
"Closes ENG-12" (or *fixes*, *resolves*) moves the issue to its team's done state: the one marked **Merged** in the
settings of the team, under **Statuses**. A team can have its issues [move earlier](#issues-that-move-along) too.

## Without it: the repositories of a project

A project's page can name its git repositories, up to 20, on any forge. That is only a link: Bento shows where the code
is, asks the forge nothing and keeps no token. It needs no `bento-git`, and the two know nothing of each other: naming a
repository there syncs nothing, and a repository in `bento-git.toml` does not show on a project by itself.

- **Add repository**, among the properties of the project, takes `https://host/owner/name`, `git@host:owner/name.git` or
  `ssh://git@host:port/owner/name.git`. Those who may edit the project add, change and remove them. The same repository can
  be on several projects, but once on each, whether by HTTPS or SSH.
- Pressing one opens its page over HTTPS. Its menu copies the address as it was given.
- An address with a user, a password or a token in it is refused: everyone who sees the project would read it.
- GitHub, GitLab, Bitbucket, Gitea, Forgejo and Codeberg show their logo. So does a forge of your own whose host says so
  (`gitlab.example.com`), or that an admin named in the workspace's forges. Any other shows a plain git icon and its host.

In the API and over MCP, `repositories` is the whole list: what is sent replaces what was there, `[]` empties it, and left
out it stays.

## Set it up

1. In **Settings → Agents**, make an agent for it and add it to the teams whose issues it links. Keep its key.
2. Write `bento-git.toml` from [the example](https://github.com/bento-pm/bento/blob/main/crates/bento-git/bento-git.example.toml): Bento's URL and the key, then
   each repository with a forge token (`read:repository`) and a webhook secret. With `[database]`, Bento's database
   URL, it keeps where each pass left off in a schema of its own, `git` ([ADR-0033](https://github.com/bento-pm/bento/blob/main/docs/adr/0033-a-service-beside-bento-keeps-its-state-in-a-schema-of-its-own.md)), and a restart reads only what
   changed since.
3. Run it: `ghcr.io/bento-pm/bento-git`, with the file at `/etc/bento-git/bento-git.toml`, or `cargo run -p
   bento-git`. Everything it serves is under `/git` ([ADR-0032](https://github.com/bento-pm/bento/blob/main/docs/adr/0032-each-service-beside-bento-serves-under-a-path-of-its-own.md)), so it can share Bento's address.
4. On each repository, add a webhook to `http://<bento-git>:8090/git/webhooks`, as JSON, with the secret (see below).
5. **In Bento's extensions**, if you like. Set `public_url` to the address it is reached at, `https://` or Bento's own; an
   admin then adds `<public_url>/git` in **Settings → Extensions**, where it shows with its version. It asks for no right:
   it goes on acting with its agent's key.

| Forge | `forge` | Token | Webhook events |
|---|---|---|---|
| Forgejo, Gitea | `forgejo` | `read:repository` (`write:issue` to sync issues) | Pull requests, commit statuses; issues, their comments, labels, assignees to sync them. A forge on your network may need to allow the host (`[webhook] ALLOWED_HOST_LIST`) |
| GitHub | `github` | fine-grained: Pull requests, Commit statuses, Checks and Contents read (Contents since the commits of a merge are kept: without it they are not) (Issues write to sync them) | Pull requests, statuses, check suites; issues and issue comments to sync them. `url` is `https://github.com` or your Enterprise server |
| GitLab | `gitlab` | `read_api` (`api` to sync issues) | Merge request, pipeline events; issue and comment events to sync them. GitLab sends the secret as is, in `X-Gitlab-Token` |

## What a merge request brings

Each merge request's diff at its last push is kept in Bento, under its link: **Changes** shows it file by file,
without asking the forge. Past 1 MiB or 300 files, only the list of its files is kept.

Its link also says the commit it is at and, once merged, the commits that landed on the target branch, whether it was
merged, squashed or rebased: `GET …/external_links?commit=<id>` finds the merge request, and its issue, from one of
them. Past 250 commits, only the merged one is kept. For the merge requests merged before, or while `bento-git` was
down, run it once by hand with the same configuration, next to the one that runs:

```sh
bento-git backfill acme/billing     # one or more repositories of bento-git.toml
```

It links each merged one that names an issue, ten a minute to stay under the forge's limits, and moves no issue.

## Issues that move along

In **Settings → Teams**, each team chooses, under **Pull requests**, the state its issues go to along with the merge
requests (pull requests, on GitHub and Forgejo) that name them. It is the same with the three forges.

| When it is | The issue goes to |
|---|---|
| A draft | The state chosen, or nowhere (the default) |
| Open, or no longer a draft | The state chosen, or nowhere (the default) |
| Merged | The done state if the merge says it closes the issue (the default), the state chosen, or nowhere |

- **Never back.** An issue already in that state or further, in the order of the team's states, stays. So does a completed
  or canceled one.
- **Once per change.** What someone moves by hand stays where they put it, until the merge request changes state again.
- **Several merge requests on an issue.** With a state chosen for *merged*, the issue moves once none is a draft or open
  any more, if at least one was merged; no "Closes" is needed. With the default, the first merge that closes the issue
  completes it, whatever the others are.
- **The activity of the issue** names the merge request that moved it.
- Members of the team and the admins change it. It counts for what happens from then, and a state that is deleted leaves
  its step on *do nothing*.
- An agent's session that succeeds with a pull request moves its issue to the last started state, whatever is chosen here.
- Run `bento-git` in the version of Bento. An older one moves nothing before the merge, and completes what a merge closes
  whatever the team chose; one newer than Bento completes nothing.

In the API, `GET` and `PUT …/teams/{team}/pull_requests`. An integration of your own moves issues too when it sends
`closes`, `true` or `false`, with the state of a merge request (`PUT …/issues/{issue}/external_links`).

## Merge from Bento

Off by default. With `merge = true` on a repository, an approved merge request can be merged from its review page or the
issue's Code section. `merge_method` is `merge` (the default), `squash` or `rebase`; on GitLab, `merge` does what the
project is set to, and `rebase` is refused at startup.

| Forge | What the token needs |
|---|---|
| Forgejo, Gitea | `write:repository`, and write access to the repository for its account |
| GitHub | fine-grained: Contents write, on top of the rest |
| GitLab | `api`, and a role that may merge in the target branch |

At startup, `bento-git` checks the token. If it may not merge, the log says so and Bento does not offer it.

- **Only the approved commit is merged.** Its last review must approve it and its CI must have passed, or the repository
  must have none. A push, another diff, a request for changes or closing it in the meantime calls the merge off.
- **The forge has the last word.** If it refuses (a conflict, a protected branch, a missing review), its words show in
  Bento and whoever asked is told in their inbox. It is not tried again until someone asks again.
- **Do not make its account an administrator** of the repository: GitHub lets one past the branch protection.
- The forge shows that account as the author of the merge. The merge or squash commit names who asked and links the
  issue; a rebase has no commit to say it in.
- With Bento's webhook (`[bento] webhook_secret`) it is merged at once; without it, at the next pass.

An admin can also let a [rule](Agents#merge-without-a-person) approve and merge. `bento-git` then reads the CI, the diff and
the state again just before it merges, and leaves it to a person if anything is not what the rule read, or if the CI
skipped everything.

## Issues in sync

With `[repository.issues]`, it also keeps the repository's issues and a project's in sync, both ways: title,
description, open or closed, labels, assignees (for the logins you map) and comments. An issue opened on either side
appears on the other; a comment edited or deleted on one side is edited or deleted on the other (GitLab sends no event
for a deleted note: its copy goes at the next change to the issue). A copy names where its original is: edit that one, as a change made to a copy is undone. Changes made in Bento reach it through a Bento webhook to `http://<bento-git>:8090/bento`, with
its secret in `[bento] webhook_secret`; for Bento to send there, list its network in `server.webhook_private_networks`.
Only the project's issues are synced: one moved out of it no longer is. `name` must be spelled as in the references Bento
keeps, capitals included. Removing the section stops the sync and keeps every issue. Give `bento-git` a forge account of its own (a bot user,
or a GitHub App's token): what that account writes is never read back, so with a person's token, their own
comments and edits would not reach Bento.

## Connect GitHub from Bento

An admin can also connect a workspace to GitHub from the app, in **Settings → GitHub**, without `bento-git` or a token.
Bento opens GitHub with an app already filled in; once confirmed, GitHub gives its keys to the server, and asks which
repositories the app may read. The page then checks each step with GitHub (the app, where it is installed, its
permissions, its repositories, its webhooks) and says what to do about what is wrong.

The app reads issues and metadata, and writes nothing. It belongs to one GitHub account: name an organization to read its
repositories, or leave the field empty for your own. The server needs `server.instance_key`, which seals the keys, and
must reach `api.github.com`. GitHub does not need to reach the server: when it cannot, the app is made without a webhook.

### Bring its issues into a project

Add the repository to a project: Bento offers its issues. They can also be asked for later, by an admin, from the menu of
the repository, **Bring the issues from GitHub…**, in one of two ways:

- **Import once**: a copy as of today. Asked again, it changes what changed on GitHub since, and brings nothing twice.
- **Keep in sync**: Bento then reads what changes, every five minutes, and at once when GitHub can reach the server.

The page of the project shows how far it is, when it last read and what went wrong, and stops it. The issues that came
stay.

| Comes over | Stays on GitHub |
|---|---|
| Title, description, open, done or canceled | Pull requests, assignees, milestones, sub-issues, reactions, history, GitHub Projects |
| Labels, dates, a link to the issue | What is deleted there: it stays in Bento |
| Comments, signed with the GitHub login of who wrote them, under the name of the admin who asked | Images of a private repository: only their address comes |

- **One way**: nothing is written on GitHub. What someone changes in Bento stays, until the same field changes there.
- An issue in the trash stays there. One that `bento-git` or `bento-import` already brought is taken as it is.
- Issues that come tell no one, nor do their comments at the first reading. Webhooks of the workspace do fire.
- A repository goes to one project of the workspace at a time. Taken off the project, its sync stops.
- Do not follow a repository here that `bento-git` also syncs both ways: pick one.

## Tested

`task test:loop` goes from an issue to its merge, with a scripted agent. `task test:forge` runs the rest against a real Forgejo in a container; GitHub and GitLab are tested on recorded
answers of their APIs.
