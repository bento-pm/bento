## v0.1.0-beta.1 - 2026-12-21
#### Features
- (**api**) accounts, workspaces and storage over JSON - (487ebde) - Max Batleforc, *Claude Opus 5.5*
- (**app**) make every page pass an accessibility audit - (9e28f6e) - Max Batleforc, *Claude Opus 5.5*
- (**app**) show issue changes at once and undo them when refused - (6c2865d) - Max Batleforc, *Claude Opus 5.5*
- (**app**) complete mentions and issue references while typing - (7edb568) - Max Batleforc, *Claude Opus 5.5*
- (**app**) Mermaid diagrams, math and colored code in Markdown - (c365b5a) - Max Batleforc, *Claude Opus 5.5*
- (**app**) Linear's shortcuts to change an issue, search, and list them - (7064cff) - Max Batleforc, *Claude Opus 5.5*
- (**app**) a board of the issues, moved by drag and drop or the keyboard - (4ebdad3) - Max Batleforc, *Claude Opus 5.5*
- (**app**) shortcuts, a command palette and empty states in the style of Linear - (4db505a) - Sn0wAlice
- (**app**) an issue page in the style of Linear - (aae81fa) - Sn0wAlice
- (**app**) menus in the style of Linear - (869ef66) - Sn0wAlice
- (**app**) an issue list in the style of Linear - (eeb23c0) - Sn0wAlice
- (**app**) open the issue once it is created - (aec3897) - Sn0wAlice
- (**app**) the hand cursor over all that can be pressed - (5ee930c) - Sn0wAlice
- (**app**) a new issue dialog in the style of Linear - (56ea4f2) - Sn0wAlice
- (**app**) use the branding icons - (4b704b9) - Sn0wAlice
- (**app**) sign in and settings as screens of the Rune client - (626cdf6) - Max Batleforc, *Claude Opus 5.5*
- (**app**) rune client for the desktop and the browser - (101d98c) - Max Batleforc, *Claude Opus 5.5*
- (**auth**) reset a forgotten password by email, and limit sign-in attempts - (40e6d76) - Sn0wAlice
- (**auth**) sign in with OpenID Connect providers - (186d2df) - Max Batleforc, *Claude Opus 5.5*
- (**cycles**) team cycles that never overlap, with their pages, and unfinished issues moved to the next one - (ffd6fe8) - Sn0wAlice
- (**inbox**) notifications, issue subscriptions and an inbox page - (7f6abd2) - Sn0wAlice
- (**members**) roles, invitations and a members page - (a015aa2) - Sn0wAlice
- (**projects**) projects and milestones, with their pages, issues and live updates - (714a46a) - Sn0wAlice
- sign in with an OpenID Connect provider in the desktop app - (45f6158) - Max Batleforc, *Claude Opus 5.5*
- attachments downloaded straight from the bucket, by a signed link - (4be09e5) - Sn0wAlice
- a reference page of the API, and openapi.json served - (75af55a) - Sn0wAlice
- a page for each member - (198846b) - Max Batleforc, *Claude Opus 5.5*
- drop files, image previews, files on comments, desktop downloads - (a2ba8a1) - Max Batleforc, *Claude Opus 5.5*
- attach files to issues - (9430bb8) - Max Batleforc, *Claude Opus 5.5*
- search the issues by identifier, title, description and comment - (6ef1495) - Max Batleforc, *Claude Opus 5.5*
- sub-issues and relations between issues - (8642c57) - Max Batleforc, *Claude Opus 5.5*
- label issues, with groups of which an issue holds one - (190e0f2) - Max Batleforc, *Claude Opus 5.5*
- comment issues, in threads one reply deep - (def662e) - Max Batleforc, *Claude Opus 5.5*
- show who else has a description open, and where they write - (7332b83) - Max Batleforc, *Claude Opus 5.5*
- show what others type in a description - (1e4b042) - Max Batleforc, *Claude Opus 5.5*
- write a description with others over the WebSocket - (8ee2b59) - Max Batleforc, *Claude Opus 5.5*
- keep the client up to date with what others do - (01a77c4) - Max Batleforc, *Claude Opus 5.5*
- follow a workspace over a WebSocket - (15654d7) - Max Batleforc, *Claude Opus 5.5*
- edit the description block by block - (00b8535) - Max Batleforc, *Claude Opus 5.5*
- merge descriptions written through the API - (19e2ec4) - Max Batleforc, *Claude Opus 5.5*
- issue page - (3b58a7e) - Max Batleforc, *Claude Opus 5.5*
- create an issue from the app - (454e48b) - Max Batleforc, *Claude Opus 5.5*
- issue list - (7f56b30) - Max Batleforc, *Claude Opus 5.5*
- issues - (4035725) - Max Batleforc, *Claude Opus 5.5*
- teams - (f6f7d81) - Max Batleforc, *Claude Opus 5.5*
- serve the client already compressed - (c3f6a23) - Maxime
- serve the client already compressed - (7e847c5) - Max Batleforc, *Claude Opus 5.5*
- <span style="background-color: #d73a49; color: white; padding: 2px 6px; border-radius: 3px; font-weight: bold; font-size: 0.85em;">BREAKING</span>serve the Rune client on / and drop the HTML pages - (ecd339d) - Max Batleforc, *Claude Opus 5.5*
- hexagonal workspace and core schema - (bc0fefc) - Max Batleforc, *Claude Opus 5.5*
#### Bug Fixes
- (**app**) a member's page from their name in the activity, and its tab title - (ddffe9d) - Sn0wAlice
- (**app**) keep the place of the activity while it loads - (d3f9fa5) - Max Batleforc, *Claude Opus 5.5*
- (**app**) keep the list title in a narrow window - (face09f) - Max Batleforc, *Claude Opus 5.5*
- (**app**) keep the session when the server is down - (821638e) - Max Batleforc, *Claude Opus 5.5*
- (**cycles**) past cycle rows that fit their dates, and a size budget of 5.25 MB - (4733f0b) - Sn0wAlice
- (**members**) skip the labels reload in the invite test, as #92 reads labels after the teams - (f8ba78b) - Sn0wAlice
- only the members of a team change its issues - (ece5b7f) - Max Batleforc, *Claude Opus 5.5*
#### Performance Improvements
- (**app**) download the code of Markdown after the first page - (ca5c309) - Max Batleforc, *Claude Opus 5.5*
- (**app**) gather the filter choices only when the menu is open - (9a25f63) - Max Batleforc, *Claude Opus 5.5*
- let the browser fetch the only sans font of the web client - (5fec203) - Max Batleforc, *Claude Opus 5.5*
- leave out of the web client what it does not use - (cdc9470) - Max Batleforc, *Claude Opus 5.5*
#### Documentation
- (**adr**) files go through a port too - (a2c3b10) - Max Batleforc
- (**adr**) record the six decisions behind the groundwork - (9543bc1) - Max Batleforc
#### Tests
- (**app**) press the platform's primary modifier in shortcuts - (2fdbe8b) - Sn0wAlice
- use a key that does not look like a secret - (e661269) - Max Batleforc, *Claude Opus 5.5*
#### Build system
- container image with the web client - (f33e978) - Max Batleforc, *Claude Opus 5.5*
#### Continuous Integration
- publish the server image on ghcr.io, scanned and signed - (a0ae31c) - Sn0wAlice
- tasks, pinned tools, git hooks and GitHub Actions - (279eace) - Max Batleforc, *Claude Opus 5.5*
#### Refactoring
- (**app**) make the Rune theme the only source of design tokens - (032a3e5) - Max Batleforc, *Claude Opus 5.5*
- accounts, workspaces and file storage behind ports - (833533b) - Max Batleforc, *Claude Opus 5.5*
#### Miscellaneous Chores
- license the server and client under AGPL-3.0-only, bento-api under MIT - (0cc71b0) - Sn0wAlice
- merge main into feat/desktop-openid - (982f603) - Max Batleforc, *Claude Opus 5.5*
- merge main into feat/signed-downloads - (aa50254) - Sn0wAlice
- merge main into feat/api-reference - (5f1e52b) - Sn0wAlice
- merge feat/theme-tokens into feat/accessibility - (aace692) - Max Batleforc, *Claude Opus 5.5*
- merge main into feat/theme-tokens - (b6d17bb) - Max Batleforc, *Claude Opus 5.5*
- merge main into feat/openid-connect - (22ae8c3) - Max Batleforc
- merge main into perf/filter-menu - (72c6c0d) - Sn0wAlice
- ignore the wska skill links and the graphify cache - (81f7d05) - Max Batleforc, *Claude Opus 5.5*


