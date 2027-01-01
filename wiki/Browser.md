# An agent in the browser

A session that needs no machine: whoever started it presses **Open in browser** on its card, Linux starts in
their browser, and they drive the agent there, in terminals. The files stay in their browser from one session to the next. It is a small
service beside Bento, `bento-shell`; Bento runs the same without it.

**Good for** reading and writing code, git, scripts and small tests.

**Not for** building or testing a JavaScript project at each step: what runs in Node's engine is 40 to 80 times slower than
on the machine. `npm ci` with a hundred packages takes about a minute, for 1.3 s outside. Rust was not tried. Give such
work to a [runner](Agents#runners), such as [hooked](Hooked).

It takes an up-to-date Chrome or Edge on a computer, and not a private window.

## Set it up

1. **Run the service**, on Bento's own address, over HTTPS (browsers give a page what it needs there only, or on
   `localhost`).
   - With the Helm chart: `shell.enabled: true`. Its Ingress or HTTPRoute sends `/shell` there.
   - Otherwise: `ghcr.io/bento-pm/bento-shell`, on port 8093, with `BENTO_SHELL__PUBLIC_URL` set to Bento's address. Have
     your reverse proxy send `/shell` and all that is under it there, WebSockets too. With Caddy:

     ```text
     bento.example.com {
       @shell path /shell /shell/*
       reverse_proxy @shell bento-shell:8093
       reverse_proxy bento:8080
     }
     ```

   Its other settings are in [the example](https://github.com/bento-pm/bento/blob/main/crates/bento-shell/bento-shell.example.toml).
2. **Add it to the workspace.** An admin enters `https://<your Bento>/shell` in **Settings → [Extensions](Extensions)**. It
   asks for one right: to run the agent sessions a person starts.
3. **Make an agent**, in **Settings → Agents**: `interactive`, in the teams whose issues it takes, with settings such as

   ```json
   {
     "runs_on": ["browser"],
     "repository": "https://github.com/acme/shop",
     "tools": ["claude"],
     "command": "claude \"$(bento issue)\""
   }
   ```

   Leave it out of **Settings → Machines**: an agent with a registered runner is for registered runners only.

| Setting | |
|---|---|
| `runs_on` | `["browser"]`, so that no other runner takes its sessions |
| `repository` | What to clone, by its `https://` address. It goes in `/data/work/<owner>/<repository>` |
| `tools` | What to install the first time, by their names in [mise](https://mise.jdx.dev/registry.html): `claude`, `npm:cowsay`, `node@24` |
| `command` | What the first terminal runs, in bash, in the clone |
| `image` | Another Linux than the one that comes with `bento-shell`: `<name>/<file>` in its folder of images |

All are optional but `runs_on`. git, curl, ripgrep, `gh`, Node and mise are there already.

If the repository has a `mise.toml`, mise wants it trusted before its tools run: start `command` with `mise trust &&`, or
`mise trust && mise install &&` to install what it asks for. Whoever may change that file then decides what runs next to your
credentials.

## Use it

Launch the agent on an issue, then **Open in browser** on the session's card. The first time, Bento asks you to allow it;
**Settings → Connected apps** revokes it. The session is yours: nobody else has the button.

- **Sign in to your model and your forge** in the terminal, as on a new computer: the agent's own sign-in, `gh auth login`.
  Bento gives none. Done once, it lasts from one session to the next.
- **In a dock at the bottom of Bento**, on the web: go from one issue to the next, and the programs go on. Drag its edge, or
  move it with the arrow keys; **Fold** hides it, and stops nothing. `Ctrl+Shift+↓` goes to its terminal; `Ctrl+Shift+↑` to
  its buttons, then once more to Bento. **Open in a tab** starts the session again in a tab of its own, which has up to four
  processors instead of one: better to install or build. From the desktop app, or on a narrow window, it is always a tab.
- **New terminal**, or `Ctrl+Shift+Enter`, opens another shell. `Ctrl+Shift+↑` leaves the terminal for the page's buttons.
- **Waiting for someone** says in Bento what you or the agent wait for. **Finish** ends the session, with a summary and the
  pull request.
- **Leave the tab open**, Bento's too for the dock: closing or reloading it stops the programs, so the browser asks first. The session goes back to
  pending a minute later.
  **Open in browser** starts it again, with its files.
- **One session at a time** in a browser, for each workspace. A second tab waits for the first to be closed.

The agent speaks to Bento with one command, `bento`:

| | |
|---|---|
| `bento issue` | The issue, its criteria and your instructions, in Markdown |
| `bento step message "Tests pass"` | Says what it is doing, in the session's log |
| `bento wait "Ship it?" yes no` | Asks in Bento, and prints the answer |
| `bento finish succeeded --pr <address> "What was done"` | Ends the session. Or `failed` |

Coding agents do not know it. Tell them in `command`, or in the repository's `CLAUDE.md` or `AGENTS.md`:

```text
`bento issue` prints the issue you work on. Ask what only a person can decide with `bento wait "<question>" [choices…]`.
Once your pull request is open, run `bento finish succeeded --pr <address> "<what you did>"`.
```

## Its network

A browser opens no connection of its own, so those of this Linux go through `bento-shell`, from its address:

- **To public addresses only**, never to Bento's. For a forge on your network, open its address: `shell.privateNetworks` in
  the chart (`["10.0.0.7/32"]`), or `BENTO_SHELL__PRIVATE_NETWORKS=10.0.0.7/32`. Whoever may run a session in the browser then
  reaches it, on every port. A forge behind the same proxy as Bento has its address, and needs this too.
- **While the session lasts**: it stops when the session ends.
- TLS goes from the terminal to the site: `bento-shell` sees names and amounts, not what is inside. TCP only.

## What to know about your files

- They are in the browser, one disk for each person and workspace. Bento has no copy: **push what counts**. Clearing the
  site's data deletes them, and the browser may do it when the computer runs out of room. **Clear this disk** does it on
  purpose.
- They are written every 20 seconds, when a session finishes and when you close the tab. If the browser itself stops at once,
  such as in a power cut, the last seconds are lost.
- **All your sessions of a workspace share that disk**, and the sign-ins on it. An agent's `command` is written by whoever
  owns the agent, and runs beside them: open the agents you trust, as on your own computer.
- The page never gives its own access to Bento to the Linux it runs.

## When it does not start

| | |
|---|---|
| No **Open in browser** button | The session is not `interactive`, or for another runner than `browser`, or someone else started it. Or the extension is not in this workspace |
| Bento cannot read the extension | Its server must reach its own public address, and `/shell` there must go to `bento-shell` |
| *This browser cannot run Linux in a tab* | Update Chrome or Edge. Firefox, Safari and phones do not do |
| *Linux has no network* | The proxy does not pass WebSockets to `/shell`, or the page is not on the address in `BENTO_SHELL__PUBLIC_URL` |
| *Not cloned* | A private repository: `gh auth login`, then the command it shows. An internal forge: see [its network](#its-network) |

Why it is made this way: ADRs [0043](https://github.com/bento-pm/bento/blob/main/docs/adr/0043-the-browsers-linux-reaches-the-internet-through-our-own-wisp-server.md),
[0044](https://github.com/bento-pm/bento/blob/main/docs/adr/0044-the-browsers-linux-is-unkernels-debian-built-by-its-own-scripts.md) and
[0045](https://github.com/bento-pm/bento/blob/main/docs/adr/0045-a-session-in-the-browser-lives-in-one-tab-its-files-in-the-browser.md).
