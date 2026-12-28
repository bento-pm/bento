/// What agents may spend, in a team or in the whole workspace. Money is in millionths of a US dollar, as the runners say
/// it: this stops accidents, not a runner that lies. `None`: no limit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Budget {
    /// Past it, a session is canceled.
    pub session_micros: Option<i64>,
    /// Past it, no session opens nor starts until the next month, in UTC.
    pub month_micros: Option<i64>,
    /// How many sessions run at once: the others wait.
    pub running: Option<i32>,
    /// Refuses an agent whose last session that succeeded said no cost.
    pub priced_only: bool,
}

/// A budget, with what counts against it now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BudgetUse {
    pub budget: Budget,
    /// By the sessions opened this month.
    pub spent_micros: i64,
    pub running: i64,
}
