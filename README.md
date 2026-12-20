# bento

Self-hosted issue tracker, Linear-style. Rust (actix-web) + Postgres.

## Dev

```bash
docker compose up -d db
cp .env.example .env
cargo run
```

Open http://localhost:8080. On first boot an admin is created from `ADMIN_EMAIL` / `ADMIN_PASSWORD`
(empty password = a random one printed once in the logs). No sign-up yet.
