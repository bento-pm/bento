# bento

Self-hosted issue tracker, Linear-style. Rust (actix-web) + Postgres.

## Self-host

```bash
POSTGRES_PASSWORD=change-me docker compose up -d --build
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

Storage can also be set by an instance admin in **Settings → Storage**; a variable set in the environment wins and is locked there. Saving tests the storage first and copies the files already uploaded, so switching never loses a logo or photo. For a local S3 to try it: `docker compose --profile s3 up -d silo silo-bucket` (endpoint `http://localhost:9000`, bucket `bento`, keys `bento` / `bento-secret`).

Put it behind a TLS reverse proxy for anything outside localhost.

## Dev

```bash
docker compose up -d db
cp .env.example .env
cargo run
```

Design spec: [docs/design/linear-style.md](docs/design/linear-style.md), tokens in `assets/css/tokens.css`.
