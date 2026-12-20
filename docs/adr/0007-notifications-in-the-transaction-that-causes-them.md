# ADR-0007: A notification is written in the transaction of what causes it

- Date: 2026-12-20
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0004

## Context

People must hear of what concerns them: an issue assigned to them, a comment or a change of state on an issue they
follow. More kinds will come (mentions, due dates, projects), from every part of the app, and later by email and on
the desktop. Each one must reach only who may see its issue, and never the person who did it.

## Decision

The operation that causes a notification writes it, in its own transaction (ADR-0004), with one call:

```rust
inbox::notify(tx, workspace, actor, &[member, ...], &NewNotification::about_issue(Kind::Assigned, issue)).await?;
inbox::notify_subscribers(tx, workspace, actor, &what, &already_told).await?;
```

`notify` leaves out the actor, duplicates, inactive or non-user members and whoever may not see the issue, writes one
row per recipient in `notifications`, and a `change_log` line naming the recipient. The live feed sends that line to
its recipient alone, as "your inbox changed". A new kind is a variant of `Kind` and a word in the client.

Who follows an issue is in `issue_subscribers`: its creator, its assignee and who commented are added as they act;
anyone may follow or stop.

## Alternatives considered

- **A job reading `events` afterwards.** Decoupled, but a second process, and the inbox would lag or miss a crash.
- **Notifications computed on read from `events`.** No table to keep, but read and archived states need one anyway.

## Consequences

Notifications are never lost nor sent for an operation that rolled back. Email and desktop delivery will read the
`notifications` table, not be called from the operations.
