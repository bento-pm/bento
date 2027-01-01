# ADR-0059: People see and close their own sessions, and Bento keeps no address

- Date: 2027-01-01
- Deciders: Alice Snow
- Related: ADR-0004, ADR-0008, ADR-0046

## Context

A session lasts 30 days, and only the one in use could be closed (#411). Whoever lost a laptop had to reset their password
to close the one left open on it. The table held the hash of a token, a user and an expiry: nothing to show, nor to name a
session by. These are the sessions people sign in with, not those of agents.

## Decision

**A session gets an id of its own, which is all the API gives.** Neither the token nor its hash leaves the server, in an
answer or in the log.

**Each person sees and closes their own, and no one else's.** Every query has the user in its condition, so the id of
someone else's session is not found. Roles do not count, not even an instance admin's. API keys and applications cannot
ask.

**No IP address.** It would help to recognize a session, but it is personal data, it would be in every backup, and behind a
proxy or a phone network it often says little.

**The device is a name from a list**, such as Firefox and Linux, read in the `User-Agent` when the session opens. The
header itself is not kept: it tells browsers apart far more than people need, and holds whatever a client sends.

**The last use is written once in five minutes at most**, by the query that reads the session. A page left open counts as a
use: its live connection asks who it is every 30 seconds.

**Closing a session tells every server**, through Postgres, in the same transaction. The message is the id of the person:
each of their live connections then reads its session again, and ends if it is gone. All that closes sessions does so:
signing out, a new password, a provider that takes an account over.

**The update closes nothing.** Sessions opened before have an id, and no device nor date.

## Alternatives considered

- **Keep the address, or a place drawn from it**: see above. A place also needs a database of addresses to keep up to date.
- **Keep the whole `User-Agent`**: a better list of names would also apply to the past, at the price of a fingerprint.
- **Wait for the next beat of the live connection**: up to 30 seconds in which a lost laptop still receives the changes.
- **Name the closed session in the message**: a connection would have to know its own id. Reading the session again is what
  it does already.

## Consequences

- Two sessions of the same browser on the same system differ by their dates only.
- A browser that lies about its name is listed under that name.
- A desktop app older than this one is an unknown device.
- During a rolling update, a server not updated yet closes its live connections at their next beat, as before.
