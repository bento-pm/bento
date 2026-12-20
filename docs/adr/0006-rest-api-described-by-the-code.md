# ADR-0006: The API is REST, and its OpenAPI document comes from the code

- Date: 2026-12-20
- Deciders: Max Batleforc
- Replaces: —
- Related: —

## Context

Bento's own client is written in Rust and shares types with the server. Integrations are not, and need an SDK in
Rust and in TypeScript that cannot drift from the server.

## Decision

The API is REST. utoipa builds the OpenAPI document from the handlers, `openapi.json` is committed, and a test fails
when it is older than the code. SDKs are generated from that file.

## Alternatives considered

- **GraphQL, like Linear**: clients choose their fields, but each query needs its own cost limits and access checks.
- **A document written by hand**: drifts.

## Consequences

- An API change shows up in review as a diff of `openapi.json`.
- Live updates and collaborative editing go through a WebSocket, which OpenAPI does not describe.
