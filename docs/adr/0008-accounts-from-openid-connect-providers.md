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

The code flow with PKCE is done by the `openidconnect` crate behind the `OpenIdClient` port, in `bento-oidc`. State,
nonce and PKCE verifier wait in an HttpOnly cookie of the browser that started, for ten minutes.

## Alternatives considered

- **Matching by email each time.** No table to keep, and the takeover above.
- **Checking the tokens ourselves.** One dependency less, but a mistake there is a way in for anyone.
- **Keeping the attempts in Postgres.** Any visitor could then fill a table; the cookie is as safe, as it only ever
  binds the browser to itself.

## Consequences

A provider that does not say an email is verified only signs in accounts already linked to it: Entra ID, by default.
When a provider turns passwords off, instance admins keep theirs, so a provider that breaks locks nobody out for good.
The desktop client has no way back from a browser yet, so it still needs a password.
`openidconnect` brings the `rsa` crate, which RUSTSEC-2023-0071 is about: it concerns private keys, and Bento only
checks signatures with public ones.
