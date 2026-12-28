# Releasing

For maintainers.

## A version

Versions follow [SemVer](https://semver.org), from the conventional commits; the first is `0.1.0-beta.1`.

1. In a pull request, set `version` in [Cargo.toml](https://github.com/bento-pm/bento/blob/main/Cargo.toml) (`cargo check` follows in `Cargo.lock`) and
   `version` and `appVersion` in [Chart.yaml](https://github.com/bento-pm/bento/blob/main/charts/bento/Chart.yaml) (`task chart:lint` checks them), then run
   `task changelog`: it writes [CHANGELOG.md](https://github.com/bento-pm/bento/blob/main/CHANGELOG.md) with what is not tagged yet under that version.
2. Once it is merged, tag that commit of `main` and push the tag:

   ```bash
   git switch main && git pull
   git tag -a v0.1.0-beta.1 -m "v0.1.0-beta.1"
   git push origin v0.1.0-beta.1
   ```

The [Release](https://github.com/bento-pm/bento/blob/main/.github/workflows/release.yaml) workflow first checks that the tag is the version in `Cargo.toml` and in the
chart. It then builds the images and the desktop packages, and creates the GitHub release last, once all of them are
there. If a job fails, *Re-run failed jobs* goes on from it. The release holds the desktop packages, `bt`, a
`docker-compose.yml` that runs this version, and their signed checksums.

[image.yaml](https://github.com/bento-pm/bento/blob/main/.github/workflows/image.yaml)
publishes `ghcr.io/bento-pm/bento:0.1.0-beta.1`, scanned and signed: check it with the [`cosign verify`](Install#the-published-image) of the install page. A
pre-release gets only its full version; `X.Y.Z` also moves `X.Y`. It also pushes the chart to
`oci://ghcr.io/bento-pm/charts/bento`, at the same version, signed.

## Signing the desktop app

[desktop.yaml](https://github.com/bento-pm/bento/blob/main/.github/workflows/desktop.yaml) signs what it has the secrets for and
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

It also attaches `bt` for each of these systems (`bt-<target>.tar.gz`, `.zip` on Windows), covered by the same signed
checksums. The binary itself carries no Apple or Windows signature yet.

What an unsigned app does: [Apps](Apps#desktop).
