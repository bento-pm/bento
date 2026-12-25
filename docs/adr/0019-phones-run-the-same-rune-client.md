# ADR-0019: Phones run the same Rune client, built without Gradle or Xcode projects

- Date: 2026-12-25
- Deciders: Max Batleforc
- Replaces: —
- Related: ADR-0001

## Context

Epic #168 asks for Bento on a phone (#69). Rune, which draws the desktop and web client (ADR-0001), also targets
Android and iOS: on Android a Kotlin activity loads the app as a native library, and on iOS the app's binary starts as
it does on the desktop. Its own examples are packaged by scripts, with neither Gradle nor an Xcode project.

## Decision

- **One client.** `bento-app` is a library and a binary. The binary serves the desktop, the browser and iOS. A
  small `bento-android` crate turns the library into the `cdylib` Android loads (`rune::android_main!`). It holds
  nothing else, and it is empty on other targets.
- **A phone layout, not a phone app.** At 600 points wide or less, the page takes the whole screen. The sidebar opens
  over it from a button in a bar at the top, and goes away on the next route or a tap beside it. Dense rows drop
  their secondary columns. The safe area (status bar, notch) and the keyboard are taken out of the window everywhere,
  covering layers included.
- **Packaging like Rune's.** `scripts/android-apk` links the manifest, compiles Rune's Kotlin from the version
  `Cargo.lock` pins, and signs with a key made for the build. `scripts/ios-app` calls Rune's own script. CI builds
  Android on every pull request, and iOS on version tags and by hand: pull requests get no macOS runner.
- **No updates from GitHub on phones.** The desktop's updater needs a package to install, and a phone installs
  nothing by itself.

## Alternatives considered

- **Gradle and an Xcode project**: the usual tools, and what a store release will want. But they are two more build
  systems to keep in step with Rune's Kotlin and Swift, which change with each pinned revision.
- **A web view around the browser client**: one more shell, with the browser's limits and none of the native input
  Rune has (IME, safe area, Back).
- **A tab bar at the bottom**: the sidebar holds teams, views and the workspace menu, too many for five tabs.

## Consequences

- A store release needs signing and a stable key: neither is set up. An APK of one run does not install over another's.
- The CI checks that Android builds and lints on each pull request; an iOS break shows only at the next tag or manual
  run. The layout is checked by an app test at a phone's size, and by hand on the
  Android emulator: nothing runs the app on a phone in CI.
- An iOS build cannot be made on Linux.
