//! What agents may spend (#319): the limits of the workspace, on its AI page, and of a team, under its settings. Admins
//! set them.

use bento_api::{Budget, BudgetUse};
use rune::{Autofill, El, TextEdit, Tx, col};
use rune_kit::Switch;

use crate::client::{Body, Failure};
use crate::route::Route;
use crate::settings::Page;
use crate::state::{State, request};
use crate::theme::UI;
use crate::ui::{card, field, label, section, setting};

/// The budget on screen. `None` until the server answers.
#[derive(Default)]
pub struct BudgetForm {
    path: Option<String>,
    session: TextEdit,
    month: TextEdit,
    running: TextEdit,
    priced_only: bool,
    spent_micros: i64,
    runs: i64,
}

/// `12.5` for 12,500,000 millionths.
fn dollars(micros: i64) -> String {
    let text = format!("{}.{:06}", micros.div_euclid(1_000_000), micros.rem_euclid(1_000_000));
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Millionths of what was typed, such as `12.50` or `12,50`. Nothing typed: no limit.
fn micros(text: &str) -> Result<Option<i64>, &'static str> {
    let text = text.trim().trim_start_matches('$').trim_end_matches('$').trim();
    if text.is_empty() {
        return Ok(None);
    }
    let (whole, part) = text.split_once(['.', ',']).unwrap_or((text, ""));
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    let read = (digits(whole) && digits(part) && part.len() <= 6)
        .then(|| format!("{whole}{part:0<6}").parse().ok())
        .flatten()
        .filter(|micros| (1..=bento_api::rules::BUDGET_MICROS_MAX).contains(micros));
    read.map(Some).ok_or(t!("budget.money-invalid"))
}

impl BudgetForm {
    fn new(path: String, read: &BudgetUse) -> Self {
        let Budget { session_micros, month_micros, running, priced_only } = read.budget;
        let money = |micros: Option<i64>| TextEdit::new(micros.map(dollars).unwrap_or_default());
        Self {
            path: Some(path),
            session: money(session_micros),
            month: money(month_micros),
            running: TextEdit::new(running.map(|n| n.to_string()).unwrap_or_default()),
            priced_only,
            spent_micros: read.spent_micros,
            runs: read.running,
        }
    }

    fn budget(&self) -> Result<Budget, &'static str> {
        let running = match self.running.text.trim() {
            "" => None,
            typed => {
                let read = typed.parse().ok().filter(|n| (1..=bento_api::rules::BUDGET_RUNNING_MAX).contains(n));
                Some(read.ok_or(t!("budget.running-invalid"))?)
            }
        };
        Ok(Budget {
            session_micros: micros(&self.session.text)?,
            month_micros: micros(&self.month.text)?,
            running,
            priced_only: self.priced_only,
        })
    }
}

#[cfg(test)]
impl BudgetForm {
    pub fn typed(&mut self, session: &str) {
        self.session = TextEdit::new(session);
    }
}

impl State {
    fn budget_path(&self) -> Option<String> {
        let workspace = self.workspace_path()?;
        match &self.route {
            Route::Team(team) => Some(format!("{workspace}/teams/{team}/budget")),
            Route::Ai => Some(format!("{workspace}/budget")),
            _ => None,
        }
    }

    /// With the settings of a team, or of the workspace's AI.
    pub fn load_budget(&mut self) {
        self.budget = BudgetForm::default();
        let Some(path) = self.budget_path() else { return };
        self.get(&path.clone(), move |s, read: Result<BudgetUse, Failure>, _| {
            if s.budget_path().as_ref() != Some(&path) {
                return;
            }
            match read {
                Ok(read) => s.budget = BudgetForm::new(path, &read),
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    pub fn save_budget(&mut self, _: &mut Tx) {
        let Some(path) = self.budget.path.clone() else { return };
        let budget = match self.budget.budget() {
            Ok(budget) => budget,
            Err(message) => return self.fail(message),
        };
        self.change(
            request("PUT", &path.clone(), Body::json(&budget)),
            move |s, saved: Result<BudgetUse, Failure>, _| match saved {
                Ok(saved) if s.budget_path().as_ref() == Some(&path) => {
                    s.budget = BudgetForm::new(path, &saved);
                    s.done(t!("budget.saved"));
                }
                Ok(_) => {}
                Err(failure) => s.fail(failure.message),
            },
        );
    }
}

impl Page<'_> {
    pub fn budget(&mut self, may_change: bool) -> Option<El> {
        let (s, t, narrow, width) = (self.s, self.t, self.narrow(), self.control_width());
        let form = &s.budget;
        form.path.as_ref()?;
        let input = |key: &str, name: &'static str, edit: &TextEdit| {
            field(t, key, name, edit)
                .w(width.min(120.0))
                .max_len(14)
                .autofill(Autofill::Off)
                .disabled(!may_change)
                .description(t!("budget.empty"))
                .on_submit(State::save_budget)
        };
        let (session, month, running) = (t!("budget.session"), t!("budget.month"), t!("budget.running"));
        let priced_help = t!("budget.priced-only-help");
        let priced = Switch::new(form.priced_only)
            .key("budget-priced-only")
            .label(t!("budget.priced-only"))
            .hide_label()
            .disabled(!may_change)
            .on_toggle(|s: &mut State| s.budget.priced_only = !s.budget.priced_only)
            .build(&t.kit)
            .min_h(24.0)
            .description(priced_help);
        let rows = [
            setting(
                t,
                session,
                t!("budget.session-help"),
                input("budget-session", session, &form.session).on_edit(|s: &mut State| &mut s.budget.session),
                narrow,
            ),
            setting(
                t,
                month,
                t!("budget.month-help"),
                input("budget-month", month, &form.month).on_edit(|s: &mut State| &mut s.budget.month),
                narrow,
            ),
            setting(
                t,
                running,
                t!("budget.running-help"),
                input("budget-running", running, &form.running).on_edit(|s: &mut State| &mut s.budget.running),
                narrow,
            ),
            setting(t, t!("budget.priced-only"), priced_help, priced, false),
        ];
        let spent = crate::sessions::cost(form.spent_micros).unwrap_or_else(|| "$0".to_owned());
        let now = t!("budget.now", spent = spent, count = form.runs);
        let mut part = col()
            .key("budget")
            .child(section(t, t!("budget.title"), false))
            .child(label(t!("budget.intro"), UI, t.text_secondary).wrap().mb(8.0))
            .child(label(now, UI, t.text).wrap().mb(16.0).key("budget-now"))
            .child(card(t, rows));
        if may_change {
            part = part.child(
                crate::settings::actions().child(self.submit(t!("budget.save"), State::save_budget)).key("budget-save"),
            );
        }
        Some(part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_is_typed_in_dollars_and_sent_in_millionths() {
        for (typed, sent) in [("12.50", 12_500_000), ("12,5", 12_500_000), ("$3", 3_000_000), (".01", 10_000)] {
            assert_eq!(micros(typed), Ok(Some(sent)), "{typed}");
        }
        assert_eq!(micros(" "), Ok(None));
        for wrong in ["0", "-1", "a lot", "1.2.3", "0.0000001", "1000001", "99999999999999999999"] {
            assert!(micros(wrong).is_err(), "{wrong}");
        }
        assert_eq!((dollars(12_500_000), dollars(10_000)), ("12.5".to_owned(), "0.01".to_owned()));
    }
}
