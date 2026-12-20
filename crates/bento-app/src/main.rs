//! The Bento client: one Rune app, native and in the browser (ADR-0001).
//! `cargo run -p bento-app -- --snap out.png` draws it without a window.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use rune::{AppSpec, Cx, El, ScrollSpec, Tx, Waker, col};
use rune_kit::{Kit, Markdown, math, mermaid, syntax};

/// Stands in for the issue view, and shows that the Markdown add-ons work on every target.
const WELCOME: &str = include_str!("welcome.md");

#[derive(Default)]
struct State {
    math: math::Client,
    /// In the browser, diagrams and code colors come from modules loaded after the first frame.
    loaded: (u64, u64),
}

fn view(_: &State, cx: &mut Cx<State>) -> El {
    let kit = Kit::neutral(cx.system_dark());
    let page = col().w_full().padding(32.0).child(Markdown::new(WELCOME).build(&kit));
    col().w_full().h_full().fill(kit.c.page).scroll(ScrollSpec { stick_bottom: false }).child(page)
}

fn setup(s: &mut State, wake: Waker) {
    let (for_diagrams, for_code) = (wake.clone(), wake.clone());
    mermaid::set_web_waker(move || for_diagrams());
    syntax::set_web_waker(move || for_code());
    s.math.set_waker(wake);
}

/// Draws again when something made in the background is ready.
fn poll(s: &mut State, _: f64, _: &mut Tx) -> bool {
    let loaded = (mermaid::web_ready_generation(), syntax::web_ready_generation());
    let changed = loaded != s.loaded;
    s.loaded = loaded;
    s.math.changed() || changed
}

fn main() {
    rune::run(AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("Bento", (1280.0, 800.0), State::default, view)
    });
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};

    use super::*;

    #[test]
    fn the_first_frame_draws() {
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(State::default(), view, (1280.0, 800.0), env);
        rt.frame(0.0);
    }
}
