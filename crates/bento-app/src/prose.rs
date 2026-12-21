//! What draws Markdown. In the browser its code is a file of its own, downloaded once the first page shows:
//! until then, a text shows as it was typed.

use rune::split::SplitSlot;
use rune::{El, Tx, Waker};
use rune_kit::Markdown;

use crate::route::Route;
use crate::state::State;
use crate::theme::Theme;

/// Reached through a `dyn` only, or its code goes back in the first download.
trait Pen {
    fn draw(&self, t: &Theme, key: &str, text: &str) -> El;
    /// Diagrams and formulas are drawn aside: whether one is done since the last time.
    fn changed(&mut self) -> bool;
}

struct Full {
    math: rune_kit::math::Client,
    /// The diagrams' module, last seen.
    diagrams: u64,
}

impl Full {
    fn new(wake: Waker) -> Self {
        let math = rune_kit::math::Client::default();
        math.set_waker(wake.clone());
        rune_kit::mermaid::set_web_waker(move || wake());
        Self { math, diagrams: 0 }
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
                    s.fail(format!("This link cannot be opened: {url}"));
                }
            })
            .build(&t.kit)
    }

    fn changed(&mut self) -> bool {
        let diagrams = rune_kit::mermaid::web_ready_generation();
        let loaded = std::mem::replace(&mut self.diagrams, diagrams) != diagrams;
        self.math.changed() | loaded
    }
}

#[rune::split("markdown")]
async fn load(wake: Waker) -> Box<dyn Pen> {
    let pen: Box<dyn Pen> = Box::new(Full::new(wake));
    pen
}

#[derive(Default)]
pub struct Prose(Option<SplitSlot<Box<dyn Pen>>>);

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
        self.0 = Some(slot);
    }

    /// Asks for the code at the first call, then tells whether what is drawn has changed.
    pub fn poll(&mut self, tx: &mut Tx) -> bool {
        let Some(slot) = &mut self.0 else { return false };
        let loaded = if slot.is_idle() { slot.load(tx) } else { slot.poll(tx) };
        loaded | slot.value_mut().is_some_and(|pen| pen.changed())
    }

    /// Nothing until the code is there.
    pub fn draw(&self, t: &Theme, key: &str, text: &str) -> Option<El> {
        Some(self.0.as_ref()?.value()?.draw(t, key, text))
    }
}
