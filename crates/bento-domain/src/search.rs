use uuid::Uuid;

use crate::{StateCategory, TeamId};

/// What to look for, in the teams a person sees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Search {
    /// Words, in any order, or the identifier of an issue.
    pub text: String,
    /// Only what people of these teams see: the caller checks that the person sees them.
    pub teams: Vec<TeamId>,
    /// Issues, without projects, docs and initiatives.
    pub issues_only: bool,
    /// Only those after this one.
    pub before: Option<Uuid>,
    /// All of them without it.
    pub limit: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub id: Uuid,
    pub title: String,
    pub what: FoundWhat,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FoundWhat {
    /// `identifier`: today's, even when an old one found it.
    Issue {
        identifier: String,
        state: String,
        category: StateCategory,
        /// `#rrggbb`, of the state.
        color: String,
    },
    Project,
    Doc,
    Initiative,
}
