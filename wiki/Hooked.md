# An agent with hooked

[hooked](https://github.com/batleforc/hooked) runs an agent's sessions as sessions a person drives: its Bento extension
lists the agent's sessions, and *Start* claims one and opens it in hooked, on the issue, in a worktree named after it.
hooked reports each turn, when it waits for the person, and the end, with the branch and the pull request; a cancel in
Bento stops the session there.

## Alone, on one machine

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

## With the hub, for several machines

With hooked's Machines extension, and the machines joined to it:

1. Do the steps above on the hub only: the hub holds the agents' keys and claims for its machines, under each one's
   name. Turn the hub's `multiMachineDrive` flag on.
2. On each machine that runs sessions: switch the Bento extension on (no URL nor agent there), and join the hub with
   `mise run hub-join <hub> --code … --allow launch --drive`. The machine must reach Bento too: it reports the sessions
   it runs itself, with the key the hub hands it with the session.
3. *Start* on the hub picks the machine: the one `runs_on` names, else the agent's default, among those online that
   match. *Open* in Bento goes to the session on the hub.
