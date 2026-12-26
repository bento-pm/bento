# ADR-0023: Metrics are written by hand, off by default and behind a token

- Date: 2026-12-26
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0011, ADR-0015, ADR-0020

## Context

An admin must watch the queues the server runs: webhook deliveries, runner leases, recurring tasks (#243). Prometheus
reads a plain text format. No metrics crate is in the tree yet.

## Decision

`GET /metrics` is written by `metrics.rs`, about a hundred lines: a counter and a sum of seconds per request (a
summary without quantiles), a few atomics, and counts of rows by status read from Postgres at each scrape. Labels are
route templates, never paths, and unknown methods are counted as `other`: what a stranger sends cannot add series.

It answers 404 until `server.metrics_token` is set, then only to `Authorization: Bearer <token>`, compared in
constant time. Not in openapi.json: it is for Prometheus, not for API clients.

## Alternatives considered

- **The `prometheus` or `metrics` crates**: a registry, macros and their dependencies, for a dozen series. Worth it
  once histograms with buckets are wanted.
- **A separate port**: one more thing to expose and wire in every deployment; a token works through the same
  Ingress and from a ServiceMonitor.
- **Counting webhook deliveries and sessions in the process**: each replica would see only its own, and lose them on
  restart. The database has the truth for every replica.

## Consequences

- Durations are an average (`sum / count`), not percentiles. Buckets mean taking a crate up again.
- Request counts are per replica: add them up across replicas in queries. Row counts are the instance's: take one
  replica's, not the sum.
