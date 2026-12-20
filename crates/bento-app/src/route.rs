//! The screens and their URLs. The same paths as the HTML pages, so links keep working.

/// Where the server serves the client.
pub const BASE: &str = "/app";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Login,
    Issues,
    Profile,
    Preferences,
    Workspaces,
    NewWorkspace,
    Workspace(String),
    Storage,
    NotFound,
}

impl Route {
    /// Reads an absolute URL or a path.
    pub fn parse(url: &str) -> Self {
        let path = url.split_once("://").map_or(url, |(_, rest)| rest.find('/').map_or("/", |at| &rest[at..]));
        let path = path.split(['?', '#']).next().unwrap_or_default();
        let path = path.strip_prefix(BASE).unwrap_or(path);
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        match parts.as_slice() {
            [] => Self::Issues,
            ["login"] => Self::Login,
            ["settings"] | ["settings", "preferences"] => Self::Preferences,
            ["settings", "profile"] => Self::Profile,
            ["settings", "workspaces"] => Self::Workspaces,
            ["settings", "workspaces", "new"] => Self::NewWorkspace,
            ["settings", "workspaces", id] => Self::Workspace((*id).to_owned()),
            ["settings", "storage"] => Self::Storage,
            _ => Self::NotFound,
        }
    }

    pub fn url(&self) -> String {
        let path = match self {
            Self::Login => "/login",
            Self::Issues | Self::NotFound => "/",
            Self::Profile => "/settings/profile",
            Self::Preferences => "/settings/preferences",
            Self::Workspaces => "/settings/workspaces",
            Self::NewWorkspace => "/settings/workspaces/new",
            Self::Workspace(id) => return format!("{BASE}/settings/workspaces/{id}"),
            Self::Storage => "/settings/storage",
        };
        format!("{BASE}{path}")
    }

    /// The heading of the screen.
    pub fn title(&self) -> &'static str {
        match self {
            Self::Login => "Log in",
            Self::Issues => "My issues",
            Self::Profile => "Profile",
            Self::Preferences => "Preferences",
            Self::Workspaces => "Workspaces",
            Self::NewWorkspace => "Create workspace",
            Self::Workspace(_) => "Workspace",
            Self::Storage => "Storage",
            Self::NotFound => "Page not found",
        }
    }

    pub fn window_title(&self) -> String {
        let title = self.title();
        match self {
            Self::Login | Self::Issues | Self::NotFound => format!("{title} · Bento"),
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
            Route::Profile,
            Route::Preferences,
            Route::Workspaces,
            Route::NewWorkspace,
            Route::Workspace("0199".into()),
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
