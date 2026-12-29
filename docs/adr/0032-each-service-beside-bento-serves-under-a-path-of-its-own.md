# ADR-0032: Each service beside Bento serves under a path of its own

- Date: 2026-12-26
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0013, ADR-0021, ADR-0026, ADR-0030

## Context

`bento-git`, `bento-slack` and `bento-discord` are services of their own (ADR-0021, ADR-0026, ADR-0030), each with its
own port. Each had picked its paths alone: three of them served `POST /bento`, `bento-discord` served
`/oauth/callback` inside the `/oauth/` that Bento's OAuth server uses (ADR-0013), and a workspace's pages start with its
URL, which any name could take. To be put behind one address with Bento, as most self-hosted instances want (one
certificate, one DNS name, one Ingress), they could not be routed apart.

## Decision

- Each service serves everything under one first path segment, its name: `/git/…`, `/slack/…`, `/discord/…`. A reverse
  proxy sends that prefix to the service and the rest to Bento; the same paths work on an address of its own.
- `/health` stays at the root of each service: probes reach the pod, not the proxy.
- The paths from before (`bento-git`'s `/webhooks` and `/bento`, `bento-slack`'s `/bento`) still answer, for webhooks
  that forges, Slack and Bento were given then. `bento-discord`, unreleased, moved without them.
- Bento refuses a workspace URL that is the first segment of one of its own paths or of one of these services
  (`rules::RESERVED_URL_KEYS`), when a workspace is made or renamed. One that already has such a URL keeps it.
- The Helm chart routes `/discord` to the bot on Bento's own host, and the bot's public URL defaults to Bento's. It routes
  `/shell` to `bento-shell` in the same way.

## Alternatives

- **A host per service** (`discord.bento.example.com`): works already, but asks for a DNS name and a certificate per
  service, which is what was to be avoided.
- **A prefix set in each service's configuration**: one more setting to get wrong, for a choice nobody needs to make.
- **The proxy rewrites the paths**: each proxy says it differently, and the services' own links (the OAuth redirect URI)
  would not know their outside path.

## Consequences

- A new service beside Bento takes a name that Bento adds to the reserved URLs.
- On a shared address the browser sends Bento's session cookie to the services too: they never read it, and the docs
  ask the proxy to drop it.
- Each service's manifest is under its path, and its URL is its OAuth client id (ADR-0031): members linked at an older
  address of `bento-discord` link again.
