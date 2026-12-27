# Desktop and phone apps

One client, the same as in the browser, connects to your server.

## Desktop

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

Unsigned, macOS says the app is damaged (`xattr -dr com.apple.quarantine /Applications/Bento.app` lets it open) and
Windows SmartScreen warns before the installer runs.

## Phones

The same client runs on Android and iOS. Under 600 points wide, the page takes the whole screen and the sidebar opens
over it from the button at the top. The [Mobile workflow](https://github.com/bento-pm/bento/blob/main/.github/workflows/mobile.yaml) builds them as the run's
artifacts: Android on each pull request, iOS on each version tag or when run by hand (*Actions → Mobile → Run
workflow*):

- **Android**: `android-arm64-v8a` holds an APK for phones from Android 8. It is signed with a key made for the build,
  so it installs from a file (allow it in the phone's settings), but not over an APK of another run: uninstall that
  one first. `task app:android` builds it locally, with `ANDROID_HOME` (platform and build-tools 35 or newer), an NDK
  and `kotlinc`; `-- --abi x86_64` for the emulator.
- **iOS**: `ios-simulator` holds `Bento.app` for the simulator. `task app:ios -- --install` builds it on a Mac with
  Xcode and opens it in the booted simulator. Running it on an iPhone needs an Apple developer certificate and a
  provisioning profile, which Rune's `scripts/ios-app` takes (`--target device --sign …`).

Neither is in a store yet. Phones do not check for updates: the next version comes the same way as the first one.

## Offline

The desktop and phone apps show what they last read: each page seen is kept on the device, and shown when
the server cannot be reached, with *Offline* in the sidebar. Nothing can be changed until it is back. Signing out
deletes what was kept. The browser keeps nothing.
