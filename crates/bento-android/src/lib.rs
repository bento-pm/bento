//! The Bento client on Android (ADR-0019): the same app as the desktop's, started by Rune's activity. Elsewhere
//! it is empty.

#[cfg(target_os = "android")]
rune::android_main!(bento_app::run);
