# Agents and runners

An admin makes **agents** in **Settings → Agents**: members that are programs, for coding agents and other
runners. Each one has a key that reads and writes as it, shown once, and settings handed to its runners as they are
(`runs_on` picks the machines). Add an agent to a team to assign it that team's issues.

**Add an agent** sets one up from start to end: its name and team, the machine it works on, what to paste there, then a
small real issue. Each check is ticked when Bento sees it happen, and **Finish** opens once the agent did that issue.
Close it at any time: **Set up**, beside an agent with no machine online, goes on from there. An agent for a connector,
such as [Slack](Slack), needs no machine: choose **No machine: only its key**. The list says, for each agent, whether
one of its machines is there.

## Your first agent

A workspace with nothing in it shows its admins four steps, in place of an empty **My issues** and in the sidebar:

1. **Make an agent**: a name and its team. It is `interactive`; change the rest in **Settings → Agents**.
2. **Connect a machine**: what to paste in [hooked](Hooked), in [caffeine](Caffeine), or in the shell of your own runner.
   The key shows once. The step is ticked when the machine calls Bento for the first time.
3. **Give it a first issue**, with its criteria: how to run the tests, in the README of your own repository.
4. **Look at the result and approve it**, on the issue. Without a [forge](Forges) connected, set the issue to a completed
   state once the agent is done: that counts too.

Each is ticked by what happened, wherever it was done. The steps go for good once all four are, or with **Hide for
good**, for every admin.

## Runners

The agent is who does the work; the runner is the machine it works on, which the app calls a **machine**. Bento never
runs an agent itself.

An admin registers the machines in **Settings → Machines**: a unique name, labels such as `gpu`, and the agents each one
runs. Its key is shown once, for that machine only. The machine decides nothing: it only sees the pending sessions of
its agents whose `runs_on` its name and labels cover, and for those it runs, it reports, reads the issue
(`GET …/agent-sessions/{session}/issue`) and comments on it (`POST …/agent-sessions/{session}/comments`).
`GET /api/v1/runner` tells it what it was registered as. Launch an agent on any runner, on a label or on one machine.

Once an agent has a registered runner, only registered runners take its sessions, and its own key no longer does. An
agent without one is run with its own key, by a runner that says its own name and labels.

An application can also run sessions for a person, with neither of these keys: it signs in with OAuth and asks for the
scope `sessions`. It then takes, by its id, an **interactive** session that person started, of an agent they may start
without a registered runner, and reports on it as the agent. It opens nothing else of the workspace, unless it asks for
`read` or `write` too. **Settings → Connected apps** revokes it.

To move an agent to registered runners, register all its machines at once and give each its key: from the first one on,
a machine that still calls with the agent's key gets 403. Removing the last one lets the agent's key take sessions again.
[caffeine](Caffeine) calls with either key: say which in its `runner.yaml`.

## Sessions

Assigning an issue to an agent opens a **session** for one of its runners. A runner calls with its key, or the agent's:
`POST …/agent-sessions/claim` takes a session (waiting up to 30 s), and each later call (`heartbeat`, `steps`, `PATCH`,
`evidence`, `finish`), with the `claim` it got (`?claim=`), holds it a minute more, or says it was canceled. A runner whose claim is
no longer the one holding the session gets 409, and stops. `runAgent` in the TypeScript SDK is that loop
([ADR-0034](https://github.com/bento-pm/bento/blob/main/docs/adr/0034-runners-an-admin-registers-pull-agent-sessions.md)). The runners seen are listed by
`GET …/runners`. `GET …/agent-sessions` lists the open sessions the key may see, with their issues, for a runner where a
person picks the one to run, and claims it with `session`; such a runner stays listed with `POST …/runners/presence`,
and a registered one with any call.
A session `waiting` for a person, with its `choices`, is answered on the issue by who started it or an admin, and its
runner gets the answer with its next call (`ask` in `runAgent`).

The claim says in `names` what the ids stand for (the agent, the project, the labels, who launched it): a registered
runner's key reads none of them itself.

**A session that suggests** (`session.suggest`) opens when AI runs through an agent, for an issue in triage or when a
member asks. It must not work on the issue. The runner answers once with `PUT …/issues/{issue}/suggestion`, with its key
or the agent's: a `summary`, `duplicates`, a `priority`, `labels`, an `assignee` and `criteria`, or an `error`. Then it
finishes the session. The ids it may give are in the claim's `suggest_from` (`open_issues`, `labels`, `people`).

## Another round

**Launch → Write instructions first…** says what to do this time, on top of the issue. **Follow up**, on a run that
ended, launches its agent again to go on from there. The runs then show as one thread, *round 1, round 2*, with the cost
of the whole. The instructions are in the activity of the issue too.

Over the API, `POST …/issues/{issue}/agent-sessions` takes `instructions` (Markdown, 16 KiB at most), `branch` (where to
start) and `follows` (an ended session of the same issue, of this agent or another; its branch is then the default).

**A runner must** hand `session.instructions` to its agent, and check out `session.from_branch` when there is one. The
claim's `follows` has the summary, the branch and the pull request of the session before: push to that branch rather
than open a second pull request. `get_session` over [MCP](MCP) gives the same. A runner that ignores them starts over.

## See what needs you

**Needs you**, above the inbox (`G` then `N`), holds what waits for you now. The inbox says what happened; here, an item
leaves for everyone once someone deals with it.

| Kind | When | Leaves when |
|---|---|---|
| `answer` | An agent asks, and you launched it, were invited to answer, or are an admin and it has no owner | It is answered, or the run ends |
| `review` | A merge request of your run or of an issue assigned to you is open, and no one reviewed its current commit | It is reviewed, merged or closed |
| `failed` | Your run failed, and none came after it on the issue | You launch again, dismiss it, or the issue is closed |

Questions come first, then the merge requests whose CI passed, then the rest, the oldest first in each. A merge request
whose CI still runs is not there yet, nor one whose commit Bento does not know: send it as `head` with the issue's links.
Pick an answer right there, or move with `J` and `K` and open with `Enter`.

Over the API: `GET /api/v1/workspaces/{id}/attention`, 50 at a time, the next ones with `?after=` and the `next` of the
page. `DELETE …/attention/{session}` dismisses a run that failed.

## Review what an agent did

When a run ends with a merge request, whoever started it gets *has changes ready for your review* in their inbox. Open it
from **Needs you**, or with **Review** in the issue's Code section. One page has what was asked, each criterion with its
proof (those without one first), the CI, the size, the rounds and their cost, the diff, and the decision.

- `J` and `K` go through the diff line by line, `Shift` with them file by file. `C` writes a note on the line.
- On a wide window the code has the height of the page, with everything else beside it. It is colored by language, from
  the name of the file.
- After a push, the page shows **only what changed since your last review**. The diff you read then is kept until the
  merge request is merged or closed. A push while you read blocks the decision until you load the new diff: your notes
  follow their lines, and one whose line is gone moves to the message.
- A diff past 1 MiB or 300 files is only a list of files: read it on the forge.
- Once you decide, the next item of **Needs you** opens.

Over the API, a review is sent with `POST /api/v1/workspaces/{id}/issues/{issue}/reviews`; its `diff` is the attachment
that was read.

- **It is of one commit**: `head`, as the issue's links give it. If the merge request has moved on, the answer is a 409. A
  push after an approval makes it `outdated`, and it no longer counts.
- **Only people review.** No API key does, an agent's or a person's. They can read reviews. An application does it only
  if you ticked *Approve and merge code in your name* [when you connected it](MCP#review-from-an-assistant), and the
  review says which one it was.
- **Whoever launched the agent may approve its work.** To ask for someone else's eyes, use the branch protection of your
  forge.
- **`changes_requested` sends the work back**: the issue goes to its team's first started state but the one of reviews, and the agent goes on from
  its branch, told the text and every note with its file and line. If it cannot, the review is kept and
  `not_sent_back` says why: `not_granted` (you may not start this agent), `busy` (it already runs on this issue),
  `gone` or `over_budget`.
- **A review is never edited or deleted.** The last one of the same commit counts.
- **Approving does not merge.** Where [`bento-git` may merge](Forges#merge-from-bento), **Approve and merge** does both,
  and an approved merge request has a **Merge** button on its issue.

A merge request a person made is reviewed the same way, with no agent to send back. Bento must know the commit of the
merge request: `bento-git` writes it ([Forges](Forges)).

## Criteria

Under **Done when**, an issue says what must be true for it to be done: up to 20 lines, each one checkable. Agents read
them with the issue (`GET …/issues/{issue}/criteria`, or `get_issue` and `get_session` over [MCP](MCP)). An agent may
give some to an issue it creates, but only people change them afterwards: it would edit what it is judged by. A task
list in the description turns into criteria with one press, and a recurring task gives its own to each issue it makes.

## Evidence

Before it finishes, a session says for each criterion whether it holds, and what shows it. The criteria come with the
claim (`criteria`), and it sends `PUT …/agent-sessions/{session}/evidence?claim=…` (`prove` in `runAgent`, or over MCP):

```json
{ "evidence": [{
  "criterion": "0198c5a2-…", "result": "met", "kind": "test",
  "text": "cargo test saves\ntest result: ok. 3 passed; 0 failed", "head": "2f9c979d6b0e4c1a8f3752be90d1c64a7e85f013"
}] }
```

- `result` is `met`, `not_met` or `not_checked`; `kind` is `test`, `capture`, `page`, `output` or `note`.
- `text` says what was done and seen, 4 KiB at most. `attachment` (a file uploaded to the issue first) and `url` (a
  page, a CI run) are optional. A capture is read by whoever sees the issue.
- `head` is the commit it was checked on, best in full: [rules](#merge-without-a-person) take nothing shorter. Without it,
  Bento cannot tell when a push leaves the proof behind.
- Sent again for a criterion, it replaces what the session said of it; the others stay.

It shows on the session's card under **Says the agent**: it is the agent's word, and Bento checks nothing. A proof is
marked **Outdated** once the session's merge request is at another commit (which [bento-git](Forges) tells), and
**Proved for an earlier wording** once the criterion was reworded. A session may succeed without any: its criteria then
show **No proof**, so runners that know nothing of evidence work as before.

What to add to the prompt of an agent whose runner sends its evidence:

```text
The issue lists criteria under "Done when". When your work is committed, check each one on that commit, and report for
each its id, a result (met, not_met or not_checked), the command you ran with its last lines, and the commit
(git rev-parse HEAD). A person reads it as your word and checks it. If you could not check one, say not_checked and why:
never guess. If one is not met, say so. After another commit, check again.
```

## Decisions

When it finishes, a session may say what it decided that would surprise who reads the code later: up to 10 `decisions` in
the body of `POST …/finish` (what `handle` returns in `runAgent`, or `finish` over MCP), 1 KiB each.

```json
{ "status": "succeeded", "decisions": [{
  "what": "Retry only on 503", "why": "A 500 of this API is not safe to repeat", "instead_of": "Retry on every 5xx"
}] }
```

A question a person answered becomes a decision by itself, with who answered. They show on the session's card and on the
review page, and they are kept when the steps are purged ([retention](Configuration)).

What to add to the prompt of an agent whose runner sends them:

```text
When you finish, list the choices that would surprise someone who reads this code in a year: what you chose, why, and what
they would have expected instead. Not a journal of what you did. If nothing would surprise them, list nothing.
Before you remove or simplify code that looks odd, ask why with the commit of its line, from git blame.
```

### Why is this code here

`GET /api/v1/workspaces/{id}/why?commit=<id>` goes from a commit to its reasons: the merge request that brought it, the
issue and its criteria, the sessions with their decisions, and the review that approved it. Up to 20 whole ids at once,
with commas between them, give one answer per merge request. A commit that is in none of them is not known, or leads to an
issue you do not see: Bento does not say which. The commits come from [bento-git](Forges), whether merged, squashed or
rebased.

From a line of code, [`bt why src/client.rs:118`](Terminal#why-is-this-line-here) does it for you, and the
[MCP](MCP) tool `why` for an agent, which runs `git blame` itself.

## Budgets

An admin limits what agents may spend, for a team in its settings and for the whole workspace on its **AI** page. The
limits of the workspace hold for every team, beside the team's own.

- **Per session**: past it, Bento cancels the session, and its issue says why. The runner learns it from the answer to its
  next call.
- **Per month**, in UTC: past it, no session opens or starts, and the refusal says why. The sessions that run go on. An
  admin can raise it, and all admins are told once at 80%.
- **Sessions at once**: the others stay pending.
- **Only agents that say their cost**: refuses an agent whose last session that succeeded reported none. Once its runner
  is fixed, turn this off for one run. A session whose steps show that no model ran, such as a maintenance with nothing
  to do, does not count.

The cost is what the runner reports in `usage`, so this stops accidents, not a runner that lies. When the month is spent, a
recurring task still makes its issue, without a session: launch the agent once there is budget again.

`GET` and `PUT /api/v1/workspaces/{id}/budget` and `…/teams/{team}/budget` do the same. Only an admin who is signed in sets
them, never an API key.

## Get help from a model, without a runner

On its **AI** page, an admin may have Bento call a model directly. A team may choose otherwise in its settings. It then
sorts new issues, and drafts what a member asks for:

- a better title and description while creating an issue, a clearer block of a description or a doc, a clearer comment;
- what to tell an agent in its next round, from the criteria, the last run and the reviews;
- the summary of a long discussion, or of the charts of a team;
- sub-issues: untick those you do not want;
- a progress update of a project or a cycle, to turn into a doc;
- where to start a review. It never says whether to approve.

A draft changes nothing until you take it, and Bento keeps none. The model reads what the draft is about, such as the
comments or the code of the merge request, so that leaves your instance. Each person may ask for 60 an hour. Budgets do
not count them: look at what they cost at the provider.

`POST /api/v1/workspaces/{id}/ai/drafts` does the same, for people who are signed in only: an agent has a model of its own.

## Merge without a person

Under **Settings → Merge rules**, admins say what needs no eyes. A rule approves and merges a merge request when **all** of
it holds:

- it goes to the default branch, one of its agents did the work, and the issue has all its labels;
- every file is under its paths (`docs/**`, `**/*.md`), and the lines changed are not too many;
- the CI succeeded: none is not a yes;
- the issue has criteria, and the run [proved](#evidence) each of them at this commit, its id in full;
- a person signed in put the labels there and wrote the criteria: not an agent, nor an assistant or a key in their name;
- no file is under a path that **always needs a person**. That list wins over every rule. At first it has the CI
  workflows, the migrations and the authentication: add yours. Lock files are in it too, unless the rule is about them.

At the least doubt, a person decides: a cut diff, a binary file, a symbolic link, a merge request that names two issues,
or someone who asked for changes before.

**To start**: choose the agent whose key [`bento-git`](Forges) uses. It must be one of its own, that no rule names: the rules
believe what it says of the CI and of the diffs, and nobody else. Give it a new key when you choose it: whoever made it may
have kept the first one. `bento-git` needs `merge = true` on the repository.

**Dry run first.** Beside each review, a new rule only says what it would have done. Once people decided on 20 commits it
would have approved, the settings show how often they agreed, and an admin may turn it on. Changed, it starts again.
Turned off, it stops at once, and **Stop all the rules** stops them all. A merge that `bento-git` is sending to the forge at
that very moment still goes through.

What it approves is signed *The rule "Docs", written by Alice*, never by a person who did not look. If the forge refuses the
merge, whoever wrote the rule is told.

Before you turn one on, protect your main branch on the forge and **name the checks that must pass**. A CI that starts its
checks one after the other can look green too early, and whoever may push can often make a check succeed. Rules hold for
every repository `bento-git` may merge in. A recurring task made before this version, or changed by anything but a person
signed in, brings labels and criteria that do not count: make it again.

`…/api/v1/workspaces/{id}/merge-rules` does the same, for an admin who is signed in, never with an API key.

## Which agent does what well

A team's **Insights** page shows what became of the work of its agents over the last 90 days, by agent and by label:
issues merged, approvals at the first review, cost per merged issue with the failures in it, time to the first review,
time spent waiting for a person, and merge requests that were reverted.

- Under 10 finished issues it shows counts and no percentage.
- The cost is what the runner says. Sessions without one are counted apart, and their issues are left out of it.
- An agent whose `usage` carries a `model`, such as `{"cost_micros": 5200, "model": "claude-opus-5-6"}`, gets one line by
  model.
- Reverts are seen by `bento-git`, when the merged revert says what it reverts, as the forges and `git revert` write it.
- It is no ranking: agents do not get the same issues. It says nothing about who reviewed.

`GET /api/v1/workspaces/{id}/teams/{team}/insights/agents?days=30` gives the same figures, for 1 to 366 days.

## Ways to run one

- [caffeine](Caffeine): each session becomes a run of a pipeline, without anyone in front of it.
- [hooked](Hooked): a person starts each session and drives it.
- [In the browser](Browser): the same in a tab, without a machine to register.
- [Over MCP](MCP#an-agent-that-reports-over-mcp): the coding agent reports by itself.
- [Recurring maintenance](Recurring-Maintenance): a schedule opens the issues.
- [Vitrine](Vitrine): the pages an agent publishes, on its issues.
