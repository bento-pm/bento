# Install

Bento is one server and a Postgres database. The browser client comes with the server; the [apps](Apps) connect to it.

## With Docker

```bash
git clone https://github.com/bento-pm/bento && cd bento
POSTGRES_PASSWORD=change-me docker compose up -d --build
```

Open http://localhost:8080. On first boot an admin is created from `ADMIN_EMAIL` / `ADMIN_PASSWORD`
(empty password = a random one printed once in `docker compose logs app`). Sign-up is closed until an admin opens it.

Next: the [settings](Configuration), [storage and email](Storage-and-Email), [who can sign in](Sign-In), and a [backup](Backup).

## The published image

The command above builds the image from the source. CI publishes it too, as `ghcr.io/bento-pm/bento`: `edge` follows
`main`, `X.Y.Z` and `X.Y` follow the version tags, each scanned for known flaws and signed. To check one:

```bash
cosign verify ghcr.io/bento-pm/bento:edge \
  --certificate-identity-regexp '^https://github.com/bento-pm/bento/\.github/workflows/image\.yaml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

## Behind a reverse proxy

Put it behind a TLS reverse proxy for anything outside localhost. The proxy must let WebSockets through
(`/api/v1/workspaces/*/live`), and either keep the `Host` header or have `PUBLIC_URL` set to the address people type.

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
