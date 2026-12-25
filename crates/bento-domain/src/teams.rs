use crate::{MemberId, TeamId, TeamKey, UserId};

/// A team as one member of its workspace sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Team {
    pub id: TeamId,
    pub details: TeamDetails,
    pub members: i64,
    /// Whether the viewer is in it.
    pub joined: bool,
    /// Whether it works in cycles.
    pub cycles: bool,
    /// Whether what people outside it create waits in its triage queue.
    pub triage: bool,
}

/// What people edit in a team.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamDetails {
    pub key: TeamKey,
    pub name: String,
    /// Only its members and the admins of the workspace see it.
    pub private: bool,
}

/// Someone of the workspace, and whether they are in the team.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamPerson {
    pub id: MemberId,
    /// `None` for an agent or an integration.
    pub user: Option<UserId>,
    pub name: String,
    pub avatar_key: Option<String>,
    pub joined: bool,
}
