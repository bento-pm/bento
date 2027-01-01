use crate::WorkflowStateId;

/// What a state means. Teams name their states freely; cycles and statistics read this. In the order an issue goes
/// through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StateCategory {
    Backlog,
    Unstarted,
    Started,
    Completed,
    Canceled,
}

impl StateCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Unstarted => "unstarted",
            Self::Started => "started",
            Self::Completed => "completed",
            Self::Canceled => "canceled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Backlog, Self::Unstarted, Self::Started, Self::Completed, Self::Canceled]
            .into_iter()
            .find(|category| category.as_str() == s)
    }
}

/// What Bento itself does with a state, whatever its name and its place (ADR-0051). One state of a team at most has each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateRole {
    /// A `started` one: where an issue goes when an agent opens a merge request for it.
    Review,
    /// A `completed` one: where an issue goes when its merge request is merged, or its run had nothing to do.
    Done,
}

impl StateRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Review => "review",
            Self::Done => "done",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Review, Self::Done].into_iter().find(|role| role.as_str() == s)
    }

    /// The kind of states that may have it.
    pub fn category(self) -> StateCategory {
        match self {
            Self::Review => StateCategory::Started,
            Self::Done => StateCategory::Completed,
        }
    }
}

/// A step an issue goes through in its team.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowState {
    pub id: WorkflowStateId,
    pub name: String,
    pub category: StateCategory,
    /// `#rrggbb`.
    pub color: String,
    pub role: Option<StateRole>,
}

/// A state to add, last of its category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewState {
    pub name: String,
    pub category: StateCategory,
    pub color: String,
}

/// `None` keeps what it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StateChange {
    pub name: Option<String>,
    pub color: Option<String>,
    /// Its place among the states of its category, from 0. Past the end: last.
    pub place: Option<u32>,
    /// Taken from the state that had it.
    pub role: Option<StateRole>,
}

pub struct DefaultState {
    pub name: &'static str,
    pub category: StateCategory,
    pub color: &'static str,
    pub role: Option<StateRole>,
}

/// The states a new team starts with, in order.
pub const DEFAULT_STATES: [DefaultState; 6] = [
    DefaultState { name: "Backlog", category: StateCategory::Backlog, color: "#95a2b3", role: None },
    DefaultState { name: "Todo", category: StateCategory::Unstarted, color: "#e2e2e2", role: None },
    DefaultState { name: "In Progress", category: StateCategory::Started, color: "#f2c94c", role: None },
    DefaultState {
        name: "In Review",
        category: StateCategory::Started,
        color: "#4cb782",
        role: Some(StateRole::Review),
    },
    DefaultState { name: "Done", category: StateCategory::Completed, color: "#5e6ad2", role: Some(StateRole::Done) },
    DefaultState { name: "Canceled", category: StateCategory::Canceled, color: "#95a2b3", role: None },
];
