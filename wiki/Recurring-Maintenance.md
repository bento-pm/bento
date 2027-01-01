# Recurring maintenance

A recurring task opens an issue on each of its projects, assigned to an agent; the runner turns each one into a
caffeine run. A run that ends with a pull request moves its issue to *In Review*, or the status marked
**Review** in the settings of its team; one that succeeds with nothing to change closes it, with a comment and a
notification to the task's followers.

This guide uses [caffeine](Caffeine) as the runner.

1. Make one agent per kind of maintenance (`deps`, `docs`…), with the pipeline in its settings:
   `{"pipeline": "deps", "runs_on": ["linux"]}`. Add it to the team.
2. In `runner.yaml`, map each of the team's projects to a caffeine target, which names the repo:

   ```yaml
   agents:
     - key_env: BENTO_AGENT_DEPS   # the pipeline comes from the agent's settings; add `pipeline:` for caffeine before 1.9
       targets: { Website: site, API: api }   # an issue whose project is not here fails its session
   ```

3. Start the pipeline with a gate, so that a project with nothing to do costs nothing and ends without a pull request:

   ```yaml
   steps:
     - name: 01-gate
       run: caffeine gate cargo        # exits 78 when cargo update changes nothing and cargo audit finds nothing
     - name: 02-update
       prompt: prompts/deps/update.md
       allowed_tools: [Read, Edit, "Bash(cargo update*)", "Bash(cargo build*)", "Bash(cargo test*)", "Bash(git status*)"]
       verify: cargo build -q && cargo test -q
     - name: 99-pr
       run: caffeine pr
   ```

   Name the allowed commands in the prompt too, and ask for one per call: a cheap model whose first command is
   refused (`git status && ls`) may give up and change nothing, and the run then succeeds and closes the issue.
4. In **Settings → Teams → Recurring tasks**, make the task: the agent as assignee, the projects (none: all of them),
   a schedule such as every Monday at 9:00. **Run now** fires it at once, to try it.
5. Each follower picks what they hear of: the auto-closes only, or every occurrence too. On the team's issues, filter
   on **Recurring task → Any** and save the view as *Maintenance*, shared with the team: the open issues there are
   the pull requests to review.
