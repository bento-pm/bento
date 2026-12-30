# ADR-0028: A sign-up becomes an account only once its email is confirmed

- Date: 2026-12-26
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0008, ADR-0027

## Context

An instance admin may open sign-up, to anyone or to some email domains (#246). An account must only work once its
email is confirmed, sign-up must not tell who already has an account, and a stranger must not land in a workspace.

## Decision

A sign-up is a row of `sign_ups` (name, email, token hash, 24 hours), not a user. Asking again replaces it. Whoever opens
the link chooses the password, which deletes the row and makes the user in one transaction, then signs in. Until then there is no account
to sign in with, to invite, or to link a provider to.

The answer to a sign-up is the same `202` whether the email has an account or not, sent before any email. An email
with an account is told so by email instead of being sent a link. Rate limits are those of password resets (#125).

Sign-up is open only while the server sends email. The mode and domains are instance settings. A workspace lists the
email domains that join it as members; there is no other way a new account gets into a workspace.

## Alternatives considered

- **The password with the request.** One screen less, but anyone may ask with someone else's email: once its owner opened
  the link, the account would have the stranger's password.
- **A user with an `email_confirmed_at`.** One table, but every sign-in, invitation and provider link must then check
  it, and unconfirmed accounts would squat emails.
- **Refuse a sign-up whose email has an account.** Clearer to the person, but it tells anyone who has an account here.

## Consequences

An unconfirmed sign-up costs a row for a day at most; the hourly purge deletes it. Someone who signs up with an email
that later gets an account by invitation finds the link gone.
