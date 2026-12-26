# ADR-0027: Notification emails follow the inbox rows, taken once by a job

- Date: 2026-12-26
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0007, ADR-0020

## Context

The inbox only helps those who open Bento (#244). Each person chooses to get an email for each notification, an
hourly or daily digest, or none. A request must not wait on an SMTP server, several servers may run, and an email
about something already read in the app is noise.

## Decision

ADR-0007 stays: the operation writes the notification. Every server runs a job each minute that takes, with
`FOR UPDATE SKIP LOCKED` on the recipients, the notifications neither read nor mailed, older than two minutes and
younger than two days, of the people whose choice makes an email due (`users.notifications_mailed_at` an hour or a
day ago for a digest). It stamps them `mailed_at` in the same transaction, then sends. What the SMTP server refuses is
put back, digest timer included, and the pass stops until the next minute. Rows written before the upgrade count as
mailed.

Each email carries `List-Unsubscribe` and `List-Unsubscribe-Post` (RFC 8058) to `/api/v1/unsubscribe/{token}`, a form
POST that sets the choice to `none`. The token is random per account and kept in clear, since every email carries it
and it can only stop emails. The default is the hourly digest.

## Alternatives considered

- **Send from the request.** Simple, but a slow SMTP server slows every comment, and a rollback could still mail.
- **A lease, like webhooks (ADR-0020).** Retries without stamping first, but an email is not worth eight tries: one
  missed pass is a minute late.
- **A token sealed with `server.instance_key`.** Nothing to store, but the key is optional and emails must not be.

## Consequences

An email can be lost if a server dies between the stamp and the send; it is never sent twice. Someone who turns
emails back on only gets what came in the last two days.
