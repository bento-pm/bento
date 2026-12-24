# ADR-0015: A recurring task only creates issues, once per tick, as no one in particular

- Date: 2026-12-24
- Deciders: Max Batleforc
- Replaces: ADR-0014 (deleted, see git history)
- Related: ADR-0004, ADR-0010, ADR-0011, #150, #183, #192

## Context

Maintenance (dependency bumps, audits, CVE triage…) comes back on a schedule. A recurring task holds an issue template,
a cron with a time zone, and the projects of a team it covers. Several servers may run at once, and any of them may be
down when a tick comes.

ADR-0014 had a scheduled tick act as the task's creator: it created the issues and started the agent sessions as them,
so only they (or an admin) answered the agent. When they left the workspace, #183 paused their tasks. Maintenance
stopped because one person left, and a removal from the team was not handled at all. The work belongs to the team.

## Decision

A tick only **creates issues**, one per project, from the template. Bento never runs the work: an issue assigned to an
agent opens a session, which a runner claims and runs, as for any assignment (ADR-0011).

A **scheduled tick acts as no one**: its issues have no creator (the app shows the task's name, or Bento once the task
is gone), its agent sessions no one who started them, its events and notifications no actor. **Run now** acts as
whoever runs it.

The question an agent asks is answered by the session's **owner**, by the admins, and by those either of them
**invited** to answer that session. The owner is who started it; for one a scheduled tick opened, who created the task,
while they are in the workspace and in the issue's team; otherwise it has none, and only the admins (and those they
invite) answer. An invited member must see the issue: a guest, only in a team they are in. Only the owner and the
admins **cancel** a session: an invited member answers it, nothing more. This holds for every agent session.

A task's followers hear of its auto-closes. Each of them may choose, for themselves, to **follow every issue it
creates** too: the fire subscribes them to each one. Saving the task keeps each kept follower's choice.

Leaving the workspace or a team pauses nothing. Who leaves the workspace stops following every task and is no longer
the assignee of any; who leaves a team is no longer the assignee of its tasks, and stops following them if the team is
private. Otherwise the next save of those tasks would be refused.

A project whose last occurrence is still **open is skipped**, and the `recurring_task.fired` event says so.

Every server runs a job that, every 30 seconds, takes the due tasks with `FOR UPDATE SKIP LOCKED` and a 60-second
lease, as webhook deliveries are (ADR-0010), and fires each in one transaction: its issues, its next run and the event
(ADR-0004). The fire locks the task again and refuses one that is no longer due, so two servers never fire the same
tick. A task that fails (two of its labels now in one group, say) stays due: it is taken again when its lease ends, a
minute later, and the others go on.

The next run is the first **after now**, not after the missed tick: after a downtime, a task fires once. A schedule
with no run left cannot be saved; the job still pauses one it meets, by no one, rather than retry it forever.

A task whose projects are all in the trash or off the team still ticks, creates nothing, and its event says why
(`"reason": "no_project"`).

## Alternatives considered

- **Fire as its creator, paused when they leave** (ADR-0014, #183): held while one person owned a task. It stops the
  team's maintenance whenever that person leaves, makes the answer to the agent theirs alone, and still fired as
  someone removed from the team. Handing the task to whoever resumes it only moved the problem.
- **Fire as an admin, or a bot member of the workspace**: one more member to explain in every list, or an admin's name
  on work they never asked for; and still one person to answer.
- **Any member of the issue's team answers a scheduled session**: no one is in charge, and an agent asking whether to
  merge or deploy gets the first answer from anyone in the team. An owner who invites keeps it a choice.
- **Every follower follows every occurrence**: a daily task fills the inbox of everyone who only wants to know when a
  run found nothing to do.
- **Bento running the work itself**: a second executor beside the runners, with its own machines and secrets.
- **One issue per tick, piling up**: a week of a stuck daily task leaves seven issues saying the same thing, and seven
  agent sessions doing the same work. The open one already says it is to be done.
- **Catching up every missed tick**: the same pile, at once, at restart.
- **A single scheduler, elected**: one more moving part; the lease and the row lock already make any number safe.

## Consequences

- An issue may have no creator, and a session no one who started it: the API says `null`, and a "created by" filter
  never matches them.
- Nobody follows such an issue for having created it: its assignee does, and the task's followers who chose to.
- A task whose creator left the team has sessions only the admins answer, until one of them invites someone.
  Revisit if teams want to hand a task to a new owner.
- A tick fires up to 30 seconds late.
- A task that keeps failing is retried every minute, logged each time, until someone fixes it or pauses it.
