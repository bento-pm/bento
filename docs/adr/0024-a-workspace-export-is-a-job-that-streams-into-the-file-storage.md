# ADR-0024: A workspace export is a job that streams its archive into the file storage, in a format of its own

- Date: 2026-12-26
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0003, ADR-0021, ADR-0022

## Context

#245: an admin downloads a whole workspace, attachments included. A big workspace takes minutes and gigabytes, more
than a request can hold. The archive must be documented, versioned, and read back by `bento-import`.

## Decision

- **A job, in the server.** The epic puts import and export outside the core where they can be; an export cannot: an
  API key sees only its teams' content (ADR-0009), and no route lists a workspace whole. An admin queues one
  (`workspace_exports`, one queued or running per workspace); each server's job takes the oldest with
  `FOR UPDATE SKIP LOCKED`, and takes again one still running after 6 hours, whose server stopped.
- **Streamed, never whole.** The `.tar.gz` is written by `tar` and `flate2` on a blocking thread, its bytes sent
  through a channel to the storage's `put_stream`. Only one kind's JSON, or one attached file, is in memory at a time.
  An error anywhere is sent into the stream, so the storage keeps nothing.
- **Its own format, from SQL.** One query per file builds its JSON in Postgres, with the fields named and documented in
  `docs/export.md`, version 1. It is not the API's types: those are what one member sees, page by page, and change
  with the screens.
- **Kept 7 days**, then the hourly purge deletes the row and its file, as does deleting the workspace. Downloads go
  through the same signed links as attachments when direct downloads are on.
- Whole means whole: private teams and everyone's views are in it. Nothing that signs in is.

## Alternatives considered

- **Built in the request**: no table and no job, but a big workspace times out, and the bytes go through memory.
- **A temporary file, then an upload**: simpler code, but twice the disk, and a container may have no writable `/tmp`.
- **ZIP**: opens with a double click on more systems, but needs another dependency; `flate2` was already in the tree.
- **The API's JSON**: one format less to document, but it would tie the archive to the screens' needs.

## Consequences

- An export taking more than 6 hours is started again by another server while the first goes on; the last to finish
  wins.
- Archives are not copied when the storage is moved: one made before is lost, and a new one is asked for.
- The admin who exports sees what the private teams hold: that is what exporting a workspace means.
