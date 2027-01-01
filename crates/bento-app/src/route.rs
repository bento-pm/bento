//! The screens and their URLs. The server answers each of them with the page that starts the client.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Login,
    /// Asks for a link to choose a new password.
    ForgotPassword,
    /// The link sent by email, with its token: it opens signed out too.
    ResetPassword(String),
    /// Asks for an account, when the server lets people sign up.
    SignUp,
    /// The link sent to confirm the email of a sign-up, with its token.
    ConfirmSignUp(String),
    /// The link sent to a new email, for the account that asked.
    ConfirmEmail(String),
    /// A sign-in with a provider that asks before it takes an account.
    LinkAccount,
    /// What the signed-in person is told about, in the current workspace.
    Inbox,
    /// What needs them (#307).
    Attention,
    /// The issues assigned to the signed-in person.
    Issues,
    CreatedIssues,
    /// The URL key of a workspace, and the key of one of its teams.
    TeamIssues {
        workspace: String,
        key: String,
    },
    /// A member of a workspace: the URL key of the workspace, the id of their membership, and which of their issues.
    Person {
        workspace: String,
        member: String,
        tab: PersonTab,
    },
    /// A saved view: the URL key of the workspace and the id of the view.
    View {
        workspace: String,
        id: String,
    },
    /// The URL key of a workspace, and what its members call one of its issues: `ENG-123`.
    Issue {
        workspace: String,
        identifier: String,
    },
    /// Where a merge request of an issue is decided on (#308). An empty `url`: the first one open.
    Review {
        workspace: String,
        identifier: String,
        url: String,
    },
    /// The projects of the teams they see.
    Projects,
    /// The goals above projects.
    Initiatives,
    Initiative {
        workspace: String,
        id: String,
    },
    /// The pages of the workspace.
    Docs,
    Doc {
        workspace: String,
        id: String,
    },
    /// `/search?q={words}`: what these words find in the workspace.
    Search(String),
    /// The URL key of a workspace and the id of one of its projects: its overview, or its issues.
    Project {
        workspace: String,
        id: String,
        issues: bool,
    },
    /// The cycles of a team: the URL key of the workspace and the key of the team.
    Cycles {
        workspace: String,
        key: String,
    },
    /// The charts of a team: the URL key of the workspace and the key of the team.
    Insights {
        workspace: String,
        key: String,
    },
    /// One cycle of a team and its issues, by its number.
    Cycle {
        workspace: String,
        key: String,
        number: u32,
    },
    Profile,
    Preferences,
    Workspaces,
    NewWorkspace,
    Workspace(String),
    Teams,
    NewTeam,
    Team(String),
    /// The recurring tasks of a team, by its id.
    RecurringTasks(String),
    Labels,
    /// The templates of issues.
    Templates,
    /// The people of the current workspace.
    Members,
    /// The keys programs use the current workspace with.
    ApiKeys,
    /// The applications the signed-in member let act as them over OAuth, in the current workspace.
    ConnectedApps,
    /// Where they are signed in. Not the sessions of agents.
    OpenSessions,
    /// `/oauth/consent?request={token}`: an application asks to act as the signed-in person.
    Consent(String),
    /// Where the events of the current workspace are sent.
    Webhooks,
    /// The GitHub App of the current workspace.
    GitHub,
    /// How the workspace runs AI, for its admins.
    Ai,
    /// The members of the current workspace that are programs.
    Agents,
    Runners,
    /// The way to a first agent, in a workspace that has none yet.
    FirstSteps,
    /// What may merge without a person, for its admins.
    MergeRules,
    Extensions,
    Storage,
    /// How the server sends email.
    Email,
    /// The providers people of this server sign in with.
    SignIn,
    /// The link of an invitation, with its token: it opens signed out too.
    Invite(String),
    NotFound,
}

/// The issues of a member: assigned to them, created by them, or where they are mentioned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PersonTab {
    Assigned,
    Created,
    Mentioned,
}

impl PersonTab {
    pub fn all() -> [(Self, &'static str); 3] {
        [
            (Self::Assigned, t!("route.tab-assigned")),
            (Self::Created, t!("route.tab-created")),
            (Self::Mentioned, t!("route.tab-mentioned")),
        ]
    }

    /// What the server calls it.
    pub fn role(self) -> &'static str {
        match self {
            Self::Assigned => "assignee",
            Self::Created => "creator",
            Self::Mentioned => "mentioned",
        }
    }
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
            ["forgot-password"] => Self::ForgotPassword,
            ["reset-password", token] => Self::ResetPassword((*token).to_owned()),
            ["sign-up"] => Self::SignUp,
            ["sign-up", token] => Self::ConfirmSignUp((*token).to_owned()),
            ["confirm-email", token] => Self::ConfirmEmail((*token).to_owned()),
            ["link-account"] => Self::LinkAccount,
            ["inbox"] => Self::Inbox,
            ["needs-you"] => Self::Attention,
            ["first-steps"] => Self::FirstSteps,
            ["projects"] => Self::Projects,
            ["initiatives"] => Self::Initiatives,
            ["docs"] => Self::Docs,
            ["search"] => Self::Search(query_value(url, "q").unwrap_or_default()),
            [workspace, "initiative", id] => {
                Self::Initiative { workspace: (*workspace).to_owned(), id: (*id).to_owned() }
            }
            [workspace, "doc", id] => Self::Doc { workspace: (*workspace).to_owned(), id: (*id).to_owned() },
            ["settings"] | ["settings", "preferences"] => Self::Preferences,
            ["settings", "profile"] => Self::Profile,
            ["settings", "workspaces"] => Self::Workspaces,
            ["settings", "workspaces", "new"] => Self::NewWorkspace,
            ["settings", "workspaces", id] => Self::Workspace((*id).to_owned()),
            ["settings", "teams"] => Self::Teams,
            ["settings", "teams", "new"] => Self::NewTeam,
            ["settings", "teams", id] => Self::Team((*id).to_owned()),
            ["settings", "teams", id, "recurring-tasks"] => Self::RecurringTasks((*id).to_owned()),
            ["settings", "labels"] => Self::Labels,
            ["settings", "templates"] => Self::Templates,
            ["settings", "members"] => Self::Members,
            ["settings", "api-keys"] => Self::ApiKeys,
            ["settings", "connected-apps"] => Self::ConnectedApps,
            ["settings", "open-sessions"] => Self::OpenSessions,
            ["oauth", "consent"] => Self::Consent(query_value(url, "request").unwrap_or_default()),
            ["settings", "webhooks"] => Self::Webhooks,
            ["settings", "github"] => Self::GitHub,
            ["settings", "ai"] => Self::Ai,
            ["settings", "agents"] => Self::Agents,
            ["settings", "runners"] => Self::Runners,
            ["settings", "merge-rules"] => Self::MergeRules,
            ["settings", "extensions"] => Self::Extensions,
            ["settings", "storage"] => Self::Storage,
            ["settings", "email"] => Self::Email,
            ["settings", "sign-in"] => Self::SignIn,
            ["invite", token] => Self::Invite((*token).to_owned()),
            ["my-issues", "created"] => Self::CreatedIssues,
            [workspace, "team", key] => {
                Self::TeamIssues { workspace: (*workspace).to_owned(), key: key.to_uppercase() }
            }
            [workspace, "team", key, "cycles"] => {
                Self::Cycles { workspace: (*workspace).to_owned(), key: key.to_uppercase() }
            }
            [workspace, "team", key, "insights"] => {
                Self::Insights { workspace: (*workspace).to_owned(), key: key.to_uppercase() }
            }
            [workspace, "team", key, "cycle", number] => match number.parse() {
                Ok(number) => Self::Cycle { workspace: (*workspace).to_owned(), key: key.to_uppercase(), number },
                Err(_) => Self::NotFound,
            },
            [workspace, "project", id] => {
                Self::Project { workspace: (*workspace).to_owned(), id: (*id).to_owned(), issues: false }
            }
            [workspace, "project", id, "issues"] => {
                Self::Project { workspace: (*workspace).to_owned(), id: (*id).to_owned(), issues: true }
            }
            [workspace, "people", member, rest @ ..] => {
                let tab = match rest {
                    [] => PersonTab::Assigned,
                    ["created"] => PersonTab::Created,
                    ["mentioned"] => PersonTab::Mentioned,
                    _ => return Self::NotFound,
                };
                Self::Person { workspace: (*workspace).to_owned(), member: (*member).to_owned(), tab }
            }
            [workspace, "view", id] => Self::View { workspace: (*workspace).to_owned(), id: (*id).to_owned() },
            [workspace, "issue", identifier] => {
                Self::Issue { workspace: (*workspace).to_owned(), identifier: identifier.to_uppercase() }
            }
            [workspace, "issue", identifier, "review"] => Self::Review {
                workspace: (*workspace).to_owned(),
                identifier: identifier.to_uppercase(),
                url: query_value(url, "of").unwrap_or_default(),
            },
            _ => Self::NotFound,
        }
    }

    /// Whether the screen goes beside the sidebar of the workspace.
    pub fn in_shell(&self) -> bool {
        matches!(
            self,
            Self::Inbox
                | Self::Attention
                | Self::FirstSteps
                | Self::Issues
                | Self::CreatedIssues
                | Self::TeamIssues { .. }
                | Self::View { .. }
                | Self::Person { .. }
                | Self::Issue { .. }
                | Self::Review { .. }
                | Self::Projects
                | Self::Project { .. }
                | Self::Initiatives
                | Self::Initiative { .. }
                | Self::Docs
                | Self::Doc { .. }
                | Self::Search(_)
                | Self::Cycles { .. }
                | Self::Cycle { .. }
                | Self::Insights { .. }
        )
    }

    /// Its page, or the one of a review of it.
    pub fn is_issue(&self) -> bool {
        matches!(self, Self::Issue { .. } | Self::Review { .. })
    }

    pub fn is_initiative(&self) -> bool {
        matches!(self, Self::Initiative { .. })
    }

    pub fn is_doc(&self) -> bool {
        matches!(self, Self::Doc { .. })
    }

    /// The URL key of the workspace the screen is in, when the URL says it.
    pub fn workspace(&self) -> Option<&str> {
        match self {
            Self::TeamIssues { workspace, .. }
            | Self::View { workspace, .. }
            | Self::Person { workspace, .. }
            | Self::Issue { workspace, .. }
            | Self::Review { workspace, .. }
            | Self::Project { workspace, .. }
            | Self::Initiative { workspace, .. }
            | Self::Doc { workspace, .. }
            | Self::Cycles { workspace, .. }
            | Self::Cycle { workspace, .. }
            | Self::Insights { workspace, .. } => Some(workspace),
            _ => None,
        }
    }

    pub fn url(&self) -> String {
        let path = match self {
            Self::Login => "/login",
            Self::ForgotPassword => "/forgot-password",
            Self::ResetPassword(token) => return format!("/reset-password/{token}"),
            Self::SignUp => "/sign-up",
            Self::ConfirmSignUp(token) => return format!("/sign-up/{token}"),
            Self::ConfirmEmail(token) => return format!("/confirm-email/{token}"),
            Self::LinkAccount => "/link-account",
            Self::Inbox => "/inbox",
            Self::Attention => "/needs-you",
            Self::FirstSteps => "/first-steps",
            Self::Projects => "/projects",
            Self::Initiatives => "/initiatives",
            Self::Docs => "/docs",
            Self::Search(words) if words.is_empty() => "/search",
            Self::Search(words) => return format!("/search?q={}", encode(words)),
            Self::Initiative { workspace, id } => return format!("/{workspace}/initiative/{id}"),
            Self::Doc { workspace, id } => return format!("/{workspace}/doc/{id}"),
            Self::Project { workspace, id, issues } => {
                return format!("/{workspace}/project/{id}{}", if *issues { "/issues" } else { "" });
            }
            Self::Cycles { workspace, key } => return format!("/{workspace}/team/{key}/cycles"),
            Self::Insights { workspace, key } => return format!("/{workspace}/team/{key}/insights"),
            Self::Cycle { workspace, key, number } => return format!("/{workspace}/team/{key}/cycle/{number}"),
            Self::Issues | Self::NotFound => "/",
            Self::CreatedIssues => "/my-issues/created",
            Self::TeamIssues { workspace, key } => return format!("/{workspace}/team/{key}"),
            Self::View { workspace, id } => return format!("/{workspace}/view/{id}"),
            Self::Person { workspace, member, tab } => {
                let tab = match tab {
                    PersonTab::Assigned => "",
                    PersonTab::Created => "/created",
                    PersonTab::Mentioned => "/mentioned",
                };
                return format!("/{workspace}/people/{member}{tab}");
            }
            Self::Issue { workspace, identifier } => return format!("/{workspace}/issue/{identifier}"),
            Self::Review { workspace, identifier, url } => {
                let of = if url.is_empty() { String::new() } else { format!("?of={}", encode(url)) };
                return format!("/{workspace}/issue/{identifier}/review{of}");
            }
            Self::Profile => "/settings/profile",
            Self::Preferences => "/settings/preferences",
            Self::Workspaces => "/settings/workspaces",
            Self::NewWorkspace => "/settings/workspaces/new",
            Self::Workspace(id) => return format!("/settings/workspaces/{id}"),
            Self::Teams => "/settings/teams",
            Self::NewTeam => "/settings/teams/new",
            Self::Team(id) => return format!("/settings/teams/{id}"),
            Self::RecurringTasks(id) => return format!("/settings/teams/{id}/recurring-tasks"),
            Self::Labels => "/settings/labels",
            Self::Templates => "/settings/templates",
            Self::Members => "/settings/members",
            Self::ApiKeys => "/settings/api-keys",
            Self::ConnectedApps => "/settings/connected-apps",
            Self::OpenSessions => "/settings/open-sessions",
            Self::Consent(token) => return format!("/oauth/consent?request={}", encode(token)),
            Self::Webhooks => "/settings/webhooks",
            Self::GitHub => "/settings/github",
            Self::Ai => "/settings/ai",
            Self::Agents => "/settings/agents",
            Self::Runners => "/settings/runners",
            Self::MergeRules => "/settings/merge-rules",
            Self::Extensions => "/settings/extensions",
            Self::Storage => "/settings/storage",
            Self::Email => "/settings/email",
            Self::SignIn => "/settings/sign-in",
            Self::Invite(token) => return format!("/invite/{token}"),
        };
        path.to_owned()
    }

    /// The heading of the screen.
    pub fn title(&self) -> &'static str {
        match self {
            Self::Login => t!("route.log-in"),
            Self::ForgotPassword => t!("route.reset-your-password"),
            Self::ResetPassword(_) => t!("route.choose-a-new-password"),
            Self::SignUp => t!("route.create-your-account"),
            Self::ConfirmSignUp(_) => t!("route.confirm-your-account"),
            Self::ConfirmEmail(_) => t!("route.confirm-your-email"),
            Self::LinkAccount => t!("route.link-your-account"),
            Self::Inbox => t!("route.inbox"),
            Self::Attention => t!("route.attention"),
            Self::FirstSteps => t!("route.first-steps"),
            Self::Projects => t!("route.projects"),
            Self::Initiatives | Self::Initiative { .. } => t!("route.initiatives"),
            Self::Docs | Self::Doc { .. } => t!("route.docs"),
            Self::Search(_) => t!("shell.search"),
            Self::Project { .. } => t!("common.project"),
            Self::Cycles { .. } => t!("route.cycles"),
            Self::Cycle { .. } => t!("route.cycle"),
            Self::Insights { .. } => t!("route.insights"),
            Self::Issues | Self::CreatedIssues => t!("route.my-issues"),
            Self::TeamIssues { .. } => t!("route.issues"),
            Self::View { .. } => t!("route.view"),
            Self::Person { .. } => t!("common.member"),
            Self::Issue { .. } => t!("route.issue"),
            Self::Review { .. } => t!("route.review"),
            Self::Profile => t!("route.profile"),
            Self::Preferences => t!("route.preferences"),
            Self::Workspaces => t!("route.workspaces"),
            Self::NewWorkspace => t!("route.create-workspace"),
            Self::Workspace(_) => t!("route.workspace"),
            Self::Teams => t!("route.teams"),
            Self::NewTeam => t!("route.create-team"),
            Self::Team(_) => t!("common.team"),
            Self::RecurringTasks(_) => t!("route.recurring-tasks"),
            Self::Labels => t!("common.labels"),
            Self::Templates => t!("templates.templates"),
            Self::Members => t!("common.members"),
            Self::ApiKeys => t!("route.api-keys"),
            Self::ConnectedApps => t!("route.connected-apps"),
            Self::OpenSessions => t!("route.open-sessions"),
            Self::Consent(_) => t!("route.allow-an-application"),
            Self::Webhooks => t!("route.webhooks"),
            Self::GitHub => "GitHub",
            Self::Ai => t!("route.ai"),
            Self::Agents => t!("route.agents"),
            Self::Runners => t!("route.runners"),
            Self::MergeRules => t!("route.merge-rules"),
            Self::Extensions => t!("route.extensions"),
            Self::Storage => t!("route.storage"),
            Self::Email => t!("common.email"),
            Self::SignIn => t!("route.sign-in"),
            Self::Invite(_) => t!("route.invitation"),
            Self::NotFound => t!("route.page-not-found"),
        }
    }

    pub fn window_title(&self) -> String {
        let title = self.title();
        match self {
            Self::TeamIssues { key, .. } | Self::Cycles { key, .. } | Self::Insights { key, .. } => {
                format!("{key} · {title} · Bento")
            }
            Self::Cycle { key, number, .. } => t!("route.window-cycle", key = key, number = number),
            Self::Issue { identifier, .. } => format!("{identifier} · Bento"),
            Self::Review { identifier, .. } => format!("{title} {identifier} · Bento"),
            Self::Login
            | Self::ForgotPassword
            | Self::ResetPassword(_)
            | Self::SignUp
            | Self::ConfirmSignUp(_)
            | Self::ConfirmEmail(_)
            | Self::LinkAccount
            | Self::Inbox
            | Self::Attention
            | Self::FirstSteps
            | Self::Projects
            | Self::Project { .. }
            | Self::Initiatives
            | Self::Initiative { .. }
            | Self::Docs
            | Self::Doc { .. }
            | Self::Search(_)
            | Self::Issues
            | Self::CreatedIssues
            | Self::View { .. }
            | Self::Person { .. }
            | Self::Invite(_)
            | Self::Consent(_)
            | Self::NotFound => {
                format!("{title} · Bento")
            }
            _ => t!("route.window-settings", title = title),
        }
    }
}

/// The value of `name` in the query of a URL, decoded.
pub fn query_value(url: &str, name: &str) -> Option<String> {
    let query = url.split('#').next()?.split_once('?')?.1;
    let raw = query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))?;
    let mut bytes = Vec::with_capacity(raw.len());
    let mut rest = raw.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        let hex = tail.get(..2).filter(|hex| hex.iter().all(u8::is_ascii_hexdigit));
        let escaped = hex.and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match (byte, escaped) {
            (b'%', Some(escaped)) => {
                bytes.push(escaped);
                rest = tail.get(2..).unwrap_or_default();
            }
            _ => {
                bytes.push(if byte == b'+' { b' ' } else { byte });
                rest = tail;
            }
        }
    }
    String::from_utf8(bytes).ok()
}

/// For a value in a query: all but letters, digits and `-._~` escaped.
pub fn encode(value: &str) -> String {
    let keep = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    value.bytes().map(|b| if keep(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_screen_has_its_url() {
        for route in [
            Route::Login,
            Route::ForgotPassword,
            Route::ResetPassword("abc123".into()),
            Route::SignUp,
            Route::ConfirmSignUp("abc123".into()),
            Route::ConfirmEmail("abc123".into()),
            Route::LinkAccount,
            Route::Inbox,
            Route::Attention,
            Route::Projects,
            Route::Initiatives,
            Route::Docs,
            Route::Initiative { workspace: "acme".into(), id: "0199".into() },
            Route::Doc { workspace: "acme".into(), id: "0199".into() },
            Route::Project { workspace: "acme".into(), id: "0199".into(), issues: false },
            Route::Project { workspace: "acme".into(), id: "0199".into(), issues: true },
            Route::Cycles { workspace: "acme".into(), key: "ENG".into() },
            Route::Cycle { workspace: "acme".into(), key: "ENG".into(), number: 3 },
            Route::Insights { workspace: "acme".into(), key: "ENG".into() },
            Route::Issues,
            Route::CreatedIssues,
            Route::TeamIssues { workspace: "acme".into(), key: "ENG".into() },
            Route::View { workspace: "acme".into(), id: "0199".into() },
            Route::Person { workspace: "acme".into(), member: "0199".into(), tab: PersonTab::Assigned },
            Route::Person { workspace: "acme".into(), member: "0199".into(), tab: PersonTab::Created },
            Route::Person { workspace: "acme".into(), member: "0199".into(), tab: PersonTab::Mentioned },
            Route::Issue { workspace: "acme".into(), identifier: "ENG-123".into() },
            Route::Profile,
            Route::Preferences,
            Route::Workspaces,
            Route::NewWorkspace,
            Route::Workspace("0199".into()),
            Route::Teams,
            Route::NewTeam,
            Route::Team("0199".into()),
            Route::RecurringTasks("0199".into()),
            Route::Labels,
            Route::Templates,
            Route::Members,
            Route::ApiKeys,
            Route::ConnectedApps,
            Route::OpenSessions,
            Route::Webhooks,
            Route::GitHub,
            Route::Ai,
            Route::Agents,
            Route::Runners,
            Route::FirstSteps,
            Route::MergeRules,
            Route::Extensions,
            Route::Storage,
            Route::Email,
            Route::Invite("abc_DEF-123".into()),
        ] {
            assert_eq!(Route::parse(&route.url()), route);
            assert_eq!(Route::parse(&format!("https://bento.example{}?saved=1#top", route.url())), route);
        }
        let url = "https://g.example/o/r/pull/4?a=b&c#d".to_owned();
        let review = |url| Route::Review { workspace: "acme".into(), identifier: "ENG-123".into(), url };
        assert_eq!(Route::parse(&review(url.clone()).url()), review(url));
        assert_eq!(Route::parse("/acme/issue/eng-123/review"), review(String::new()));
        let consent = Route::Consent("ab12".into());
        assert_eq!(Route::parse(&consent.url()), consent);
        assert_eq!(Route::parse("https://bento.example/oauth/consent?x=1&request=ab12#top"), consent);
        assert_eq!(Route::parse("/oauth/consent"), Route::Consent(String::new()));
        for words in ["", "login error", "BEN-1 a&b=c%d/é#?"] {
            let search = Route::Search(words.into());
            assert_eq!(Route::parse(&search.url()), search);
        }
        assert_eq!(Route::parse("/settings"), Route::Preferences);
        assert_eq!(Route::parse("https://bento.example"), Route::Issues);
        assert_eq!(Route::parse("/settings/billing"), Route::NotFound);
        assert_eq!(Route::parse("/acme/people/0199/followed"), Route::NotFound);
    }

    #[test]
    fn a_query_value_is_read_as_the_browser_wrote_it() {
        let next = "/oauth/consent?request=ab12&x=a b";
        let url = format!("/login?problem=failed&next={}", encode(next));
        assert_eq!(query_value(&url, "next").as_deref(), Some(next));
        assert_eq!(query_value("/login?next=%2Fa+b%2", "next").as_deref(), Some("/a b%2"));
        assert_eq!(query_value("/login?nextdoor=1", "next"), None);
        assert_eq!(query_value("/login#next=1", "next"), None);
        assert_eq!(query_value("/login?next=%FF", "next"), None, "not UTF-8");
    }
}
