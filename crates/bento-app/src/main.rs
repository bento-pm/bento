//! The Bento client on the desktop, in the browser and on iOS: see the library.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    bento_app::run();
}
