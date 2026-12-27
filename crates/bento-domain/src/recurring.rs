//! Recurring tasks: an issue that comes back on a schedule, once per project of a team (#150). The scheduler fires
//! them; firing only creates issues, as a person would.

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use croner::Cron;
use croner::parser::{CronParser, Seconds, Year};

use crate::{IssueId, LabelId, MemberId, Priority, ProjectId, RecurringTaskId, TeamId, WorkspaceId};

/// When a task fires: a standard cron of 5 fields, read in an IANA time zone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule {
    /// Such as `0 9 * * 1`: minute, hour, day of the month, month, day of the week.
    pub cron: String,
    /// Such as `Europe/Paris`.
    pub time_zone: String,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidSchedule {
    #[error("The schedule is not a cron of 5 fields, such as `0 9 * * 1`: {0}")]
    Cron(String),
    #[error("The time zone is not an IANA name, such as `Europe/Paris`.")]
    TimeZone,
    #[error("This schedule never runs.")]
    Never,
}

impl Schedule {
    fn parse(&self) -> Result<(Cron, Tz), InvalidSchedule> {
        let zone = self.time_zone.parse::<Tz>().map_err(|_| InvalidSchedule::TimeZone)?;
        let cron = CronParser::builder()
            .seconds(Seconds::Disallowed)
            .year(Year::Disallowed)
            .build()
            .parse(&self.cron)
            .map_err(|e| InvalidSchedule::Cron(e.to_string()))?;
        Ok((cron, zone))
    }

    /// The first `count` runs strictly after `after`. A wall-clock time skipped by a change of the clock runs at the
    /// end of the gap; one that happens twice runs once.
    pub fn runs_after(&self, after: DateTime<Utc>, count: usize) -> Result<Vec<DateTime<Utc>>, InvalidSchedule> {
        let (cron, zone) = self.parse()?;
        let runs: Vec<_> = cron.iter_after(after.with_timezone(&zone)).take(count).map(|run| run.to_utc()).collect();
        if runs.is_empty() && count > 0 { Err(InvalidSchedule::Never) } else { Ok(runs) }
    }

    pub fn next_after(&self, after: DateTime<Utc>) -> Result<DateTime<Utc>, InvalidSchedule> {
        self.runs_after(after, 1)?.first().copied().ok_or(InvalidSchedule::Never)
    }
}

/// What each issue of a task starts as.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueTemplate {
    pub title: String,
    /// Markdown.
    pub description: String,
    /// Shared ones, or of the team.
    pub labels: Vec<LabelId>,
    pub priority: Priority,
    /// A member of the team; an agent opens a session on each issue.
    pub assignee: Option<MemberId>,
    /// Copied to each issue.
    pub criteria: Vec<String>,
}

/// What people edit in a recurring task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecurringTaskDetails {
    pub name: String,
    /// Of the team. Empty: all of them, those it joins later too.
    pub projects: Vec<ProjectId>,
    pub template: IssueTemplate,
    pub schedule: Schedule,
    pub paused: bool,
    /// Who hears of what it does.
    pub subscribers: Vec<MemberId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecurringTask {
    pub id: RecurringTaskId,
    pub workspace: WorkspaceId,
    pub team: TeamId,
    pub details: RecurringTaskDetails,
    /// `None` when paused.
    pub next_run_at: Option<DateTime<Utc>>,
    pub created_by: MemberId,
    pub created_at: DateTime<Utc>,
}

/// Why a task fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// It was due; it runs next at this time.
    Schedule(DateTime<Utc>),
    /// Someone asked, out of its schedule: its next run stays.
    RunNow,
}

impl Trigger {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Schedule(_) => "schedule",
            Self::RunNow => "run_now",
        }
    }
}

/// A project that got no issue, because the last one of the task there is still open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Skipped {
    pub project: ProjectId,
    pub open: IssueId,
}

/// What one firing did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fired {
    pub created: Vec<IssueId>,
    pub skipped: Vec<Skipped>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn schedule(cron: &str, time_zone: &str) -> Schedule {
        Schedule { cron: cron.into(), time_zone: time_zone.into() }
    }

    #[test]
    fn runs_follow_the_cron_in_its_time_zone() {
        // 9:00 in Paris is 8:00 UTC in winter. Wednesday the 23rd, after 9:00: the next Monday.
        let weekly = schedule("0 9 * * 1", "Europe/Paris");
        let runs = weekly.runs_after(at("2026-12-23T10:00:00Z"), 2).unwrap();
        assert_eq!(runs, [at("2026-12-28T08:00:00Z"), at("2027-01-04T08:00:00Z")]);
        assert_eq!(
            weekly.next_after(at("2026-12-28T08:00:00Z")).unwrap(),
            at("2027-01-04T08:00:00Z"),
            "strictly after"
        );
    }

    #[test]
    fn a_change_of_the_clock_neither_skips_nor_doubles_a_daily_run() {
        // Paris skips 2:00-3:00 on 2027-03-28 and goes through 2:00-3:00 twice on 2027-10-31.
        let spring = schedule("30 2 * * *", "Europe/Paris").runs_after(at("2027-03-27T12:00:00Z"), 2).unwrap();
        assert_eq!(spring, [at("2027-03-28T01:00:00Z"), at("2027-03-29T00:30:00Z")], "at the end of the gap");
        let autumn = schedule("30 2 * * *", "Europe/Paris").runs_after(at("2027-10-30T12:00:00Z"), 2).unwrap();
        assert_eq!(autumn, [at("2027-10-31T00:30:00Z"), at("2027-11-01T01:30:00Z")], "once");
    }

    #[test]
    fn only_5_fields_and_iana_zones_are_taken() {
        let now = at("2026-12-23T10:00:00Z");
        for bad in ["", "* * * *", "0 0 9 * * 1", "0 9 * * 1 2027", "61 * * * *", "nonsense"] {
            assert!(matches!(schedule(bad, "UTC").runs_after(now, 1), Err(InvalidSchedule::Cron(_))), "{bad}");
        }
        assert_eq!(schedule("0 9 * * 1", "Mars/Olympus").runs_after(now, 1), Err(InvalidSchedule::TimeZone));
        assert_eq!(schedule("0 9 * * 1", "").runs_after(now, 1), Err(InvalidSchedule::TimeZone));
        assert_eq!(schedule("0 0 30 2 *", "UTC").runs_after(now, 1), Err(InvalidSchedule::Never));
    }
}
