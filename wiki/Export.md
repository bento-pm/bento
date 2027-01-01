# Export

An admin downloads the whole workspace from **Settings → Workspace → Export**: one `.tar.gz` with a JSON file per kind
of thing, the docs as Markdown and the attached files. The server makes it in the background, one at a time per
workspace, into the file storage; it is deleted 7 days later.

The API does the same with `POST /api/v1/workspaces/{id}/exports`.

## Format 1

The archive has one folder, `bento-export-<date>/`, which holds:

| File | What it is |
|---|---|
| `manifest.json` | `{"format": "bento-export", "version": 1, "exported_at", "workspace": {id, name, url_key, color, created_at}}`. Read `format` and `version` first. |
| `members.json` | `[{id, kind, name, email, role, joined_at, deactivated_at}]`. `kind` is `person` or `agent`; an agent has no email. |
| `teams.json` | `[{id, key, name, private, triage, default_template, created_at, states: [{id, name, category, color}], members: [member id]}]`. States are in their order. |
| `labels.json` | `[{id, name, color, team, group}]`. `team` is null for a label of the workspace; `group` is the name of its group. |
| `projects.json` | `[{id, name, summary, description, status, color, lead, start_date, target_date, initiative, creator, created_at, updated_at, started_at, completed_at, canceled_at, deleted_at, teams: [team id], repositories: [address], milestones: [{id, name, target_date}], updates: [{id, author, health, body, created_at, edited_at}]}]`. Updates are from the oldest to the latest; `health` is `on_track`, `at_risk` or `off_track`. |
| `cycles.json` | `[{id, team, number, name, starts_at, ends_at, closed_at}]` |
| `initiatives.json` | `[{id, name, description, status, owner, target_date, creator, created_at, updated_at, deleted_at}]` |
| `docs.json`, `docs/<id>.md` | `[{id, title, file, project, initiative, creator, created_at, updated_at, deleted_at}]`; `file` is the doc's Markdown. |
| `issues.json` | `[{id, identifier, team, number, title, description, state, priority, estimate, due_date, creator, assignee, parent, project, milestone, cycle, recurring_task, triage, labels: [label id], criteria: [{id, text, author}], external_ref, created_at, updated_at, started_at, completed_at, canceled_at, trashed_at}]` |
| `comments.json` | `[{id, issue, parent, author, body, created_at, edited_at}]`. Deleted comments are left out. |
| `relations.json` | `[{issue, related, kind, created_at}]` |
| `links.json` | `[{id, issue, session, kind, provider, url, title, state, head, ci_status, ci_url, attachment, commits: [commit id], commits_partial, updated_at}]`: external links. |
| `reviews.json` | `[{id, issue, url, session, head, author, verdict, text, notes: [{path, line, side, text}], created_at}]`: what people decided on merge requests. |
| `decisions.json` | `[{id, issue, session, what, why, instead_of, question, answered_by, created_at}]`: what was decided while agents worked. `answered_by` is the person who answered the agent's `question`; null when the agent decided. |
| `attachments.json`, `attachments/<id>/<name>` | `[{id, issue, comment, file_name, content_type, size, uploaded_by, created_at, file}]`. `file` is the path of its bytes, or null when the storage had lost them. |
| `views.json` | `[{id, team, owner, name, shared, filter, created_at, updated_at}]`. `filter` is as the API gives it. |
| `recurring_tasks.json` | `[{id, team, name, title, description, priority, assignee, cron, time_zone, paused, criteria: [text], created_by, created_at, projects: [project id], labels: [label id]}]` |
| `issue_templates.json` | `[{id, team, name, title, description, priority, assignee, criteria: [text], created_at, labels: [label id]}]`, without a `team` for those of the workspace |

Fields that name something else hold its id, as a string, or null. Descriptions are Markdown. Dates are RFC 3339;
days (`due_date`, `start_date`…) are `YYYY-MM-DD`. A priority is `none`, `urgent`, `high`, `medium` or `low`; a state's
category is `backlog`, `unstarted`, `started`, `completed` or `canceled`.

Everything in the workspace is in it, private teams and everyone's views included. Nothing that signs in is: no
passwords, API keys, webhook secrets or OAuth tokens. Neither are the activity, notifications or agent sessions,
whose decisions are.

A new field may be added within a version; a field removed or changed bumps `version`.

`bento-import bento <archive> --team KEY [--from-team KEY]` reads it back, one team at a time ([Import](Import#from-a-bento-export)).
