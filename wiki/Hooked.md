# An agent with hooked

[hooked](https://github.com/batleforc/hooked) runs an agent's sessions as sessions a person drives: its Bento extension
lists the sessions this machine may run, and *Start* claims one and opens it in hooked, on the issue, in a worktree named after it.
hooked reports each turn, when it waits for the person, and the end, with the branch and the pull request; a cancel in
Bento stops the session there.

## One machine

1. In Bento, **Settings → Agents**: make an agent, `interactive`. Add it to the teams whose issues it takes (it reads
   and comments on them as a member).
2. **Settings → Machines**, as an admin: register the machine, with its name, its labels and the agents it runs. Copy its
   key.
3. In hooked, install the [Bento extension](https://github.com/batleforc/hooked-ext-bento), switch it on, and set
   **Bento URL** to this server, such as `https://bento.example.com`. The machine must reach it.
4. On hooked's **Bento** page: **Connect this machine** with its key, then set the **Project** of each agent, the
   repository its sessions run in.
5. Assign an issue to the agent, or launch it on an issue. The session shows on the Bento page of hooked: **Start**.
   *Open* on the issue in Bento then goes to the session in hooked.

## Several machines

Do steps 2 to 4 for each machine, with a key of its own: none passes through hooked's hub. Launch the agent on a machine
or on a label, and only the machines it names see the session.

With **Start the sessions launched for this machine** on, in the extension's settings, a machine starts by itself the
sessions launched on its name or labels. One launched on any runner always waits for a **Start**.

## From a version with the agents' keys

Register every machine of the agent, update the extension on each, and **Connect this machine** with its key. Set the
projects again, then delete the old `agents.json` in `~/.claude/hooked/extension-data/bento/`: it still holds the agents'
keys.
