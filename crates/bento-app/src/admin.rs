//! The settings only admins open, or nearly: the agents, the way to a first one, and the recurring tasks and templates of teams. In
//! the browser their code is a file of its own, as `prose`: nobody else downloads it.

use rune::split::SplitSlot;
use rune::{El, Tx, Waker, col};

use crate::route::Route;
use crate::settings::Page;
use crate::state::State;
use crate::theme::UI;
use crate::ui::{Tone, label, small_button};

/// Reached through a `dyn` only, or its code goes back in the first download.
trait Screens {
    fn draw(&self, page: &mut Page) -> El;
}

struct All;

impl Screens for All {
    fn draw(&self, page: &mut Page) -> El {
        match &page.s.route {
            Route::Storage => page.storage(),
            Route::Email => page.email(),
            Route::RecurringTasks(_) => page.recurring_tasks(),
            Route::Templates => page.templates_page(),
            Route::SignIn => page.providers(),
            Route::Webhooks => page.webhooks(),
            Route::GitHub => page.github(),
            Route::Ai => page.ai_settings(),
            Route::Agents => page.agents(),
            Route::Runners => page.runners(),
            Route::Extensions => page.extensions(),
            Route::FirstSteps | Route::Issues => page.first_steps(),
            _ => page.merge_rules(),
        }
    }
}

#[rune::split("admin")]
async fn load() -> Box<dyn Screens> {
    let all: Box<dyn Screens> = Box::new(All);
    all
}

#[derive(Default)]
pub struct Admin(Option<SplitSlot<Box<dyn Screens>>>);

impl Admin {
    pub fn setup(&mut self, wake: Waker) {
        let mut slot = rune::split::slot(load);
        slot.set_waker(wake);
        // The desktop has the code already: nothing to wait for.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(attempt) = rune::lazy::LazySlot::load(&mut slot, 0.0).started_attempt() {
            slot.resolve(attempt, Box::new(All));
        }
        self.0 = Some(slot);
    }

    /// Asks for the code once one of its screens is open. Whether it came, or cannot.
    pub fn poll(&mut self, wanted: bool, tx: &mut Tx) -> bool {
        let Some(slot) = &mut self.0 else { return false };
        if !slot.is_idle() { slot.poll(tx) } else { wanted && slot.load(tx) }
    }
}

/// The settings that are here; the first steps are too.
pub fn is_admin(route: &Route) -> bool {
    matches!(
        route,
        Route::Storage
            | Route::Email
            | Route::SignIn
            | Route::Webhooks
            | Route::GitHub
            | Route::Ai
            | Route::Agents
            | Route::Runners
            | Route::MergeRules
            | Route::Extensions
            | Route::RecurringTasks(_)
            | Route::Templates
    )
}

impl Page<'_> {
    pub fn admin(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let slot = s.admin.0.as_ref();
        if let Some(screens) = slot.and_then(|slot| slot.value()) {
            return screens.draw(self);
        }
        if slot.is_some_and(|slot| slot.is_failed()) {
            let again = small_button(t, t!("admin.try-again"), Tone::Secondary).key("admin-again").on_press(
                |s: &mut State, tx: &mut Tx| {
                    if let Some(slot) = &mut s.admin.0 {
                        slot.retry(tx);
                    }
                },
            );
            let why = label(t!("admin.not-loaded"), UI, t.text_secondary).wrap().role("alert");
            return col().gap(12.0).items_start().child(why).child(again);
        }
        label(t!("common.loading"), UI, t.text_secondary).role("status")
    }
}
