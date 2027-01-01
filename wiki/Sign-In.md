# Sign-in

## Sign-up

Sign-up is closed by default: accounts come from invitations, providers and the first admin. With email set up, an
instance admin opens it in **Settings → Sign-in**, to anyone or to some email domains. Sign-up asks for a name and an
email. The link sent to that email, good for 24 hours, asks for a password and makes the account; the answer
never says whether the email has an account. Sign-ups are limited to 3 per email and 10 per address in an hour. A new
account joins no workspace, unless a workspace lists its domain under **Email domains** in its settings.

## OpenID Connect

An instance admin adds OpenID Connect providers (Keycloak, Authentik, Google…) in **Settings → Sign-in**. Register Bento at the provider with the redirect URI shown there, `<PUBLIC_URL>/auth/callback`: `PUBLIC_URL` must be the address people type. By default a provider only signs in accounts it already knows; linking by verified email and creating accounts are turned on there. Linking an account whose email was never confirmed (one made from an invitation, or before Bento kept track of it) removes its password and closes its sessions, API keys and connected apps: whoever made it may not be the owner of the email. They are warned first, and may cancel. The account of an instance admin is only linked with its Bento password, and loses nothing. The desktop app does the same through the system's browser.

## Roles from the groups of a provider

`bento.toml` ties the groups of a provider to workspaces, with a role, and says which groups administer the instance:

```toml
[[provider]]
issuer = "https://id.example.com/realms/acme"  # as typed in Settings → Sign-in
groups_claim = "groups"                        # or "realm_access.roles" for the realm roles of Keycloak
admin_groups = ["bento-admins"]

[[provider.roles]]
group = "dev"
workspace = "umami"                            # the key of the workspace in its URL
role = "member"                                # admin, member or guest
```

- **It is read at each sign-in with this provider**, from the ID token. Leaving a group counts at the next sign-in: a session
  already open keeps what it had, for up to 30 days. Take someone out in **Settings → Members** when it cannot wait, and out
  of the group too, or they come back.
- **The highest role counts** when several groups give one in the same workspace.
- **What was given by hand stays.** A group raises it, never lowers it, and it comes back when the group goes. Owners, and
  instance admins made by hand, are never changed.
- **What only came from a group goes with it**, and with its lines in the file: the membership is closed, with its API keys.
- **Make the workspace first**, or name it in the [file](Configuration#workspaces). Anyone may take a free key, and the groups
  then join theirs. Until it exists, the log says so.
- **It makes no account.** Turn on **Create accounts** for the provider, or invite people.
- The names of groups are compared to the letter. A token without the claim is in no group.
- Whoever manages these groups at the provider decides who administers Bento.

With Docker, mount the file: `volumes: ["./bento.toml:/bento/bento.toml:ro"]`. With the Helm chart, put it in `config`. The
server reads it when it starts.

## Open sessions

**Settings → Open sessions** lists where your account is signed in: the browser or Bento's app, the system, when it was
signed in, and when it was last used, to within five minutes. Sign out of one, or of all the others: it stops working at
once, and a page left open there goes back to the login screen.

- A session ends by itself after 30 days.
- Everyone sees their own only, instance admins included.
- Bento does not keep the IP address, and knows the device only by what the browser says of itself.
- Sessions opened before this list existed are in it, as an *Unknown device*.
- [API keys and connected apps](MCP) are not sessions: revoke them in their own settings.

## Password and email

Change them in **Settings → Profile**, under **Logging in**, with your current password.

- **A new password** signs out your other sessions.
- **A new email** counts once you open the link sent to it, where you are signed in, within an hour. The old one is told.
  The server must [send email](Storage-and-Email#email).
- If you sign in only with a provider, there is no password here, and your email cannot be changed.

A forgotten password is reset by email, or by an instance admin on the server: see [Email](Storage-and-Email#email).

## Two-factor authentication

Turn it on in **Settings → Profile**: scan the QR code with an authenticator app, type the code it shows, and keep the ten
recovery codes. From then on, a code is asked after your password, also when you reset it. A recovery code works in place of
one, once.

- The server needs [`server.instance_key`](Configuration), which seals the secrets. Keep it with your
  [backups](Backup): without it, only the recovery codes work.
- Signing in with a provider asks no code here: turn it on at the provider.
- [API keys and connected apps](MCP) ask none either.
- For someone who lost both their phone and their recovery codes, turn it off on the server:

```bash
docker compose exec app ./bento remove-two-factor ann@example.com
```
