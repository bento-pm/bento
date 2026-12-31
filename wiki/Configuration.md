# Configuration

Set these in the environment, or in a `.env` file next to `docker-compose.yml`:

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
| `SMTP_HOST` | | Email, for password resets and notifications. Off while empty. |
| `SMTP_PORT` | `587` | |
| `SMTP_SECURITY` | `starttls` | `starttls`, `tls` (port 465), or `none` on a network you trust. |
| `SMTP_USERNAME`, `SMTP_PASSWORD` | | When the server asks for an account. |
| `SMTP_FROM` | | Who the email is from, such as `Bento <bento@example.com>`. |
| `METRICS_TOKEN` | | Turns on `/metrics`, for Prometheus, behind this bearer token. |

The server reads `STORAGE_FS_PATH` and `S3_DIRECT_DOWNLOADS` too, but `docker-compose.yml` does not hand them to it: add
them to the `environment` of its `app` to use them there.

[bento.example.toml](https://github.com/bento-pm/bento/blob/main/bento.example.toml) lists the other settings: use it as `bento.toml`, or set
`BENTO__<SECTION>__<NAME>` variables.

Storage and email can be set in the app instead: see [Storage and email](Storage-and-Email).

## Workspaces

`bento.toml` can name workspaces to make when the server starts:

```toml
[[workspace]]
key = "umami"      # in its URL: small letters, digits and dashes
name = "Umami"
```

- One is made, with a first team, when no workspace has this key. One that exists is not touched: change it in the app.
- **The first instance admin owns it.** They can name another owner in **Settings → Members**.
- Removing its lines deletes nothing. Deleting it in the app, or changing its URL there, makes an empty one again at the next
  start: change the file too.
- To put people in it from the groups of a provider, see [Sign-in](Sign-In#roles-from-the-groups-of-a-provider).

## Health

`GET /health` answers 204 while the process runs: no database, no sign-in. The image's `HEALTHCHECK` asks it with
`./bento health`. `GET /ready` answers 200 once Postgres has every migration of this version and the file storage
answers a read (nothing is written), 503 otherwise, with `{"database": "ok", "storage": "failed"}` saying which part
failed; the server's log says why. Point liveness probes at `/health` and readiness probes or load balancers at
`/ready` (it can take up to 5 seconds when the database or the storage hangs).

## Metrics

`GET /metrics` gives Prometheus the requests by route template and status with their seconds, the live connections,
the recurring task runs, the webhook deliveries and agent sessions by status, and the database pool. It is off until
`server.metrics_token` is set (`METRICS_TOKEN` in compose), then answers only to `Authorization: Bearer <token>`:

```yaml
scrape_configs:
  - job_name: bento
    authorization: { credentials_file: /etc/prometheus/bento-token }
    static_configs: [{ targets: ["bento:8080"] }]
```

## Languages

The app speaks English and French. It follows the system or browser, unless someone picks a language in
**Settings → Preferences**; the emails they get then speak it too. A new language is a file with the keys of `en.json`
in `crates/bento-app/i18n/app/` (listed in `i18n/locales.json`) and one in `crates/bento-server/i18n/` (listed in
`LANGUAGES`, `src/words.rs`).
