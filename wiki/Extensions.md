# Extensions

An extension is a service that works beside Bento, or a page, with a small file that says what it is: its *manifest*. An
admin adds it to a workspace; then each member allows it for themselves, on the usual consent page, the first time they use
it.

## Add one

Under **Settings → Extensions**, enter its address and press **Look at it**. Bento reads
`<address>/.well-known/bento-extension.json` and shows, before you add anything:

- **what it asks for**: to read, to write, to run the agent sessions a person starts, to approve and merge code;
- **where it shows**: the links it adds to issues, agent sessions or projects, and the site each one opens.

What you add is what you saw. If it asks for more by then, that waits for you.

The address is public and starts with `https://`, or is a path of Bento's own address, such as
`https://bento.example.com/shell`: the server then reads it even on a private network. It must reach its own public
address for that.

## Where it shows

An extension adds links, never a screen: nothing of it runs in Bento.

- On an **issue** or a **project**: in the menu **…** at the top of its page, with the name of the extension.
- On an **agent session**: as a button on its card, on the page of the issue.

A link shows only where it applies, such as on the interactive sessions you started. It opens a new tab, or your browser
from the desktop app; on the web, an extension on Bento's own address may open in a dock at the bottom instead. Its address says which object you come from, by its id; to read more, the extension asks for your
permission.

## Those that come with Bento

[Discord](Discord), [Slack](Slack) and [the forges](Forges) are services you run beside Bento. Each has its manifest, at
`…/discord`, `…/slack` and `…/git`, once its `public_url` is set. Adding one does not set it up: its guide does. Only
Discord asks for rights, to act as the members who link their account. A fourth, at `…/shell`, runs agent sessions
[in the browser](Browser), and asks for that right.

## What an approval does

Members give an extension their own rights, one by one. **Nobody can give it more than what you approved here**, whatever
they tick. Approving gives nothing by itself.

An application that is not in the list can still ask a member for access, as an assistant does over [MCP](MCP): Bento does
not limit those.

## Afterwards

Bento reads the manifest again every day, and when you press **Refresh**.

- A new name, new links and a newer version are taken as they come.
- **New rights wait**: the line says which, and **Approve** gives them. The ones approved before go on working.
- A right it no longer asks for is gone, and needs your approval if it comes back. What members gave before that stays, until
  they revoke it or you remove the extension.
- An older version, or a manifest that Bento cannot read or take, changes nothing: the line says why. **Refresh** takes an
  older version, if that is what you want.

**Remove** stops it at once for everyone who allowed it in this workspace.

Over the API, `…/api/v1/workspaces/{id}/extensions` does the same, for an admin who is signed in, never with an API key.

## Write one

[Write an extension](Write-an-Extension) has a small one that works, and
[ADR-0041](https://github.com/bento-pm/bento/blob/main/docs/adr/0041-an-extension-runs-beside-bento-known-by-a-manifest.md)
says why they run beside Bento. One caution from it: **an extension on Bento's own address is trusted as Bento is**, since
its page can act with the session of whoever opens it. Put there only what you would run as Bento itself.
