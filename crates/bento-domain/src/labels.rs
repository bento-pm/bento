use crate::{LabelGroupId, LabelId, TeamId};

/// A tag on issues. `team`: `None` when the whole workspace shares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub id: LabelId,
    pub team: Option<TeamId>,
    pub details: LabelDetails,
}

/// What people edit in a label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabelDetails {
    pub name: String,
    /// `#rrggbb`, in lower case.
    pub color: String,
    /// Of the same team, or shared as the label is.
    pub group: Option<LabelGroupId>,
}

/// Labels of which an issue holds one at most, such as the kinds of work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabelGroup {
    pub id: LabelGroupId,
    pub team: Option<TeamId>,
    pub name: String,
}
