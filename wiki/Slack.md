# Bento in a Slack channel

`bento-slack` is a small service next to Bento, like `bento-git` ([ADR-0026](https://github.com/bento-pm/bento/blob/main/docs/adr/0026-slack-through-an-incoming-webhook-and-a-slash-command.md)). It does two things:

- It posts to one Slack channel when an issue is created, moves to another state, or gets a comment, with a link to
  the issue.
- It answers `/bento ENG Fix the login page` in Slack by filing that issue in the team `ENG`, and says so in the
  channel.

Bento runs the same without it. It acts through the public API, as one agent.

## Set it up

1. **An agent in Bento.** In **Settings → Agents**, make one for it (`Slack`) and keep its key. Add it to the teams
   people may file issues in from Slack: like any write, filing needs it. It reads the issues the events are about.
2. **A Slack app.** At <https://api.slack.com/apps>, **Create New App → From a manifest**, in your workspace, with:

   ```yaml
   display_information:
     name: Bento
   features:
     bot_user:
       display_name: Bento
     slash_commands:
       - command: /bento
         url: https://bento-slack.example.com/slack/command
         description: File a Bento issue
         usage_hint: TEAM title
   oauth_config:
     scopes:
       bot:
         - commands
         - incoming-webhook
   ```

   Install it, choosing the channel the events go to. Keep two values: the **Incoming Webhooks** URL of that channel,
   and the **Signing Secret** under **Basic Information**.
3. **Its configuration.** Write `bento-slack.toml` from [the example](https://github.com/bento-pm/bento/blob/main/crates/bento-slack/bento-slack.example.toml):
   Bento's URL and the agent's key, a webhook secret you choose, the Slack webhook URL and the signing secret.
4. **Run it**: `ghcr.io/bento-pm/bento-slack`, with the file at `/etc/bento-slack/bento-slack.toml`, or `cargo run -p
   bento-slack`. It listens on port 8091. Slack must reach `/slack/command` over HTTPS: put it behind your reverse
   proxy at the URL of the manifest. Everything it serves is under `/slack` ([ADR-0032](https://github.com/bento-pm/bento/blob/main/docs/adr/0032-each-service-beside-bento-serves-under-a-path-of-its-own.md)), so it can share Bento's address.
5. **A Bento webhook.** In **Settings → Webhooks**, send to `http://<bento-slack>:8091/slack/bento`, with the secret of step
   3, and the events `issue.created`, `issue.updated` and `comment.created` (it ignores the others). For Bento to send
   to a private address, whoever runs the server lists its range in `server.webhook_private_networks`.
6. **In Bento's extensions**, if you like. Set `public_url` to the address it is reached at, `https://` or Bento's own; an
   admin then adds `<public_url>/slack` in **Settings → Extensions**, where it shows with its version. It asks for no right:
   it goes on acting with its agent's key.

## What it checks

- Every slash command is signed by Slack with the signing secret: one that is not, or that was signed more than five
  minutes ago, is refused before anything is done.
- Every event is signed by Bento with the webhook's secret, under the same five minutes.
- When Slack does not take a message, it answers Bento with an error, and Bento sends the event again later.

The issue says who filed it from Slack in its description; in Bento, its creator is the agent.
