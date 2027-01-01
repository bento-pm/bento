//! The issues that come from GitHub into the open project (ADR-0049): asking for them, once or for good, and how it goes.

use std::time::Duration;

use bento_api::{
    GitHubSync, GitHubSyncProblem, GitHubSyncStatus, LinkProvider, NewGitHubSync, Project, ProjectGitHub, rules,
};
use rune::{Color, El, Tx, col, el, row, spacer};

use crate::client::{Body, Failure};
use crate::issue::moment;
use crate::palette::encode;
use crate::route::Route;
use crate::state::{State, request};
use crate::theme::{HAIRLINE, MINI, SECTION, Theme, UI, UI_MEDIUM, hue, radius};
use crate::ui::{Tone, button, icon_button, label, small_button};
use crate::{icons, ui};

/// Seconds between two looks while issues come, and once only their changes do.
const SOON: f64 = 2.0;
const LATER: f64 = 60.0;

#[derive(Default)]
pub struct FromGitHub {
    /// `None` until the server answers.
    got: Option<ProjectGitHub>,
    /// When it last looked, in seconds. Infinite while an answer is on its way.
    looked_at: Option<f64>,
    /// The repository just added, whose issues are proposed.
    pub offered: Option<String>,
    asking: Option<Asking>,
    /// The one asked to stop, which waits for a yes.
    stopping: Option<String>,
}

/// What the dialog holds.
struct Asking {
    address: String,
    follow: bool,
    team: String,
    refused: Option<Failure>,
}

/// `owner/name` of a repository on github.com, the only place an app reads.
pub fn on_github(address: &str) -> Option<String> {
    rules::repository(address).ok().filter(|one| one.host == "github.com").map(|one| one.path)
}

fn coming(sync: &GitHubSync) -> bool {
    matches!(sync.status, GitHubSyncStatus::Waiting | GitHubSyncStatus::Running)
}

impl State {
    fn project_github_path(&self) -> Option<String> {
        Some(format!("{}/projects/{}/github", self.workspace_path()?, self.projects.open.as_ref()?.id))
    }

    fn brings_issues(&self) -> bool {
        self.account().and_then(|account| account.current()).is_some_and(bento_api::Workspace::is_admin)
    }

    /// Looks at what comes from GitHub, at once then again while something does. `now` is in seconds.
    pub fn check_project_github(&mut self, now: f64, tx: &mut Tx) {
        let Some(project) = &self.projects.open else { return };
        if !project.repositories.iter().any(|one| one.provider == LinkProvider::Github) {
            return;
        }
        let page = &self.projects.repositories.github;
        let every = match &page.got {
            Some(got) if got.syncs.iter().any(coming) => SOON,
            Some(got) if got.syncs.iter().any(|sync| sync.follow) => LATER,
            Some(_) if page.looked_at.is_some() => return,
            _ => 0.0,
        };
        let due = page.looked_at.map_or(now, |at| at + every);
        if due > now {
            if due.is_finite() {
                tx.wake_after(Duration::from_secs_f64(due - now));
            }
            return;
        }
        let Some(path) = self.project_github_path() else { return };
        self.projects.repositories.github.looked_at = Some(f64::INFINITY);
        self.get(&path.clone(), move |s, got: Result<ProjectGitHub, Failure>, _| {
            if s.project_github_path() != Some(path) {
                return;
            }
            let page = &mut s.projects.repositories.github;
            page.looked_at = Some(now);
            match got {
                Ok(got) => page.got = Some(got),
                // Not at each frame. The dialog asks again.
                Err(_) => _ = page.got.get_or_insert_default(),
            }
        });
    }

    /// Opens the dialog that asks how they come.
    pub fn ask_for_issues(&mut self, address: &str) {
        let Some(project) = &self.projects.open else { return };
        let page = &mut self.projects.repositories.github;
        let known = page.got.iter().flat_map(|got| &got.syncs).find(|sync| sync.address == address);
        let team = known.map(|sync| &sync.team).filter(|team| project.teams.contains(team));
        page.asking = Some(Asking {
            address: address.to_owned(),
            follow: known.is_none_or(|sync| sync.follow),
            team: team.or(project.teams.first()).cloned().unwrap_or_default(),
            refused: None,
        });
        page.offered = None;
        // An admin may have connected GitHub since the page opened.
        if page.got.as_ref().is_some_and(|got| !got.connected) {
            (page.got, page.looked_at) = (None, None);
        }
    }

    fn bring_issues(&mut self) {
        let (Some(path), Some(asking)) = (self.project_github_path(), &self.projects.repositories.github.asking) else {
            return;
        };
        let sent =
            NewGitHubSync { address: asking.address.clone(), team: Some(asking.team.clone()), follow: asking.follow };
        self.send_project_github("POST", &path, Body::json(&sent));
    }

    fn stop_issues(&mut self, address: &str) {
        let Some(path) = self.project_github_path() else { return };
        self.send_project_github("DELETE", &format!("{path}?address={}", encode(address)), Body::None);
    }

    fn send_project_github(&mut self, method: &'static str, path: &str, body: Body) {
        let of = self.project_github_path();
        self.change(request(method, path, body), move |s, got: Result<ProjectGitHub, Failure>, _| {
            if s.project_github_path() != of {
                return;
            }
            let page = &mut s.projects.repositories.github;
            match (got, &mut page.asking) {
                (Ok(got), _) => {
                    page.got = Some(got);
                    (page.asking, page.stopping, page.looked_at) = (None, None, None);
                }
                (Err(failure), Some(asking)) => {
                    let words = failure.message.clone();
                    asking.refused = Some(failure);
                    s.say(words, rune::LiveRegion::Assertive);
                }
                (Err(failure), None) => s.fail(failure.message),
            }
        });
    }
}

/// How the issues of each repository come, and the offer to bring those of the one just added.
pub fn view(s: &State, t: &Theme, project: &Project) -> Option<El> {
    let page = &s.projects.repositories.github;
    let admin = s.brings_issues();
    let syncs = || page.got.iter().flat_map(|got| &got.syncs);
    let mut rows: Vec<El> = syncs().map(|sync| state_of(s, t, sync, admin)).collect();
    let still = |address: &&String| {
        project.repositories.iter().any(|one| one.address == **address)
            && !syncs().any(|sync| sync.address == **address)
    };
    if let Some(address) = page.offered.as_ref().filter(still).filter(|_| admin)
        && let Some(name) = on_github(address)
    {
        rows.push(offer(t, address, &name));
    }
    (!rows.is_empty()).then(|| col().key("project-github").w_full().gap(8.0).children(rows))
}

fn frame(t: &Theme) -> El {
    col().w_full().px(12.0).py(10.0).gap(8.0).radius(radius::CARD).border(HAIRLINE, t.border_solid).fill(t.card)
}

fn offer(t: &Theme, address: &str, name: &str) -> El {
    let address = address.to_owned();
    let bring = small_button(t, t!("project-github.bring"), Tone::Primary)
        .key("project-github-offer")
        .on_press(move |s: &mut State| s.ask_for_issues(&address));
    let close = icon_button(t, &icons::CLOSE, t!("common.close"))
        .key("project-github-offer-close")
        .on_press(|s: &mut State| s.projects.repositories.github.offered = None);
    let words = label(t!("project-github.offer", name = name), UI, t.text).wrap().grow(1.0).min_w(0.0);
    frame(t).child(row().w_full().gap(8.0).center_y().child(words).child(bring).child(close))
}

fn state_of(s: &State, t: &Theme, sync: &GitHubSync, admin: bool) -> El {
    let page = &s.projects.repositories.github;
    let name = sync.repository.as_str();
    let count = usize::try_from(sync.issues).unwrap_or_default();
    let came = tn!("project-github.count", count);
    let total = sync.total.and_then(|total| usize::try_from(total).ok()).filter(|total| *total > 0);
    let failed = sync.status == GitHubSyncStatus::Failed;
    let title = match (sync.status, sync.follow) {
        (GitHubSyncStatus::Failed, _) => t!("project-github.failed", name = name),
        (GitHubSyncStatus::Done, true) => t!("project-github.followed", name = name),
        (GitHubSyncStatus::Done, false) => t!("project-github.imported", name = name),
        _ => t!("project-github.coming", name = name),
    };
    let mut words = match (sync.status, total) {
        (GitHubSyncStatus::Failed, _) => why(sync.problem).to_owned(),
        (GitHubSyncStatus::Done, _) => match &sync.read_at {
            Some(at) => t!("project-github.read", issues = came, at = moment(at)),
            None => came,
        },
        (_, Some(total)) => t!("project-github.progress", done = count.min(total), total = total),
        (_, None) => came,
    };
    if sync.skipped > 0 {
        let left = usize::try_from(sync.skipped).unwrap_or_default();
        words = format!("{words} {}", tn!("project-github.skipped", left));
    }
    let about = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(label(title, UI_MEDIUM, t.text).wrap())
        .child(label(words, MINI, if failed { t.danger_text } else { t.text_secondary }).wrap());
    let line = row().w_full().gap(8.0).center_y().child(about);
    let line = if admin { line.children(actions(s, t, sync)) } else { line };
    let mut state = frame(t).key(format!("project-github-{name}")).child(line);
    if page.stopping.as_ref() == Some(&sync.address) {
        state = state.child(label(t!("project-github.stop-help"), MINI, t.text_secondary).wrap());
    }
    if let Some(total) = total.filter(|_| coming(sync)) {
        // Two parts that grow as what came, and what did not yet. The words above say it.
        let part = |many: usize| f32::from(u16::try_from(many).unwrap_or(u16::MAX));
        let done = count.min(total);
        let bar = row()
            .w_full()
            .h(4.0)
            .radius(2.0)
            .clip_rounded(2.0)
            .fill(t.tertiary_selected)
            .a11y_hidden()
            .child(el().h_full().grow(part(done)).fill(Color::srgb(hue::DONE)))
            .child(el().h_full().grow(part(total.saturating_sub(done))));
        state = state.child(bar);
    }
    state
}

fn actions(s: &State, t: &Theme, sync: &GitHubSync) -> Vec<El> {
    let name = &sync.repository;
    let address = sync.address.clone();
    let confirm = format!("project-github-stop-confirm-{name}");
    if s.projects.repositories.github.stopping.as_ref() == Some(&address) {
        let cancel = small_button(t, t!("common.cancel"), Tone::Ghost)
            .key(format!("project-github-go-on-{name}"))
            .on_press(|s: &mut State| s.projects.repositories.github.stopping = None);
        let yes = small_button(t, t!("project-github.stop"), Tone::Danger)
            .key(confirm)
            .disabled(s.busy)
            .on_press(move |s: &mut State| s.stop_issues(&address));
        return vec![cancel, yes];
    }
    // One that is over is only put away.
    let over = !sync.follow && !coming(sync);
    let words = if over { t!("project-github.hide") } else { t!("project-github.stop") };
    let again = (sync.status == GitHubSyncStatus::Failed).then(|| {
        let address = address.clone();
        small_button(t, t!("project-github.retry"), Tone::Secondary)
            .key(format!("project-github-retry-{name}"))
            .on_press(move |s: &mut State| s.ask_for_issues(&address))
    });
    let stop = small_button(t, words, Tone::Ghost).key(format!("project-github-stop-{name}")).disabled(s.busy);
    let stop = stop.on_press(move |s: &mut State, tx: &mut Tx| {
        if over {
            return s.stop_issues(&address);
        }
        tx.focus_when_shown(confirm.clone(), true);
        s.projects.repositories.github.stopping = Some(address.clone());
    });
    again.into_iter().chain([stop]).collect()
}

fn why(problem: Option<GitHubSyncProblem>) -> &'static str {
    match problem {
        Some(GitHubSyncProblem::NoAccess) => t!("project-github.no-access"),
        Some(GitHubSyncProblem::Unreachable) => t!("project-github.unreachable"),
        Some(GitHubSyncProblem::Team) => t!("project-github.no-team"),
        Some(GitHubSyncProblem::Failed) | None => t!("project-github.broken"),
    }
}

/// The dialog, when it is open.
pub fn dialog(s: &State, t: &Theme, project: &Project, window: (f32, f32)) -> Option<El> {
    let page = &s.projects.repositories.github;
    let asking = page.asking.as_ref()?;
    let title = t!("project-github.title", name = on_github(&asking.address)?);
    let to_settings =
        |words: &str, tone| ui::link(button(t, words, tone, true).key("project-github-connect"), Route::GitHub);
    let (body, action) = match page.got.as_ref().map(|got| got.connected) {
        None => (label(t!("common.loading"), UI, t.text_secondary).role("status"), None),
        Some(false) => (
            label(t!("project-github.not-connected"), UI, t.text_secondary).wrap(),
            Some(to_settings(t!("project-github.connect"), Tone::Primary)),
        ),
        Some(true) => {
            let words = if asking.follow { t!("project-github.sync") } else { t!("project-github.import") };
            let start = button(t, words, Tone::Primary, !s.busy).key("project-github-start");
            (choices(s, t, project, asking), Some(if s.busy { start } else { start.on_press(State::bring_issues) }))
        }
    };
    // Most often, the app does not see it: the assistant is where it is put right.
    let settings = asking.refused.as_ref().filter(|refused| refused.status == 409);
    let settings = settings.map(|_| to_settings(t!("project-github.settings"), Tone::Secondary));
    let close = |s: &mut State| s.projects.repositories.github.asking = None;
    let cancel = button(t, t!("common.cancel"), Tone::Ghost, true).key("project-github-cancel").on_press(close);
    let panel = col()
        .w(480.0_f32.min(window.0 - 32.0))
        .padding(20.0)
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("dialog")
        .label(title.clone())
        .modal(true, close)
        .focus_return(format!("repository-more-{}", asking.address))
        .child(label(title, SECTION, t.title).role("heading").level(2).wrap().mb(12.0))
        .child(body.mb(20.0))
        .child(row().gap(8.0).child(spacer()).child(cancel).children(settings).children(action));
    Some(
        el().key("project-github-dialog")
            .absolute(ui::origin().0, ui::origin().1)
            .size(window.0, window.1)
            .center()
            .fill(t.overlay)
            .child(t.raise_high(panel)),
    )
}

fn choices(s: &State, t: &Theme, project: &Project, asking: &Asking) -> El {
    let way = |follow: bool, key: &str, words: &str, help: &str| {
        choice(t, key.to_owned(), words, help, asking.follow == follow, move |asking| asking.follow = follow)
    };
    let ways = col()
        .gap(4.0)
        .role("radiogroup")
        .label(t!("project-github.menu"))
        .child(way(false, "project-github-once", t!("project-github.once"), t!("project-github.once-help")))
        .child(way(true, "project-github-follow", t!("project-github.follow"), t!("project-github.follow-help")));
    let mut body = col().gap(12.0).child(ways);
    if project.teams.len() > 1 {
        let teams = s.teams.list.iter().flatten().filter(|team| project.teams.contains(&team.id)).map(|team| {
            let id = team.id.clone();
            let key = format!("project-github-team-{id}");
            choice(t, key, &team.name, "", asking.team == id, move |asking| asking.team.clone_from(&id))
        });
        let teams: Vec<El> = teams.collect();
        let name = t!("project-github.team");
        body = body
            .child(label(name, UI_MEDIUM, t.text))
            .child(col().gap(4.0).role("radiogroup").label(name).children(teams));
    }
    body = body.child(label(t!("project-github.covers"), MINI, t.text_secondary).wrap());
    let refused = asking.refused.as_ref();
    body.children(refused.map(|why| label(why.message.clone(), UI, t.danger_text).wrap().key("project-github-refused")))
}

fn choice(t: &Theme, key: String, name: &str, help: &str, on: bool, set: impl Fn(&mut Asking) + 'static) -> El {
    let (width, ink) = if on { (4.0, t.accent) } else { (1.0, t.text_secondary) };
    let dot = el().size(14.0, 14.0).radius(7.0).mt(3.0).border(width, ink);
    let mut words = col().grow(1.0).min_w(0.0).child(label(name, UI, t.text));
    let choice = row()
        .key(key)
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(10.0)
        .radius(radius::CONTROL)
        .role("radio")
        .checked(on)
        .label(format!("{name} {help}").trim_end().to_owned())
        .hover_fill(t.translucent)
        .focus_ring(1.0, -1.0, t.accent);
    if !help.is_empty() {
        words = words.child(label(help, MINI, t.text_secondary).wrap());
    }
    choice.child(dot).child(words).on_press(move |s: &mut State| {
        if let Some(asking) = &mut s.projects.repositories.github.asking {
            set(asking);
            asking.refused = None;
        }
    })
}

/// The line of the menu of a repository. Nothing for one that is not on GitHub, nor to who is not an admin.
pub fn menu_item(s: &State, address: &str) -> Option<rune_kit::MenuItem> {
    on_github(address).filter(|_| s.brings_issues())?;
    let address = address.to_owned();
    Some(
        rune_kit::MenuItem::new(t!("project-github.menu"))
            .key("repository-issues")
            .icon(&icons::ISSUES)
            .on_select(move |s: &mut State| s.ask_for_issues(&address)),
    )
}
