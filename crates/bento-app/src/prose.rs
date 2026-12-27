//! What draws Markdown and colors code. In the browser its code is a file of its own, downloaded once the first page shows:
//! until then, a text shows as it was typed.

use std::rc::Rc;

use rune::split::SplitSlot;
use rune::{El, Tx, Waker};
use rune_kit::Markdown;
use rune_kit::syntax::{Highlight, Highlighter, lang_for_path};

use crate::route::Route;
use crate::state::State;
use crate::theme::Theme;

/// Reached through a `dyn` only, or its code goes back in the first download.
trait Pen {
    fn draw(&self, t: &Theme, key: &str, text: &str) -> El;
    fn highlight(&self, path: &str, code: &str) -> Rc<[Highlight]>;
    /// Diagrams, formulas and, in the browser, the colors of code are made aside: whether one is done since the
    /// last time.
    fn changed(&mut self) -> bool;
}

struct Full {
    math: rune_kit::math::Client,
    /// The diagrams' module, last seen.
    diagrams: u64,
    /// The colors of code, last seen.
    colors: u64,
}

impl Full {
    fn new(wake: Waker) -> Self {
        let math = rune_kit::math::Client::default();
        math.set_waker(wake.clone());
        let waker = wake.clone();
        rune_kit::syntax::set_web_waker(move || waker());
        rune_kit::mermaid::set_web_waker(move || wake());
        Self { math, diagrams: 0, colors: 0 }
    }
}

impl Pen for Full {
    fn draw(&self, t: &Theme, key: &str, text: &str) -> El {
        Markdown::new(text)
            .key(format!("{key}-markdown"))
            .html_as_text(true)
            .on_link_tx(|s: &mut State, url, tx| {
                if url.starts_with('/') {
                    return s.go(Route::parse(url), tx);
                }
                if tx.open_url(url).is_err() {
                    s.fail(t!("prose.link-unopenable", url = url));
                }
            })
            .build(&t.kit)
    }

    fn highlight(&self, path: &str, code: &str) -> Rc<[Highlight]> {
        lang_for_path(path).map(|lang| Highlighter::builtin().highlight(Some(lang), code)).unwrap_or_default()
    }

    fn changed(&mut self) -> bool {
        let colors = rune_kit::syntax::web_ready_generation();
        let colored = std::mem::replace(&mut self.colors, colors) != colors;
        let diagrams = rune_kit::mermaid::web_ready_generation();
        let loaded = std::mem::replace(&mut self.diagrams, diagrams) != diagrams;
        self.math.changed() | loaded | colored
    }
}

#[rune::split("markdown")]
async fn load(wake: Waker) -> Box<dyn Pen> {
    let pen: Box<dyn Pen> = Box::new(Full::new(wake));
    pen
}

#[derive(Default)]
pub struct Prose {
    pen: Option<SplitSlot<Box<dyn Pen>>>,
    /// Goes up when what is drawn may have changed.
    version: u64,
}

impl Prose {
    pub fn setup(&mut self, wake: Waker) {
        let waker = wake.clone();
        let mut slot = rune::split::slot(move || load(wake.clone()));
        slot.set_waker(waker.clone());
        // The desktop has the code already: nothing to wait for.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(attempt) = rune::lazy::LazySlot::load(&mut slot, 0.0).started_attempt() {
            slot.resolve(attempt, Box::new(Full::new(waker)));
        }
        self.pen = Some(slot);
    }

    /// Asks for the code at the first call, then tells whether what is drawn has changed.
    pub fn poll(&mut self, tx: &mut Tx) -> bool {
        let Some(slot) = &mut self.pen else { return false };
        let loaded = if slot.is_idle() { slot.load(tx) } else { slot.poll(tx) };
        let changed = loaded | slot.value_mut().is_some_and(|pen| pen.changed());
        self.version = self.version.wrapping_add(changed.into());
        changed
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// The colors of some code of the file at `path`. Nothing until the code that knows them is there.
    pub fn highlight(&self, path: &str, code: &str) -> Option<Rc<[Highlight]>> {
        Some(self.pen.as_ref()?.value()?.highlight(path, code))
    }

    /// Nothing until the code is there.
    pub fn draw(&self, t: &Theme, key: &str, text: &str) -> Option<El> {
        Some(self.pen.as_ref()?.value()?.draw(t, key, text))
    }
}
