//! Cycles: the weeks a team works in, one after the other, never overlapping. A team that has them plans some
//! ahead; when one ends, what is not done goes to the next one.

use chrono::{DateTime, Datelike, TimeDelta, Utc, Weekday};

use crate::{CycleId, Progress, TeamId};

/// How a team schedules its cycles. Cycles start at midnight UTC.
// shortcut: UTC midnight for everyone, a time zone per team when teams span continents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CycleSettings {
    /// How long one lasts, 1 to 8.
    pub weeks: u8,
    /// Weeks between two, 0 to 4.
    pub cooldown: u8,
    /// 0 is Monday.
    pub start_day: u8,
    /// How many are planned ahead, 1 to 8.
    pub upcoming: u8,
}

impl Default for CycleSettings {
    /// As Linear starts them: two weeks from Monday, no cooldown, two ahead.
    fn default() -> Self {
        Self { weeks: 2, cooldown: 0, start_day: 0, upcoming: 2 }
    }
}

impl CycleSettings {
    pub fn valid(&self) -> bool {
        (1..=8).contains(&self.weeks) && self.cooldown <= 4 && self.start_day <= 6 && (1..=8).contains(&self.upcoming)
    }

    fn length(&self) -> TimeDelta {
        TimeDelta::weeks(self.weeks.into())
    }

    fn gap(&self) -> TimeDelta {
        TimeDelta::weeks(self.cooldown.into())
    }

    /// Midnight of the last start day, today included.
    fn last_start_day(&self, now: DateTime<Utc>) -> DateTime<Utc> {
        let today = now.date_naive();
        let back = Weekday::try_from(self.start_day).map_or(0, |day| today.weekday().days_since(day));
        let day = today.checked_sub_days(chrono::Days::new(back.into())).unwrap_or(today);
        day.and_hms_opt(0, 0, 0).map_or(now, |midnight| midnight.and_utc())
    }

    /// The cycles to come, current one included if none runs: `last` is the end of the last one that started, and
    /// whether it still runs. One that runs is never moved.
    pub fn plan(&self, now: DateTime<Utc>, last: Option<(DateTime<Utc>, bool)>) -> Vec<(DateTime<Utc>, DateTime<Utc>)> {
        let mut start = match last {
            Some((end, true)) => later(end, self.gap()),
            Some((end, false)) => later(end, self.gap()).max(self.last_start_day(now)),
            None => self.last_start_day(now),
        };
        let count = usize::from(self.upcoming).saturating_add(usize::from(start <= now));
        let mut plan = Vec::with_capacity(count);
        for _ in 0..count {
            let end = later(start, self.length());
            plan.push((start, end));
            start = later(end, self.gap());
        }
        plan
    }
}

/// Weeks after a moment; cycles are years away from the end of time.
fn later(at: DateTime<Utc>, by: TimeDelta) -> DateTime<Utc> {
    at.checked_add_signed(by).unwrap_or(DateTime::<Utc>::MAX_UTC)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cycle {
    pub id: CycleId,
    pub team: TeamId,
    /// 1 for the first of the team.
    pub number: u32,
    pub name: Option<String>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    /// When its unfinished issues went to the next one.
    pub closed_at: Option<DateTime<Utc>>,
    /// How many went then.
    pub moved: u32,
    pub progress: Progress,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    #[test]
    fn cycles_start_on_their_day_and_follow_each_other() {
        // A Wednesday.
        let now = at("2026-12-23T15:00:00Z");
        let settings = CycleSettings { weeks: 1, cooldown: 1, start_day: 0, upcoming: 2 };
        let first = settings.plan(now, None);
        assert_eq!(first.len(), 3, "the current one, and two ahead");
        assert_eq!(first[0], (at("2026-12-21T00:00:00Z"), at("2026-12-28T00:00:00Z")));
        assert_eq!(first[1].0, at("2027-01-04T00:00:00Z"), "after a week of cooldown");
        // One runs: the plan starts after it, and none is current.
        let next = settings.plan(now, Some((at("2026-12-28T00:00:00Z"), true)));
        assert_eq!(next.len(), 2);
        assert_eq!(next[0].0, at("2027-01-04T00:00:00Z"));
        // The last ended long ago: a new one starts on the last start day.
        let again = settings.plan(now, Some((at("2026-01-05T00:00:00Z"), false)));
        assert_eq!(again[0].0, at("2026-12-21T00:00:00Z"));
        // It ended yesterday: the cooldown comes first, and none is current until the next start.
        let soon = settings.plan(now, Some((at("2026-12-22T00:00:00Z"), false)));
        assert_eq!(soon[0].0, at("2026-12-29T00:00:00Z"));
        assert_eq!(soon.len(), 2);
        assert!(!CycleSettings { weeks: 9, ..settings }.valid());
    }
}
