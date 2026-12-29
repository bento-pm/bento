# Terminal: `bt`

Your issues without leaving the terminal, for you, your scripts and your git hooks.

```bash
bt login https://bento.example.com    # your browser asks which workspace
bt                                    # what needs you, and your issues
```

## Install

Each release on the [releases page](https://github.com/bento-pm/bento/releases) has `bt` for Linux and Windows (x86-64)
and macOS (Apple silicon and Intel): unpack it somewhere in your `PATH`. [Check it](Apps#desktop) as the app. Or, with Rust:

```bash
cargo install --git https://github.com/bento-pm/bento bento-cli
```

## From an issue to its merge

With an agent you may start, a [runner](Agents#runners) online, and [bento-git](Forges) on the repository, allowed to
[merge](Forges#merge-from-bento):

```bash
bt login https://bento.example.com --review   # tick "Approve and merge code in your name"
bt new "Keep the basket" --done-when "It is there after signing in" --done-when "A test covers it"
bt run ENG-42                                 # name the agent with --agent when you have several
bt log ENG-42 -f                              # follow it, or leave: bt says when it needs you
bt                                            # "ENG-42  answer" or "ENG-42  review"
bt answer ENG-42                              # its question and its choices, when it has one
bt review ENG-42                              # what was asked, its proofs, the CI, the diff
bt review ENG-42 --edit                       # write under a line what is wrong with it
bt changes ENG-42 -m "Almost."                # your notes go with it, and the agent starts again
bt approve ENG-42                             # shows what changed since you read, and stops
bt approve ENG-42 --merge                     # you read that too: approve and merge
bt why src/basket.ts:12                       # in six months, in the repository
```

If someone pushes after you approve, the merge is called off and you read again. `scripts/loop-e2e` plays most of this
against a real forge on each change of Bento.

[What each step guarantees, and what it does not](Trust).

## Commands

| | |
|---|---|
| `bt` | What needs you, as in **Needs you**, and your open issues |
| `bt list [--team ENG] [--mine] [--state "In Progress"]` | The open issues of your teams, or those in one state; 50 at most, `-n` for more |
| `bt show [ENG-42]` | An issue, its criteria, its agent sessions |
| `bt new "Title" [--team ENG] [-m "…"] [--edit] [--done-when "…"]` | A new issue; `--done-when` once for each of its [criteria](Agents#criteria) |
| `bt move [ENG-42] "In Review"` | Another state; the beginning of its name is enough when only one starts so |
| `bt comment [ENG-42] [-m "…"]` | From `-m`, standard input, or your `$EDITOR` |
| `bt open [ENG-42]` | In the app |

## Agents

| | |
|---|---|
| `bt agents` | The agents you may start, and the machines online |
| `bt run [ENG-42] [--agent fixer] [--on big-box] [-m "…"]` | Launches one. `--wait` stays until it ends, and the exit code says whether it succeeded |
| `bt sessions [--all]` | The sessions open, their cost, what they wait for |
| `bt log [ENG-42] [-f]` | The steps of the last one; `-f` follows, and goes on where it was after a cut |
| `bt answer [ENG-42] [yes]` | Answers its question; without an answer, shows it with its choices |
| `bt stop [ENG-42]` | Stops it |
| `bt watch` | What needs you and what runs, live, in one screen. It rings when an agent starts to wait for you, unless `--quiet` |

## Reviews

| | |
|---|---|
| `bt review [ENG-42]` | The criteria, the agent's proofs, the CI, then the diff in your pager: `$BENTO_PAGER`, else the one git uses, such as delta |
| `bt review --edit` | The diff in your `$EDITOR`: what you write under a line is a note on it, as in an email. It goes with your next decision |
| `bt approve [ENG-42] [--merge]` | Approves what `bt review` showed |
| `bt changes [ENG-42] -m "…"` | Sends the agent back to work |
| `bt merge [ENG-42]` | Merges what was approved, where [Bento may](Forges#merge-from-bento) |

Deciding needs a right of its own: sign in with `bt login --review`, and tick *Approve and merge code in your name*. An
API key never has it.

**You approve the commit you read.** If the agent pushed since `bt review`, `bt approve` refuses and shows the files that
changed; run it again to approve them. When you read it elsewhere, say which commit with `--head`.

## Why is this line here

```text
$ bt why src/client.rs:118
src/client.rs:118  if status == 503 {

ENG-214 Payments are sometimes charged twice
  Done when A payment is never charged twice
  Done by   Fixer, in 2 rounds · approved by Bob · https://git.example.com/acme/shop/pulls/381
  Answered  Never repeat a call that may have gone through (Alice, 2026-03-12 09:14)
            Asked: May I repeat every call that fails?
  Decided   Retry only on 503
            Because: A 500 of this API is not safe to repeat
            Instead of: Retry on every 5xx
```

| | |
|---|---|
| `bt why src/client.rs:118` | The issue behind a line, what was decided on the way, and who approved. `:118-130` for several lines |
| `bt why src/client.rs` | The issues behind the whole file, the last one first |

- git finds the commits on your machine, following a file that was renamed and skipping those listed in
  `.git-blame-ignore-revs`. Bento gets their ids, never the path nor the code.
- **It never makes up a reason.** When Bento does not know a commit but its message names an issue, `bt` looks that issue
  up and says it is a guess. Otherwise it shows the commit and says that it does not know.
- It knows the merge requests [bento-git](Forges) linked to an issue, and the [decisions](Agents#decisions) of agents.

## Between you and an agent

| | |
|---|---|
| `bt take [ENG-42]` | Takes an issue over: its branch in a worktree next to this repository, the issue assigned to you and started |
| `bt take ENG-42 --with claude` | The same, then starts that command there, with the issue, its criteria, what the agents said and the notes left as its first message. Put `"with": "claude"` in `~/.config/bt/config.json` to write `--with` alone |
| `bt take --list` | Your worktrees on an issue, and the command that removes those already merged |
| `bt handoff [ENG-42] [--agent fixer] [-m "what is left"]` | Pushes your branch, never by force, and launches the agent on it. Without `-m`, your `$EDITOR` opens on the criteria left |

- **One writer at a time.** `bt take` refuses while an agent runs on the issue; `--stop-agent` stops it first.
- **Commit first.** `bt handoff` refuses with changes not committed, and when the branch moved on the remote.
- **The right repository.** The remote must be the one of the issue's merge request. When `bt` cannot tell, such as with an
  SSH alias or a fork, say which with `--remote`.
- The branch is the one of the last session. If there is none, a new one is made from the default branch, such as
  `eng-42-fix-login`. A branch made by [hooked](Hooked), `bento/eng-42`, is found the same way.

## With Claude

`bt setup claude` connects Claude Code to Bento, after asking you, and adds a skill that teaches it how to work with it.
`--remove` undoes it. See [Bento from anywhere](From-Anywhere).

## The issue of your branch

**Without an issue, it is the one your branch names**, such as `eng-42-fix-login`, read as [bento-git](Forges) reads it.

## Several workspaces

Each `bt login` adds one, on any server: choose a single one in the browser. `bt use` lists them, `bt use acme` changes the current one, and `-w acme` picks
one for a single command. Two of the same name are told apart by their server: `bento.example.com/acme`.
`bt logout` forgets the current one.

## Without a browser

`bt login --key https://bento.example.com` reads an [API key](API) from standard input. It is not taken as an argument,
where your shell's history would keep it.

The token goes to the system's keychain. Where none answers, as on most servers, it goes to `~/.config/bt/tokens.json`
(`%APPDATA%\bt` on Windows). `bt` says which. End its access in **Settings → Connected apps**, or **API keys**.

## In scripts

- `--json` gives the objects of the [API](API), with its names. The text without it may change from one version to the next.
- Exit codes: `0` done, `1` refused or failed, `2` wrong usage, `3` not signed in.
- Styles go only to a terminal, and never with `NO_COLOR`.

```bash
# The titles of what is in review
bt list --state "In Review" --json | jq -r '.[].title'
```

## Completions

```bash
bt completions bash > ~/.local/share/bash-completion/completions/bt
bt completions zsh > "${fpath[1]}/_bt"
bt completions fish > ~/.config/fish/completions/bt.fish
```
