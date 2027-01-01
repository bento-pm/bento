//! Templates people pick when they write an issue.

use serde::{Deserialize, Serialize};

use crate::IssueTemplate;

/// A template with its name, for the issues of a team or of any team of the workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NamedTemplate {
    pub id: String,
    /// Id of its team. None: of the whole workspace.
    pub team: Option<String>,
    pub name: String,
    /// A label deleted since, or someone who left, is no longer in it.
    pub template: IssueTemplate,
    /// Ids of the teams whose new issues start from it, among those one sees.
    pub default_for: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NewNamedTemplate {
    /// 1 to 255 characters, on one line.
    pub name: String,
    /// Id of its team, where it stays. None: the whole workspace, and then its labels are shared ones and its
    /// assignee is any member.
    #[serde(default)]
    pub team: Option<String>,
    pub template: IssueTemplate,
}

/// Fields left out keep their value; `template` is given whole.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct NamedTemplateChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<IssueTemplate>,
}

/// What the new issues of a team start from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DefaultTemplate {
    /// Id of a template of the team or of the workspace. None: an empty issue.
    pub template: Option<String>,
}
