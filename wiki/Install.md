# Install

Bento is one server and a Postgres database. The browser client comes with the server; the [apps](Apps) connect to it.

## With Docker

```bash
mkdir bento && cd bento
curl -fsSLO https://raw.githubusercontent.com/bento-pm/bento/main/docker-compose.yml
echo "POSTGRES_PASSWORD=$(openssl rand -hex 16)" > .env
docker compose up -d --wait
```

Open http://localhost:8080. On first boot an admin is created from `ADMIN_EMAIL` / `ADMIN_PASSWORD`
(empty password = a random one printed once in `docker compose logs app`). Sign-up is closed until an admin opens it.

Next: the [settings](Configuration), [storage and email](Storage-and-Email), [who can sign in](Sign-In), and a [backup](Backup).

## Update

Make a [backup](Backup), then, in the same folder:

```bash
docker compose pull && docker compose up -d --wait
```

The data is in the volumes `bento-db` and `bento-uploads`, which Docker names after the folder: from another folder, or a
renamed one, Bento starts empty.

**An install that built Bento from a clone** changes nothing but the command: `git pull`, then the one above. If you gave
`POSTGRES_PASSWORD` on the command line, write the same one in `.env` first: the database keeps the one it was made with.

## The published image

CI publishes `ghcr.io/bento-pm/bento` for amd64 and arm64: `edge` follows `main`, which is what `docker-compose.yml` runs,
and `X.Y.Z` and `X.Y` follow the version tags. To stay on a version, set `BENTO_VERSION` in `.env`, or
take the `docker-compose.yml` attached to its [release](https://github.com/bento-pm/bento/releases), which runs that one. Each image is scanned
for known flaws and signed. To check one:

```bash
cosign verify ghcr.io/bento-pm/bento:edge \
  --certificate-identity-regexp '^https://github.com/bento-pm/bento/\.github/workflows/image\.yaml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

To build it from the source instead, in a clone: `task up`, or
`docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build`.

## Behind a reverse proxy

Put it behind a TLS reverse proxy for anything outside localhost. The proxy must let WebSockets through
(`/api/v1/workspaces/*/live`), and either keep the `Host` header or have `PUBLIC_URL` set to the address people type.

## The database user

Bento reads each workspace under a Postgres role of its own, `bento_tenant`, so that the database refuses the rows of the
others ([ADR-0046](https://github.com/bento-pm/bento/blob/main/docs/adr/0046-the-database-refuses-the-rows-of-another-workspace.md)). It makes this role at its first start. A user without the right to make roles, as on some managed
Postgres, gets a warning in the logs and Bento works without this guard. To turn it on, run this as an administrator,
with the user of `DATABASE_URL`, then restart Bento:

```sql
CREATE ROLE bento_tenant NOLOGIN;
GRANT bento_tenant TO bento;
```

On Kubernetes, look for the warning with `kubectl logs deploy/bento | grep 'Row-Level Security is off'`.

Another user you connect to the same database, for reports or [backups](Backup), reads no row and gets no error from a plain
query: the policies hold everyone but the owner of the tables and superusers. Give it `BYPASSRLS` if it is meant to read every workspace.

## On Kubernetes

The Helm chart in [charts/bento](https://github.com/bento-pm/bento/tree/main/charts/bento) is published with each version, next to the image and signed the same
way. Postgres runs outside it:

```bash
helm install bento oci://ghcr.io/bento-pm/charts/bento --version 0.1.0-beta.1 \
  --set publicUrl=https://bento.example.com --set database.existingSecret=bento-db \
  --set ingress.enabled=true --set ingress.host=bento.example.com --set ingress.tlsSecret=bento-tls
cosign verify ghcr.io/bento-pm/charts/bento:0.1.0-beta.1 \
  --certificate-identity-regexp '^https://github.com/bento-pm/bento/\.github/workflows/image\.yaml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

[values.yaml](https://github.com/bento-pm/bento/blob/main/charts/bento/values.yaml) lists the rest: uploads on a volume (`storage.backend: fs`, one replica) or in
a bucket (`s3`, as many as you like), any setting as `env` or `envFrom`, an Ingress or a Gateway API `httpRoute`, and
a `ServiceMonitor` once `metrics.token` is set. Probes use `/health` and `/ready`. They are described in [Configuration](Configuration#health).
