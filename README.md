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

Put it behind a TLS reverse proxy for anything outside localhost.

## Dev

```bash
docker compose up -d db
cp .env.example .env
cargo run
```

Design spec: [docs/design/linear-style.md](docs/design/linear-style.md), tokens in `assets/css/tokens.css`.
