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

## Commands

| | |
|---|---|
| `bt` | What needs you, as in **Needs you**, and your open issues |
| `bt list [--team ENG] [--mine] [--state "In Progress"]` | The open issues of your teams, or those in one state; 50 at most, `-n` for more |
| `bt show [ENG-42]` | An issue, its criteria, its agent sessions |
| `bt new "Title" [--team ENG] [-m "…"] [--edit]` | A new issue |
| `bt move [ENG-42] "In Review"` | Another state; the beginning of its name is enough when only one starts so |
| `bt comment [ENG-42] [-m "…"]` | From `-m`, standard input, or your `$EDITOR` |
| `bt open [ENG-42]` | In the app |

**Without an issue, it is the one your branch names**, such as `eng-42-fix-login`, read as [bento-git](Forges) reads it.

## Several workspaces

Each `bt login` adds one, on any server. `bt use` lists them, `bt use acme` changes the current one, and `-w acme` picks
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
