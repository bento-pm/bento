# ADR-0008: An account is found by who the provider says it is, not by its email

- Date: 2026-12-21
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0002, ADR-0004

## Context

People sign in with an account they have elsewhere, over OpenID Connect. An email looks like the natural key, but it is
not proof: some providers let anyone type one, and a company gives the address of someone who left to someone else.
Taking an account over that way would open everything it can see.

## Decision

`linked_identities` ties an account to an issuer and the `sub` it gave. At a first sign-in, and only then, the email
may find the account or name a new one: when the provider says it is verified, and an instance admin turned that on for
this provider. One account has one identity per issuer, so an address given to someone else opens nothing.

The account found must be proven too. An invitation's link is also given to who invites, so its account may have been made
by someone else than the owner of the email. `users.email_confirmed` says whether a link sent to the email, or a
provider, showed it. Linking an account that is not confirmed removes its password, and closes its sessions, API keys
and applications, in the same transaction. They are told before, and may cancel: nothing changes until they agree.

A provider's word is not enough for the account of an instance admin, which opens everything: linking it asks its Bento
password, and takes nothing away. What waits for an answer is in `pending_links` for ten minutes, once a provider vouched
for someone. Its token is in a cookie and not in the address: an admin could otherwise be sent the link of someone else's
sign-in, and give that person their account with their own password.

The code flow with PKCE is done by the `openidconnect` crate behind the `OpenIdClient` port, in `bento-oidc`. State,
nonce and PKCE verifier wait in an HttpOnly cookie of the browser that started, for ten minutes.

The desktop app signs in through the system's browser, where people see the address they type their password at, and
are often signed in already (RFC 8252). It listens on `127.0.0.1` for that time only, and starts with its port and the
hash of a secret. The provider still answers to Bento, which sends the browser to that port with a code. The app trades
the code and its secret for the session. The code works once, for a minute, and opens nothing without the secret: it may
stay in the browser's history. `sign_in_codes` only gets a row once a provider vouched for someone.

## Alternatives considered

- **Matching by email each time.** No table to keep, and the takeover above.
- **Checking the tokens ourselves.** One dependency less, but a mistake there is a way in for anyone.
- **Keeping the attempts in Postgres.** Any visitor could then fill a table; the cookie is as safe, as it only ever
  binds the browser to itself.
- **A web view in the app.** It could read the password, which is why several providers refuse them.
- **A `bento://` link.** Any app can claim the scheme, and it needs an installed package.

## Consequences

Someone invited, who had a password and links a provider, signs in with the provider from then on and makes their API keys
again. So does, once, an account made before `email_confirmed` was kept: nothing tells how its email was shown.
A provider that does not say an email is verified only signs in accounts already linked to it: Entra ID, by default.
When a provider turns passwords off, instance admins keep theirs, so a provider that breaks locks nobody out for good.
A provider sees one redirect URI, the same for the browser and the desktop app.
`openidconnect` brings the `rsa` crate, which RUSTSEC-2023-0071 is about: it concerns private keys, and Bento only
checks signatures with public ones.
