# ADR-0053: A template writes only what nobody typed, and what it names may be gone

- Date: 2027-01-01
- Deciders: Alice Snow
- Related: ADR-0004, ADR-0040, ADR-0046

## Context

Issues of one kind start the same way: the same headings, labels, criteria. Only recurring tasks had a template
(`IssueTemplate`), and only for themselves. People want to pick one when they write an issue, and teams want theirs to be
there already (#405). Two things can go wrong: a template wipes a text someone was writing, and a template names a label or
a person that is gone by the time it is used.

## Decision

**A template is an `IssueTemplate` with a name, and a team or none.** Without a team it is of the workspace, and may only
name shared labels. The members of a team manage its own; the admins, those of the workspace. It stays where it was made.

**The form remembers what its template wrote.** A field that still says so, or that is empty, was typed by nobody: another
template may take it. Any other field is theirs, and the form asks before it replaces one: replace, keep mine, or cancel.

**A team has one default template at most**, its own or one of the workspace. The app fills its form with it. The API does
not: an issue made by a program starts from a template only when the request names one, so that a default someone sets in
the settings never changes what a script creates.

**`template` in a new issue fills what the request leaves empty.** What the request says wins. Its criteria are not taken as
written by hand, whoever asks: a program may have written the template, and a merge rule trusts only criteria a person wrote
(ADR-0040).

**What is gone is left out when the template is read**, not when it goes. A deleted label goes with its row; an assignee who
left the team or the workspace, and the second of two labels put in one group since, stay in the table and are not given.
Who comes back is the assignee again.

## Alternatives considered

- **The names of the labels and people, as text**: they never break, but point to nothing after a renaming.
- **Cleaning the templates when someone leaves or a label changes**: every such operation, now and later, would have to
  know of templates.
- **Recurring tasks that point to a template**: a change to it would change what runs unattended. They keep their copy.
- **The default template applied by the API too**: a script that worked would create other issues from one day to the next.

## Consequences

- A template of the workspace may name someone who is not in the team of the issue: that issue starts without an assignee.
- An issue keeps no link to its template: changing or deleting one changes no issue.
- The app reads the templates each time the form opens: a change someone else makes shows the next time, not live.
- The form of a new issue shows labels, and the criteria a template brought.
