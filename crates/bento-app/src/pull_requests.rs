//! Where the issues of a team go along with their pull requests, under its settings (#406).

use bento_api::{PullRequestStates, WorkflowState};
use rune::{El, Tx, col};
use rune_kit::{MenuItem, MenuState};

use crate::client::{Body, Failure};
use crate::list::state_icon;
use crate::route::Route;
use crate::settings::Page;
use crate::state::{State, request};
use crate::theme::UI;
use crate::ui::{Tone, card, label, opens_on, section, setting, small_button};

/// What the team whose settings are open chose. `None` until the server answers.
#[derive(Default)]
pub struct PullRequestForm {
    chosen: Option<PullRequestStates>,
    menus: [MenuState; 3],
    /// Opened when a step is out of `menus`, which cannot happen.
    spare: MenuState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Draft,
    Open,
    Merged,
}

impl Step {
    const ALL: [Self; 3] = [Self::Draft, Self::Open, Self::Merged];

    fn key(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Open => "open",
            Self::Merged => "merged",
        }
    }

    /// Its name and its help.
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::Draft => (t!("pull-requests.draft"), t!("pull-requests.draft-help")),
            Self::Open => (t!("pull-requests.open"), t!("pull-requests.open-help")),
            Self::Merged => (t!("pull-requests.merged"), t!("pull-requests.merged-help")),
        }
    }
}

/// What a step does.
#[derive(Clone, PartialEq, Eq)]
enum Move {
    Nothing,
    /// Completes the issue that the merge closes.
    Completes,
    To(String),
}

fn chosen(states: &PullRequestStates, step: Step) -> Move {
    let state = match step {
        Step::Draft => &states.draft,
        Step::Open => &states.open,
        Step::Merged if states.merged_completes => return Move::Completes,
        Step::Merged => &states.merged,
    };
    state.clone().map_or(Move::Nothing, Move::To)
}

fn choose(states: &mut PullRequestStates, step: Step, to: Move) {
    let completes = to == Move::Completes;
    let state = if let Move::To(id) = to { Some(id) } else { None };
    match step {
        Step::Draft => states.draft = state,
        Step::Open => states.open = state,
        Step::Merged => (states.merged, states.merged_completes) = (state, completes),
    }
}

/// A state deleted since leaves its step with nothing to do, as on the server. No states: not read yet.
fn without_deleted(mut chosen: PullRequestStates, states: &[WorkflowState]) -> PullRequestStates {
    for to in [&mut chosen.draft, &mut chosen.open, &mut chosen.merged] {
        *to = to.take().filter(|id| states.is_empty() || states.iter().any(|state| state.id == *id));
    }
    chosen
}

impl State {
    fn pull_requests_path(&self) -> Option<String> {
        let Route::Team(id) = &self.route else { return None };
        Some(format!("{}/teams/{id}/pull_requests", self.workspace_path()?))
    }

    /// With the team's settings.
    pub fn load_pull_requests(&mut self) {
        self.pull_requests = PullRequestForm::default();
        let Some(path) = self.pull_requests_path() else { return };
        self.get(&path.clone(), move |s, read: Result<PullRequestStates, Failure>, _| {
            if s.pull_requests_path() != Some(path) {
                return;
            }
            match read {
                Ok(read) => s.pull_requests.chosen = Some(read),
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    pub fn save_pull_requests(&mut self, _: &mut Tx) {
        let Route::Team(team) = &self.route else { return };
        let Some((path, chosen)) = self.pull_requests_path().zip(self.pull_requests.chosen.clone()) else { return };
        let chosen = without_deleted(chosen, self.issues.states_of(team));
        self.change(
            request("PUT", &path, Body::json(&chosen)),
            move |s, saved: Result<PullRequestStates, Failure>, _| match saved {
                Ok(saved) if s.pull_requests_path().as_ref() == Some(&path) => {
                    s.pull_requests.chosen = Some(saved);
                    s.done(t!("pull-requests.saved"));
                }
                Ok(_) => {}
                Err(failure) => s.fail(failure.message),
            },
        );
    }
}

impl Page<'_> {
    /// Under a team's settings, for its members and the admins.
    pub fn team_pull_requests(&mut self, team: &str, may_change: bool) -> Option<El> {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let form = &s.pull_requests;
        let states = &without_deleted(form.chosen.clone()?, s.issues.states_of(team));
        let named = |to: &Move| match to {
            Move::Nothing => t!("pull-requests.nothing").to_owned(),
            Move::Completes => t!("pull-requests.completes").to_owned(),
            Move::To(id) => s.issues.state_name(id).unwrap_or(t!("issue.another-status")).to_owned(),
        };
        let mut rows = Vec::new();
        for (at, step) in Step::ALL.into_iter().enumerate() {
            let (name, help) = step.words();
            let key = format!("team-pr-{}", step.key());
            let now = chosen(states, step);
            let item_key = |to: &Move| match to {
                Move::Nothing => format!("{key}-nothing"),
                Move::Completes => format!("{key}-completes"),
                Move::To(id) => format!("{key}-{id}"),
            };
            let mut menu = opens_on(format!("{key}-menu"), item_key(&now)).label(name).gutter(4.0).min_width(200.0);
            if let Some(open) = form.menus.get(at) {
                menu = menu.open_state(open, move |s: &mut State| {
                    let form = &mut s.pull_requests;
                    form.menus.get_mut(at).unwrap_or(&mut form.spare)
                });
            }
            let fixed = [Some(Move::Nothing), (step == Step::Merged).then_some(Move::Completes)];
            let fixed = fixed.into_iter().flatten().map(|to| (to, None));
            let known = s.issues.states_of(team).iter();
            let known =
                known.map(|state| (Move::To(state.id.clone()), Some(state_icon(t, state.category, &state.color))));
            for (to, lead) in fixed.chain(known) {
                let item = MenuItem::new(named(&to)).key(item_key(&to)).checked(to == now);
                let item = if let Some(lead) = lead { item.lead(lead) } else { item };
                menu = menu.item(item.on_select(move |s: &mut State| {
                    if let Some(states) = &mut s.pull_requests.chosen {
                        choose(states, step, to.clone());
                    }
                }));
            }
            let value = named(&now);
            let trigger = small_button(t, &value, Tone::Secondary)
                .key(key.clone())
                .label(t!("pull-requests.step-label", step = name, to = value))
                .description(help)
                .disabled(!may_change);
            rows.push(setting(t, name, help, menu.trigger(trigger).build(&t.kit, self.layer), narrow));
        }
        let mut part = col()
            .key("team-pull-requests")
            .child(section(t, t!("pull-requests.title"), false))
            .child(label(t!("pull-requests.intro"), UI, t.text_secondary).wrap().mb(16.0))
            .child(card(t, rows));
        if may_change {
            let save = self.submit(t!("pull-requests.save"), State::save_pull_requests);
            part = part.child(crate::settings::actions().child(save).key("team-pr-save"));
        }
        Some(part)
    }
}
