use crate::WorkflowStateId;

/// What a state means. Teams name their states freely; cycles and statistics read this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// A step an issue goes through in its team.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowState {
    pub id: WorkflowStateId,
    pub name: String,
    pub category: StateCategory,
    /// `#rrggbb`.
    pub color: String,
}

pub struct DefaultState {
    pub name: &'static str,
    pub category: StateCategory,
    pub color: &'static str,
}

/// The states a new team starts with, in order.
pub const DEFAULT_STATES: [DefaultState; 6] = [
    DefaultState { name: "Backlog", category: StateCategory::Backlog, color: "#95a2b3" },
    DefaultState { name: "Todo", category: StateCategory::Unstarted, color: "#e2e2e2" },
    DefaultState { name: "In Progress", category: StateCategory::Started, color: "#f2c94c" },
    DefaultState { name: "In Review", category: StateCategory::Started, color: "#4cb782" },
    DefaultState { name: "Done", category: StateCategory::Completed, color: "#5e6ad2" },
    DefaultState { name: "Canceled", category: StateCategory::Canceled, color: "#95a2b3" },
];
