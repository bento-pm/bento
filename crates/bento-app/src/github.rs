//! The GitHub App of the current workspace, for its admins (ADR-0049): how to make one, and each step checked as it is
//! done on GitHub.

use std::time::Duration;

use bento_api::{
    GitHub, GitHubAccount, GitHubCheck, GitHubProblem, GitHubSetup, GitHubStatus, GitHubStep, NewGitHubApp, rules,
};
use rune::{Autofill, El, TextEdit, Tx, col, row};

use crate::client::{Body, Failure};
use crate::first_steps::step_card;
use crate::preference;
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, field, label, section, setting, small_button};

/// Seconds between two looks while a step waits. Each asks GitHub up to six times, which takes 5000 an hour.
const CHECK_EVERY: f64 = 10.0;

#[derive(Default)]
pub struct Connection {
    /// `None` until the server answers.
    got: Option<GitHub>,
    /// When to look again, in seconds. Infinite while an answer is on its way.
    check_at: Option<f64>,
    organization: TextEdit,
    /// Disconnecting waits for a yes.
    leaving: bool,
}

/// Everything that can be done is. Not before there is an app: the desktop waits for one made in a browser.
fn all_done(got: &GitHub) -> bool {
    got.app.is_some()
        && got.checks.iter().all(|check| matches!(check.status, GitHubStatus::Done | GitHubStatus::Skipped))
}

impl State {
    fn github_path(&self) -> Option<String> {
        Some(format!("{}/github", self.workspace_path()?))
    }

    /// `check_github` then asks for it.
    pub fn open_github(&mut self) {
        self.github = Connection::default();
    }

    /// Looks at the connection, at once then again while someone may be busy on GitHub. `now` is in seconds.
    pub fn check_github(&mut self, now: f64, tx: &mut Tx) {
        if self.route != Route::GitHub || self.github.got.as_ref().is_some_and(all_done) {
            return;
        }
        let due = self.github.check_at.unwrap_or(now);
        if due > now {
            if due.is_finite() {
                tx.wake_after(Duration::from_secs_f64(due - now));
            }
            return;
        }
        let Some(path) = self.github_path() else { return };
        // Not again until it answers.
        self.github.check_at = Some(f64::INFINITY);
        self.get(&path.clone(), move |s, got: Result<GitHub, Failure>, _| {
            if s.route != Route::GitHub || s.github_path() != Some(path) {
                return;
            }
            s.github.check_at = Some(now + CHECK_EVERY);
            match got {
                Ok(got) => s.github.got = Some(got),
                Err(failure) if s.github.got.is_none() && s.notice.is_none() => s.fail(failure.message),
                Err(_) => {}
            }
        });
    }

    fn make_github_app(&mut self, _: &mut Tx) {
        let Some(path) = self.github_path() else { return };
        let typed = self.github.organization.text.trim().to_owned();
        if !typed.is_empty() && !rules::valid_github_login(&typed) {
            return self.fail(rules::GITHUB_LOGIN_INVALID);
        }
        let sent = NewGitHubApp { organization: Some(typed).filter(|name| !name.is_empty()) };
        let then = |s: &mut State, setup: Result<GitHubSetup, Failure>, tx: &mut Tx| match setup {
            // A browser comes back here once done. The desktop stays, and sees it done.
            Ok(setup) => {
                if let Err(e) = preference::leave(&setup.url, tx) {
                    s.fail(e);
                }
            }
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("POST", &format!("{path}/setup"), Body::json(&sent)), then);
    }

    fn disconnect_github(&mut self) {
        let Some(path) = self.github_path() else { return };
        let then = |s: &mut State, gone: Result<(), Failure>, _: &mut Tx| match gone {
            Ok(()) => {
                s.open_github();
                s.done(t!("github.disconnected"));
            }
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("DELETE", &path, Body::None), then);
    }
}

impl Page<'_> {
    pub fn github(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let page = col().child(label(t!("github.intro"), UI, t.text_secondary).wrap().mb(24.0));
        let Some(got) = &s.github.got else {
            return page.child(label(t!("common.loading"), UI, t.text_secondary).role("status"));
        };
        let Some(app) = &got.app else {
            return page.child(if got.ready { self.new_github_app() } else { self.no_instance_key() });
        };
        let now = got.checks.iter().position(|c| !matches!(c.status, GitHubStatus::Done | GitHubStatus::Skipped));
        let steps = got
            .checks
            .iter()
            .enumerate()
            .map(|(at, check)| self.github_step(at, check, now == Some(at), &app.install_url));
        let steps: Vec<El> = steps.collect();
        let said = if now.is_none() { t!("github.all-done") } else { t!("github.checking") };
        let mut page = page
            .child(section(t, &app.name, true))
            .child(label(said, UI, t.text_secondary).wrap().mb(12.0).role("status"))
            .child(col().w_full().gap(8.0).role("list").label(t!("github.steps")).children(steps));
        if !got.accounts.is_empty() {
            let rows: Vec<El> = got.accounts.iter().map(|account| self.github_account(account)).collect();
            page = page.child(section(t, t!("github.repositories"), false)).child(card(t, rows));
        }
        page.child(section(t, t!("github.disconnect"), false)).child(self.leave_github(&app.name))
    }

    fn no_instance_key(&self) -> El {
        let t = self.t;
        let words = col()
            .w_full()
            .px(16.0)
            .py(16.0)
            .gap(4.0)
            .child(label(t!("github.no-key"), UI_MEDIUM, t.text))
            .child(label(t!("github.no-key-help"), UI, t.text_secondary).wrap());
        card(t, [words]).key("github-no-key")
    }

    fn new_github_app(&mut self) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let help = t!("github.organization-help");
        let organization = field(t, "github-organization", t!("github.organization"), &s.github.organization)
            .w(self.control_width())
            .max_len(39)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.github.organization)
            .on_submit(State::make_github_app);
        let steps = [t!("github.how-1"), t!("github.how-2"), t!("github.how-3")];
        let how = steps.iter().zip(1..).map(|(words, at)| label(format!("{at}. {words}"), UI, t.text).wrap());
        let how = col().w_full().px(16.0).py(16.0).gap(8.0).children(how.collect::<Vec<_>>());
        col()
            .key("github-new")
            .child(section(t, t!("github.new"), true))
            .child(card(t, [how, setting(t, t!("github.organization"), help, organization, narrow)]))
            .child(actions().child(self.submit(t!("github.make"), State::make_github_app)))
    }

    /// `install`: where most of what is wrong is put right.
    fn github_step(&self, at: usize, check: &GitHubCheck, now: bool, install: &str) -> El {
        let t = self.t;
        let title = match check.step {
            GitHubStep::App => t!("github.step-app"),
            GitHubStep::Installed => t!("github.step-installed"),
            GitHubStep::Permissions => t!("github.step-permissions"),
            GitHubStep::Repositories => t!("github.step-repositories"),
            GitHubStep::Webhooks => t!("github.step-webhooks"),
        };
        let number = at.saturating_add(1).to_string();
        let (mark, said) = match check.status {
            GitHubStatus::Done => (("✓".to_owned(), t.primary, t.primary_text), t!("steps.done")),
            GitHubStatus::Failed => (("!".to_owned(), t.danger_tint, t.danger_text), t!("github.failed")),
            GitHubStatus::Skipped => (("–".to_owned(), t.tertiary_selected, t.text_secondary), t!("github.skipped")),
            GitHubStatus::Waiting => ((number, t.tertiary_selected, t.text_secondary), t!("steps.to-do")),
        };
        let why =
            why(check).or_else(|| (now && check.step == GitHubStep::Installed).then(|| t!("github.install").into()));
        let why = why.or_else(|| (now && check.step == GitHubStep::Webhooks).then(|| t!("github.no-delivery").into()));
        let body = why.map(|why| {
            let words = label(why, UI, t.text_secondary).wrap();
            let words = if check.status == GitHubStatus::Failed { words.role("alert") } else { words };
            let there = match (check.step, check.problem) {
                (GitHubStep::Installed | GitHubStep::Repositories, None | Some(GitHubProblem::NoRepository)) => {
                    Some(t!("github.choose"))
                }
                (_, Some(GitHubProblem::Suspended | GitHubProblem::PermissionMissing)) => Some(t!("github.open")),
                _ => None,
            };
            let body = col().w_full().gap(12.0).child(words);
            let there = there.map(|name| button(t, name, Tone::Primary, true).key("github-there").role("link"));
            match there {
                Some(there) => body.child(row().child(there.on_press(open(install)))),
                None => body,
            }
        });
        step_card(t, at, mark, title, said, now || check.status == GitHubStatus::Done, body)
    }

    fn github_account(&self, account: &GitHubAccount) -> El {
        let t = self.t;
        let some: Vec<&str> = account.repositories.iter().take(5).map(|r| r.name.as_str()).collect();
        let mut names = some.join(", ");
        let total = usize::try_from(account.total).unwrap_or(usize::MAX);
        if total > some.len() {
            names.push_str(", …");
        }
        let count = tn!("github.count", total);
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(format!("{} · {count}", account.login), UI_MEDIUM, t.text).truncate())
            .child(label(names, MINI, t.text_secondary).wrap());
        let change = small_button(t, t!("github.change"), Tone::Ghost)
            .key(format!("github-account-{}", account.login))
            .label(t!("github.change-of", account = account.login))
            .role("link")
            .on_press(open(&account.url));
        row().w_full().min_h(60.0).py(10.0).px(16.0).gap(12.0).center_y().child(words).child(change)
    }

    fn leave_github(&self, name: &str) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let buttons = if s.github.leaving {
            let cancel = small_button(t, t!("common.cancel"), Tone::Ghost)
                .key("github-stay")
                .on_press(|s: &mut State| s.github.leaving = false);
            let yes = small_button(t, t!("github.disconnect"), Tone::Danger)
                .key("github-leave-confirm")
                .disabled(s.busy)
                .on_press(State::disconnect_github);
            row().gap(8.0).child(cancel).child(yes)
        } else {
            row().child(small_button(t, t!("github.disconnect"), Tone::Secondary).key("github-leave").on_press(
                |s: &mut State, tx: &mut Tx| {
                    tx.focus_when_shown("github-leave-confirm", true);
                    s.github.leaving = true;
                },
            ))
        };
        card(t, [setting(t, name, t!("github.disconnect-help"), buttons, narrow)])
    }
}

/// Opens a page of GitHub beside the app.
fn open(url: &str) -> impl Fn(&mut State, &mut Tx) + use<> {
    let url = url.to_owned();
    move |s: &mut State, tx: &mut Tx| {
        // Looked at again soon after.
        s.github.check_at = s.github.check_at.filter(|at| at.is_infinite());
        if tx.open_url(&url).is_err() {
            s.fail(t!("prose.link-unopenable", url = url));
        }
    }
}

/// What is wrong, and what to do.
fn why(check: &GitHubCheck) -> Option<String> {
    let detail = check.detail.as_deref();
    Some(match check.problem? {
        GitHubProblem::KeyUnreadable => t!("github.key-unreadable").into(),
        GitHubProblem::AppGone => t!("github.app-gone").into(),
        GitHubProblem::Unreachable => match detail {
            Some(status) => t!("github.refused", status = status),
            None => t!("github.unreachable").into(),
        },
        GitHubProblem::Suspended => t!("github.suspended", account = detail.unwrap_or("GitHub")),
        GitHubProblem::PermissionMissing => t!("github.permission-missing", permission = detail.unwrap_or("issues")),
        GitHubProblem::NoRepository => t!("github.no-repository").into(),
        GitHubProblem::NoWebhook => t!("github.no-webhook").into(),
        GitHubProblem::DeliveryFailed => t!("github.delivery-failed", status = detail.unwrap_or("?")),
    })
}
