# ADR-0058: A reminder is a notification that has not arrived yet

- Date: 2027-01-01
- Deciders: Alice Snow
- Replaces: —
- Related: ADR-0007, ADR-0027

## Context

What cannot be dealt with now stays in the inbox, or is archived and forgotten. People want to put a notification off,
and to be told of an issue on a day they choose, at an hour of their own clock. Several servers may run.

## Decision

`notifications.snoozed_until` takes a notification out of the inbox, the unread count and the emails. **A reminder is a
notification of the kind `reminder`, by no one, written with that date**: the same list, job and emails serve both.

Every server runs a job each minute (`InboxStore::wake`) that takes what is due with `FOR UPDATE SKIP LOCKED`, clears the
date, and marks it unread and not mailed, so it comes back once whatever the number of servers. `returned_at` says
when: the inbox sorts by it and the two days of ADR-0027 count from it, while `created_at` still says when it happened.

The job only takes what its person may see, by the rule of the inbox. The rest waits, out of their list too, and comes
back if they may see the issue again: one restored from the trash, say.

**The server only knows instants.** The client turns "tomorrow at 9" into one with the time zone of the device, and
shows it back the same way. An hour the clocks skip is the hour after; one they show twice, the first.

## Alternatives considered

- **A table of reminders.** A second list, job and email for the same thing.
- **The inbox reading what is past its date, with no job.** Nothing would tell the open clients, nor mark it unread.
- **A time zone in the profile.** One more setting, wrong for whoever travels, when every device knows its own.

## Consequences

It comes back up to a minute late. One already mailed is mailed again once it is back, if it stays unread. Someone who
changes time zone keeps the instant, not the hour. One may set several reminders on an issue.
