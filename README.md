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

## Desktop app

Each version tag publishes the app on the [releases page](https://github.com/bento-pm/bento/releases): a `.dmg` for
macOS (Apple silicon `aarch64`, Intel `x64`), an installer for Windows (`x64-setup.exe`), and a `.deb` and an
AppImage for Linux. The app looks for a newer release at launch and offers it at the bottom of the sidebar: it
downloads the package, checks its signature against the key built into it, then opens the installer (an AppImage
is replaced in place).

To check a download by hand, against the checksums signed by the release workflow:

```bash
cosign verify-blob SHA256SUMS --bundle SHA256SUMS.sigstore.json \
  --certificate-identity-regexp '^https://github.com/bento-pm/bento/\.github/workflows/desktop\.yaml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
sha256sum --check --ignore-missing SHA256SUMS
```

`task app:package` builds the package for your own system (`-- deb,appimage` on Linux, `-- nsis` on Windows).

**For maintainers**: [desktop.yaml](.github/workflows/desktop.yaml) signs what it has the secrets for and
publishes the rest unsigned. Settings → Secrets and variables → Actions:

| Name | Kind | |
|---|---|---|
| `APPLE_CERTIFICATE` | secret | A *Developer ID Application* certificate with its key, exported as `.p12`, in base64. |
| `APPLE_CERTIFICATE_PASSWORD` | secret | The password of that `.p12`. |
| `APPLE_SIGNING_IDENTITY` | secret | Its name, `Developer ID Application: Name (TEAMID)`. |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | secrets | For notarization: the Apple ID of the developer account, an [app-specific password](https://support.apple.com/102654), the team ID. |
| `WINDOWS_CERTIFICATE` | secret | An Authenticode code-signing certificate with its key, as `.pfx`, in base64. |
| `WINDOWS_CERTIFICATE_PASSWORD` | secret | The password of that `.pfx`. |
| `UPDATE_PRIVATE_KEY`, `UPDATE_PRIVATE_KEY_PASSWORD` | secrets | The key that signs updates, from `cargo packager signer generate`: the content of the key file, and its password. |
| `BENTO_UPDATE_KEY` | variable | The public half of it (the `.pub` file). Built into the app: without it, the app opens the release page instead of installing. |

Unsigned, macOS says the app is damaged (`xattr -dr com.apple.quarantine /Applications/Bento.app` lets it open) and
Windows SmartScreen warns before the installer runs.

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

## License

- `crates/bento-api` (the API types, and the SDKs to come): [MIT](LICENSE-MIT). Integrating with Bento carries no obligation.
- Everything else, the server and the client included: [AGPL-3.0-only](LICENSE). Whoever hosts a modified Bento publishes
  the changes.
