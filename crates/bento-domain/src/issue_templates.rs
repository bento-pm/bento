//! Templates people pick when they write an issue (ADR-0053).

use crate::{IssueTemplate, IssueTemplateId, TeamId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedTemplate {
    pub id: IssueTemplateId,
    /// None: of the whole workspace.
    pub team: Option<TeamId>,
    pub name: String,
    /// Without what is gone since it was saved: a deleted label, someone who left.
    pub template: IssueTemplate,
    /// The teams whose new issues start from it.
    pub default_for: Vec<TeamId>,
}
