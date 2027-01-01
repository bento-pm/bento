# ADR-0060: People change how they sign in themselves, and a code can be asked after the password

- Date: 2027-01-01
- Deciders: Alice Snow
- Related: ADR-0008, ADR-0020, ADR-0059

## Context

A password was changed only through "Forgot password?", which needs the server to send email, or by an admin on the server.
An email was never changed. A password alone opened an account, its workspaces and its agents.

## Decision

**All three are on the profile, and ask the password again.** A session left open is not enough to take an account. Wrong
passwords there count with those of the login, in the same limits. They answer 422, as a 401 means the session is over.

**The second factor is a code of an authenticator app** (TOTP, RFC 6238), with ten recovery codes. It is optional, and on
only once a first code was typed, so a setup given up locks nobody out. Each code works once, recovery codes too.

**The secret is sealed with `server.instance_key`**, as the secrets of webhooks are: the server needs it in clear to check a
code. Without the key, it cannot be turned on. Recovery codes are kept as hashes, and work even if the key is lost.

**The code is asked wherever the password signs in**: the login, an invitation, linking a provider, and a link to reset the
password, which whoever reads the mailbox has. The server answers 428 to a right password without its code. It says so
only once the password is right, and that is not counted as a wrong try.

**A provider keeps its own second factor.** Signing in with OpenID Connect asks no code here.

**A new email is confirmed from its own mailbox, by the account that asked.** The link needs the session of the account:
opened by someone else, it changes nothing. The old email is told. The answer does not say whether the new one
already has an account; its owner gets an email instead.

**A new password closes the other sessions**, and voids the links that wait.

## Alternatives considered

- **Passkeys**: stronger, as they cannot be phished. They need HTTPS and a domain that does not change, which many
  self-hosted servers lack, and support in the desktop and phone apps. They can come beside the codes.
- **A code by email or SMS**: the mailbox already resets the password, and SMS needs a provider.
- **The secret in clear when there is no key**: a copy of the database would then hold the second factor of everyone.
- **Enforcing it for a workspace**: not asked for yet.

## Consequences

- Losing `server.instance_key`, or changing it, leaves only the recovery codes. `bento remove-two-factor <email>` turns
  it off from the server, also for who lost both phone and codes.
- New recovery codes are had by turning it off, then on.
- An app older than this one shows the message of the server, but has no field for the code.
- Without email, a new address cannot be confirmed, so it cannot be changed.
