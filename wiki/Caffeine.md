# An agent with caffeine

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
   They call with the agent's key: do not [register a runner](Agents#runners) for this agent, or its key takes no more
   sessions.
4. Assign an issue to the agent. The machine shows up in `GET …/runners`; **Cancel** on the issue stops the run.

A question the run asks makes the session `waiting`, with the question. caffeine's docs (*Bento sessions*,
`docs/runner.md`) have the rest: the event, what each step becomes, and what happens while Bento is down.

To run it on a schedule: [Recurring maintenance](Recurring-Maintenance).
