//! What became of the work of each agent (#318, ADR-0038): counted from its sessions, and the merge requests and reviews
//! that came of them. Of agents only, never of who reviewed.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};

use crate::insights::median;
use crate::{AgentSessionId, IssueId, LabelId, LinkState, MemberId, SessionStatus, Verdict};

/// Under this many finished issues, a share says nothing.
pub const RESULTS_ENOUGH: u32 = 10;

/// One session that worked on an issue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub id: AgentSessionId,
    pub agent: MemberId,
    pub name: String,
    pub model: Option<String>,
    pub status: SessionStatus,
    /// A runner took it.
    pub taken: bool,
    /// 0: its runner said none.
    pub cost_micros: i64,
    pub follows: Option<AgentSessionId>,
    pub pull_request: Option<String>,
    /// How long it waited for an answer.
    pub waited_seconds: i64,
    pub created_at: DateTime<Utc>,
}

/// A merge request of an issue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub url: String,
    pub session: Option<AgentSessionId>,
    pub state: Option<LinkState>,
    pub undone: bool,
    /// One by commit reviewed, its last verdict and its first time, the first commit first.
    pub reviews: Vec<(Verdict, DateTime<Utc>)>,
}

/// An issue agents worked on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worked {
    pub issue: IssueId,
    pub labels: Vec<LabelId>,
    /// The last one first.
    pub runs: Vec<Run>,
    pub requests: Vec<Request>,
}

/// The results of an agent, with one model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentResult {
    pub name: String,
    pub open: u32,
    pub succeeded: u32,
    pub failed: u32,
    pub canceled: u32,
    /// Ended, by a runner that said no cost.
    pub without_cost: u32,
    /// Issues it worked on.
    pub issues: u32,
    /// Those with nothing left to wait for: no open session of its, nor open merge request.
    pub finished: u32,
    pub merged: u32,
    /// Finished without any merge request.
    pub without_request: u32,
    /// Its merge requests that were reviewed in Bento, and those the first review approved.
    pub reviewed: u32,
    pub approved_first: u32,
    /// The median, of those approved: 1 is at the first review.
    pub rounds: Option<f32>,
    /// All that the finished issues cost, by issue merged. An issue with a session of unknown cost is in neither.
    pub cost_per_merged: Option<i64>,
    /// The median, from the launch to the first review.
    pub review_hours: Option<f32>,
    /// All that the sessions of the finished issues waited for an answer.
    pub waited_hours: f32,
    /// Its merged merge requests that were reverted.
    pub undone: u32,
    /// Finished and merged issues, by label.
    pub labels: BTreeMap<uuid::Uuid, (u32, u32)>,
}

fn add(count: &mut u32, when: bool) {
    *count = count.saturating_add(u32::from(when));
}

/// The runs behind a merge request: those that made it, and those they go on from.
fn behind<'a>(runs: &'a [Run], request: &Request) -> Vec<&'a Run> {
    let mut wanted: Vec<AgentSessionId> = request.session.into_iter().collect();
    let mut found = Vec::new();
    // A run comes before the one it follows.
    for run in runs {
        if wanted.contains(&run.id) || run.pull_request.as_deref() == Some(request.url.as_str()) {
            wanted.extend(run.follows);
            found.push(run);
        }
    }
    found
}

type Group = (MemberId, Option<String>);

#[derive(Default)]
struct Sums {
    rounds: Vec<f32>,
    review_hours: Vec<f32>,
    cost: i64,
    /// Issues merged whose cost is known.
    priced: u32,
}

/// By agent and model, over the issues each first worked on since `since`. A merge request counts for every one with a
/// session behind it: the sum of the lines is more than the team's.
pub fn agent_results(worked: &[Worked], since: DateTime<Utc>) -> Vec<(Group, AgentResult)> {
    let mut all: Vec<(Group, AgentResult, Sums)> = Vec::new();
    for issue in worked {
        let mut groups: Vec<Group> = issue.runs.iter().map(|run| (run.agent, run.model.clone())).collect();
        groups.sort_by(|a, b| (a.0.0, &a.1).cmp(&(b.0.0, &b.1)));
        groups.dedup();
        for group in groups {
            let own = |run: &&Run| run.agent == group.0 && run.model == group.1;
            let runs: Vec<&Run> = issue.runs.iter().filter(own).collect();
            if runs.iter().any(|run| run.created_at < since) {
                continue;
            }
            let at = all.iter().position(|(known, ..)| *known == group).unwrap_or_else(|| {
                all.push((group.clone(), AgentResult::default(), Sums::default()));
                all.len().saturating_sub(1)
            });
            if let Some((_, result, sums)) = all.get_mut(at) {
                result.name = runs.first().map(|run| run.name.clone()).unwrap_or_default();
                count(issue, &runs, result, sums);
            }
        }
    }
    let done = all.into_iter().map(|(group, mut result, sums)| {
        result.rounds = median(sums.rounds);
        result.review_hours = median(sums.review_hours);
        result.cost_per_merged = sums.cost.checked_div(i64::from(sums.priced));
        (group, result)
    });
    let mut done: Vec<(Group, AgentResult)> = done.collect();
    done.sort_by_cached_key(|((agent, model), result)| (result.name.to_lowercase(), agent.0, model.clone()));
    done
}

fn count(issue: &Worked, runs: &[&Run], result: &mut AgentResult, sums: &mut Sums) {
    for run in runs {
        let ended = matches!(run.status, SessionStatus::Succeeded | SessionStatus::Failed);
        add(&mut result.open, run.status.is_open());
        add(&mut result.succeeded, run.status == SessionStatus::Succeeded);
        add(&mut result.failed, run.status == SessionStatus::Failed);
        add(&mut result.canceled, run.status == SessionStatus::Canceled);
        add(&mut result.without_cost, ended && run.cost_micros == 0);
    }
    // Canceled before a runner took it: no one worked.
    if !runs.iter().any(|run| run.taken) {
        return;
    }
    add(&mut result.issues, true);
    let mut requests = Vec::new();
    for request in &issue.requests {
        let behind = behind(&issue.runs, request);
        if !behind.iter().any(|run| runs.contains(run)) {
            continue;
        }
        requests.push(request);
        if let Some((verdict, at)) = request.reviews.first() {
            add(&mut result.reviewed, true);
            add(&mut result.approved_first, *verdict == Verdict::Approved);
            let launched = behind.iter().map(|run| run.created_at).min().filter(|launched| launched <= at);
            let hours = launched.map(|launched| at.signed_duration_since(launched).num_seconds() as f32 / 3600.0);
            sums.review_hours.extend(hours);
        }
        // Each round is one review: the approval ends the last.
        if let Some(sent_back) = request.reviews.iter().position(|(verdict, _)| *verdict == Verdict::Approved) {
            sums.rounds.push(sent_back.saturating_add(1) as f32);
        }
        add(&mut result.undone, request.undone && request.state == Some(LinkState::Merged));
    }
    let is = |state| requests.iter().any(|request| request.state == Some(state));
    let merged = is(LinkState::Merged);
    let waits = requests.iter().any(|request| !matches!(request.state, Some(LinkState::Merged | LinkState::Closed)));
    if runs.iter().any(|run| run.status.is_open()) || (waits && !merged) {
        return;
    }
    add(&mut result.finished, true);
    add(&mut result.merged, merged);
    add(&mut result.without_request, requests.is_empty());
    let silent = |run: &&Run| run.cost_micros == 0 && run.status != SessionStatus::Canceled;
    if !runs.iter().any(silent) {
        add(&mut sums.priced, merged);
        sums.cost = runs.iter().fold(sums.cost, |sum, run| sum.saturating_add(run.cost_micros));
    }
    for run in runs {
        result.waited_hours += run.waited_seconds as f32 / 3600.0;
    }
    for label in &issue.labels {
        let (finished, of_label) = result.labels.entry(label.0).or_default();
        add(finished, true);
        add(of_label, merged);
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;

    fn at(hour: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_000_000, 0).unwrap().checked_add_signed(TimeDelta::hours(hour)).unwrap()
    }

    fn run(agent: MemberId, status: SessionStatus, cost_micros: i64, hour: i64) -> Run {
        Run {
            id: AgentSessionId::new(),
            agent,
            name: "Coder".into(),
            model: None,
            status,
            taken: true,
            cost_micros,
            follows: None,
            pull_request: None,
            waited_seconds: 0,
            created_at: at(hour),
        }
    }

    fn request(session: &Run, state: LinkState, reviews: &[(Verdict, i64)]) -> Request {
        Request {
            url: format!("https://git.example/{}", session.id.0),
            session: Some(session.id),
            state: Some(state),
            undone: false,
            reviews: reviews.iter().map(|(verdict, hour)| (*verdict, at(*hour))).collect(),
        }
    }

    fn worked(runs: Vec<Run>, requests: Vec<Request>) -> Worked {
        Worked { issue: IssueId::new(), labels: vec![], runs, requests }
    }

    fn only(worked: &[Worked]) -> AgentResult {
        let mut all = agent_results(worked, at(0));
        assert_eq!(all.len(), 1);
        all.remove(0).1
    }

    use LinkState::{Closed, Merged, Open};
    use SessionStatus::{Canceled, Failed, Succeeded, Waiting};
    use Verdict::{Approved, ChangesRequested};

    #[test]
    fn two_sessions_on_an_issue_are_one_issue_in_two_rounds() {
        let agent = MemberId::new();
        let first = run(agent, Succeeded, 300, 1);
        let second = Run { follows: Some(first.id), waited_seconds: 1800, ..run(agent, Succeeded, 200, 5) };
        let made = request(&second, Merged, &[(ChangesRequested, 4), (Approved, 7)]);
        let once = run(agent, Succeeded, 100, 1);
        let other = request(&once, Merged, &[(Approved, 2)]);
        let result = only(&[worked(vec![second, first], vec![made]), worked(vec![once], vec![other])]);
        assert_eq!((result.succeeded, result.issues, result.finished, result.merged), (3, 2, 2, 2));
        assert_eq!((result.reviewed, result.approved_first, result.rounds), (2, 1, Some(1.5)));
        assert_eq!((result.cost_per_merged, result.review_hours), (Some(300), Some(2.0)), "from the first launch");
        assert_eq!(result.waited_hours, 0.5);
    }

    #[test]
    fn what_failed_is_paid_by_what_was_merged_and_no_cost_is_not_free() {
        let agent = MemberId::new();
        let good = run(agent, Succeeded, 100, 1);
        let merged = request(&good, Merged, &[]);
        let failed = worked(vec![run(agent, Failed, 900, 2)], vec![]);
        let result = only(&[worked(vec![good], vec![merged]), failed.clone()]);
        assert_eq!((result.finished, result.merged, result.without_request), (2, 1, 1));
        assert_eq!((result.cost_per_merged, result.without_cost), (Some(1000), 0));
        assert_eq!((result.reviewed, result.rounds, result.review_hours), (0, None, None), "merged on the forge");
        assert_eq!(only(&[failed]).cost_per_merged, None, "none was merged");

        let silent = run(agent, Succeeded, 0, 1);
        let merged = request(&silent, Merged, &[]);
        let silent = worked(vec![silent], vec![merged]);
        let result = only(std::slice::from_ref(&silent));
        assert_eq!((result.cost_per_merged, result.without_cost), (None, 1));
        let known = run(agent, Succeeded, 100, 1);
        let merged = request(&known, Merged, &[]);
        let result = only(&[silent, worked(vec![known], vec![merged])]);
        assert_eq!((result.merged, result.cost_per_merged), (2, Some(100)), "it does not lower the others'");
    }

    #[test]
    fn closed_is_finished_and_reopened_no_longer_is() {
        let agent = MemberId::new();
        let done = run(agent, Succeeded, 100, 1);
        let mut issue = worked(vec![done.clone()], vec![request(&done, Closed, &[])]);
        let result = only(std::slice::from_ref(&issue));
        assert_eq!((result.finished, result.merged, result.without_request), (1, 0, 0));
        issue.requests[0].state = Some(Open);
        let result = only(std::slice::from_ref(&issue));
        assert_eq!((result.issues, result.finished), (1, 0), "it may still be merged");
        issue.requests.push(Request { url: "https://git.example/2".into(), ..request(&done, Merged, &[]) });
        assert_eq!(only(&[issue]).merged, 1, "one of the two is enough");
    }

    #[test]
    fn a_merge_counts_for_those_behind_it_only() {
        let [stuck, fixer, helper] = [MemberId::new(), MemberId::new(), MemberId::new()];
        let failed = run(stuck, Failed, 10, 1);
        let begun = run(helper, Succeeded, 20, 2);
        let ended = Run { follows: Some(begun.id), ..run(fixer, Succeeded, 30, 3) };
        let made = Request { undone: true, ..request(&ended, Merged, &[]) };
        let all = agent_results(&[worked(vec![ended, begun, failed], vec![made])], at(0));
        let of = |agent| all.iter().find(|((of, _), _)| *of == agent).map(|(_, r)| (r.finished, r.merged, r.undone));
        assert_eq!((of(stuck), of(helper), of(fixer)), (Some((1, 0, 0)), Some((1, 1, 1)), Some((1, 1, 1))));
    }

    #[test]
    fn models_are_told_apart_and_what_is_not_finished_or_older_is_not_judged() {
        let agent = MemberId::new();
        let of = |model: &str, status| Run { model: Some(model.into()), ..run(agent, status, 5, 1) };
        let label = LabelId::new();
        let labelled = Worked { labels: vec![label], ..worked(vec![of("a", Succeeded)], vec![]) };
        let never = Run { taken: false, ..of("a", Canceled) };
        let older = worked(vec![run(agent, Succeeded, 5, 1), run(agent, Failed, 5, -1)], vec![]);
        let all = agent_results(
            &[labelled, worked(vec![of("b", Waiting)], vec![]), worked(vec![never], vec![]), older],
            at(0),
        );
        assert_eq!(all.len(), 2, "one begun before is left out whole");
        let (a, b) = (&all[0].1, &all[1].1);
        assert_eq!((a.issues, a.finished, a.canceled), (1, 1, 1), "no runner took the other");
        assert_eq!(a.labels.get(&label.0), Some(&(1, 0)));
        assert_eq!((b.open, b.issues, b.finished, b.cost_per_merged), (1, 1, 0, None));
    }
}
