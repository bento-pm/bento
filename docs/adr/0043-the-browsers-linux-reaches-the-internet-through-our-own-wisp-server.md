# ADR-0043: The browser's Linux reaches the internet through our own Wisp server

- Date: 2026-12-29
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0020, ADR-0023, ADR-0032, ADR-0034, ADR-0041

## Context

A session in the browser (#283) runs a Linux in a tab, and a browser opens no TCP connection. unkernel sends them over one
WebSocket, with the Wisp protocol, to a server that opens them for it. Such a server is a relay: whoever gets in goes out
from its address, and maybe into the network around it.

## Decision

`bento-shell` has its own server for Wisp v1, at `/shell/wisp/<workspace>/<session>`, TCP only.

- **Who**: a token that Bento lets see that session, while it is not over and is one for a `browser`. Bento is asked when
  the connection opens, then each minute; it closes when Bento says no, or says nothing five times in a row.
- **How the token comes**: unkernel opens the WebSocket itself, and in a browser it sets no header and no protocol. The page
  first posts its token, as `Authorization`, to the same address, and gets it back as a cookie: `HttpOnly`,
  `SameSite=Strict`, for that path only, an hour. The connection must also come from Bento's origin. The page posts again
  when it renews its token, and an open connection takes the new one up.
- **Where to**: public addresses, checked on what the name resolves to, and that same address is the one connected to. Not
  Bento's own addresses: the guest acts on Bento through its page. Whoever runs the server may open ranges
  (`private_networks`), as for webhooks (ADR-0020).
- **How much**: 64 connections per session, 8 packets of 64 KB held for one that does not take them, 10 minutes without a
  byte. A browser that sends more than it was told to is cut off.
- **What is kept**: bytes, in the metrics: a total, and by session while it is connected, so that series do not pile up
  (ADR-0023). Names of hosts are logged at the debug level only.

## Alternatives considered

- **wisp-js or another server**: there are some, but each needs the token, the check with Bento and the addresses added
  around it, and brings Node or a second binary. The protocol is four frames.
- **The token in the address**: nothing to set up, but proxies write addresses in their logs.
- **The token as a WebSocket protocol**, as #283 planned: unkernel gives no way to say one.
- **A ticket of our own in the cookie**: the token would not be on the person's disk, but a restart would forget the
  tickets, and two replicas would not share them.

## Consequences

- A forge on the same address as Bento, behind one proxy, is refused with it: its address goes in `private_networks`.
- A renewed token reaches an open connection only on the replica that got it: the chart runs one.
- Any member who sees a browser session can use its network, with an application that may read. They could as well start
  one of their own.
- No UDP: names are resolved by the server, but QUIC and the like fail, and programs fall back to TCP.
- Data goes through the server that runs Bento: a session that downloads a lot uses its bandwidth.
