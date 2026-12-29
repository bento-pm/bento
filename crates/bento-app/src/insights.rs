//! Charts the server counts from the events and the client draws: the burn-up of a cycle on its page, and the
//! velocity, cycle time and created and closed issues of a team on its insights page.

use bento_api::{AgentResult, AgentResults, Burnup, CreatedClosed, CycleTime, Team, Velocity};
use rune::{Color, El, ScrollSpec, Shape, Tx, canvas, col, el, row, spacer};

use crate::client::Failure;
use crate::drafts::Place;
use crate::icons;
use crate::route::Route;
use crate::state::State;
use crate::theme::{HAIRLINE, MINI, Theme, UI, UI_MEDIUM, hue, radius};
use crate::ui::{Tone, chevron, label, link, small_button};

#[derive(Default)]
pub struct Insights {
    /// The burn-up of the open cycle, with its id.
    burnup: Option<(String, Burnup)>,
    /// The team whose charts are read.
    team: String,
    velocity: Option<Velocity>,
    cycle_time: Option<CycleTime>,
    created_closed: Option<CreatedClosed>,
    agents: Option<AgentResults>,
    pub error: Option<String>,
}

impl State {
    pub fn insights_route(&self, team: &Team) -> Option<Route> {
        let workspace = self.account()?.current()?.url_key.clone();
        Some(Route::Insights { workspace, key: team.key.clone() })
    }

    pub fn load_burnup(&mut self, cycle: &str) {
        let Some(workspace) = self.workspace_path() else { return };
        let id = cycle.to_owned();
        self.get(&format!("{workspace}/cycles/{id}/burnup"), move |s, read: Result<Burnup, Failure>, _| {
            // Without it the page still lists the issues.
            s.insights.burnup = read.ok().map(|read| (id, read));
        });
    }

    /// Reads the charts of the team in sight.
    pub fn load_insights(&mut self, team: &Team) {
        let Some(workspace) = self.workspace_path() else { return };
        let charts = format!("{workspace}/teams/{}/insights", team.id);
        self.load_ai(Some(&team.id));
        self.insights = Insights { team: team.id.clone(), burnup: self.insights.burnup.take(), ..Insights::default() };
        let team = team.id.clone();
        let fail = |s: &mut State, failure: Failure| s.insights.error = Some(failure.message);
        let ours = move |s: &State| s.insights.team == team;
        let mine = ours.clone();
        self.get(&format!("{charts}/created-closed"), move |s, read: Result<CreatedClosed, Failure>, _| match read {
            Ok(read) if mine(s) => s.insights.created_closed = Some(read),
            Ok(_) => {}
            Err(failure) => fail(s, failure),
        });
        let mine = ours.clone();
        self.get(&format!("{charts}/agents"), move |s, read: Result<AgentResults, Failure>, _| match read {
            Ok(read) if mine(s) => s.insights.agents = Some(read),
            Ok(_) => {}
            Err(failure) => fail(s, failure),
        });
        let mine = ours.clone();
        self.get(&format!("{charts}/cycle-time"), move |s, read: Result<CycleTime, Failure>, _| match read {
            Ok(read) if mine(s) => s.insights.cycle_time = Some(read),
            Ok(_) => {}
            Err(failure) => fail(s, failure),
        });
        self.get(&format!("{charts}/velocity"), move |s, read: Result<Velocity, Failure>, _| match read {
            Ok(read) if ours(s) => s.insights.velocity = Some(read),
            Ok(_) => {}
            Err(failure) => fail(s, failure),
        });
    }
}

impl Insights {
    /// The charts of the team as numbers, for a model to sum up. What agents did is left out: it judges nobody.
    pub fn numbers(&self) -> Option<String> {
        let (velocity, time, flow) =
            (self.velocity.as_ref()?, self.cycle_time.as_ref()?, self.created_closed.as_ref()?);
        serde_json::to_string(&(velocity, time, flow)).ok()
    }
}

/// One line, or one bar of each group, of a chart. `None`: nothing to draw there.
struct Series {
    name: &'static str,
    ink: Color,
    values: Vec<Option<f32>>,
}

fn number(value: f32) -> String {
    if value.fract() == 0.0 { format!("{value:.0}") } else { format!("{value:.1}") }
}

/// `Dec 21`.
fn short(date: &str) -> String {
    crate::list::short_day(date)
}

/// Bars side by side over each label, or lines through them, from 0 to the highest value. Its words say every
/// value, for those who do not see it.
fn chart(t: &Theme, key: &str, title: &str, labels: &[String], series: &[Series], bars: bool) -> El {
    let top = series.iter().flat_map(|s| s.values.iter().flatten()).fold(1.0f32, |top, v| top.max(*v));
    let count = labels.len().max(1) as f32;
    let mut shape =
        Shape::new().view_box(count, top).line([0.0, top], [count, top], 1.0, rune::LineCap::Butt, t.border);
    let width = 0.7 / series.len().max(1) as f32;
    for (at, line) in series.iter().enumerate() {
        let mut run: Vec<[f32; 2]> = Vec::new();
        for (x, value) in line.values.iter().enumerate() {
            let x = x as f32;
            match value {
                Some(v) if bars => {
                    let left = x + 0.15 + width * at as f32;
                    shape = shape.rect([left, top - v, width * 0.9, *v], line.ink);
                }
                Some(v) => run.push([x + 0.5, top - v]),
                None if run.len() == 1 => shape = dot(shape, std::mem::take(&mut run), line.ink, top),
                None => shape = shape.stroke(std::mem::take(&mut run), 2.0, line.ink),
            }
        }
        shape = if run.len() == 1 { dot(shape, run, line.ink, top) } else { shape.stroke(run, 2.0, line.ink) };
    }
    let words = series.iter().map(|line| {
        let values = labels.iter().zip(&line.values).map(|(at, value)| match value {
            Some(value) => format!("{at} {}", number(*value)),
            None => t!("insights.no-value", at = at),
        });
        format!("{}: {}", line.name, values.collect::<Vec<_>>().join(", "))
    });
    let words = format!("{title}. {}.", words.collect::<Vec<_>>().join(". "));
    let legend = series.iter().map(|line| {
        let mark = el().size(8.0, 8.0).radius(2.0).fill(line.ink).a11y_hidden();
        row().gap(6.0).center_y().child(mark).child(label(line.name, MINI, t.text_secondary))
    });
    let named = row()
        .gap(16.0)
        .center_y()
        .flex_wrap()
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .child(label(title.to_owned(), UI_MEDIUM, t.text).wrap().role("heading").level(2))
        .children(legend);
    let heading = row()
        .gap(16.0)
        .child(named)
        .child(label(number(top), MINI.features("'tnum' 1"), t.text_tertiary).a11y_hidden());
    // Under each group of bars when they are few, else at both ends.
    let under = |words: &String| label(words.clone(), MINI, t.text_tertiary);
    let ends = if bars && labels.len() <= 6 {
        let each = labels
            .iter()
            .map(|at| row().grow(1.0).flex_basis(0.0).min_w(0.0).justify_center().child(under(at).truncate()));
        row().children(each).a11y_hidden()
    } else {
        row().children(labels.first().map(under)).child(spacer()).children(labels.last().map(under)).a11y_hidden()
    };
    col()
        .key(key.to_owned())
        .w_full()
        .gap(8.0)
        .px(16.0)
        .py(16.0)
        .radius(radius::CARD)
        .border(HAIRLINE, t.border_solid)
        .child(heading)
        .child(canvas(shape).key(format!("{key}-chart")).w_full().h(140.0).label(words))
        .child(ends)
}

/// A lone value of a line, where there is no line to draw.
fn dot(shape: Shape, run: Vec<[f32; 2]>, ink: Color, top: f32) -> Shape {
    let Some([x, y]) = run.first().copied() else { return shape };
    shape.rect([x - 0.05, y - top / 80.0, 0.1, top / 40.0], ink)
}

/// The burn-up of the open cycle, once it started.
pub fn burnup(s: &State, t: &Theme) -> Option<El> {
    let cycle = s.open_cycle()?;
    let (id, burnup) = s.insights.burnup.as_ref()?;
    if *id != cycle.id || burnup.days.is_empty() {
        return None;
    }
    let labels: Vec<String> = burnup.days.iter().map(|d| short(&d.day)).collect();
    let line = |name, ink, of: fn(&bento_api::Tally) -> u32| Series {
        name,
        ink,
        values: burnup.days.iter().map(|d| Some(of(&d.tally) as f32)).collect(),
    };
    let done = Color::srgb(hue::DONE);
    let issues = [line(t!("insights.scope"), t.text_tertiary, |t| t.issues), line(t!("common.done"), done, |t| t.done)];
    let points =
        [line(t!("insights.scope"), t.text_tertiary, |t| t.points), line(t!("common.done"), done, |t| t.done_points)];
    let mut charts = row()
        .key("cycle-burnup")
        .w_full()
        .gap(16.0)
        .px(16.0)
        .pt(16.0)
        .child(chart(t, "burnup-issues", t!("insights.issues"), &labels, &issues, false).grow(1.0).flex_basis(0.0));
    if burnup.days.iter().any(|d| d.tally.points > 0) {
        charts = charts.child(
            chart(t, "burnup-points", t!("insights.estimates"), &labels, &points, false).grow(1.0).flex_basis(0.0),
        );
    }
    Some(charts)
}

/// A team's charts.
pub fn page(s: &State, t: &Theme) -> El {
    let Some(team) = s.listed_team() else {
        return col()
            .key("insights")
            .grow(1.0)
            .center()
            .child(label(t!("common.loading"), UI, t.text_secondary).role("status"));
    };
    let to = s
        .account()
        .and_then(|account| account.current())
        .map(|workspace| Route::TeamIssues { workspace: workspace.url_key.clone(), key: team.key.clone() });
    let team_name = label(team.name.clone(), UI_MEDIUM, t.text_secondary).key("insights-crumb-team").py(2.5);
    let team_name = match to {
        Some(to) => link(team_name, to),
        None => team_name,
    };
    let header = row()
        .key("insights-header")
        .h(44.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(team_name)
        .child(chevron(t))
        .child(label(t!("route.insights"), UI_MEDIUM, t.text).role("heading").level(1));
    let i = &s.insights;
    let body = if let Some(error) = &i.error {
        let again = small_button(t, t!("insights.try-again"), Tone::Secondary).key("insights-retry");
        let again = again.on_press(|s: &mut State, _: &mut Tx| {
            if let Some(team) = s.listed_team().cloned() {
                s.load_insights(&team);
            }
        });
        let words = label(error.clone(), UI, t.danger_text).wrap().role("alert");
        col().grow(1.0).center().gap(12.0).px(16.0).child(words).child(again)
    } else if i.created_closed.is_none() || i.cycle_time.is_none() || i.velocity.is_none() || i.agents.is_none() {
        col().grow(1.0).center().child(label(t!("insights.loading-charts"), UI, t.text_secondary).role("status"))
    } else {
        let mut charts = col().key("insights-charts").w_full().max_w(960.0).px(24.0).py(24.0).gap(16.0);
        charts = charts
            .children(crate::drafts::button(s, t, Place::Insights).map(|ask| row().ml(-8.0).child(ask)))
            .children(crate::drafts::panel(s, t, &Place::Insights));
        if let Some(velocity) = i.velocity.as_ref().filter(|v| !v.cycles.is_empty()) {
            let labels: Vec<String> =
                velocity.cycles.iter().map(|c| t!("cycles.cycle-number", number = c.number)).collect();
            let bar = |name, ink, of: fn(&bento_api::Tally) -> u32| Series {
                name,
                ink,
                values: velocity.cycles.iter().map(|c| Some(of(&c.tally) as f32)).collect(),
            };
            let series = [
                bar(t!("insights.scope"), t.text_tertiary, |t| t.issues),
                bar(t!("common.done"), Color::srgb(hue::DONE), |t| t.done),
            ];
            charts = charts.child(chart(t, "insights-velocity", t!("insights.velocity"), &labels, &series, true));
        }
        if let Some(times) = &i.cycle_time {
            let labels: Vec<String> = times.weeks.iter().map(|w| short(&w.week)).collect();
            let series = [
                Series {
                    name: t!("insights.cycle-time"),
                    ink: t.started,
                    values: times.weeks.iter().map(|w| w.cycle_days).collect(),
                },
                Series {
                    name: t!("insights.lead-time"),
                    ink: Color::srgb(hue::SECOND),
                    values: times.weeks.iter().map(|w| w.lead_days).collect(),
                },
            ];
            charts =
                charts.child(chart(t, "insights-cycle-time", t!("insights.days-to-complete"), &labels, &series, false));
        }
        if let Some(flow) = &i.created_closed {
            let labels: Vec<String> = flow.weeks.iter().map(|w| short(&w.week)).collect();
            let series = [
                Series {
                    name: t!("insights.created"),
                    ink: t.text_tertiary,
                    values: flow.weeks.iter().map(|w| Some(w.created as f32)).collect(),
                },
                Series {
                    name: t!("insights.closed"),
                    ink: Color::srgb(hue::DONE),
                    values: flow.weeks.iter().map(|w| Some(w.closed as f32)).collect(),
                },
            ];
            charts = charts.child(chart(
                t,
                "insights-created-closed",
                t!("insights.created-closed"),
                &labels,
                &series,
                true,
            ));
        }
        if let Some(results) = i.agents.as_ref().filter(|r| !r.agents.is_empty()) {
            charts = charts.child(agents(t, results));
        }
        col().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).items_center().child(charts)
    };
    let line = el().key("insights-line").h(HAIRLINE).fill(t.border);
    col().key("insights").child(header).child(line).child(body)
}

/// An agent, with its model when its runner said it.
fn named(agent: &AgentResult) -> String {
    agent.model.as_ref().map_or_else(|| agent.name.clone(), |model| format!("{} · {model}", agent.name))
}

/// `8 of 11 (73%)`, or the counts alone under 10.
fn share(count: u32, all: u32) -> String {
    if all == 0 {
        return t!("insights.agents-unknown").to_owned();
    }
    let of = t!("insights.agents-of", count = count, all = all);
    if all < 10 { of } else { format!("{of} ({:.0}%)", f64::from(count) * 100.0 / f64::from(all)) }
}

fn hours(hours: f32) -> String {
    if hours < 1.0 {
        t!("insights.agents-minutes", minutes = format!("{:.0}", hours * 60.0))
    } else {
        t!("insights.agents-hours", hours = number((hours * 10.0).round() / 10.0))
    }
}

/// A word and its figure, on one line.
fn figure(t: &Theme, name: &str, value: String) -> El {
    let words = format!("{name}: {value}");
    row()
        .w_full()
        .max_w(480.0)
        .gap(16.0)
        .child(label(name.to_owned(), UI, t.text_secondary).wrap().grow(1.0).flex_basis(0.0))
        .child(label(value, UI_MEDIUM, t.text))
        .label(words)
}

fn card(t: &Theme, key: String, title: String) -> El {
    col()
        .key(key)
        .w_full()
        .gap(8.0)
        .px(16.0)
        .py(16.0)
        .radius(radius::CARD)
        .border(HAIRLINE, t.border_solid)
        .child(label(title, UI_MEDIUM, t.text).role("heading").level(2))
}

fn agent_card(t: &Theme, at: usize, agent: &AgentResult) -> El {
    let unknown = || t!("insights.agents-unknown").to_owned();
    let sessions = t!(
        "insights.agents-sessions",
        succeeded = agent.succeeded,
        failed = agent.failed,
        canceled = agent.canceled,
        open = agent.open
    );
    let cost = agent.cost_per_merged_micros.and_then(crate::sessions::cost).unwrap_or_else(unknown);
    let mut card = card(t, format!("insights-agent-{at}"), named(agent));
    card = card.child(label(sessions, MINI, t.text_secondary).wrap());
    if !agent.enough {
        card = card.child(
            label(t!("insights.agents-few"), MINI, t.text_secondary).wrap().key(format!("insights-agent-{at}-few")),
        );
    }
    card.child(figure(t, t!("insights.agents-merged-issues"), share(agent.merged, agent.finished)))
        .child(figure(t, t!("insights.agents-first"), share(agent.approved_first, agent.reviewed)))
        .child(figure(t, t!("insights.agents-rounds"), agent.rounds.map_or_else(unknown, number)))
        .child(figure(t, t!("insights.agents-cost"), cost))
        .children(
            (agent.without_cost > 0).then(|| figure(t, t!("insights.agents-no-cost"), agent.without_cost.to_string())),
        )
        .child(figure(t, t!("insights.agents-review"), agent.review_hours.map_or_else(unknown, hours)))
        .child(figure(t, t!("insights.agents-waited"), hours(agent.waited_hours)))
        .child(figure(t, t!("insights.agents-undone"), agent.undone.to_string()))
}

/// What became of the work of each agent, then label by label.
fn agents(t: &Theme, results: &AgentResults) -> El {
    let names: Vec<String> = results.agents.iter().map(named).collect();
    let bar = |name, ink, of: fn(&AgentResult) -> u32| Series {
        name,
        ink,
        values: results.agents.iter().map(|a| Some(of(a) as f32)).collect(),
    };
    let series = [
        bar(t!("insights.agents-finished"), t.text_tertiary, |a| a.finished),
        bar(t!("insights.agents-merged"), Color::srgb(hue::DONE), |a| a.merged),
    ];
    let title = t!("insights.agents", days = results.days);
    let mut labels: Vec<(&str, &str, u32)> = Vec::new();
    for of in results.agents.iter().flat_map(|agent| &agent.labels) {
        match labels.iter_mut().find(|(id, ..)| *id == of.label) {
            Some((.., all)) => *all = all.saturating_add(of.finished),
            None => labels.push((&of.label, &of.name, of.finished)),
        }
    }
    labels.sort_by_key(|(.., all)| std::cmp::Reverse(*all));
    let by_label = labels.iter().map(|(id, name, _)| {
        let lines = results.agents.iter().zip(&names).filter_map(|(agent, name)| {
            let of = agent.labels.iter().find(|of| of.label == *id)?;
            Some(figure(t, name, share(of.merged, of.finished)))
        });
        col()
            .w_full()
            .gap(4.0)
            .pt(8.0)
            .child(label((*name).to_owned(), UI_MEDIUM, t.text).role("heading").level(3))
            .children(lines)
    });
    let by_label = (!labels.is_empty()).then(|| {
        card(t, "insights-agent-labels".to_owned(), t!("insights.agents-labels").to_owned()).children(by_label)
    });
    col()
        .key("insights-agents")
        .w_full()
        .gap(16.0)
        .child(chart(t, "insights-agents-merged", &title, &names, &series, true))
        .child(label(t!("insights.agents-note"), MINI, t.text_secondary).wrap())
        .children(by_label)
        .children(results.agents.iter().enumerate().map(|(at, agent)| agent_card(t, at, agent)))
}

/// The button of a team's header that opens its insights.
pub fn button(s: &State, t: &Theme, team: &Team) -> Option<El> {
    let to = s.insights_route(team)?;
    let button = crate::ui::icon_button(t, &icons::INSIGHTS, t!("route.insights")).hover_fill(t.tertiary_hover);
    Some(link(button.key("team-insights").help(t!("route.insights")), to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_as_few_digits_and_dates_without_their_year() {
        assert_eq!((number(3.0), number(2.54)), ("3".to_owned(), "2.5".to_owned()));
        assert_eq!(short("2026-12-21"), "Dec 21");
        assert_eq!((share(3, 9), share(8, 11)), ("3 of 9".to_owned(), "8 of 11 (73%)".to_owned()));
        assert_eq!((hours(0.5), hours(2.54)), ("30 min".to_owned(), "2.5 h".to_owned()));
    }
}
