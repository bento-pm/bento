# ADR-0031: A linked Discord account acts as its Bento member through an OAuth grant of their own

- Date: 2026-12-26
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0009, ADR-0013, ADR-0016, ADR-0030

## Context

`bento-discord` acts in Bento as one agent (ADR-0030): what it files is the agent's, and anyone in the channel reads
and writes with the agent's rights. #267 asks that a member who links their Discord account acts as themselves, with
Bento's rights, without the bot holding a key per person that someone made and pasted.

## Decision

`bento-discord` is an OAuth client of Bento's own authorization server (ADR-0013). With `public_url` set, it registers
once (RFC 7591) with `<public_url>/discord/oauth/callback` as its redirect URI, and keeps its client id.

- `/bento link` answers whoever asked, only them, with a link to `/oauth/authorize`: PKCE S256, and a `state` bound to
  their Discord id, which works once and for ten minutes. The member signs in and allows it on Bento's consent page.
- The callback trades the code for tokens, checks they are for the bot's workspace, and keeps them by Discord id, in a
  file readable by its user only.
- `new`, `issue`, `search` and the team choices then call Bento with that member's access token. It is refreshed a
  minute before its end, one refresh at a time, as a refresh token used twice revokes its grant.
- A refused refresh (grant revoked in Settings → Connected apps, member removed, a month unused) forgets the link and
  tells them. `/bento unlink` forgets it too.
- Not linked: done as the agent, or refused when `require_link` is set. Channel settings and events stay the agent's.

## Alternatives considered

- **Grants of ADR-0016**: they say who may start an agent, not who an agent acts for; the agent would still write as
  itself, with its own rights.
- **The agent acting "on behalf of" a member it names**: Bento would have to trust the bot to say who is who, a new
  header and check in the server, for one client.
- **An API key per member, pasted in a modal**: works today, but a key lives for months, shows in Discord's client
  while pasted, and is not revoked when its member leaves.

## Consequences

- Nothing new in the server: tokens act as a key would (ADR-0013), so Bento's rights apply as they are.
- A grant revoked in Bento is noticed at the next refresh, within the hour: until then its access token still works.
- `/bento unlink` forgets the tokens; the grant stays listed in Connected apps until revoked there or unused for a
  month, as a token cannot revoke itself yet.
- Whoever follows a `/bento link` link links their Bento account to the Discord user who asked for it: the link is shown
  only to them, and the page says which account was linked.
- The links file holds refresh tokens: it is on a volume, and backed up as a secret.
