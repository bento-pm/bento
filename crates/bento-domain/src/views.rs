use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::{MemberId, SavedViewId, TeamId};

/// A named filter over the issues of a team. Personal: only its owner sees it. Shared: whoever sees the team.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedView {
    pub id: SavedViewId,
    pub team: TeamId,
    pub owner: MemberId,
    pub details: SavedViewDetails,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// What its owner edits.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedViewDetails {
    pub name: String,
    pub shared: bool,
    /// What the clients filter the issues with, as the API describes it: the server checks it before it is saved.
    pub filter: Value,
}
