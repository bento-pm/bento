# ADR-0036: `bt` is a client of the public API, and keeps one token per workspace

- Date: 2026-12-27
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0006, ADR-0009, ADR-0013

## Context

People, scripts and git hooks want Bento in a terminal (#312). A terminal obeys what is printed in it, and a command line
is run many times at once, by programs too.

## Decision

1. **`bt` is `bento-cli`, on `bento-sdk` and nothing private.** What it needs and the API lacks is added to the API.
2. **It signs in with OAuth** and a port of this machine (ADR-0013), or with an API key read from standard input. A key is
   never an argument: it would stay in the shell's history and show in the list of processes.
3. **One token per workspace of a server**, since a grant opens one workspace. It is in the system's keychain, or, where
   none answers, in a file only its owner reads. `bt` says which.
4. **A token is renewed under a file lock.** A refresh token works once, and using it twice revokes the grant: two `bt` at
   once would sign the person out.
5. **`--json` is the contract**, with the objects and names of the API. The text for people may change.
6. **One place prints**, and it drops every control character and what reorders a line. Styles are private characters
   until then, so that no text from a server can bring its own.

7. **`bt approve` is of what `bt review` showed** (#313). `bt` keeps the commit and a hash of each file: after a push it
   refuses, and shows the files that changed. It keeps no code.
8. **`bt watch` is a board, not a client.** Whatever takes more room is another command, which it opens. It hears of a
   change over the app's WebSocket and asks again over HTTP; without the first, it asks every 5 seconds.

9. **`bt take` and `bt handoff` move a branch, nothing else** (#314). Uncommitted changes do not travel: a patch breaks on
   binary files, and could carry a secret left out on purpose. A branch only has to name its issue: hooked's
   `bento/eng-42` and bt's `eng-42-fix-login` both do, so neither had to change. For one that does not, `bt take` notes the
   issue in the branch's git configuration.

## Alternatives considered

- **A full-screen interface**: a second client to keep up with, when the app is one. Commands compose.
- **A diff viewer of ours**: each developer has one, set up over years. The diff goes to their pager and their editor.
- **A subcommand of the server's binary**: everyone would download a server to list their issues.
- **Commands generated from `openapi.json`**: good for coverage, bad for people.
- **`secret-tool` and `security`** instead of a crate: the second takes the secret as an argument.
- **The `keyring` crate**, which picks the store of the system: its last stable version holds a `zbus` with a known flaw.
  `bt` takes `keyring-core` and one store per system, as `keyring` itself does.
- **Cleaning each text where it is used**: one is forgotten sooner or later.

## Consequences

- `clap`, `crossterm`, `keyring-core` with its stores, and `rpassword` are new dependencies, of `bt` only.
- In JSON an issue's state and team are ids, as in the API: a script that wants their names asks for them.
- Signing out forgets the token here. Ending the grant is done in Settings → Connected apps, as for any application.
