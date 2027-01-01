# Decisions in force

| ADR | Decision | Date |
|---|---|---|
| [0001](0001-one-rune-client-for-desktop-and-browser.md) | One Rune client serves the desktop and the browser | 2026-12-20 |
| [0002](0002-hexagonal-workspace.md) | The domain owns the ports, adapters are separate crates | 2026-12-20 |
| [0003](0003-tenant-is-a-workspace.md) | A tenant is a workspace, isolated by composite foreign keys | 2026-12-20 |
| [0004](0004-one-operation-one-transaction-two-logs.md) | One port method is one transaction, and writes two logs | 2026-12-20 |
| [0005](0005-collaborative-markdown-with-yrs.md) | Descriptions are Markdown text in a yrs document | 2026-12-20 |
| [0006](0006-rest-api-described-by-the-code.md) | The API is REST, and its OpenAPI document comes from the code | 2026-12-20 |
| [0007](0007-notifications-in-the-transaction-that-causes-them.md) | A notification is written in the transaction of what causes it | 2026-12-20 |
| [0008](0008-accounts-from-openid-connect-providers.md) | An account is found by its issuer and subject, not by its email | 2026-12-21 |
| [0009](0009-api-keys-act-as-a-member.md) | An API key acts as a member, in one workspace, on its content only | 2026-12-21 |
| [0012](0012-mcp-hand-written-over-streamable-http.md) | MCP is a hand-written JSON-RPC route of the server, over Streamable HTTP | 2026-12-24 |
| [0013](0013-bento-is-the-authorization-server-of-its-mcp.md) | Bento is the OAuth authorization server of its own `/mcp` | 2026-12-24 |
| [0015](0015-recurring-tasks-create-issues-as-no-one.md) | A recurring task only creates issues, once per tick, as no one in particular | 2026-12-24 |
| [0016](0016-an-agent-has-an-owner-and-grants.md) | An agent has an owner and grants, checked where every session opens | 2026-12-25 |
| [0017](0017-ai-suggests-and-a-member-applies.md) | AI only suggests, through an agent or a model the workspace names, and a member applies | 2026-12-25 |
| [0018](0018-initiatives-and-docs-above-projects.md) | Initiatives and docs sit above projects, and a doc is seen as what it belongs to | 2026-12-25 |
| [0019](0019-phones-run-the-same-rune-client.md) | Phones run the same Rune client, built without Gradle or Xcode projects | 2026-12-25 |
| [0020](0020-webhooks-queued-with-their-event.md) | A webhook delivery is queued in the transaction of its event, and reaches only the private ranges the instance allows | 2026-12-25 |
| [0021](0021-forges-are-an-integration-outside-the-server.md) | Forges are an integration outside the server, written on the public API | 2026-12-25 |
| [0022](0022-an-import-finds-its-issues-by-their-external-reference.md) | An import finds its issues again by their external reference, and only fills in what its source says | 2026-12-26 |
| [0023](0023-metrics-written-by-hand-behind-a-token.md) | Metrics are written by hand, off by default and behind a token | 2026-12-26 |
| [0024](0024-a-workspace-export-is-a-job-that-streams-into-the-file-storage.md) | A workspace export is a job that streams its archive into the file storage, in a format of its own | 2026-12-26 |
| [0025](0025-insights-replayed-from-the-events.md) | Insights are replayed from the events when they are asked for | 2026-12-26 |
| [0026](0026-slack-through-an-incoming-webhook-and-a-slash-command.md) | Slack is reached through an incoming webhook and a slash command, from a service outside the server | 2026-12-26 |
| [0027](0027-notification-emails-follow-the-inbox.md) | Notification emails follow the inbox rows, taken once by a job | 2026-12-26 |
| [0028](0028-a-sign-up-is-an-account-only-once-confirmed.md) | A sign-up becomes an account only once its email is confirmed | 2026-12-26 |
| [0029](0029-words-in-catalogues-checked-at-build-time.md) | The app's words are in one catalogue per language, checked at build time | 2026-12-26 |
| [0030](0030-discord-through-signed-interactions-from-a-service-of-its-own.md) | Discord is reached through signed HTTP interactions, from a service of its own | 2026-12-26 |
| [0031](0031-a-discord-account-acts-as-its-member-through-an-oauth-grant.md) | A linked Discord account acts as its Bento member through an OAuth grant of their own | 2026-12-26 |
| [0032](0032-each-service-beside-bento-serves-under-a-path-of-its-own.md) | Each service beside Bento serves under a path of its own, so that all can share one address | 2026-12-26 |
| [0033](0033-a-service-beside-bento-keeps-its-state-in-a-schema-of-its-own.md) | A service beside Bento keeps its state in a schema of its own of Bento's database | 2026-12-27 |
| [0034](0034-runners-an-admin-registers-pull-agent-sessions.md) | Runners an admin registers pull agent sessions with a lease, each with its own key | 2026-12-27 |
| [0035](0035-a-person-reviews-one-commit.md) | A person reviews one commit, and a review is never changed | 2026-12-27 |
| [0036](0036-bt-is-a-client-of-the-public-api-and-keeps-one-token-per-workspace.md) | `bt` is a client of the public API, and keeps one token per workspace | 2026-12-27 |
| [0037](0037-decisions-outlive-the-events.md) | What was decided in a session is kept for good, and a commit leads to it | 2026-12-28 |
| [0038](0038-results-by-agent-are-counted-when-asked-and-judge-no-one.md) | Results by agent are counted when asked, and judge no one | 2026-12-28 |
| [0039](0039-agents-stop-at-a-budget-their-runners-report.md) | Agents stop at a budget their runners report | 2026-12-28 |
| [0040](0040-a-rule-approves-in-its-own-name-and-only-what-the-forge-says.md) | A rule approves in its own name, and believes only the forge | 2026-12-28 |
| [0041](0041-an-extension-runs-beside-bento-known-by-a-manifest.md) | An extension runs beside Bento, known by a manifest, and shows as links | 2026-12-28 |
| [0042](0042-one-oauth-connection-covers-the-workspaces-its-person-chooses.md) | One OAuth connection covers the workspaces its person chooses | 2026-12-29 |
| [0043](0043-the-browsers-linux-reaches-the-internet-through-our-own-wisp-server.md) | The browser's Linux reaches the internet through our own Wisp server | 2026-12-29 |
| [0044](0044-the-browsers-linux-is-unkernels-debian-built-by-its-own-scripts.md) | The browser's Linux is unkernel's Debian, built by its own scripts | 2026-12-29 |
| [0045](0045-a-session-in-the-browser-lives-in-one-tab-its-files-in-the-browser.md) | A session in the browser lives in one tab, its files in the browser | 2026-12-29 |
| [0046](0046-the-database-refuses-the-rows-of-another-workspace.md) | The database refuses the rows of another workspace, through a role taken by each transaction | 2026-12-30 |
| [0047](0047-the-groups-of-a-provider-give-roles-from-the-configuration-file.md) | The groups of a provider give roles, from the configuration file | 2026-12-30 |
| [0048](0048-the-configuration-file-makes-workspaces-and-does-not-manage-them.md) | The configuration file makes workspaces, and does not manage them | 2026-12-31 |
| [0049](0049-github-issues-come-in-through-an-app-of-the-workspace.md) | GitHub issues come in through an app of the workspace, read by the server | 2026-12-31 |
| [0050](0050-a-mention-in-a-description-is-told-once-its-writer-stops.md) | A mention in a description is told once its writer stops | 2027-01-01 |
| [0051](0051-teams-edit-their-states-and-mark-the-two-bento-uses.md) | Teams edit their states, and mark the two that Bento uses | 2027-01-01 |
| [0052](0052-filters-are-two-levels-of-conditions.md) | Filters are two levels of conditions, the same in the app, the API and the views | 2027-01-01 |
| [0053](0053-a-template-writes-only-what-nobody-typed.md) | A template writes only what nobody typed, and what it names may be gone | 2027-01-01 |
| [0054](0054-the-server-moves-an-issue-along-with-its-pull-requests.md) | The server moves an issue along with its pull requests, and never back | 2027-01-01 |
| [0055](0055-notifications-outside-the-app-and-how-a-server-reaches-phones.md) | Notifications outside the app come from its live connection; phones would be reached with Web Push (proposed) | 2027-01-01 |
| [0056](0056-the-latest-update-of-a-project-says-its-health.md) | The latest update of a project says its health | 2027-01-01 |
| [0057](0057-one-search-by-words-looks-up-as-the-owner-and-answers-as-the-person.md) | One search, by words, looks up as the owner and answers as the person | 2027-01-01 |
| [0058](0058-a-reminder-is-a-notification-that-has-not-arrived-yet.md) | A reminder is a notification that has not arrived yet | 2027-01-01 |
| [0059](0059-people-see-their-sessions-and-bento-keeps-no-address.md) | People see and close their own sessions, and Bento keeps no address | 2027-01-01 |
| [0060](0060-people-change-how-they-sign-in-and-a-code-can-be-asked-too.md) | People change how they sign in themselves, and a code can be asked after the password | 2027-01-01 |
