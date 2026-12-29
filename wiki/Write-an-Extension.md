# Write an extension

An extension is a service, or a page, that runs beside Bento. It adds links to issues, agent sessions and projects, and it
may ask each member to act for them. Nothing of it runs inside Bento
([ADR-0041](https://github.com/bento-pm/bento/blob/main/docs/adr/0041-an-extension-runs-beside-bento-known-by-a-manifest.md)).
[Extensions](Extensions) says how an admin adds one.

## Where it runs

| | On its own address | Under a path of Bento's address |
|---|---|---|
| Such as | `https://hello.example.com` | `https://bento.example.com/hello` |
| It needs | A server: Bento answers no call that a browser makes from another site | A page is enough. The reverse proxy sends `/hello/` to it |
| Trust | It has only what its scopes give | **As much as Bento**: its page can use the session of whoever opens it |

Someone else's code goes on an address of its own. Under Bento's, pick a path that is no workspace's URL.

## The manifest

Serve it at `<your address>/.well-known/bento-extension.json`. This one is for the page at the end:

```json
{
  "client_id": "https://bento.example.com/hello/.well-known/bento-extension.json",
  "client_name": "Hello",
  "redirect_uris": ["https://bento.example.com/hello/"],
  "scope": "read",
  "bento": {
    "version": "1.0.0",
    "api": "1",
    "actions": [
      {
        "on": "issue",
        "when": { "state": "started" },
        "label": { "en": "Say hello", "fr": "Dire bonjour" },
        "url": "https://bento.example.com/hello/?workspace={workspace.id}&issue={issue.id}"
      }
    ]
  }
}
```

- `client_id` is the exact URL of the manifest, without a redirect.
- `redirect_uris`: up to 10, `https://`, or `http://localhost` to try it. Leave it out if you ask for no scope.
- `version` is three numbers. Bento reads the manifest each day and takes a higher version, not an older one.
- `api` is `1`, the only one so far.
- 32 KB at most. Bento refuses a manifest with a scope, a filter or a value it does not know, and says why to the admin.

## Links

Up to 20 `actions`, each shown on one kind of object:

| `on` | Where | `when`, all of it must hold | Values for `url` |
|---|---|---|---|
| `issue` | Its **…** menu | `state`: `backlog`, `unstarted`, `started`, `completed`, `canceled`<br>`label`: the name of one | `{workspace.id}` `{issue.id}` `{issue.identifier}` |
| `agent_session` | A button on its card | `state`: `pending`, `running`, `waiting`, `succeeded`, `failed`, `canceled`<br>`started_by`: `me`<br>`mode`: `interactive`, `headless`<br>`runs_on`: one of its runner labels | The same, and `{session.id}` |
| `project` | Its **…** menu | `state`: `backlog`, `planned`, `started`, `paused`, `completed`, `canceled` | `{workspace.id}` `{project.id}` |

- `label` has `en`, and any other language of Bento; 64 characters at most.
- `url` is `https://`. The values come after the address of the site, never in it.
- `"open": "panel"` opens the page in a dock at the bottom of Bento, when it is on Bento's own address and Bento is in a
  browser wide enough. Elsewhere it opens a tab, as without it. The page must let Bento frame it
  (`frame-ancestors 'self'`), and Bento's consent page refuses to be framed: send people there in a tab.

A link carries no right: anyone can write the same address by hand. Check who you talk to with OAuth.

## Scopes

Ask for the least. An admin approves them for the workspace, then each member for themselves.

| `scope` | What it gives, always as the member and with their rights |
|---|---|
| `read` | Read what they see |
| `write` | Create and change, too. Ask for `read write` |
| `sessions` | Run the **interactive** agent sessions they started, and read those with their issue. Nothing else |
| `review` | Approve and merge code. The member ticks it apart |

You may get fewer than you asked for: read `scope` in the answer to your token request.

With `sessions`, you make the calls of a [runner](Agents): `claim` with the `session`, then `heartbeat`, `steps`, `PATCH`
and `finish`. What you write there is the agent's; the session says who started it.

## Sign in

Bento is an OAuth 2.1 server with PKCE, for clients without a secret. Any OAuth library works;
`/.well-known/oauth-authorization-server` has the addresses.

1. Send the browser to `/oauth/authorize` with `response_type=code`, your `client_id`, a `redirect_uri` of the manifest, a
   `state`, your `scope`, `resource=https://bento.example.com/mcp` (the same for the whole API), `code_challenge` and
   `code_challenge_method=S256`.
2. The member allows it. They come back with `code` and `state`, or with `error`. The code lasts a minute.
   They may allow several of their workspaces: the token then works in each, and `GET /api/v1/me` lists them.
3. Trade it at `/oauth/token`, as a form: `grant_type=authorization_code`, `code`, `redirect_uri`, `client_id`,
   `code_verifier`.
4. Call the [API](API) with `Authorization: Bearer <access_token>`. It lasts an hour.
5. Then `grant_type=refresh_token` with `refresh_token` and `client_id`. **Each refresh token works once**: keep the new
   one, and never refresh twice at a time, or the grant is revoked. Unused for 30 days, it ends.

A member revokes it in **Settings → Connected apps**, an admin by removing the extension: be ready for a 401.

## One that works

This page is the whole extension. Serve it as `index.html` at `/hello/` of Bento's address, with the manifest above, and
replace `bento.example.com` there.

```html
<!DOCTYPE html>
<html lang="en">
<meta charset="utf-8">
<title>Hello</title>
<h1>Hello</h1>
<p id="said" role="status">Signing in…</p>
<script type="module">
const bento = location.origin;
const page = `${bento}/hello/`;
const client_id = `${page}.well-known/bento-extension.json`;
const base64url = (bytes) =>
  btoa(String.fromCharCode(...new Uint8Array(bytes))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const random = () => base64url(crypto.getRandomValues(new Uint8Array(32)));
const say = (text) => { document.getElementById("said").textContent = text; };

async function signIn(workspace, issue) {
  const [state, verifier] = [random(), random()];
  sessionStorage.setItem(state, JSON.stringify({ verifier, workspace, issue }));
  const challenge = base64url(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier)));
  location.assign(`${bento}/oauth/authorize?` + new URLSearchParams({
    response_type: "code", client_id, redirect_uri: page, state, scope: "read", resource: `${bento}/mcp`,
    code_challenge: challenge, code_challenge_method: "S256",
  }));
}

async function hello(code, { verifier, workspace, issue }) {
  // Without the cookie: only what the token allows.
  const token = await fetch(`${bento}/oauth/token`, {
    method: "POST", credentials: "omit",
    body: new URLSearchParams({
      grant_type: "authorization_code", code, redirect_uri: page, client_id, code_verifier: verifier,
    }),
  });
  if (!token.ok) return say("Bento refused the code.");
  const { access_token } = await token.json();
  const path = `/api/v1/workspaces/${encodeURIComponent(workspace)}/issues/${encodeURIComponent(issue)}`;
  const read = await fetch(bento + path, {
    credentials: "omit", headers: { Authorization: `Bearer ${access_token}` },
  });
  if (!read.ok) return say("This issue cannot be read.");
  const { identifier, title } = await read.json();
  say(`Hello from ${identifier}: ${title}`);
}

const query = new URLSearchParams(location.search);
const kept = sessionStorage.getItem(query.get("state") ?? "");
history.replaceState(null, "", page);
if (query.has("error")) say(query.get("error_description") ?? "It was not allowed.");
else if (query.has("code") && kept) {
  sessionStorage.removeItem(query.get("state"));
  await hello(query.get("code"), JSON.parse(kept));
} else if (query.has("issue")) await signIn(query.get("workspace"), query.get("issue"));
else say("Open this page from an issue in Bento.");
</script>
</html>
```

It asks for a new grant each time it is opened. One that stays open keeps its tokens on its server, sealed, as
[bento-discord](https://github.com/bento-pm/bento/tree/main/crates/bento-discord) does.

## Before you share it

- Add it to a workspace of your own, from **Settings → Extensions**. What Bento refuses, it explains there.
- Say no on the consent page, and revoke the grant while the page is open.
- Raise `version` with each change. A new scope waits for each admin: until then, do without it.
