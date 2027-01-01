//! What a search over the whole workspace finds.

use serde::{Deserialize, Serialize};

use crate::StateCategory;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SearchPage {
    /// The best first, 50 at most.
    pub results: Vec<SearchResult>,
    /// Send it as `before` to get the following ones. None on the last page.
    pub next: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SearchResult {
    pub kind: SearchKind,
    pub id: String,
    /// Title of the issue or the doc, name of the project or the initiative.
    pub title: String,
    /// Of an issue, such as `ENG-123`.
    pub identifier: Option<String>,
    /// Of an issue.
    pub state: Option<SearchState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum SearchKind {
    Issue,
    Project,
    Doc,
    Initiative,
}

/// The state of an issue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SearchState {
    pub name: String,
    pub category: StateCategory,
    /// `#rrggbb`.
    pub color: String,
}
