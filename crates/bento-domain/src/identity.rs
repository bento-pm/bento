use std::collections::BTreeMap;

use crate::{IdentityProviderId, Role, UserId, WorkspaceId};

/// Where people may sign in with an account they have elsewhere, over OpenID Connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityProvider {
    pub id: IdentityProviderId,
    /// The name of the workspace new accounts join.
    pub workspace_name: Option<String>,
    pub details: IdentityProviderDetails,
}

/// What an instance admin edits in a provider.
#[derive(Clone, PartialEq, Eq)]
pub struct IdentityProviderDetails {
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    /// Whether an account with the same email is taken as theirs, when the provider verified it.
    pub link_by_email: bool,
    /// Whether someone without an account gets one.
    pub create_accounts: bool,
    /// What a new account joins, with `role`.
    pub workspace: Option<WorkspaceId>,
    /// Never `Owner`.
    pub role: Role,
    /// Whether its accounts may no longer sign in with a password. Instance admins always may.
    pub password_off: bool,
}

impl std::fmt::Debug for IdentityProviderDetails {
    /// Without the secret: this may go to a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentityProviderDetails")
            .field("name", &self.name)
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

/// Who a provider says someone is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalIdentity {
    /// Their id at the issuer: it never changes, and is never given to someone else.
    pub subject: String,
    /// Only when the provider verified it.
    pub email: Option<String>,
    pub name: String,
    /// Those it says they are in, when the configuration reads them.
    pub groups: Vec<String>,
}

/// What the groups of a provider give, from the configuration file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupRules {
    pub issuer: String,
    /// The claim of the ID token that lists them, such as `groups` or `realm_access.roles`.
    pub claim: String,
    /// Those whose people administer the instance.
    pub admins: Vec<String>,
    pub roles: Vec<GroupRole>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupRole {
    pub group: String,
    /// The key of the workspace in its URL.
    pub workspace: String,
    /// Never `Owner`.
    pub role: Role,
}

/// What someone's groups give them. The default gives nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Granted {
    pub admin: bool,
    /// The highest role in each workspace, by its key.
    pub roles: BTreeMap<String, Role>,
}

impl GroupRules {
    pub fn granted(&self, groups: &[String]) -> Granted {
        let mut roles = BTreeMap::new();
        for rule in self.roles.iter().filter(|rule| groups.contains(&rule.group)) {
            let role = roles.entry(rule.workspace.clone()).or_insert(rule.role);
            *role = rule.role.max(*role);
        }
        Granted { admin: self.admins.iter().any(|group| groups.contains(group)), roles }
    }
}

/// What someone new to a provider must give before it opens the account that has their email.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkAsks {
    /// Nobody proved the email of this account: they must know that its password, sessions and keys go.
    Agreement,
    /// An instance admin's: a provider's word is not enough.
    Password,
}

impl LinkAsks {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Agreement => "agreement",
            Self::Password => "password",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Agreement, Self::Password].into_iter().find(|asks| asks.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignedIn {
    As(UserId),
    /// Nothing changed yet.
    Asks(LinkAsks),
}

/// A sign-in that waits for what `asks` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingLink {
    pub provider: IdentityProviderId,
    /// With an email.
    pub who: ExternalIdentity,
    pub asks: LinkAsks,
    /// The port and the challenge of the desktop app that waits.
    pub desktop: Option<(u16, String)>,
    /// The page of this site to open after.
    pub next: Option<String>,
}

/// A sign-in that went to a provider. The browser keeps the last three until it comes back.
#[derive(Clone, Debug)]
pub struct SignInAttempt {
    /// Where to send the browser.
    pub url: String,
    pub state: String,
    pub nonce: String,
    /// What proves that who brings the code back is who asked for it (PKCE).
    pub verifier: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_role_of_their_groups_counts() {
        let rule =
            |group: &str, workspace: &str, role| GroupRole { group: group.into(), workspace: workspace.into(), role };
        let rules = GroupRules {
            issuer: "https://id.b.c".into(),
            claim: "groups".into(),
            admins: vec!["root".into()],
            roles: vec![
                rule("dev", "umami", Role::Member),
                rule("leads", "umami", Role::Admin),
                rule("all", "umami", Role::Guest),
                rule("dev", "lab", Role::Guest),
            ],
        };
        let granted = |groups: &[&str]| rules.granted(&groups.iter().map(|g| (*g).to_owned()).collect::<Vec<_>>());
        let roles = granted(&["dev", "leads", "all"]).roles;
        assert_eq!(roles, [("umami".into(), Role::Admin), ("lab".into(), Role::Guest)].into());
        assert!(granted(&["root"]).admin && granted(&["root"]).roles.is_empty());
        // To the letter, and nothing without a group.
        assert_eq!(granted(&["Root", "DEV"]), Granted::default());
        assert_eq!(granted(&[]), Granted::default());
    }
}
