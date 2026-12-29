//! The applications a member let act as them over OAuth, in the current workspace (ADR-0013), and maybe in others
//! (ADR-0042).

use bento_api::{KeyScope, OAuthGrant};
use rune::{El, Tx, col, row};

use crate::client::{Body, Failure};
use crate::consent::host;
use crate::list::day;
use crate::route::Route;
use crate::settings::Page;
use crate::state::{State, request};
use crate::theme::{MINI, UI, UI_MEDIUM};
use crate::ui::{Tone, card, label, section, small_button};

#[derive(Default)]
pub struct Apps {
    /// `None` until the server answers.
    list: Option<Vec<OAuthGrant>>,
    /// The one whose Revoke was pressed, waiting for a second press.
    revoking: Option<String>,
}

impl State {
    fn grants_path(&self) -> Option<String> {
        Some(format!("{}/oauth-grants", self.workspace_path()?))
    }

    pub fn open_apps(&mut self) {
        self.apps = Apps::default();
        let Some(path) = self.grants_path() else { return };
        self.get(&path, |s, list: Result<Vec<OAuthGrant>, Failure>, _| s.got_apps(list));
    }

    fn got_apps(&mut self, list: Result<Vec<OAuthGrant>, Failure>) {
        if self.route != Route::ConnectedApps {
            return;
        }
        match list {
            Ok(list) => self.apps.list = Some(list),
            Err(failure) => self.fail(failure.message),
        }
    }

    fn ask_to_revoke_app(&mut self, id: &str, tx: &mut Tx) {
        self.apps.revoking = Some(id.to_owned());
        tx.focus_when_shown(format!("confirm-revoke-app-{id}"), true);
    }

    fn revoke_app(&mut self, id: &str, name: &str) {
        let Some(path) = self.grants_path() else { return };
        self.apps.revoking = None;
        let done = t!("connected-apps.revoked", name = name);
        let then = move |s: &mut State, left: Result<Vec<OAuthGrant>, Failure>, _: &mut Tx| {
            let ok = left.is_ok();
            s.got_apps(left);
            if ok {
                s.done(done);
            }
        };
        self.change(request("DELETE", &format!("{path}/{id}"), Body::None), then);
    }
}

impl Page<'_> {
    pub fn connected_apps(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let workspace = self.account.current().map_or("", |w| w.name.as_str());
        let intro = t!("connected-apps.intro", workspace = workspace);
        let page = col().child(label(intro, UI, t.text_secondary).wrap().mb(24.0));
        let Some(list) = &s.apps.list else {
            return page.child(label(t!("connected-apps.loading"), UI, t.text_secondary).role("status"));
        };
        if list.is_empty() {
            let none = label(t!("connected-apps.none"), UI, t.text_secondary).key("no-apps");
            return page.child(none);
        }
        page.child(section(t, t!("connected-apps.applications"), true))
            .child(card(t, list.iter().map(|grant| self.app_row(grant))))
    }

    fn app_row(&self, grant: &OAuthGrant) -> El {
        let t = self.t;
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(grant.client_name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(details(grant), MINI, t.text_secondary).wrap())
            .children(others(grant).map(|others| label(others, MINI, t.text_secondary).wrap()));
        let (id, name) = (grant.id.clone(), grant.client_name.clone());
        let line = row()
            .key(format!("app-{}", grant.id))
            .w_full()
            .min_h(60.0)
            .py(10.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(words);
        if self.s.apps.revoking.as_deref() == Some(grant.id.as_str()) {
            let cancel = small_button(t, t!("common.cancel"), Tone::Ghost)
                .key(format!("cancel-revoke-app-{id}"))
                .on_press(|s: &mut State| s.apps.revoking = None);
            let confirm = small_button(t, t!("connected-apps.revoke"), Tone::Danger)
                .key(format!("confirm-revoke-app-{id}"))
                .label(t!("connected-apps.revoke-confirm-name", name = name));
            let confirm = if self.s.busy {
                confirm.disabled(true)
            } else {
                confirm.on_press(move |s: &mut State| s.revoke_app(&id, &name))
            };
            return line.child(cancel).child(confirm);
        }
        let revoke = small_button(t, t!("connected-apps.revoke"), Tone::Ghost)
            .key(format!("revoke-app-{id}"))
            .label(t!("connected-apps.revoke-name", name = name));
        let revoke = if self.s.busy {
            revoke.disabled(true)
        } else {
            revoke.on_press(move |s: &mut State, tx: &mut Tx| s.ask_to_revoke_app(&id, tx))
        };
        line.child(revoke)
    }
}

/// Where else it works: revoking it here ends it there too.
fn others(grant: &OAuthGrant) -> Option<String> {
    (!grant.others.is_empty()).then(|| t!("connected-apps.others", others = grant.others.join(", ")))
}

fn details(grant: &OAuthGrant) -> String {
    let date = |at: &str| at.get(..10).map(day);
    let access = grant.scope.map(|scope| match scope {
        KeyScope::Write => t!("connected-apps.read-write"),
        // No application has the last one.
        KeyScope::Read | KeyScope::Errors => t!("connected-apps.read-only"),
    });
    let sessions = grant.sessions.then_some(t!("connected-apps.sessions"));
    let review = grant.review.then_some(t!("connected-apps.review"));
    let scope = access.into_iter().chain(review).chain(sessions).collect::<Vec<_>>().join(" · ");
    let site = grant.client_site.as_deref().map(|site| format!("{} · ", host(site))).unwrap_or_default();
    let granted = date(&grant.created_at)
        .map_or_else(String::new, |on| format!(" · {}", t!("connected-apps.allowed-on", on = on)));
    let used = grant
        .last_used_at
        .as_deref()
        .and_then(date)
        .map_or(t!("connected-apps.never-used").to_owned(), |on| t!("connected-apps.last-used-on", on = on));
    format!("{site}{scope}{granted} · {used}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_where_it_is_from_what_it_may_do_and_when_it_was_used() {
        let mut grant = OAuthGrant {
            id: "g1".into(),
            client_name: "Claude Code".into(),
            client_site: Some("https://claude.ai/code".into()),
            scope: Some(KeyScope::Write),
            others: Vec::new(),
            sessions: false,
            review: false,
            created_at: "2026-12-21T10:00:00Z".into(),
            last_used_at: None,
        };
        assert_eq!(details(&grant), "claude.ai · Read and write · Allowed Dec 21, 2026 · Never used");
        assert_eq!(others(&grant), None);
        grant.others = vec!["Beta".into(), "Gamma".into()];
        assert_eq!(others(&grant).as_deref(), Some("Also works in Beta, Gamma. Revoking ends it there too."));
        grant.client_site = None;
        grant.scope = Some(KeyScope::Read);
        grant.last_used_at = Some("2026-12-23T08:15Z".into());
        assert_eq!(details(&grant), "Read only · Allowed Dec 21, 2026 · Last used Dec 23, 2026");
        grant.sessions = true;
        grant.review = true;
        assert!(
            details(&grant).starts_with("Read only · Approves and merges code · Runs your agent sessions · Allowed")
        );
        (grant.scope, grant.review) = (None, false);
        assert!(details(&grant).starts_with("Runs your agent sessions · Allowed"));
    }
}
