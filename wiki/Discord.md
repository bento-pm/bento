# Bento in Discord

`bento-discord` is a small service next to Bento, like `bento-slack` ([ADR-0030](https://github.com/bento-pm/bento/blob/main/docs/adr/0030-discord-through-signed-interactions-from-a-service-of-its-own.md)). Bento runs the same without it.

- A team's issues in a channel: created, moved, assigned, commented, and an agent that waits for an answer. Each issue
  has buttons under its message: **Assign to me**, **Move to…**, **Open in Bento**; a waiting agent has **Answer**.
- `/bento new` files an issue, in the team named or the channel's; **Create a Bento issue**, in a message's menu, files
  that message. `/bento issue ENG-12` and `/bento search` answer you only.
- `/bento link` lets you act as yourself in Bento ([ADR-0031](https://github.com/bento-pm/bento/blob/main/docs/adr/0031-a-discord-account-acts-as-its-member-through-an-oauth-grant.md)). Until then, what you file is the agent's, and buttons
  ask you to link first.

It acts through the public API, as one agent, or as the members who linked. It never reads messages: Discord sends it
only what people do with its commands and buttons.

## Set it up

1. **An agent in Bento.** In **Settings → Agents**, make one (`Discord`) and keep its key. Add it to the teams whose
   issues go to Discord, and to those people file in as the agent.
2. **A Discord application.** At <https://discord.com/developers/applications>, **New Application**. Keep the
   **Application ID** and the **Public Key** of **General Information**, and under **Bot**, **Reset Token**: the bot
   token. It needs no privileged intent.
3. **Invite it** to your server, with this link (your application id in it):

   ```text
   https://discord.com/oauth2/authorize?client_id=APPLICATION_ID&scope=bot+applications.commands&permissions=19456
   ```

   19456 is *View Channels*, *Send Messages* and *Embed Links*. Keep the server's id: **User Settings → Advanced →
   Developer Mode**, then **Copy Server ID** in the server's menu.
4. **Its configuration.** Write `bento-discord.toml` from [the example](https://github.com/bento-pm/bento/blob/main/crates/bento-discord/bento-discord.example.toml),
   or set the same as `BENTO_DISCORD__<SECTION>__<NAME>` variables: Bento's URL and the agent's key, a webhook secret
   you choose, the application id, public key and bot token, the server ids in `guilds`, `public_url`, the address it
   is reached at, for linking accounts, and `[database]`: Bento's database URL and a key, `openssl rand -base64 32`,
   which the linked members' tokens are sealed with. It keeps the subscriptions and the linked accounts in a schema of
   its own there, `discord`, which it makes at start if it may ([ADR-0033](https://github.com/bento-pm/bento/blob/main/docs/adr/0033-a-service-beside-bento-keeps-its-state-in-a-schema-of-its-own.md)). To give it a role of its own instead, which
   can touch nothing of Bento's:

   ```sql
   CREATE ROLE bento_discord LOGIN PASSWORD '…';
   CREATE SCHEMA discord AUTHORIZATION bento_discord;
   ```
5. **Run it**: `ghcr.io/bento-pm/bento-discord`, or `cargo run -p bento-discord`. It listens on port 8092 and registers its commands in
   each server at start. Everything it serves is under `/discord` ([ADR-0032](https://github.com/bento-pm/bento/blob/main/docs/adr/0032-each-service-beside-bento-serves-under-a-path-of-its-own.md)), so it can share Bento's
   address: have your reverse proxy send `/discord/` to it and the rest to Bento, and set `public_url` to Bento's own
   URL. Discord must reach `/discord/interactions` over HTTPS, and members' browsers `/discord/oauth/callback`. On a
   shared address, the proxy had better drop Bento's session cookie from what it sends to the bot, which never reads
   it.
6. **Its interactions URL.** In the application's **General Information**, set **Interactions Endpoint URL** to
   `https://<public_url>/discord/interactions`. Discord checks it when you save, with a signed `PING` and a forged one:
   it must be running.
7. **A Bento webhook.** In **Settings → Webhooks**, send to `http://<bento-discord>:8092/discord/bento`, with the secret of step
   4, and the events `issue.created`, `issue.updated`, `comment.created` and `agent_session.updated` (it ignores the
   others). For Bento to send to a private address, whoever runs the server lists its range in
   `server.webhook_private_networks`.
8. **A channel.** In it, `/bento subscribe ENG`, by someone who may manage the channel. `/bento unsubscribe` stops it.

9. **In Bento's extensions**, if you like. An admin adds `https://<public_url>/discord` in **Settings → Extensions**: it
   shows there with its version, and nobody can give it more than you approve. Members can link without it.

With the Helm chart: `discord.enabled`, and the values under `discord` (a Secret with the keys and tokens, the
application id, the servers, `publicUrl`, Bento's own when empty); its Ingress or HTTPRoute sends `/discord` to the bot. With
docker-compose: `docker compose --profile discord up`, with the `DISCORD_*` variables of `docker-compose.yml`.

## Linked accounts

`/bento link` shows you a button to Bento, which works once and for ten minutes. Sign in, pick the bot's workspace, only that one, and
allow it: from then on, what you do from Discord is done as you, with your rights. It is an OAuth grant like any
connected app: **Settings → Connected apps** lists it as *Bento in Discord* and revokes it, and it ends when you leave the workspace.
`/bento unlink` makes the bot forget you; revoke the grant there too.

For linking, `bento.url` must be Bento's public URL, the one browsers reach: Bento's tokens are for its own address.
Bento must also reach the bot at `public_url`, where it reads who asks
(`<public_url>/discord/.well-known/bento-extension.json`): a public `https://` address, or Bento's own. If the consent
page says that it cannot be read, open that URL from the machine Bento runs on. When `public_url` changes, members link
again.
With `require_link = true`, nothing is filed, shown or searched as the agent: who has not linked is asked to.

## What it checks

- Every interaction is signed by Discord with the application's key: one that is not, or that was signed more than
  five minutes ago, is refused before anything is done.
- Every event is signed by Bento with the webhook's secret, under the same five minutes.
- When Discord does not take a message, it answers Bento with an error, and Bento sends the event again later; a short
  rate limit is waited for.
- No message it writes mentions anyone, whatever an issue's title or a comment says.

The linked members' tokens are sealed in the database with `database.key`: a backup of Bento's database holds them
(and the subscriptions, in the schema `discord`) but cannot use them without it. Lost, the key only means that members
link again.
