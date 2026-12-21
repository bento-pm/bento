# bento

Self-hosted issue tracker, Linear-style. Rust (actix-web) + Postgres, with one [Rune](https://github.com/anomalyco/rune)
client for the desktop and the browser.

## Self-host

```bash
POSTGRES_PASSWORD=change-me docker compose up -d --build
```

That builds the image from the source. CI publishes it too, as `ghcr.io/bento-pm/bento`: `edge` follows
`main`, `X.Y.Z` and `X.Y` follow the version tags, each scanned for known flaws and signed. To check one:

```bash
cosign verify ghcr.io/bento-pm/bento:edge \
  --certificate-identity-regexp '^https://github.com/bento-pm/bento/\.github/workflows/image\.yaml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

Open http://localhost:8080. On first boot an admin is created from `ADMIN_EMAIL` / `ADMIN_PASSWORD`
(empty password = a random one printed once in `docker compose logs app`). No sign-up yet.

| Variable | Default | |
|---|---|---|
| `POSTGRES_PASSWORD` | `bento` | Set it for any real install. |
| `ADMIN_EMAIL` | `admin@bento.local` | First boot only. |
| `ADMIN_PASSWORD` | random | First boot only. |
| `PUBLIC_URL` | `http://localhost:8080` | `https://…` turns on Secure cookies. |
| `BENTO_PORT` | `8080` | Host port. |
| `STORAGE_BACKEND` | `fs` | Where uploads go: `fs` (local folder) or `s3`. |
| `STORAGE_FS_PATH` | `/data/uploads` | `fs` only. The `bento-uploads` volume in Docker. |
| `S3_ENDPOINT` | AWS | `s3` only. Any S3-compatible URL (Silo, MinIO, Garage, R2…). |
| `S3_REGION` | `us-east-1` | `s3` only. |
| `S3_BUCKET` | | `s3` only. The bucket must exist. |
| `S3_ACCESS_KEY_ID`, `S3_SECRET_ACCESS_KEY` | | `s3` only. |
| `S3_DIRECT_DOWNLOADS` | `off` | `s3` only. `on`: attachments are downloaded straight from the bucket, by a link signed for 5 minutes, so their bytes skip Bento. The endpoint must be reachable from people's browsers, not only from the server. |

Storage can also be set by an instance admin in **Settings → Storage**; a variable set in the environment wins and is locked there. Saving tests the storage first and copies the files already uploaded, so switching never loses a logo or photo. For a local S3 to try it: `docker compose --profile s3 up -d silo silo-bucket` (endpoint `http://localhost:9000`, bucket `bento`, keys `bento` / `bento-secret`).

An instance admin adds OpenID Connect providers (Keycloak, Authentik, Google…) in **Settings → Sign-in**. Register Bento at the provider with the redirect URI shown there, `<PUBLIC_URL>/auth/callback`: `PUBLIC_URL` must be the address people type. By default a provider only signs in accounts it already knows; linking by verified email and creating accounts are turned on there. The desktop app does the same through the system's browser.

[bento.example.toml](bento.example.toml) lists the other settings: use it as `bento.toml`, or set
`BENTO__<SECTION>__<NAME>` variables.

Put it behind a TLS reverse proxy for anything outside localhost. The proxy must let WebSockets through
(`/api/v1/workspaces/*/live`), and either keep the `Host` header or have `PUBLIC_URL` set to the address people type.

## API

Bento's client uses the same REST API as everyone. Each server documents it at `/api`, and `openapi.json` describes it.
Make a key in **Settings → API keys**. It acts as you, in one workspace, and only reads unless you say otherwise:

```bash
curl -H "Authorization: Bearer bento_…" https://bento.example.com/api/v1/me
```

## Dev

Needs [mise](https://mise.jdx.dev), rustup, and docker or podman.

```bash
mise trust && mise install && task init
task db            # Postgres
task app:web       # the client for the browser, served by the server
task dev           # the server, http://localhost:8080
task app           # the native client
task test lint     # what CI runs; `task --list` has the rest
```

| Crate | Holds |
|---|---|
| `bento-domain` | Entities, rules, and the ports: what the application needs from the outside |
| `bento-postgres`, `bento-blob` | Adapters: Postgres, and files on disk or S3 |
| `bento-server` | The HTTP API, the files of the browser client, wiring |
| `bento-api` | What the server and its clients exchange |
| `bento-collab` | Text edited by several people at once, on both sides |
| `bento-app` | The client, native and wasm |

Why it is built this way: [docs/adr](docs/adr/README.md). Schema:
[0004_core.sql](crates/bento-postgres/migrations/0004_core.sql). Design spec:
[docs/design/linear-style.md](docs/design/linear-style.md), tokens in
[theme.rs](crates/bento-app/src/theme.rs).
