//! The screens and their URLs. The server answers each of them with the page that starts the client.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Login,
    /// The issues assigned to the signed-in person.
    Issues,
    CreatedIssues,
    /// The URL key of a workspace, and the key of one of its teams.
    TeamIssues {
        workspace: String,
        key: String,
    },
    Profile,
    Preferences,
    Workspaces,
    NewWorkspace,
    Workspace(String),
    Teams,
    NewTeam,
    Team(String),
    Storage,
    NotFound,
}

impl Route {
    /// Reads an absolute URL or a path.
    pub fn parse(url: &str) -> Self {
        let path = url.split_once("://").map_or(url, |(_, rest)| rest.find('/').map_or("/", |at| &rest[at..]));
        let path = path.split(['?', '#']).next().unwrap_or_default();
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        match parts.as_slice() {
            [] => Self::Issues,
            ["login"] => Self::Login,
            ["settings"] | ["settings", "preferences"] => Self::Preferences,
            ["settings", "profile"] => Self::Profile,
            ["settings", "workspaces"] => Self::Workspaces,
            ["settings", "workspaces", "new"] => Self::NewWorkspace,
            ["settings", "workspaces", id] => Self::Workspace((*id).to_owned()),
            ["settings", "teams"] => Self::Teams,
            ["settings", "teams", "new"] => Self::NewTeam,
            ["settings", "teams", id] => Self::Team((*id).to_owned()),
            ["settings", "storage"] => Self::Storage,
            ["my-issues", "created"] => Self::CreatedIssues,
            [workspace, "team", key] => {
                Self::TeamIssues { workspace: (*workspace).to_owned(), key: key.to_uppercase() }
            }
            _ => Self::NotFound,
        }
    }

    /// Whether the screen is a list of issues.
    pub fn is_list(&self) -> bool {
        matches!(self, Self::Issues | Self::CreatedIssues | Self::TeamIssues { .. })
    }

    pub fn url(&self) -> String {
        let path = match self {
            Self::Login => "/login",
            Self::Issues | Self::NotFound => "/",
            Self::CreatedIssues => "/my-issues/created",
            Self::TeamIssues { workspace, key } => return format!("/{workspace}/team/{key}"),
            Self::Profile => "/settings/profile",
            Self::Preferences => "/settings/preferences",
            Self::Workspaces => "/settings/workspaces",
            Self::NewWorkspace => "/settings/workspaces/new",
            Self::Workspace(id) => return format!("/settings/workspaces/{id}"),
            Self::Teams => "/settings/teams",
            Self::NewTeam => "/settings/teams/new",
            Self::Team(id) => return format!("/settings/teams/{id}"),
            Self::Storage => "/settings/storage",
        };
        path.to_owned()
    }

    /// The heading of the screen.
    pub fn title(&self) -> &'static str {
        match self {
            Self::Login => "Log in",
            Self::Issues | Self::CreatedIssues => "My issues",
            Self::TeamIssues { .. } => "Issues",
            Self::Profile => "Profile",
            Self::Preferences => "Preferences",
            Self::Workspaces => "Workspaces",
            Self::NewWorkspace => "Create workspace",
            Self::Workspace(_) => "Workspace",
            Self::Teams => "Teams",
            Self::NewTeam => "Create team",
            Self::Team(_) => "Team",
            Self::Storage => "Storage",
            Self::NotFound => "Page not found",
        }
    }

    pub fn window_title(&self) -> String {
        let title = self.title();
        match self {
            Self::TeamIssues { key, .. } => format!("{key} · {title} · Bento"),
            Self::Login | Self::Issues | Self::CreatedIssues | Self::NotFound => format!("{title} · Bento"),
            _ => format!("{title} · Settings · Bento"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_screen_has_its_url() {
        for route in [
            Route::Login,
            Route::Issues,
            Route::CreatedIssues,
            Route::TeamIssues { workspace: "acme".into(), key: "ENG".into() },
            Route::Profile,
            Route::Preferences,
            Route::Workspaces,
            Route::NewWorkspace,
            Route::Workspace("0199".into()),
            Route::Teams,
            Route::NewTeam,
            Route::Team("0199".into()),
            Route::Storage,
        ] {
            assert_eq!(Route::parse(&route.url()), route);
            assert_eq!(Route::parse(&format!("https://bento.example{}?saved=1#top", route.url())), route);
        }
        assert_eq!(Route::parse("/settings"), Route::Preferences);
        assert_eq!(Route::parse("https://bento.example"), Route::Issues);
        assert_eq!(Route::parse("/settings/billing"), Route::NotFound);
    }
}
