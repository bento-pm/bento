# ADR-0055: Notifications outside the app come from its live connection, and phones would be reached with Web Push

- Date: 2027-01-01
- Deciders: Alice Snow
- Status: decided for computers and browsers; **proposed** for phones, where nothing is built
- Replaces: —
- Related: ADR-0007, ADR-0019, ADR-0020, ADR-0027

## Context

What needs someone reaches them in the app, by email and in the channels of a team, and nothing outside the app says so
(#407). While Bento runs, it already hears each change of its person's inbox on the live connection (ADR-0007).

A phone stops an app that is not on screen, and its connection with it. Only the maker of the system may wake it: Apple
through APNs, Google through FCM. Both take a key that belongs to whoever signs and publishes the app. A server that
someone hosts themself has none, and the key of the project cannot be given to every server: whoever holds it can write
to all the phones that have the app.

## Decision: computers and browsers

**The app tells what its inbox gains, while it runs.** It reads its inbox again when the live connection says it moved,
and compares. The server needs nothing new, and its rights hold: what someone may not see is not in their inbox. What was
there when the app opened is not told, nor is what the device kept for reading offline. More than five at once are told
as one.

**What is read anywhere goes everywhere.** The same reading takes back the notifications of what was read on another
device, and sets the count on the icon.

**Each device has its own choice**, kept on the device and not on the server. On by default in the app for computers. Off
in a browser, which asks its permission only once the person turns it on.

**`rune-notify` does it**, from the repository of the interface's own library: it speaks to each system, and to the
Notification API of browsers, and brings no other dependency.

**Phones are left out** until the part below is decided: the line is not in their settings.

## Proposed: phones, with the app closed

**The server speaks one protocol, Web Push, and encrypts for the device.** Web Push is a standard (RFC 8030): the device
gives an address at its push service, and a public key. The server posts a message to it, encrypted for that device alone
(RFC 8291), and signs with a pair of keys it makes itself (RFC 8292). Nobody opens an account or asks the project for
anything. It reaches:

| Where | How | What it takes |
|---|---|---|
| Android, in the app | UnifiedPush, which takes the same messages | A distributor on the phone, such as ntfy, whose server can be one's own |
| Android, in a browser | The push service of the browser | A service worker, and HTTPS |
| iPhone and iPad, from 16.4 | Bento added to the Home Screen from Safari | A manifest, a service worker, and HTTPS |
| iPhone and iPad, in an app from the store | **Not reached**: it takes APNs | The relay below, later |

**An app in Apple's store would need a small relay, run by the project.** It would hold the key of the app, take the same
encrypted messages and hand them to APNs, which the app would decrypt on the phone. It is a service to run and to answer
for, and it has no use before there is a signed app: that is decided then. A server whose people do not use that app
never calls it.

**What leaves the server.** To the push service: the address of the device, the time, the size, and a message it cannot
read. In the message: by default, only that something is new and where to read it. The title of an issue and the words of
a comment go in only if the person chooses it, for they show on a locked screen.

**An address comes from a device, so the server does not trust it**: it goes through the same check as the address of a
webhook (ADR-0020), and a refused or expired one is forgotten. A list of allowed push services is left to the
configuration.

## Alternatives considered

- **A relay of the project for every phone**, holding the keys of APNs and FCM: the least to set up for who hosts a
  server, and every notification of every server would pass through the project, which would have to keep it running.
  Kept only for what nothing else reaches.
- **Keys given by each server**: nothing of the project in between, but the keys go with the signature of the app. Each
  team would build, sign and publish its own, with an account at Apple and at Google.
- **UnifiedPush alone**: nothing on an iPhone.
- **The app keeps its own connection**: iOS does not allow it. Android does with a notification always on screen, and
  the battery pays.
- **Email alone**: it is there (ADR-0027), and remains for who wants nothing else.
- **A notification sent by the server to the computers too**: a second path beside the live connection, for an app that
  hears it already.

## Consequences

- Nothing is told once the app is closed, on any device. Only the workspace on screen is told.
- On macOS, notifications take the packaged app. On Linux, a notification service, which a bare window manager may not
  have, and the count shows only on the docks that read it. In a browser, the count shows only if Bento is installed
  from it. On Android, browsers refuse notifications that do not come from a service worker.
- Two devices that run at once both tell. Two tabs of a browser show one.
- If the proposal is accepted: a table of the devices of each person, a job beside the one of the emails, a service
  worker, and UnifiedPush in the Android app.
