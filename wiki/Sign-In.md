# Sign-in

## Sign-up

Sign-up is closed by default: accounts come from invitations, providers and the first admin. With email set up, an
instance admin opens it in **Settings → Sign-in**, to anyone or to some email domains. Sign-up asks for a name, an
email and a password, and the account is made once the link sent to that email is opened, within 24 hours; the answer
never says whether the email has an account. Sign-ups are limited to 3 per email and 10 per address in an hour. A new
account joins no workspace, unless a workspace lists its domain under **Email domains** in its settings.

## OpenID Connect

An instance admin adds OpenID Connect providers (Keycloak, Authentik, Google…) in **Settings → Sign-in**. Register Bento at the provider with the redirect URI shown there, `<PUBLIC_URL>/auth/callback`: `PUBLIC_URL` must be the address people type. By default a provider only signs in accounts it already knows; linking by verified email and creating accounts are turned on there. The desktop app does the same through the system's browser.

## Passwords

A forgotten password is reset by email, or by an instance admin on the server: see [Email](Storage-and-Email#email).
