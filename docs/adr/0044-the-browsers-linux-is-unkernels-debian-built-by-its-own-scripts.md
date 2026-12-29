# ADR-0044: The browser's Linux is unkernel's Debian, built by its own scripts

- Date: 2026-12-29
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0032, ADR-0041, ADR-0043

## Context

A session in the browser (#283) needs a disk with git, Node, ripgrep, `gh` and mise. unkernel publishes a Debian without
them: installing them took about a minute and a half at each first start. The disk is 230 MB, read by pieces while the
session runs, so a piece of another version would break it.

## Decision

`crates/bento-shell/guest/build` takes unkernel's sources at the version of the page, adds our packages to its script and
runs it. The script boots the image under emulation to install them, so any machine builds it. The result is in the
container image of `bento-shell`.

- **Pinned**: the Debian packages by the date of unkernel's lists, the rest by its SHA-256. Two builds give the same bytes.
- **Checked**: the build ends by booting the image, without a network, and running each tool as the session's user.
- **Named by its content**, under `/shell/images/<id>/`, always with the same date: unkernel stops reading a disk whose date
  changes. `/shell/image.json`, never cached, gives the page the current one.
- **mise by its shims**, not `mise activate`, which runs at each prompt on a slow CPU. The image's Node is one mise knows,
  and is in `/usr/local/bin`, before unkernel's own `node`, which downloads another.
- **No agent**: mise installs the one its settings name (#294).

## Alternatives considered

- **unkernel's published Debian, and an install at the first start**: nothing to build, but the wait, for each person.
- **A Debian of our own, with debootstrap**: its start, its layout and its header, which make it start after 5 MB, would be
  ours to write.
- **A fork of unkernel**: two edits to one script do not need one. The build stops when the lines it edits are gone.
- **Parts of 95 MB**, as #283 planned: for hosts that limit the size of a file. Ours answers ranges.

## Consequences

- The version of unkernel is in the page and in `guest/build`: they change together.
- The container image grows by 230 MB, and takes a few minutes more to build when the guest changes.
- An update of `bento-shell` that changes the image takes the old one away: a session open at that time fails on what it had
  not read yet, and has to be started again.
- Trivy does not look inside the disk. Debian's fixes come with a newer version of unkernel, or `apt` in the session.
