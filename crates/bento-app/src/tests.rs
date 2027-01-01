//! The screens without a window or a server: each test answers the requests itself.

use bento_api::{
    Account, Action, Activity, ActivityPage, Agent, ApiKey, ApiKeyCreated, Bytes, Change, Comment, Email,
    IdentityProvider, IdentityProviders, Instance, Issue, IssuePage, KeyScope, Label, Labels, LiveMessage, LiveRequest,
    Notification, NotificationActor, NotificationIssue, NotificationKind, Priority, Role, SearchKind, SearchPage,
    SearchResult, SearchState, SignInProvider, StateCategory, Storage, StorageSetting, Team, TeamPerson, Workspace,
};
use bento_collab::Document;
use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime};

use crate::client::{Body, Failure, Heard};
use crate::forms::StorageForm;
use crate::issues::tests::{issue, states};
use crate::route::Route;
use crate::state::{Notice, State};
use crate::view;

mod security;
mod templates;

fn workspace(id: &str, role: Role) -> Workspace {
    Workspace {
        id: id.into(),
        name: format!("Team {id}"),
        url_key: format!("team-{id}"),
        color: "teal".into(),
        icon: None,
        member: "m1".into(),
        role,
        create_agents: false,
        members: 2,
        last_change: 7,
        join_domains: Vec::new(),
        first_steps: false,
    }
}

fn account(is_admin: bool) -> Account {
    Account {
        id: "u1".into(),
        email: "ada@bento.local".into(),
        name: "Ada Lovelace".into(),
        is_admin,
        avatar: None,
        workspaces: vec![workspace("a", Role::Admin), workspace("b", Role::Member)],
        current_workspace: Some("a".into()),
        email_notifications: bento_api::EmailNotifications::Hourly,
        language: None,
    }
}

fn team(id: &str, private: bool, joined: bool) -> Team {
    Team {
        id: id.into(),
        key: id.to_uppercase(),
        name: format!("Team {id}"),
        private,
        members: 1,
        joined,
        cycles: false,
        triage: false,
    }
}

/// What an issue's page loads beside it, answered empty unless a test waits for it.
const SIDE: [&str; 18] = [
    "/updates",
    "/extension-actions",
    "/merge-rules",
    "/budget",
    "/criteria",
    "/links",
    "/attachments",
    "/agent-sessions",
    "/runners",
    "/flow",
    "/pull_requests",
    "/ai",
    "/suggestion",
    "/docs",
    "/initiatives",
    "/external_links",
    "/issue-templates",
    "/me/security",
];

/// The app, the time of its last frame, and the agents it may not start: the others it may. Boxed, as a test has 2 MB of
/// stack, and each copy of the state takes some 100 KB of it.
struct App(Box<Runtime<State>>, f64, Vec<String>);

impl App {
    fn open(route: Route) -> Self {
        Self::open_sized(route, 800.0)
    }

    fn open_sized(route: Route, height: f32) -> Self {
        Self::open_at(route, (1280.0, height))
    }

    fn open_at(route: Route, size: (f32, f32)) -> Self {
        let mut rt = Box::new(Runtime::new(State::default(), view, size, Env { system_dark: true, scale: 1.0 }));
        rt.update(|s, _| {
            s.route = route;
            s.setup(std::sync::Arc::new(|| {}));
        });
        Self(rt, 0.0, Vec::new())
    }

    fn signed_in(route: Route, account: Account) -> Self {
        Self::signed_in_told(route, account, &[])
    }

    /// Signed in, with these in their inbox.
    fn signed_in_told(route: Route, account: Account, inbox: &[Notification]) -> Self {
        Self::signed_in_at(Self::open(route), account, inbox)
    }

    /// Signed in on a phone's screen.
    fn phone(route: Route, account: Account) -> Self {
        Self::signed_in_at(Self::open_at(route, (390.0, 844.0)), account, &[])
    }

    fn signed_in_at(mut app: Self, account: Account, inbox: &[Notification]) -> Self {
        let ws = account.current_workspace.as_ref().map(|id| format!("GET /api/v1/workspaces/{id}"));
        app.0.update(move |s, tx| s.sign_in(account, tx));
        app.frame();
        if let Some(ws) = ws {
            app.answer(&format!("{ws}/teams"), Ok(&json(&vec![team("eng", false, true), team("ops", false, false)])));
            app.answer(&format!("{ws}/notifications"), Ok(&json(&inbox)));
            app.skip_labels();
        }
        app
    }

    /// The labels and the views are read again with the teams, whenever: those tests that do not look at them skip
    /// them, with no view.
    fn skip_labels(&mut self) {
        let skipped = |r: &crate::client::Request| {
            r.method == "GET" && (r.path.ends_with("/labels") || r.path.ends_with("/views?format=2"))
        };
        while self.0.state.client.sent.first().is_some_and(|(r, _)| skipped(r)) {
            let (request, then) = self.0.state.client.sent.remove(0);
            let reply =
                if request.path.ends_with("/views?format=2") { "[]".to_owned() } else { json(&labels()) }.into_bytes();
            self.0.update(move |s, tx| then(s, Ok(reply), tx));
            self.frame();
        }
    }

    /// Answers the links and the attachments of an issue, wherever they are asked: none, unless the test says
    /// otherwise.
    fn skip_links(&mut self) {
        let ruling = self.0.state.route == Route::MergeRules;
        let asked = move |sent: &(crate::client::Request, _)| {
            let path = &sent.0.path;
            let of_the_page = ruling && path.ends_with("/merge-rules");
            sent.0.method == "GET" && !of_the_page && SIDE.iter().any(|side| path.ends_with(side))
        };
        while let Some(at) = self.0.state.client.sent.iter().position(asked) {
            let (request, then) = self.0.state.client.sent.remove(at);
            let path = &request.path;
            let reply = if path.ends_with("/links") {
                Ok(json(&bento_api::IssueLinks::default()).into_bytes())
            } else if path.ends_with("/flow") {
                Ok(json(&bento_api::TeamFlow::default()).into_bytes())
            } else if path.ends_with("/pull_requests") {
                Ok(br#"{"draft":null,"open":null,"merged":null,"merged_completes":true}"#.to_vec())
            } else if path.ends_with("/budget") {
                Ok(json(&bento_api::BudgetUse::default()).into_bytes())
            } else if path.ends_with("/ai") {
                Ok(json(&bento_api::WorkspaceAi::default()).into_bytes())
            } else if path.ends_with("/suggestion") {
                Err(Failure { status: 404, message: "none".into() })
            } else {
                Ok(b"[]".to_vec())
            };
            self.0.update(move |s, tx| then(s, reply, tx));
            self.frame();
        }
    }

    /// Answers which agents they may start, asked with the people, wherever it is: all the agents known, but those
    /// the test says. The agents page asks its own list, and its tests answer it.
    fn skip_startable(&mut self) {
        if matches!(self.0.state.route, Route::Agents | Route::Runners | Route::MergeRules | Route::Ai) {
            return;
        }
        let asked = |sent: &(crate::client::Request, _)| {
            sent.0.method == "GET" && sent.0.path.ends_with("/agents") && !sent.0.path.contains("/insights/")
        };
        while let Some(at) = self.0.state.client.sent.iter().position(asked) {
            let (_, then) = self.0.state.client.sent.remove(at);
            let people = self.0.state.issues.people();
            let agents: Vec<Agent> = people
                .iter()
                .filter(|person| person.user.is_none())
                .map(|person| agent(&person.id, &person.name, !self.2.contains(&person.id)))
                .collect();
            let reply = json(&agents).into_bytes();
            self.0.update(move |s, tx| then(s, Ok(reply), tx));
            self.1 += 1.0;
            self.0.frame(self.1);
        }
    }

    /// What needs them is asked with the workspace and by the live view: nothing, but for the tests of its page.
    fn skip_attention(&mut self) {
        let asked = |sent: &(crate::client::Request, _)| sent.0.method == "GET" && sent.0.path.ends_with("/attention");
        while let Some(at) = self.0.state.client.sent.iter().position(asked) {
            if self.0.state.route == Route::Attention {
                return;
            }
            let (_, then) = self.0.state.client.sent.remove(at);
            let reply = json(&bento_api::AttentionPage::default()).into_bytes();
            self.0.update(move |s, tx| then(s, Ok(reply), tx));
        }
    }

    fn frame(&mut self) {
        self.1 += 1.0;
        self.skip_attention();
        // The app's `poll` says these; the tests run no `poll`.
        if !self.0.state.said.is_empty() {
            self.0.update(crate::state::speak);
        }
        self.0.frame(self.1);
        self.skip_startable();
        // What is on screen has a name, takes the focus and is large enough to press, whatever a test does.
        let by_design = |issue: &rune::A11yIssue| {
            // A page and a list take the keys for what is in them; Rune knows no such roles.
            issue.rule == rune::A11yAuditRule::FocusRoleMismatch
                && (issue.role == "region" || issue.role == "list-box-option")
        };
        let wrong: Vec<_> = self.0.a11y_audit().into_iter().filter(|issue| !by_design(issue)).collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    fn click(&mut self, key: &str) {
        assert!(self.0.find(key).is_some(), "no {key} on screen");
        self.0.click(key);
        self.frame();
        self.no_menu_keeps_the_focus();
    }

    /// The arrows do nothing on a menu itself: it opens on one of its items, whatever a test does.
    fn no_menu_keeps_the_focus(&mut self) {
        let tree = self.0.accessibility_tree();
        let on = tree.nodes.iter().find(|(id, _)| *id == tree.focus).map(|(_, node)| format!("{:?}", node.role()));
        assert_ne!(on.as_deref(), Some("Menu"), "{}", self.focused());
    }

    /// Answers the oldest request, after checking it is the expected one; returns what it carried.
    fn answer(&mut self, expected: &str, reply: Result<&str, u16>) -> String {
        if !expected.ends_with("/labels") && !expected.ends_with("/views?format=2") {
            self.skip_labels();
        }
        if !SIDE.iter().any(|side| expected.ends_with(side)) {
            self.skip_links();
        }
        let (request, then) = self.0.state.client.sent.remove(0);
        assert_eq!(format!("{} {}", request.method, request.path), expected);
        let reply = reply
            .map(|body| body.as_bytes().to_vec())
            .map_err(|status| Failure { status, message: format!("refused with {status}") });
        self.0.update(move |s, tx| then(s, reply, tx));
        self.frame();
        match request.body {
            Body::Json(json) => json,
            Body::None | Body::Bytes(_) => String::new(),
        }
    }

    fn route(&self) -> &Route {
        &self.0.state.route
    }
}

/// A shared group of two, and one label of the team `eng`.
fn labels() -> Labels {
    let label = |id: &str, team: Option<&str>, group: Option<&str>| Label {
        id: id.into(),
        team: team.map(Into::into),
        group: group.map(Into::into),
        name: format!("{}{}", id[..1].to_uppercase(), &id[1..]),
        color: "#eb5757".into(),
    };
    Labels {
        groups: vec![bento_api::LabelGroup { id: "kind".into(), team: None, name: "Kind".into() }],
        labels: vec![
            label("bug", None, Some("kind")),
            label("feature", None, Some("kind")),
            label("backend", Some("eng"), None),
        ],
    }
}

fn json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).unwrap()
}

#[test]
fn signing_in_opens_the_issues_and_a_refusal_stays_on_the_login() {
    let mut app = App::open(Route::Issues);
    app.0.update(|s, tx| s.sign_out(tx));
    app.frame();
    assert_eq!(app.route(), &Route::Login);
    app.0.update(|s, _| {
        s.login.server = rune::TextEdit::new("localhost:8080");
        s.login.email = rune::TextEdit::new("ada@bento.local");
        s.login.password = rune::SecretInput::new("wrong");
    });
    app.frame();
    app.answer("GET /api/v1/instance", Err(500));
    app.click("submit");
    // The focus left the address: that server is asked for its providers.
    app.answer("GET /api/v1/instance", Err(500));
    let sent = app.answer("POST /api/v1/session", Err(401));
    assert!(sent.contains("ada@bento.local") && sent.contains("wrong"));
    assert_eq!(app.0.state.login.error.as_deref(), Some("refused with 401"));
    assert!(app.0.state.login.password.is_empty());

    app.0.update(|s, _| s.login.password = rune::SecretInput::new("right"));
    app.frame();
    app.click("submit");
    app.answer("POST /api/v1/session", Ok(&json(&account(false))));
    assert_eq!(app.route(), &Route::Issues);
    assert!(app.0.find("workspace-menu-trigger").is_some());
}

#[test]
fn each_route_opens_only_for_who_may_see_it() {
    let open = |route: Route, account: Account| App::signed_in(route, account).route().clone();
    let nobody_in = Account { workspaces: Vec::new(), current_workspace: None, ..account(true) };
    assert_eq!(open(Route::Login, account(false)), Route::Issues);
    assert_eq!(open(Route::Issues, nobody_in), Route::Workspaces);
    assert_eq!(open(Route::Workspace("a".into()), account(false)), Route::Workspace("a".into()));
    assert_eq!(open(Route::Workspace("b".into()), account(false)), Route::Workspaces);
    assert_eq!(open(Route::Storage, account(false)), Route::NotFound);
    assert_eq!(open(Route::Storage, account(true)), Route::Storage);
    assert_eq!(open(Route::Email, account(false)), Route::NotFound);
    assert_eq!(open(Route::ForgotPassword, account(false)), Route::Issues);
}

#[test]
fn a_session_that_ended_goes_back_to_the_login() {
    let mut app = App::signed_in(Route::Profile, account(false));
    app.click("save");
    app.answer("PATCH /api/v1/me", Err(401));
    assert_eq!(app.route(), &Route::Login);
}

#[test]
fn a_server_that_is_down_does_not_end_the_session() {
    let mut app = App::open(Route::Issues);
    app.0.update(|s, _| {
        s.client.session.token = Some("abc".into());
        s.load();
    });
    app.answer("GET /api/v1/me", Err(0));
    assert_eq!(app.route(), &Route::Login);
    assert_eq!(app.0.state.login.error.as_deref(), Some("refused with 0"));
    assert_eq!(app.0.state.client.session.token.as_deref(), Some("abc"));
}

#[test]
fn an_answer_after_the_logout_does_not_sign_in_again() {
    let mut app = App::signed_in(Route::Profile, account(false));
    app.click("save");
    app.0.update(|s, tx| s.sign_out(tx));
    app.answer("PATCH /api/v1/me", Ok(&json(&account(false))));
    assert!(app.0.state.account().is_none());
    assert_eq!(app.route(), &Route::Login);
}

#[test]
fn the_email_notifications_are_kept_on_the_server() {
    use bento_api::EmailNotifications;
    let mut app = App::signed_in(Route::Preferences, account(false));
    app.0.update(|s, _| s.set_email_notifications(EmailNotifications::Daily));
    let daily = Account { email_notifications: EmailNotifications::Daily, ..account(false) };
    let sent = app.answer("PATCH /api/v1/me/preferences", Ok(&json(&daily)));
    assert_eq!(sent, r#"{"email_notifications":"daily"}"#);
    assert_eq!(app.0.state.account().unwrap().email_notifications, EmailNotifications::Daily);
    assert!(matches!(&app.0.state.notice, Some(Notice::Done(m)) if m.contains("saved")));
}

#[test]
fn the_language_is_kept_on_the_server_and_system_follows_it_again() {
    let mut app = App::signed_in(Route::Preferences, account(false));
    app.0.update(|s, _| s.set_language("fr"));
    let french = Account { language: Some("fr".into()), ..account(false) };
    assert_eq!(app.answer("PATCH /api/v1/me/preferences", Ok(&json(&french))), r#"{"language":"fr"}"#);
    assert_eq!(app.0.state.account().unwrap().language.as_deref(), Some("fr"));
    app.0.update(|s, _| s.set_language(""));
    assert_eq!(app.answer("PATCH /api/v1/me/preferences", Ok(&json(&account(false)))), r#"{"language":""}"#);
}

#[test]
fn every_language_has_every_message_with_its_placeholders() {
    use std::collections::{BTreeMap, BTreeSet};
    let read = |text: &str| -> BTreeMap<String, String> { serde_json::from_str(text).unwrap() };
    let english = read(include_str!("../i18n/app/en.json"));
    let french = read(include_str!("../i18n/app/fr.json"));
    let holes = |message: &str| -> BTreeSet<String> {
        message.split("{{").skip(1).filter_map(|rest| rest.split_once("}}")).map(|(name, _)| name.to_owned()).collect()
    };
    let missing: Vec<&String> = english.keys().filter(|key| !french.contains_key(*key)).collect();
    assert!(missing.is_empty(), "French lacks {missing:?}");
    let extra: Vec<&String> = french.keys().filter(|key| !english.contains_key(*key)).collect();
    assert!(extra.is_empty(), "French has what English does not: {extra:?}");
    for (key, message) in &english {
        assert_eq!(holes(message), holes(&french[key]), "the placeholders of {key}");
    }
    let fr = crate::i18n::I18N.find_locale("fr").unwrap();
    const KEY: rune_i18n::Key = rune_i18n::Key::named(crate::i18n::KEYS, "settings.language");
    assert_eq!(crate::i18n::I18N.text_in(fr, KEY), "Langue");
}

/// Read in the source: what is drawn does not say which icon it is.
#[test]
fn no_two_entries_of_the_settings_share_an_icon() {
    let sidebar = include_str!("settings.rs").split_once("fn sidebar(").unwrap().1.split_once("\n    fn ").unwrap().0;
    let mut icons: Vec<_> = sidebar.split("&icons::").skip(1).map(|rest| rest.split_once(',').unwrap().0).collect();
    assert!(icons.len() > 15, "{icons:?}");
    icons.sort_unstable();
    let shared: Vec<_> = icons.windows(2).filter(|pair| pair[0] == pair[1]).collect();
    assert!(shared.is_empty(), "{shared:?}");
}

#[test]
fn what_runs_agents_has_its_own_section_in_the_settings() {
    let section = |role, create_agents| {
        let mut me = account(false);
        me.workspaces = vec![Workspace { create_agents, ..workspace("a", role) }];
        let app = App::signed_in(Route::Profile, me);
        let tree = app.0.accessibility_tree();
        let said = tree.nodes.iter().filter_map(|(_, node)| node.label().or(node.value()).map(str::to_owned));
        let mut after: Vec<String> = said.skip_while(|name| name != "Automation").collect();
        after.retain(|name| {
            ["Automation", "Agents", "Machines", "Merge rules", "AI", "Webhooks", "Extensions"].contains(&name.as_str())
        });
        after.dedup();
        after
    };
    assert_eq!(section(Role::Admin, false), ["Automation", "Agents", "Machines", "Merge rules", "AI"]);
    assert_eq!(section(Role::Member, true), ["Automation", "Agents"], "a member let make agents");
    assert!(section(Role::Member, false).is_empty(), "no title over nothing");
}

#[test]
fn a_bad_name_is_refused_before_it_is_sent() {
    let mut app = App::signed_in(Route::Profile, account(false));
    app.0.update(|s, _| s.profile.name = rune::TextEdit::new("  "));
    app.frame();
    app.click("save");
    assert!(app.0.state.client.sent.iter().all(|(r, _)| r.method == "GET"));
    assert!(matches!(&app.0.state.notice, Some(Notice::Error(m)) if m.contains("1 and 64")));
}

#[test]
fn the_url_follows_the_name_until_it_is_typed() {
    let mut app = App::signed_in(Route::NewWorkspace, account(false));
    app.0.update(|s, _| {
        let form = &mut s.workspace;
        form.name = rune::TextEdit::new("Équipe Core");
        form.name_changed();
        assert_eq!(form.url_key.text, "equipe-core");
        form.url_key = rune::TextEdit::new("core");
        form.url_changed();
        form.name = rune::TextEdit::new("Other");
        form.name_changed();
        assert_eq!(form.url_key.text, "core");
    });
    app.frame();
    app.0.state.client.sent.clear();
    app.click("save");
    let created = Account {
        workspaces: vec![workspace("a", Role::Admin), workspace("c", Role::Admin)],
        current_workspace: Some("c".into()),
        ..account(false)
    };
    let sent = app.answer("POST /api/v1/workspaces", Ok(&json(&created)));
    assert_eq!(sent, r#"{"name":"Other","url_key":"core","color":"indigo","join_domains":[]}"#);
    assert_eq!(app.route(), &Route::Workspaces);
    assert_eq!(app.0.state.notice, Some(Notice::Done("Workspace created. You are now in it.".into())));
}

#[test]
fn deleting_a_workspace_asks_for_its_name_and_escape_cancels() {
    // An admin does not see the button; an owner does.
    let app = App::signed_in(Route::Workspace("a".into()), account(false));
    assert!(app.0.find("delete").is_none());
    let mut owner = account(false);
    owner.workspaces[0].role = Role::Owner;
    // Tall enough for the button, under the email domains and the exports.
    let mut app = App::signed_in_at(App::open_sized(Route::Workspace("a".into()), 1400.0), owner, &[]);
    app.0.state.client.sent.clear();
    app.click("delete");
    assert!(app.0.find("confirm").is_some());
    app.0.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    app.frame();
    assert!(!app.0.state.workspace.deleting);

    app.click("delete");
    app.0.update(|s, _| s.workspace.confirm = rune::TextEdit::new("Team a"));
    app.frame();
    app.click("confirm-delete");
    let left = Account {
        workspaces: vec![workspace("b", Role::Member)],
        current_workspace: Some("b".into()),
        ..account(false)
    };
    let sent = app.answer("DELETE /api/v1/workspaces/a", Ok(&json(&left)));
    assert_eq!(sent, r#"{"confirm":"Team a"}"#);
    assert_eq!(app.route(), &Route::Workspaces);
}

#[test]
fn the_environment_and_an_untouched_secret_stay_out_of_a_storage_change() {
    let setting = |key: &str, value: &str, set_by: Option<&str>| StorageSetting {
        key: key.into(),
        value: value.into(),
        is_set: true,
        set_by: set_by.map(Into::into),
    };
    let storage = Storage {
        description: "bucket uploads".into(),
        error: None,
        files: 1,
        settings: vec![
            setting("backend", "s3", None),
            setting("s3_bucket", "uploads", Some("S3_BUCKET")),
            setting("s3_secret_access_key", "", None),
        ],
    };
    let mut app = App::signed_in(Route::Storage, account(true));
    app.answer("GET /api/v1/admin/storage", Ok(&json(&storage)));
    assert_eq!(app.0.state.storage.set_by("s3_bucket"), Some("S3_BUCKET"));
    app.click("s3_direct_downloads-trigger");
    app.click("s3_direct_downloads-option-on");
    app.type_in("s3_region", "eu-west-1");
    app.press(Key::Enter);
    let sent = app.answer("PUT /api/v1/admin/storage", Err(422));
    assert!(sent.contains(r#""s3_direct_downloads":"on""#), "{sent}");
    assert!(sent.contains(r#""backend":"s3""#) && sent.contains(r#""s3_region":"eu-west-1""#));
    assert!(sent.contains(r#""s3_bucket":null"#) && sent.contains(r#""s3_secret_access_key":null"#));
    let StorageForm { loaded, .. } = &app.0.state.storage;
    assert!(loaded.is_some(), "a refusal keeps the form");
}

#[test]
fn the_keyboard_alone_opens_the_workspace_menu() {
    let mut app = App::signed_in(Route::Issues, account(false));
    for key in [Key::Tab, Key::Enter] {
        app.0.key(KeyEvent { key, mods: Mods::default() });
        app.frame();
    }
    assert!(app.0.state.menu.is_open());
}

#[test]
fn the_sidebar_shows_the_teams_one_is_in_and_follows_the_workspace() {
    let mut app = App::signed_in(Route::Issues, account(false));
    assert!(app.0.find("team-eng").is_some() && app.0.find("team-ops").is_none());
    app.0.state.client.sent.clear();
    app.0.update(|s, _| s.set_account(Account { current_workspace: Some("b".into()), ..account(false) }));
    app.frame();
    assert!(app.0.find("team-eng").is_none(), "the teams of the other workspace are gone at once");
    app.answer("GET /api/v1/workspaces/b/teams", Ok(&json(&vec![team("sre", false, true)])));
    app.answer("GET /api/v1/workspaces/b/notifications", Ok("[]"));
    assert!(app.0.find("team-sre").is_some());
}

#[test]
fn a_team_is_created_with_the_key_of_its_name() {
    let mut app = App::signed_in(Route::NewTeam, account(false));
    app.0.update(|s, _| s.teams.type_name("Équipe Core"));
    app.frame();
    app.click("team-private");
    app.click("save");
    let teams = json(&vec![team("eng", false, true), team("equ", true, true)]);
    let sent = app.answer("POST /api/v1/workspaces/a/teams", Ok(&teams));
    assert_eq!(sent, r#"{"key":"EQU","name":"Équipe Core","private":true}"#);
    assert_eq!(app.route(), &Route::Teams);
    assert!(app.0.find("team-equ").is_some());
}

#[test]
fn only_its_people_and_the_admins_change_a_team() {
    let person = |id: &str, joined| TeamPerson {
        id: format!("m-{id}"),
        user: Some(id.into()),
        name: id.into(),
        avatar: None,
        joined,
    };
    // Ada is a plain member of the workspace `b`, and not in `ops`.
    let plain = || Account { current_workspace: Some("b".into()), ..account(false) };
    let people = json(&vec![person("u1", false), person("u2", true)]);
    let mut app = App::signed_in_at(App::open_sized(Route::Team("ops".into()), 1600.0), plain(), &[]);
    app.answer("GET /api/v1/workspaces/b/teams/ops/members", Ok(&people));
    app.answer("GET /api/v1/workspaces/b/teams/ops/states", Ok(&json(&states("ops"))));
    assert!(app.0.find("save").is_none() && app.0.find("member-m-u2").is_none());
    app.click("member-m-u1");
    let joined = json(&vec![team("eng", false, true), team("ops", false, true)]);
    app.answer("PUT /api/v1/workspaces/b/teams/ops/members/m-u1", Ok(&joined));
    assert!(app.0.find("save").is_some() && app.0.find("member-m-u2").is_some());

    // Leaving a private team puts it out of sight.
    app.click("member-m-u1");
    app.answer("DELETE /api/v1/workspaces/b/teams/ops/members/m-u1", Ok(&json(&vec![team("eng", false, true)])));
    assert_eq!(app.route(), &Route::Teams);

    let mut app = App::signed_in(Route::Team("ops".into()), account(false));
    app.answer("GET /api/v1/workspaces/a/teams/ops/members", Ok(&people));
    assert!(app.0.find("save").is_some(), "an admin of the workspace");
    assert_eq!(App::signed_in(Route::Team("gone".into()), account(false)).route(), &Route::Teams);
}

const MINE: &str = "GET /api/v1/workspaces/a/my-issues?role=assignee";
const PEOPLE: &str = "GET /api/v1/workspaces/a/teams/eng/members";
const STATES: &str = "GET /api/v1/workspaces/a/teams/eng/states";

fn page(issues: Vec<Issue>, next: Option<&str>) -> String {
    json(&IssuePage { issues, next: next.map(Into::into) })
}

fn assigned(issue: Issue) -> Issue {
    Issue { assignee: Some("m1".into()), ..issue }
}

fn team_issues(workspace: &str, key: &str) -> Route {
    Route::TeamIssues { workspace: workspace.into(), key: key.into() }
}

impl App {
    fn press(&mut self, key: Key) {
        self.0.key(KeyEvent { key, mods: Mods::default() });
        self.frame();
        self.frame();
        self.no_menu_keeps_the_focus();
    }

    /// Whether the field keyed so is marked invalid for a screen reader, and what describes it.
    fn field_state(&self, key: &str) -> (bool, Option<String>) {
        let tree = self.0.accessibility_tree();
        let node = tree.nodes.iter().map(|(_, node)| node).find(|node| node.author_id() == Some(key));
        node.map_or((false, None), |node| (node.invalid().is_some(), node.description().map(str::to_owned)))
    }

    /// Where the focus is in the tree: the keys down to it.
    fn focused(&self) -> String {
        self.0.elements().into_iter().find(|e| e.focused).map(|e| e.path.to_string()).unwrap_or_default()
    }

    /// My issues, with these ones.
    fn with_issues(issues: Vec<Issue>) -> Self {
        let issues = issues.into_iter().map(assigned).collect();
        let mut app = Self::signed_in(Route::Issues, account(false));
        app.answer(MINE, Ok(&page(issues, None)));
        app.answer(PEOPLE, Ok("[]"));
        app.answer(STATES, Ok(&json(&states("eng"))));
        app
    }
}

#[test]
fn a_long_list_comes_page_by_page_and_only_the_rows_in_sight_are_built() {
    let many =
        |from: u32| (0..100).map(|n| assigned(issue(&(from - n).to_string(), "eng-todo", Priority::None))).collect();
    let mut app = App::signed_in(Route::Issues, account(false));
    app.answer(MINE, Ok(&page(many(200), Some("101"))));
    app.answer(PEOPLE, Ok("[]"));
    app.answer(STATES, Ok(&json(&states("eng"))));
    assert!(app.0.find("issue-200").is_some(), "the first page is shown before the second comes");
    app.answer(&format!("{MINE}&before=101"), Ok(&page(many(100), None)));
    assert!(app.0.state.client.sent.is_empty() && !app.0.state.issues.loading);
    assert_eq!(app.0.state.issues.order().count(), 200);
    assert!(app.0.find("issue-1").is_none(), "far below, so not built");

    // Tab reaches the list, End its last row.
    for _ in 0..20 {
        app.press(Key::Tab);
        if app.0.state.issues.selected_row().is_some() {
            break;
        }
    }
    assert_eq!(app.0.state.issues.selected_row().as_deref(), Some("issue-200"));
    app.press(Key::End);
    for _ in 0..120 {
        app.frame();
    }
    assert!(app.0.find("issue-1").is_some() && app.0.find("issue-200").is_none());
    for (key, row) in [
        (Key::Up, "issue-2"),
        (Key::PageUp, "issue-12"),
        (Key::Text("j".into()), "issue-11"),
        (Key::Home, "issue-200"),
        (Key::Up, "issue-200"),
    ] {
        app.press(key);
        assert_eq!(app.0.state.issues.selected_row().as_deref(), Some(row));
    }
}

#[test]
fn the_list_is_filtered_and_regrouped_from_its_menus() {
    let mut app = App::with_issues(vec![
        issue("3", "eng-todo", Priority::High),
        issue("2", "eng-doing", Priority::Low),
        issue("1", "eng-done", Priority::Low),
    ]);
    assert!(app.0.find("group-state-0-Doing").is_some());
    app.click("display-menu-trigger");
    app.click("grouping");
    app.click("group-by-priority");
    assert!(app.0.find("group-state-0-Doing").is_none() && app.0.find("group-priority-3").is_some());
    app.click("show-closed");
    assert!(app.0.find("issue-1").is_none(), "done is closed");
    app.click("show-closed");
    app.click("column-id");
    assert!(app.0.state.issues.hidden.contains(&crate::issues::Column::Id));
    app.press(Key::Escape);
    app.press(Key::Escape);

    app.click("filter-menu-trigger");
    assert!(app.0.find("filter-assignee").is_none(), "they are all mine");
    // Typed: the values themselves, of every kind.
    app.press(Key::Text("hig".into()));
    assert!(app.0.find("filter-priority-1").is_some() && app.0.find("filter-priority").is_none());
    app.press(Key::Escape);
    app.click("filter-menu-trigger");
    assert_eq!(app.0.state.issues.filter_query.text, "", "a new menu starts empty");
    app.click("filter-priority");
    app.click("filter-priority-1");
    assert!(app.0.find("issue-3").is_some() && app.0.find("issue-2").is_none());
    app.press(Key::Escape);
    app.press(Key::Escape);
    app.click("clear-filters");
    assert!(app.0.find("issue-2").is_some());
}

#[test]
fn pages_of_a_list_left_behind_are_ignored() {
    let mut app = App::signed_in(Route::Issues, account(false));
    app.0.update(|s, tx| s.go(team_issues("team-a", "ENG"), tx));
    app.frame();
    app.answer(MINE, Ok(&page(vec![issue("1", "eng-todo", Priority::None)], Some("1"))));
    app.answer(PEOPLE, Ok("[]"));
    assert!(app.0.state.issues.is_empty());
    app.answer("GET /api/v1/workspaces/a/teams/eng/issues", Err(500));
    assert!(app.0.find("retry").is_some());
    app.0.state.client.sent.clear();
    app.click("retry");
    app.answer("GET /api/v1/workspaces/a/teams/eng/issues", Ok(&page(vec![], None)));
    assert!(app.0.find("retry").is_none() && app.0.find("filter-menu-trigger").is_none());
}

#[test]
fn a_link_opens_the_workspace_it_names() {
    let mut app = App::signed_in(team_issues("team-b", "SRE"), account(false));
    let there = Account { current_workspace: Some("b".into()), ..account(false) };
    // Asked when signing in, then again with the teams of the workspace left.
    app.answer("PUT /api/v1/me/current-workspace", Ok(&json(&there)));
    app.0.state.client.sent.retain(|(request, _)| request.method == "GET");
    app.answer("GET /api/v1/workspaces/b/teams", Ok(&json(&vec![team("sre", false, true)])));
    app.answer("GET /api/v1/workspaces/b/notifications", Ok("[]"));
    app.answer("GET /api/v1/workspaces/b/teams/sre/issues", Ok(&page(vec![], None)));
    assert_eq!(app.route(), &team_issues("team-b", "SRE"));

    assert_eq!(App::signed_in(team_issues("team-a", "NOPE"), account(false)).route(), &Route::NotFound);
    assert_eq!(App::signed_in(team_issues("stranger", "ENG"), account(false)).route(), &Route::NotFound);
}

#[test]
fn the_menus_work_from_the_keyboard() {
    let mut app = App::with_issues(vec![issue("2", "eng-todo", Priority::High), issue("1", "eng-todo", Priority::Low)]);
    let open = |app: &mut App, trigger: &str| {
        for _ in 0..30 {
            if app.focused().contains(trigger) {
                return app.press(Key::Enter);
            }
            app.press(Key::Tab);
        }
        panic!("{trigger} is out of reach");
    };
    open(&mut app, "display-menu-trigger");
    for key in [Key::Right, Key::Down, Key::Enter] {
        app.press(key);
    }
    assert!(app.0.find("group-priority-1").is_some());
    app.press(Key::Escape);
    app.press(Key::Escape);
    assert!(app.focused().contains("display-menu-trigger"), "{}", app.focused());

    open(&mut app, "filter-menu-trigger");
    for key in [Key::Down, Key::Down, Key::Right, Key::Enter, Key::Escape, Key::Escape] {
        app.press(key);
    }
    assert_eq!(app.0.state.issues.order().collect::<Vec<_>>(), ["2"]);

    open(&mut app, "workspace-menu-trigger");
    app.press(Key::Enter);
    assert_eq!(app.route(), &Route::Preferences);
}

/// Ada and Bob are in the team; Cyd is not.
fn people() -> String {
    let person = |id: &str, user: &str, joined| TeamPerson {
        id: id.into(),
        user: Some(user.into()),
        name: format!("Person {id}"),
        avatar: None,
        joined,
    };
    json(&vec![person("m1", "u1", true), person("m2", "u2", true), person("m3", "u3", false)])
}

const CREATE: &str = "POST /api/v1/workspaces/a/teams/eng/issues";

#[test]
fn an_issue_is_created_from_the_keyboard_and_shows_up_in_the_list() {
    let mut app = App::signed_in(Route::Issues, account(false));
    app.answer(MINE, Ok(&page(vec![assigned(issue("1", "eng-todo", Priority::None))], None)));
    app.answer(PEOPLE, Ok(&people()));
    app.answer(STATES, Ok(&json(&states("eng"))));
    app.click("compose");
    app.answer(PEOPLE, Ok(&people()));
    assert!(app.focused().contains("compose-title"), "{}", app.focused());

    // Nothing typed: refused here.
    app.press(Key::Enter);
    assert!(app.0.state.client.sent.is_empty() && app.0.find("compose-error").is_some());

    app.press(Key::Text("Fix it".into()));
    for _ in 0..4 {
        app.press(Key::Tab);
    }
    assert!(app.focused().contains("compose-assignee"), "{}", app.focused());
    for key in [Key::Enter, Key::Down, Key::Enter] {
        app.press(key);
    }
    app.0.key(KeyEvent { key: Key::Enter, mods: Mods { cmd: true, ..Mods::default() } });
    app.frame();

    // A failure keeps what was typed.
    app.answer(CREATE, Err(500));
    assert_eq!(app.0.state.compose.error.as_deref(), Some("refused with 500"));
    app.click("compose-create");
    let created = Issue { assignee: Some("m1".into()), ..issue("2", "eng-todo", Priority::None) };
    let sent: bento_api::NewIssue = serde_json::from_str(&app.answer(CREATE, Ok(&json(&created)))).unwrap();
    assert_eq!((sent.title.as_str(), sent.assignee.as_deref()), ("Fix it", Some("m1")));
    // The new issue opens.
    assert!(!app.0.state.compose.open);
    assert_eq!(app.route(), &issue_route("ENG-2"));
    assert!(app.0.state.issues.order().any(|id| id == "2"), "it is in the list too");
}

#[test]
fn an_issue_assigned_to_nobody_is_not_one_of_mine() {
    let mut app = App::signed_in(Route::Issues, account(false));
    app.answer(MINE, Ok(&page(vec![assigned(issue("1", "eng-todo", Priority::None))], None)));
    app.answer(PEOPLE, Ok(&people()));
    app.answer(STATES, Ok(&json(&states("eng"))));
    // With Create more the list stays in sight.
    app.click("compose");
    app.answer(PEOPLE, Ok(&people()));
    app.press(Key::Text("Other".into()));
    app.click("compose-more");
    app.click("compose-create");
    app.answer(CREATE, Ok(&json(&issue("3", "eng-todo", Priority::None))));
    assert_eq!(app.route(), &Route::Issues);
    assert!(app.0.find("issue-3").is_none() && app.0.state.notice.is_some());
}

#[test]
fn closing_keeps_the_draft_and_canceling_drops_it() {
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    app.click("compose");
    app.press(Key::Text("Draft".into()));
    app.press(Key::Escape);
    assert!(!app.0.state.compose.open);
    app.click("compose");
    assert_eq!(app.0.state.compose.title.text, "Draft");
    app.press(Key::Tab);
    for key in [Key::Text("One".into()), Key::Enter, Key::Text("two".into())] {
        app.press(key);
    }
    assert_eq!(app.0.state.compose.description.text, "One\ntwo");
    app.click("compose-cancel");
    app.click("compose");
    assert_eq!(app.0.state.compose.title.text, "");
}

#[test]
fn create_more_keeps_the_dialog_and_its_properties() {
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    app.click("compose");
    app.answer(PEOPLE, Ok(&people()));
    app.press(Key::Text("First".into()));
    app.click("compose-priority-trigger");
    app.click("compose-priority-high");
    app.click("compose-more");
    app.click("compose-create");
    let sent = app.answer(CREATE, Ok(&json(&issue("2", "eng-todo", Priority::High))));
    let form = &app.0.state.compose;
    assert!(form.open && form.title.text.is_empty(), "the dialog stays, empty");
    let sent: bento_api::NewIssue = serde_json::from_str(&sent).unwrap();
    assert_eq!(sent.priority, Priority::High);
    assert!(app.0.find("compose-priority-trigger").is_some_and(|_| app.0.state.compose.open));
    assert!(app.focused().contains("compose-title"), "{}", app.focused());
}

#[test]
fn someone_in_no_team_cannot_create() {
    let mut app = App::open(Route::Issues);
    app.0.update(|s, tx| s.sign_in(account(false), tx));
    app.answer("GET /api/v1/workspaces/a/teams", Ok(&json(&vec![team("ops", false, false)])));
    app.click("compose");
    assert!(!app.0.state.compose.open);
}

const ISSUE: &str = "/api/v1/workspaces/a/issues/1";

fn issue_route(identifier: &str) -> Route {
    Route::Issue { workspace: "team-a".into(), identifier: identifier.into() }
}

fn happened(id: &str, action: Action) -> String {
    let activity = Activity {
        id: id.into(),
        at: "2026-12-20T08:05:00.000Z".into(),
        actor: Some("m1".into()),
        action,
        changes: Vec::new(),
        pull_request: None,
    };
    json(&ActivityPage { activity: vec![activity], next: None })
}

impl App {
    /// The page of `issue`, opened by its identifier.
    fn with_issue(identifier: &str, issue: &Issue) -> Self {
        let mut app = Self::signed_in(issue_route(identifier), account(false));
        app.answer(&format!("GET /api/v1/workspaces/a/issues/{identifier}"), Ok(&json(issue)));
        app.answer(&format!("GET /api/v1/workspaces/a/teams/{}/states", issue.team), Ok(&json(&states(&issue.team))));
        app.answer(&format!("GET /api/v1/workspaces/a/teams/{}/members", issue.team), Ok(&people()));
        app.answer(&format!("GET {ISSUE}/activity"), Ok(&happened("e1", Action::Created)));
        app.answer(&format!("GET {ISSUE}/comments"), Ok("[]"));
        app.answer(&format!("GET {ISSUE}/subscription"), Ok(r#"{"subscribed":true}"#));
        app
    }

    /// Answers the request for `expected`, wherever it is among those waiting.
    fn answer_any(&mut self, expected: &str, reply: &str) {
        let at = self.0.state.client.sent.iter().position(|(r, _)| format!("{} {}", r.method, r.path) == expected);
        let at = at.unwrap_or_else(|| panic!("{expected} is not asked"));
        let (_, then) = self.0.state.client.sent.remove(at);
        let reply = reply.as_bytes().to_vec();
        self.0.update(move |s, tx| then(s, Ok(reply), tx));
        self.frame();
    }

    /// As `answer_any`; returns what it carried.
    fn answer_last(&mut self, expected: &str, reply: &str) -> String {
        let sent = &self.0.state.client.sent;
        let carried = sent.iter().rev().find_map(|(r, _)| match &r.body {
            Body::Json(json) if format!("{} {}", r.method, r.path) == expected => Some(json.clone()),
            _ => None,
        });
        self.answer_any(expected, reply);
        carried.unwrap()
    }

    /// Answers a review with nothing said of the agent; returns what it carried.
    fn answer_sent(&mut self, expected: &str) -> String {
        let sent = &mut self.0.state.client.sent;
        let at = sent.iter().position(|(r, _)| format!("{} {}", r.method, r.path) == expected);
        let (request, then) = sent.remove(at.unwrap_or_else(|| panic!("{expected} is not asked")));
        let Body::Json(json) = request.body else { panic!("no body") };
        let reply = br#"{"reviews":[],"session":null,"not_sent_back":null}"#.to_vec();
        self.0.update(move |s, tx| then(s, Ok(reply), tx));
        self.frame();
        json
    }

    /// A key no control takes, as the shell gets it.
    fn shortcut(&mut self, text: &str, shift: bool) {
        let event = KeyEvent { key: Key::Text(text.into()), mods: Mods { shift, ..Mods::default() } };
        self.0.update(move |s, tx| {
            crate::shell::on_key(s, &event, tx);
        });
        self.frame();
    }

    fn type_in(&mut self, key: &str, text: &str) {
        self.click(key);
        self.0.key(KeyEvent { key: Key::Text("a".into()), mods: Mods { cmd: true, ..Mods::default() } });
        self.press(Key::Text(text.into()));
    }
}

#[test]
fn an_issue_opens_from_the_list_and_back() {
    let mut app =
        App::with_issues(vec![issue("2", "eng-todo", Priority::None), issue("1", "eng-todo", Priority::None)]);
    app.0.update(|s, _| s.issues.select("1"));
    app.0.update(|_, tx| tx.focus("issue-list", false));
    app.frame();
    app.press(Key::Enter);
    assert_eq!(app.route(), &issue_route("ENG-1"));
    app.answer("GET /api/v1/workspaces/a/issues/ENG-1", Ok(&json(&issue("1", "eng-todo", Priority::None))));
    assert!(app.focused().contains("issue-page"), "{}", app.focused());

    app.0.state.client.sent.clear();
    app.0.update(|s, tx| s.go(Route::Issues, tx));
    app.frame();
    app.frame();
    assert_eq!(app.0.state.issues.selected_row().as_deref(), Some("issue-1"));
    assert!(app.focused().contains("issue-list"), "{}", app.focused());
    app.click("issue-2");
    assert_eq!(app.route(), &issue_route("ENG-2"));
}

#[test]
fn fields_are_saved_when_left_and_only_what_changed_is_sent() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    let patch = format!("PATCH {ISSUE}");
    app.type_in("issue-title", "Better");
    app.press(Key::Enter);
    // Typed while the first change is on its way: its answer leaves it alone.
    app.type_in("issue-due-date", "2027-01-31");
    let renamed = Issue { title: "Better".into(), ..issue("1", "eng-todo", Priority::None) };
    assert_eq!(app.answer(&patch, Ok(&json(&renamed))), r#"{"title":"Better"}"#);
    app.answer(&format!("GET {ISSUE}/activity?after=e1"), Ok(&happened("e2", Action::Restored)));
    assert_eq!(app.0.state.detail.due_date.text, "2027-01-31");

    // Leaving the page saves it too, and a refusal is told on the next one.
    app.0.update(|s, tx| s.go(Route::Preferences, tx));
    assert_eq!(app.answer(&patch, Err(422)), r#"{"due_date":"2027-01-31"}"#);
    assert_eq!(app.0.state.notice, Some(Notice::Error("Not saved: refused with 422".into())));
    assert!(app.0.state.client.sent.is_empty());

    // An empty title is refused here, beside the field and read aloud.
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    app.type_in("issue-title", " ");
    app.0.take_announcements();
    app.press(Key::Enter);
    assert!(app.0.state.client.sent.is_empty() && app.0.find("issue-title-error").is_some());
    let refused = Some(bento_api::rules::TITLE_INVALID.to_owned());
    assert_eq!(app.field_state("issue-title"), (true, refused.clone()));
    let said = app.0.take_announcements();
    assert!(said.iter().any(|(words, how)| Some(words) == refused.as_ref() && *how == rune::LiveRegion::Assertive));
    app.type_in("issue-title", "Better");
    app.press(Key::Enter);
    assert!(app.0.find("issue-title-error").is_none() && !app.field_state("issue-title").0);
    // A bad estimate, beside its own field.
    app.type_in("issue-estimate", "x");
    app.press(Key::Enter);
    assert!(app.field_state("issue-estimate").0 && app.0.find("issue-estimate-error").is_some());
}

#[test]
fn a_property_is_chosen_from_the_keyboard_and_adds_to_the_activity() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    for _ in 0..20 {
        if app.focused().contains("issue-state") {
            break;
        }
        app.press(Key::Tab);
    }
    for key in [Key::Enter, Key::Down, Key::Enter] {
        app.press(key);
    }
    let done = issue("1", "eng-doing", Priority::None);
    assert_eq!(app.answer(&format!("PATCH {ISSUE}"), Ok(&json(&done))), r#"{"state":"eng-doing"}"#);
    app.answer(&format!("GET {ISSUE}/activity?after=e1"), Ok(&happened("e2", Action::Trashed)));
    assert!(app.0.find("activity-e1-0").is_some() && app.0.find("activity-e2-0").is_some());
}

#[test]
fn an_old_identifier_leads_to_the_issue_and_an_unknown_one_nowhere() {
    let app = App::with_issue("OLD-7", &issue("1", "eng-todo", Priority::None));
    assert_eq!(app.route(), &issue_route("ENG-1"));

    let mut app = App::signed_in(issue_route("ENG-9"), account(false));
    app.answer("GET /api/v1/workspaces/a/issues/ENG-9", Err(404));
    assert_eq!(app.route(), &Route::NotFound);
}

#[test]
fn others_and_the_trash_are_read_only() {
    let elsewhere = Issue { team: "ops".into(), ..issue("1", "ops-todo", Priority::None) };
    let trashed = Issue { trashed_at: Some("2026-12-20".into()), ..issue("1", "eng-todo", Priority::None) };
    for shown in [elsewhere, trashed] {
        let mut app = App::with_issue("ENG-1", &shown);
        app.0.update(|s, tx| {
            s.detail.title = rune::TextEdit::new("Mine");
            s.go(Route::Preferences, tx);
        });
        assert!(app.0.state.client.sent.is_empty());
    }
}

fn said(id: &str, parent: Option<&str>, author: &str, body: &str) -> Comment {
    Comment {
        id: id.into(),
        issue: "1".into(),
        parent: parent.map(Into::into),
        author: author.into(),
        body: body.into(),
        created_at: format!("2026-12-20T10:00:0{id}.000Z"),
        edited_at: None,
        deleted_at: None,
    }
}

#[test]
fn a_thread_is_written_answered_and_changed_by_its_authors() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    let comments = format!("{ISSUE}/comments");
    assert!(app.0.find("comment-composer").is_some() && app.0.find("comment-new").is_some());

    // Control and Return sends it; the field empties once it is saved.
    app.type_in("comment-new", "**Ready?**");
    app.0.key(KeyEvent { key: Key::Enter, mods: Mods { cmd: true, ..Mods::default() } });
    app.frame();
    app.click("comment-new-send");
    let sent = app.answer(&format!("POST {comments}"), Ok(&json(&said("1", None, "m1", "**Ready?**"))));
    assert_eq!(sent, r#"{"body":"**Ready?**","parent":null}"#, "sent once");
    assert!(app.0.state.client.sent.is_empty());
    assert_eq!(app.0.state.detail.thread.list.len(), 1);
    assert!(app.0.find("comment-new").is_some() && app.0.find("comment-1-markdown").is_some());

    // Someone else answers, live: only its author may change it, anyone in the team may answer it.
    let theirs = said("2", Some("1"), "m2", "Yes");
    app.changes(8, vec![Change::Comment(Box::new(theirs))]);
    assert!(app.0.find("comment-2").is_some());
    assert!(app.0.find("comment-edit-1").is_some() && app.0.find("comment-edit-2").is_none());
    assert!(app.0.find("comment-answer-1").is_some() && app.0.find("comment-answer-2").is_none(), "one reply deep");

    app.click("comment-answer-1");
    assert!(app.focused().contains("comment-reply-1"), "{}", app.focused());
    app.press(Key::Text("Good".into()));
    app.click("comment-reply-1-send");
    let sent = app.answer(&format!("POST {comments}"), Ok(&json(&said("3", Some("1"), "m1", "Good"))));
    assert_eq!(sent, r#"{"body":"Good","parent":"1"}"#);
    assert!(app.0.find("comment-reply-1").is_none(), "closed once sent");

    // A change starts from its text; Escape drops it.
    app.click("comment-edit-1");
    assert_eq!(app.0.find("comment-change-1").map(|_| ()), Some(()));
    app.press(Key::Escape);
    assert!(app.0.find("comment-change-1").is_none() && app.0.state.client.sent.is_empty());
    app.click("comment-edit-1");
    app.press(Key::Text(" Now.".into()));
    app.click("comment-change-1-send");
    let edited = Comment { body: "**Ready?** Now.".into(), edited_at: Some("x".into()), ..said("1", None, "m1", "") };
    let sent = app.answer(&format!("PATCH {comments}/1"), Ok(&json(&edited)));
    assert_eq!(sent, r#"{"body":"**Ready?** Now."}"#);

    // Deleted while answered: it stays, empty.
    app.click("comment-delete-1");
    let gone = Comment { deleted_at: Some("x".into()), ..said("1", None, "m1", "") };
    app.answer(&format!("DELETE {comments}/1"), Ok(&json(&gone)));
    assert!(app.0.find("comment-gone-1").is_some() && app.0.find("comment-2").is_some());

    // Empty is refused here; outside the team there is no field.
    app.click("comment-new-send");
    assert!(app.0.state.client.sent.is_empty() && app.0.find("notice").is_some());
    let elsewhere = Issue { team: "ops".into(), ..issue("1", "ops-todo", Priority::None) };
    let app = App::with_issue("ENG-1", &elsewhere);
    assert!(app.0.find("comment-new").is_none() && app.0.find("comments").is_some());
}

#[test]
fn a_label_is_added_in_place_of_the_other_one_of_its_group_and_taken_off() {
    let held = Issue { labels: vec!["feature".into()], ..issue("1", "eng-todo", Priority::None) };
    let mut app = App::with_issue("ENG-1", &held);
    assert!(app.0.find("issue-label-feature").is_some());
    for _ in 0..30 {
        if app.focused().contains("issue-label-add") {
            break;
        }
        app.press(Key::Tab);
    }
    // The menu opens on its first label, Bug.
    for key in [Key::Enter, Key::Enter] {
        app.press(key);
    }
    let bugged = Issue { labels: vec!["bug".into()], ..held.clone() };
    assert_eq!(app.answer(&format!("PATCH {ISSUE}"), Ok(&json(&bugged))), r#"{"labels":["bug"]}"#, "one of Kind");
    app.answer(&format!("GET {ISSUE}/activity?after=e1"), Ok(&happened("e2", Action::Restored)));
    assert!(app.0.find("issue-label-bug").is_some() && app.0.find("issue-label-feature").is_none());
    app.click("issue-label-bug");
    assert_eq!(app.answer(&format!("PATCH {ISSUE}"), Ok(&json(&held))), r#"{"labels":[]}"#);

    // The activity names them.
    let change = bento_api::FieldChange {
        field: bento_api::IssueField::Labels,
        before: Some(r#"["feature"]"#.into()),
        after: Some(r#"["bug","gone"]"#.into()),
    };
    let page = ActivityPage {
        activity: vec![Activity {
            changes: vec![change],
            ..serde_json::from_str::<ActivityPage>(&happened("e3", Action::Updated)).unwrap().activity.remove(0)
        }],
        next: None,
    };
    app.answer(&format!("GET {ISSUE}/activity?after=e2"), Ok(&json(&page)));
    // Added, added a deleted one, removed.
    assert!((0..3).all(|at| app.0.find(&format!("activity-e3-{at}")).is_some()));
}

#[test]
fn the_list_is_filtered_by_label() {
    let tagged = |id: &str, labels: &[&str]| Issue {
        labels: labels.iter().map(|label| (*label).to_owned()).collect(),
        ..issue(id, "eng-todo", Priority::None)
    };
    let mut app = App::with_issues(vec![tagged("2", &["bug"]), tagged("1", &["backend"])]);
    app.click("filter-menu-trigger");
    app.click("filter-labels");
    assert!(app.0.find("filter-label-feature").is_none(), "only those the issues hold");
    app.click("filter-label-bug");
    assert!(app.0.find("issue-2").is_some() && app.0.find("issue-1").is_none());
}

#[test]
fn a_label_is_made_in_a_team_and_shared_ones_are_for_the_admins() {
    let member = Account { workspaces: vec![workspace("a", Role::Member)], ..account(false) };
    let mut app = App::signed_in(Route::Labels, member);
    app.skip_labels();
    assert!(app.0.find("label-bug").is_some() && app.0.find("label-edit-bug").is_none(), "shared: an admin's");
    assert!(app.0.find("label-edit-backend").is_some(), "of a team they are in");
    app.type_in("label-name", "Frontend");
    app.click("label-save");
    let sent = app.answer("POST /api/v1/workspaces/a/labels", Ok(&json(&labels().labels[2])));
    assert!(
        sent.starts_with(r##"{"name":"Frontend","color":"#"##) && sent.ends_with(r#","team":"eng","group":null}"#),
        "{sent}"
    );
    app.answer("GET /api/v1/workspaces/a/labels", Ok(&json(&labels())));
    assert!(matches!(&app.0.state.notice, Some(Notice::Done(_))));

    app.click("label-delete-backend");
    let left = Labels { labels: labels().labels.into_iter().take(2).collect(), ..labels() };
    app.answer("DELETE /api/v1/workspaces/a/labels/backend", Ok(&json(&left)));
    assert!(app.0.find("label-backend").is_none());
}

/// The server's side of one description.
struct Room(Document);

impl Room {
    /// The page of an issue whose description is `text`, once its document is open.
    fn with(text: &str) -> (App, Self) {
        let issue = Issue {
            description: Some(text.into()),
            description_version: Some(1),
            ..issue("1", "eng-todo", Priority::None)
        };
        let mut app = App::with_issue("ENG-1", &issue);
        let room = Self(Document::default());
        room.0.set_markdown(text);
        app.hear(Heard::Opened);
        room.open(&mut app);
        (app, room)
    }

    fn open(&self, app: &mut App) {
        let [LiveRequest::Open { issue, has }] = &*std::mem::take(&mut app.0.state.client.said) else {
            panic!("the document is not asked for");
        };
        let update = has.as_ref().map_or_else(|| self.0.encode(), |has| self.0.since(&has.0).unwrap());
        let has = Bytes(self.0.version());
        app.hear(Heard::Message(json(&LiveMessage::Document { issue: issue.clone(), update: Bytes(update), has })));
        app.later();
    }

    /// Someone else turns the description into `text`.
    fn edit(&self, app: &mut App, text: &str) {
        let update = self.0.set_markdown(text);
        self.tell(app, update);
    }

    fn tell(&self, app: &mut App, update: Vec<u8>) {
        app.hear(Heard::Message(json(&LiveMessage::Edits { issue: "1".into(), updates: vec![Bytes(update)] })));
        app.later();
        app.later();
    }

    /// Takes what the client wrote, and tells it so.
    fn read(&self, app: &mut App) -> String {
        app.later();
        for said in std::mem::take(&mut app.0.state.client.said) {
            let LiveRequest::Edit { issue, update } = said else {
                assert!(matches!(said, LiveRequest::Here { .. }), "not an edit: {said:?}");
                continue;
            };
            assert_eq!(issue, "1");
            assert!(self.0.take(&update.0).unwrap(), "an edit that brings nothing");
            self.tell(app, update.0);
        }
        self.0.markdown()
    }
}

impl App {
    /// A second later.
    fn later(&mut self) {
        self.frame();
        let now = self.1;
        self.0.update(|s, tx| _ = crate::state::poll(s, now, tx));
        self.frame();
    }

    fn draft(&self) -> String {
        self.0.state.detail.editing.as_ref().expect("no block is open").draft.text.clone()
    }

    fn with_ctrl(&mut self, key: Key) {
        self.0.key(KeyEvent { key, mods: Mods { cmd: true, ..Mods::default() } });
        self.frame();
        self.frame();
    }
}

#[test]
fn two_people_write_in_the_same_block() {
    let (mut app, room) = Room::with("# Plan\n\nShip it.\n\nThe end.");
    app.click("edit-1");
    app.frame();
    assert!(app.focused().contains("block-editor"), "{}", app.focused());
    assert!(app.0.state.client.said.is_empty());

    // The caret stays where they write, whatever is written before it or after it.
    // Both parts at the same time: on a busy machine, the real one would put a pause between them.
    // Rune adds the time of the frame to the one it is given.
    let same_time = |app: &mut App| {
        let hour = std::time::UNIX_EPOCH + std::time::Duration::from_secs(3600);
        app.0.set_wall_time(hour - std::time::Duration::from_secs_f64(app.1));
    };
    same_time(&mut app);
    app.press(Key::Text(" Now".into()));
    assert_eq!(room.read(&mut app), "# Plan\n\nShip it. Now\n\nThe end.");
    room.edit(&mut app, "# Plan B\n\nPlease: ship it. Now\n\nThe end.");
    room.edit(&mut app, "# Plan B\n\nPlease: ship it. Now!\n\nThe end.");
    assert_eq!(app.draft(), "Please: ship it. Now!");
    same_time(&mut app);
    app.press(Key::Text(" or never".into()));
    assert_eq!(room.read(&mut app), "# Plan B\n\nPlease: ship it. Now or never!\n\nThe end.");

    // Undoing takes back what was written here, only that.
    // Both parts were typed without a pause: one step.
    app.with_ctrl(Key::Text("z".into()));
    app.with_ctrl(Key::Text("z".into()));
    assert_eq!(room.read(&mut app), "# Plan B\n\nPlease: ship it.!\n\nThe end.");
    app.with_ctrl(Key::Text("y".into()));
    assert!(room.read(&mut app).contains("ship it. Now or never!"));

    // A word being composed is not cut by what others write.
    app.0.ime(Ime::Preedit("に".into(), None, Vec::new()));
    app.frame();
    room.edit(&mut app, &room.0.markdown().replace("Please", "Pretty please"));
    assert!(app.draft().starts_with("Please"), "{}", app.draft());
    app.0.ime(Ime::Commit("日本".into()));
    app.frame();
    let text = room.read(&mut app);
    assert!(text.contains("Pretty please: ship it. Now or never日本!"), "{text}");

    // What is put before the selection is not part of it.
    app.with_ctrl(Key::Text("a".into()));
    room.edit(&mut app, &text.replace("Pretty", "Oh! Pretty"));
    app.press(Key::Text("Go.".into()));
    let text = room.read(&mut app);
    assert!(text.contains("\n\nOh! Go.\n\n"), "{text}");

    app.press(Key::Escape);
    assert!(app.0.find("block-editor").is_none() && app.focused().contains("edit-1"), "{}", app.focused());
    assert_eq!(room.read(&mut app), text, "Escape loses nothing");
}

#[test]
fn others_are_seen_where_they_write() {
    let (mut app, room) = Room::with("One é.\n\nTwo.\n\nThree.");
    let place = |at| Bytes(room.0.hold(at, true).encode());
    let hear = |app: &mut App, message: &LiveMessage| {
        app.hear(Heard::Message(json(message)));
        app.later();
        app.later();
    };
    let here = |connection: &str, member: &str, name: &str, at: Option<(usize, usize)>| LiveMessage::Here {
        issue: "1".into(),
        person: bento_api::Viewer {
            connection: connection.into(),
            member: member.into(),
            name: name.into(),
            selection: at.map(|(anchor, focus)| bento_api::Selection { anchor: place(anchor), focus: place(focus) }),
        },
    };
    let own = match &app.0.state.session {
        crate::state::Session::In(account) => account.current().unwrap().member.clone(),
        _ => panic!("signed out"),
    };
    let shown = |app: &App, key: &str| app.0.find(key).is_some();
    hear(&mut app, &here("a", &own, "Me", None));
    assert!(!shown(&app, "issue-viewers"), "their own other window");

    // Bob reads in one window, and writes in another.
    hear(&mut app, &here("b", "bob", "Bob", None));
    assert!(shown(&app, "issue-viewers") && !shown(&app, "block-1-people"));
    hear(&mut app, &here("c", "bob", "Bob", Some((11, 13))));
    assert!(shown(&app, "block-1-people") && !shown(&app, "block-0-people") && !shown(&app, "block-2-people"));
    assert_eq!(crate::presence::viewers(&app.0.state.documents["1"]).len(), 1);

    // In the block that is open, his selection follows what is written before it.
    app.click("edit-1");
    app.later();
    app.later();
    let marks = |app: &App| {
        let open = app.0.state.detail.editing.as_ref().unwrap();
        let marks = crate::presence::highlights(&app.0.state.documents["1"], 9, &open.draft.text);
        marks.iter().map(|mark| (mark.start, mark.end)).collect::<Vec<_>>()
    };
    assert!(shown(&app, "block-people"));
    assert_eq!(marks(&app), [(2, 4), (4, 4)]);
    app.0.state.detail.editing.as_mut().unwrap().draft.set_caret(0);
    app.press(Key::Text("Oh ".into()));
    assert_eq!(marks(&app), [(5, 7), (7, 7)]);

    // They are told where this one is, once for each place.
    app.later();
    app.0.state.client.said.clear();
    app.0.state.detail.editing.as_mut().unwrap().draft.set_caret(1);
    app.later();
    app.later();
    let said = std::mem::take(&mut app.0.state.client.said);
    let [LiveRequest::Here { selection: Some(told), .. }] = &*said else { panic!("{said:?}") };
    let told = bento_collab::Place::decode(&told.focus.0).unwrap();
    assert_eq!(app.0.state.documents["1"].document.locate(&told), Some(10));
    app.press(Key::Escape);
    app.later();
    let said = std::mem::take(&mut app.0.state.client.said);
    assert!(matches!(&*said, [LiveRequest::Here { selection: None, .. }]), "{said:?}");

    // A place nobody can read, or that is not there yet, is not shown. The person is.
    let odd = Bytes(b"garbage".to_vec());
    let mut lost = here("c", "bob", "Bob", None);
    if let LiveMessage::Here { person, .. } = &mut lost {
        person.selection = Some(bento_api::Selection { anchor: odd.clone(), focus: odd });
    }
    hear(&mut app, &lost);
    assert!(shown(&app, "issue-viewers") && !shown(&app, "block-1-people"));

    for connection in ["b", "c"] {
        assert!(shown(&app, "issue-viewers"));
        hear(&mut app, &LiveMessage::Gone { issue: "1".into(), connection: connection.into() });
    }
    assert!(!shown(&app, "issue-viewers"));
    hear(&mut app, &here("c", "bob", "Bob", None));
    app.hear(Heard::Closed);
    assert!(!shown(&app, "issue-viewers"), "nobody is known without a connection");
}

#[test]
fn what_is_written_without_a_connection_is_saved_after() {
    let (mut app, room) = Room::with("One.\n\nTwo.");
    app.click("edit-0");
    app.frame();
    app.press(Key::Text(" Sent".into()));
    // Sent, and lost on the way.
    app.later();
    let edits =
        |app: &App| app.0.state.client.said.iter().filter(|said| matches!(said, LiveRequest::Edit { .. })).count();
    assert_eq!(edits(&app), 1);
    app.0.state.client.said.clear();
    app.hear(Heard::Closed);
    app.press(Key::Text(" and not.".into()));
    assert!(app.0.state.client.said.is_empty());
    assert!(app.0.find("block-problem").unwrap().0 > 0.0, "they are told");

    // They even leave the page, and come back on a new connection.
    app.0.update(|s, tx| s.go(Route::Preferences, tx));
    room.0.set_markdown("One.\n\nBy Bob.\n\nTwo.");
    app.later();
    app.later();
    app.answer("GET /api/v1/me", Ok(&json(&account(false))));
    app.hear(Heard::Opened);
    room.open(&mut app);
    assert_eq!(room.read(&mut app), "One. Sent and not.\n\nBy Bob.\n\nTwo.");
    assert!(matches!(&*app.0.state.client.said, [LiveRequest::Close { .. }]), "{:?}", app.0.state.client.said);
    assert!(app.0.state.documents.is_empty());
}

#[test]
fn a_new_block_and_a_description_that_closes() {
    let (mut app, room) = Room::with("");
    app.click("edit-new");
    app.frame();
    app.press(Key::Text("First.".into()));
    // A press on another one closes it.
    app.click("edit-new");
    app.frame();
    app.press(Key::Text("Second.".into()));
    for key in [Key::Enter, Key::Enter, Key::Text("Third.".into())] {
        app.press(key);
    }
    assert_eq!(room.read(&mut app), "First.\n\nSecond.\n\nThird.\n");
    // Those after it already have the number they get once it is closed.
    app.with_ctrl(Key::Enter);
    assert!(app.focused().contains("edit-1"), "{}", app.focused());

    // Emptied, it goes.
    app.click("edit-2");
    app.frame();
    app.with_ctrl(Key::Text("a".into()));
    app.press(Key::Backspace);
    app.press(Key::Escape);
    assert_eq!(room.read(&mut app), "First.\n\nSecond.");

    // The issue goes to the trash while they write: the text can still be copied.
    app.click("edit-1");
    app.frame();
    app.press(Key::Text(" Lost".into()));
    app.hear(Heard::Message(json(&LiveMessage::DocumentClosed { issue: "1".into() })));
    app.later();
    assert_eq!(app.0.state.documents.len(), 1, "not before the next frame: a browser would refuse what they type");
    app.later();
    assert_eq!(app.draft(), "Second. Lost");
    app.0.state.client.said.clear();
    app.press(Key::Text("?".into()));
    app.press(Key::Escape);
    assert!(app.0.find("block-editor").is_none() && app.0.state.client.said.is_empty());
}

impl App {
    /// What the server tells, on the line that is open.
    fn hear(&mut self, heard: Heard) {
        let (path, listener) = self.0.state.client.line.take().unwrap();
        self.0.update(|s, tx| listener(s, heard, tx));
        // Not if it was just replaced.
        self.0.state.client.line.get_or_insert((path, listener));
        self.frame();
    }

    fn changes(&mut self, last: i64, changes: Vec<Change>) {
        self.hear(Heard::Message(json(&LiveMessage::Changes { last, changes })));
    }

    fn line(&self) -> &str {
        &self.0.state.client.line.as_ref().unwrap().0
    }

    fn ids(&self) -> Vec<&str> {
        self.0.state.issues.order().collect()
    }

    fn poll(&mut self, now: f64) {
        self.0.update(|s, tx| assert!(!crate::state::poll(s, now, tx)));
    }
}

fn mine(id: &str, at: &str) -> Issue {
    Issue { updated_at: at.into(), ..assigned(issue(id, "eng-todo", Priority::None)) }
}

fn upsert(issue: Issue) -> Change {
    Change::Issue(Box::new(issue))
}

#[test]
fn a_list_follows_the_changes_and_is_read_once() {
    let mut app = App::with_issues(vec![mine("2", "20"), mine("1", "10")]);
    assert_eq!(app.line(), "/api/v1/workspaces/a/live?after=7", "from before anything was read");
    app.hear(Heard::Opened);
    app.0.update(|s, _| s.issues.select("1"));
    let trashed = Issue { trashed_at: Some("x".into()), ..mine("2", "21") };
    app.changes(8, vec![upsert(mine("3", "30")), upsert(trashed), upsert(issue("4", "eng-todo", Priority::None))]);
    assert_eq!(app.ids(), ["3", "1"], "4 is not mine");
    assert_eq!(app.0.state.issues.selected_row().as_deref(), Some("issue-1"));
    app.changes(9, vec![Change::IssueGone { id: "3".into() }]);
    assert_eq!(app.ids(), ["1"]);

    // Seen again at once, without asking; another list is asked for, and shows what is known of it.
    app.0.update(|s, tx| s.go(team_issues("team-a", "ENG"), tx));
    assert_eq!(app.ids(), ["4", "1"]);
    assert_eq!(app.0.state.client.sent.pop().unwrap().0.path, "/api/v1/workspaces/a/teams/eng/members");
    let (four, one) = (Issue { title: "Old".into(), updated_at: "0".into(), ..mine("4", "0") }, mine("1", "10"));
    // Read before 3 was gone, before 4 changed and before 5 was created.
    app.changes(10, vec![upsert(issue("5", "eng-todo", Priority::None))]);
    app.answer("GET /api/v1/workspaces/a/teams/eng/issues", Ok(&page(vec![four, mine("3", "30"), one], None)));
    assert_eq!(app.ids(), ["5", "4", "1"]);
    assert!(app.0.state.issues.issue(1).is_some_and(|issue| issue.title == "Issue 4"));
    app.0.update(|s, tx| s.go(Route::Issues, tx));
    app.0.update(|s, tx| s.go(team_issues("team-a", "ENG"), tx));
    assert!(app.0.state.client.sent.is_empty() && app.ids().len() == 3);

    // Once the line is cut, lists are asked for again.
    app.hear(Heard::Closed);
    app.0.update(|s, tx| s.go(Route::Issues, tx));
    app.answer(MINE, Ok(&page(vec![], None)));
    assert!(app.ids().is_empty());
}

#[test]
fn a_lost_line_is_opened_again_from_the_last_change() {
    let mut app = App::with_issues(vec![mine("1", "10")]);
    app.hear(Heard::Opened);
    app.changes(12, vec![]);
    let me = "GET /api/v1/me";
    app.hear(Heard::Closed);
    app.poll(100.0);
    app.poll(100.9);
    assert!(app.0.state.client.sent.is_empty());
    app.poll(101.0);
    app.answer(me, Err(0));
    // Twice as long each time.
    app.poll(102.0);
    app.poll(103.9);
    assert!(app.0.state.client.sent.is_empty());
    app.poll(104.0);
    app.answer(me, Ok(&json(&Account { current_workspace: Some("b".into()), ..account(false) })));
    assert_eq!(app.line(), "/api/v1/workspaces/a/live?after=12", "another window may be in another workspace");

    // Not understood: everything is read again.
    app.hear(Heard::Opened);
    app.hear(Heard::Message(r#"{"type":"changes","last":13,"changes":[{"moon":1}]}"#.into()));
    app.poll(200.0);
    app.poll(201.0);
    app.answer(me, Ok(&json(&account(false))));
    assert_eq!(app.line(), "/api/v1/workspaces/a/live");
    app.hear(Heard::Closed);
    app.poll(300.0);
    app.poll(302.0);
    app.answer(me, Err(401));
    assert_eq!(app.route(), &Route::Login);
}

#[test]
fn after_a_reload_the_list_goes_on_under_the_new_key_of_its_team() {
    let mut app = App::signed_in(team_issues("team-a", "ENG"), account(false));
    let issues = "GET /api/v1/workspaces/a/teams/eng/issues";
    let other = Issue { team: "ops".into(), ..mine("9", "9") };
    app.answer(issues, Ok(&page(vec![issue("1", "eng-todo", Priority::None)], None)));
    app.answer(PEOPLE, Ok("[]"));
    app.answer(STATES, Ok(&json(&states("eng"))));
    app.hear(Heard::Opened);
    app.changes(8, vec![upsert(other)]);
    app.hear(Heard::Message(json(&LiveMessage::Reload { last: 20 })));
    assert_eq!(app.ids(), ["1"], "still there meanwhile");
    let renamed = Team { key: "CORE".into(), ..team("eng", false, true) };
    app.answer("GET /api/v1/workspaces/a/teams", Ok(&json(&vec![renamed])));
    assert_eq!(app.route(), &team_issues("team-a", "CORE"));
    let sent: Vec<_> = app.0.state.client.sent.iter().map(|(request, _)| request.path.clone()).collect();
    assert!(sent.iter().any(|path| issues.ends_with(path.as_str())), "{sent:?}");
    app.0.state.client.sent.clear();
    app.0.update(|s, tx| s.go(Route::Issues, tx));
    assert!(app.ids().is_empty(), "the team of 9 is out of sight");
}

#[test]
fn a_list_on_its_way_when_a_reload_comes_is_asked_for_again() {
    let issues = "GET /api/v1/workspaces/a/teams/eng/issues";
    let mut app = App::with_issues(vec![mine("9", "9")]);
    app.hear(Heard::Opened);
    app.0.update(|s, tx| s.go(team_issues("team-a", "ENG"), tx));
    app.hear(Heard::Message(json(&LiveMessage::Reload { last: 20 })));
    app.answer(issues, Ok(&page(vec![issue("1", "eng-todo", Priority::None)], None)));
    app.answer(PEOPLE, Ok("[]"));
    app.answer("GET /api/v1/workspaces/a/teams", Ok(&json(&vec![team("eng", false, true)])));
    app.answer("GET /api/v1/workspaces/a/notifications", Ok("[]"));
    assert_eq!(app.ids(), ["9"], "what came from before the reload is not taken");
    app.answer(STATES, Ok(&json(&states("eng"))));
    app.answer(issues, Ok(&page(vec![issue("2", "eng-todo", Priority::None)], None)));
    assert_eq!(app.ids(), ["2"]);
}

#[test]
fn the_open_issue_follows_the_changes_but_what_is_typed_stays() {
    let one = |title: &str, at: &str| Issue {
        title: title.into(),
        description: Some("Text.".into()),
        description_version: Some(1),
        ..mine("1", at)
    };
    let listed = |issue: Issue| upsert(Issue { description: None, description_version: None, ..issue });
    let mut app = App::with_issue("ENG-1", &one("One", "10"));
    app.hear(Heard::Opened);
    app.changes(8, vec![listed(one("One", "10"))]);
    assert!(app.0.state.client.sent.is_empty(), "nothing new");

    app.type_in("issue-due-date", "2027");
    app.changes(9, vec![listed(one("Two", "20"))]);
    let theirs = Issue { description: Some("By Bob.".into()), ..one("Two", "20") };
    app.answer(&format!("GET {ISSUE}"), Ok(&json(&theirs)));
    app.answer(&format!("GET {ISSUE}/activity?after=e1"), Ok(&happened("e2", Action::Restored)));
    let page = &app.0.state.detail;
    assert_eq!((page.title.text.as_str(), page.due_date.text.as_str()), ("Two", "2027"));
    assert_eq!(page.issue().unwrap().description.as_deref(), Some("By Bob."));

    // A new count of people does not touch the rest.
    app.changes(10, vec![Change::Team(Team { members: 2, ..team("eng", false, true) })]);
    app.answer("GET /api/v1/workspaces/a/teams/eng/members", Ok(&people()));
    app.changes(11, vec![Change::IssueGone { id: "1".into() }]);
    assert_eq!(app.route(), &Route::NotFound);
}

#[test]
fn checked_issues_change_together() {
    let mut app =
        App::with_issues(vec![issue("1", "eng-todo", Priority::None), issue("2", "eng-todo", Priority::None)]);
    assert!(app.0.find("bulk-bar").is_none());
    app.click("check-1");
    app.click("check-2");
    for menu in ["bulk-state-trigger", "bulk-assignee-trigger"] {
        app.click(menu);
        app.press(Key::Escape);
    }
    app.click("bulk-priority-trigger");
    app.click("bulk-priority-high");
    for id in ["1", "2"] {
        let high = assigned(issue(id, "eng-todo", Priority::High));
        let sent = app.answer(&format!("PATCH /api/v1/workspaces/a/issues/{id}"), Ok(&json(&high)));
        assert_eq!(sent, r#"{"priority":"high"}"#);
    }
    assert!(app.0.state.issues.checked_issues().all(|issue| issue.priority == Priority::High));
    app.click("bulk-clear");
    assert!(app.0.find("bulk-bar").is_none());
}

#[test]
fn the_plus_of_a_group_starts_an_issue_in_it() {
    let mut app = App::with_issues(vec![issue("1", "eng-doing", Priority::None)]);
    app.click("add-state-0-Doing");
    app.answer(PEOPLE, Ok(&people()));
    app.press(Key::Text("In progress".into()));
    app.click("compose-create");
    let sent: bento_api::NewIssue =
        serde_json::from_str(&app.answer(CREATE, Ok(&json(&issue("2", "eng-doing", Priority::None))))).unwrap();
    assert_eq!(sent.state.as_deref(), Some("eng-doing"));
}

#[test]
fn g_then_s_opens_the_settings() {
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    let key = |text: &str| KeyEvent { key: Key::Text(text.into()), mods: Mods::default() };
    app.0.update(|s, tx| {
        crate::shell::on_key(s, &key("g"), tx);
        crate::shell::on_key(s, &key("s"), tx);
    });
    app.frame();
    assert_eq!(app.route(), &Route::Preferences);
}

#[test]
fn the_palette_opens_with_cmd_k_and_runs_what_is_typed() {
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    let cmd_k = KeyEvent {
        key: Key::Command('k'),
        mods: Mods { cmd: true, logo: cfg!(target_os = "macos"), ..Mods::default() },
    };
    app.0.update(|s, tx| {
        crate::shell::on_key(s, &cmd_k, tx);
    });
    app.frame();
    assert!(app.0.find("palette").is_some() && app.focused().contains("palette-query"), "{}", app.focused());
    app.type_in("palette-query", "settings");
    assert!(app.0.find("palette-settings").is_some() && app.0.find("palette-compose").is_none());
    app.press(Key::Enter);
    assert_eq!(app.route(), &Route::Preferences);
    assert!(app.0.find("palette").is_none());
}

#[test]
fn c_starts_an_issue_from_anywhere_in_the_shell() {
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    let c = KeyEvent { key: Key::Text("c".into()), mods: Mods::default() };
    app.0.update(|s, tx| {
        assert!(crate::shell::on_key(s, &c, tx));
    });
    app.frame();
    assert!(app.0.state.compose.open);
}

/// An agent of the workspace, the workspace's, granted to all of it.
fn agent(id: &str, name: &str, may_start: bool) -> Agent {
    Agent {
        id: id.into(),
        name: name.into(),
        mode: bento_api::LaunchMode::Headless,
        settings: serde_json::Map::new(),
        owner: None,
        on_owner_leave: bento_api::OnOwnerLeave::Transfer,
        grants: vec![bento_api::AgentGrant::default()],
        may_start,
        created_at: "2026-12-23T10:00:00Z".into(),
    }
}

fn member(id: &str, name: &str, role: Role) -> bento_api::Member {
    bento_api::Member {
        id: id.into(),
        user: if id == "m1" { "u1".into() } else { format!("user-{id}") },
        name: name.into(),
        email: format!("{}@bento.local", name.to_lowercase()),
        create_agents: false,
        avatar: None,
        role,
        joined_at: "2026-12-01T00:00:00.000Z".into(),
    }
}

fn told(id: &str, kind: NotificationKind, read: bool) -> Notification {
    Notification {
        id: id.into(),
        kind,
        actor: Some(NotificationActor { id: "m2".into(), name: "Grace Hopper".into(), avatar: None }),
        issue: Some(NotificationIssue {
            id: "1".into(),
            identifier: "ENG-1".into(),
            title: "Ship the inbox".into(),
            state: "In Progress".into(),
            category: StateCategory::Started,
            color: "#f2c94c".into(),
        }),
        comment: (kind == NotificationKind::Commented).then(|| "Looks good to me".into()),
        from: Some("Todo".into()),
        to: Some("In Progress".into()),
        created_at: "2026-12-20T10:00:00.000Z".into(),
        read_at: read.then(|| "2026-12-20T11:00:00.000Z".into()),
        snoozed_until: None,
        returned_at: None,
    }
}

#[test]
fn an_admin_invites_from_the_members_page_and_gets_the_link_once() {
    let mut app = App::signed_in(Route::Members, account(false));
    let people =
        vec![member("m1", "Ada", Role::Admin), member("m2", "Owen", Role::Owner), member("m3", "Bob", Role::Member)];
    app.answer("GET /api/v1/workspaces/a/members", Ok(&json(&people)));
    app.answer("GET /api/v1/workspaces/a/invitations", Ok("[]"));
    app.skip_labels();
    // An admin changes the role of a member, not of an owner; and leaves rather than removes themself.
    assert!(app.0.find("role-m3-trigger").is_some() && app.0.find("remove-m3").is_some());
    assert!(app.0.find("role-m2-trigger").is_none() && app.0.find("remove-m2").is_none());
    assert!(app.0.find("leave").is_some());

    app.click("invite");
    app.0.update(|s, _| s.members.dialog.as_mut().unwrap().email = rune::TextEdit::new("nope"));
    app.click("send-invite");
    assert!(app.0.state.client.sent.is_empty(), "refused here first");
    app.click("invite-role-guest");
    app.0.update(|s, _| s.members.dialog.as_mut().unwrap().email = rune::TextEdit::new(" Zoe@Bento.local "));
    app.click("send-invite");
    assert_eq!(app.0.state.members.dialog.as_ref().unwrap().error.as_deref(), Some("A guest needs a team to work in."));
    app.click("invite-team-eng");
    app.click("send-invite");
    let invitation = bento_api::Invitation {
        id: "i1".into(),
        email: "zoe@bento.local".into(),
        role: Role::Guest,
        teams: vec!["eng".into()],
        invited_by: Some("Ada".into()),
        created_at: "2026-12-20T00:00:00.000Z".into(),
        expires_at: "2026-12-27T00:00:00.000Z".into(),
    };
    let made = bento_api::InvitationCreated { invitation, link: "https://bento.local/invite/t0k".into() };
    let sent = app.answer("POST /api/v1/workspaces/a/invitations", Ok(&json(&made)));
    assert_eq!(sent, r#"{"email":"zoe@bento.local","role":"guest","teams":["eng"]}"#);
    assert!(app.0.find("copy-link").is_some());
    assert!(app.0.find("invitation-i1").is_some() && app.0.find("revoke-i1").is_some());
    app.click("invite-done");
    assert!(app.0.state.members.dialog.is_none());
}

#[test]
fn a_guest_has_no_members_page() {
    let mut guest = account(false);
    guest.workspaces[0].role = Role::Guest;
    let app = App::signed_in(Route::Members, guest);
    assert_eq!(app.route(), &Route::Workspaces);
}

#[test]
fn an_invitation_link_makes_the_account_when_signed_out() {
    let mut app = App::open(Route::Invite("t0k".into()));
    app.0.update(|s, tx| s.sign_out(tx));
    app.frame();
    assert_eq!(app.route(), &Route::Invite("t0k".into()), "not sent to the login");
    let preview = bento_api::InvitationPreview {
        workspace: "a".into(),
        workspace_name: "Team a".into(),
        email: "ada@bento.local".into(),
        role: Role::Member,
        invited_by: Some("Owen".into()),
        has_account: false,
    };
    app.answer("GET /api/v1/invitations/t0k", Ok(&json(&preview)));
    assert!(app.0.find("invite-name").is_some());
    app.0.update(|s, _| {
        s.members.page.name = rune::TextEdit::new("Ada");
        s.members.page.password = rune::SecretInput::new("short");
    });
    app.click("join");
    assert!(app.0.state.client.sent.is_empty());
    assert_eq!(app.0.state.members.page.error.as_deref(), Some(bento_api::rules::PASSWORD_INVALID));
    app.0.update(|s, _| s.members.page.password = rune::SecretInput::new("long enough"));
    app.click("join");
    let sent = app.answer("POST /api/v1/invitations/t0k/account", Ok(&json(&account(false))));
    assert_eq!(sent, r#"{"name":"Ada","password":"long enough"}"#);
    assert_eq!(app.route(), &Route::Issues);
}

#[test]
fn the_inbox_is_read_cleared_and_opens_the_issues() {
    let list = [
        told("n3", NotificationKind::Commented, false),
        told("n2", NotificationKind::StateChanged, false),
        told("n1", NotificationKind::Assigned, true),
    ];
    let mut app = App::signed_in_told(Route::Issues, account(false), &list);
    let inbox = "/api/v1/workspaces/a/notifications";
    app.0.state.client.sent.clear();
    // The sidebar counts what is unread; G then I opens the inbox.
    assert!(app.0.find("nav-inbox-count").is_some());
    let key = |text: &str| KeyEvent { key: Key::Text(text.into()), mods: Mods::default() };
    app.0.update(|s, tx| {
        crate::shell::on_key(s, &key("g"), tx);
        crate::shell::on_key(s, &key("i"), tx);
    });
    app.frame();
    assert_eq!(app.route(), &Route::Inbox);

    // The first one is open on the right, and read.
    assert!(app.0.find("inbox-preview").is_some() && app.0.find("inbox-comment").is_some());
    let sent = app.answer(&format!("PATCH {inbox}/n3"), Ok(&json(&list)));
    assert_eq!(sent, r#"{"read":true}"#);
    // J goes to the next one; U marks it unread again.
    app.press(Key::Text("j".into()));
    assert_eq!(app.0.state.inbox.selected.as_deref(), Some("n2"));
    let read = [list[0].clone(), told("n2", NotificationKind::StateChanged, true), list[2].clone()];
    app.answer(&format!("PATCH {inbox}/n2"), Ok(&json(&read)));
    app.press(Key::Text("u".into()));
    assert_eq!(app.answer(&format!("PATCH {inbox}/n2"), Ok(&json(&list))), r#"{"read":false}"#);

    // Backspace archives it and selects the next.
    app.press(Key::Backspace);
    assert_eq!(app.0.state.inbox.selected.as_deref(), Some("n1"));
    let left = [list[0].clone(), list[2].clone()];
    app.answer(&format!("DELETE {inbox}/n2"), Ok(&json(&left)));
    assert_eq!(app.0.state.inbox.list.as_ref().map(Vec::len), Some(2));

    // Everything read at once, from the menu.
    app.click("inbox-more-button");
    app.click("inbox-read-all");
    let all_read = [told("n3", NotificationKind::Commented, true), list[2].clone()];
    app.answer(&format!("PUT {inbox}/read"), Ok(&json(&all_read)));
    assert_eq!(app.0.state.inbox.unread(), 0);

    // The server says it moved: it is loaded again.
    app.changes(9, vec![Change::Inbox]);
    app.answer(&format!("GET {inbox}"), Ok(&json(&Vec::<Notification>::new())));
    assert!(app.0.find("empty-state").is_some());
}

#[test]
fn a_mention_says_so_with_the_comment_if_it_is_in_one() {
    let comment = Some("@Ada can you look?".to_owned());
    let list = [
        Notification { comment, ..told("n2", NotificationKind::Mentioned, false) },
        told("n1", NotificationKind::Mentioned, false),
    ];
    assert_eq!(crate::inbox::sentence(&list[0]), "mentioned you");
    let mut app = App::signed_in_told(Route::Inbox, account(false), &list);
    app.press(Key::Text("j".into()));
    assert!(app.0.find("inbox-comment").is_some());
    app.press(Key::Text("j".into()));
    assert_eq!(app.0.state.inbox.selected.as_deref(), Some("n1"));
    assert!(app.0.find("inbox-preview").is_some() && app.0.find("inbox-comment").is_none());
}

#[test]
fn a_notification_is_snoozed_with_h_and_found_in_the_list_of_what_is() {
    let list = [told("n2", NotificationKind::Commented, true), told("n1", NotificationKind::Assigned, true)];
    let mut app = App::signed_in_told(Route::Inbox, account(false), &list);
    let inbox = "/api/v1/workspaces/a/notifications";
    app.0.state.client.sent.clear();
    app.press(Key::Text("j".into()));
    assert_eq!(app.0.state.inbox.selected.as_deref(), Some("n2"));

    // H asks when, on its first answer; Escape leaves it where it is.
    app.press(Key::Text("h".into()));
    assert!(app.0.find("snooze-panel").is_some());
    app.press(Key::Escape);
    assert!(app.0.find("snooze-panel").is_none() && app.0.state.client.sent.is_empty());

    app.press(Key::Text("h".into()));
    app.click("snooze-tomorrow");
    assert_eq!(app.0.state.inbox.selected.as_deref(), Some("n1"), "the next one");
    let sent = app.answer(&format!("PUT {inbox}/n2/snooze"), Ok(&json(&[list[1].clone()])));
    assert!(sent.starts_with(r#"{"until":"20"#) && sent.ends_with(r#"Z"}"#), "{sent}");
    assert_eq!(app.0.state.inbox.list.as_ref().map(Vec::len), Some(1));
    assert!(matches!(&app.0.state.notice, Some(Notice::Done(said)) if said.starts_with("Snoozed until ")));

    // The list says when it comes back; the time changes there.
    app.click("inbox-snoozed");
    let until = Some("2999-07-14T12:00:00.000Z".to_owned());
    let snoozed = Notification { snoozed_until: until.clone(), ..list[0].clone() };
    let reminder = Notification {
        snoozed_until: until,
        actor: None,
        comment: None,
        ..told("n3", NotificationKind::Reminder, false)
    };
    app.answer(&format!("GET {inbox}/snoozed"), Ok(&json(&[snoozed, reminder.clone()])));
    assert_eq!(app.0.state.inbox.unread(), 0, "a reminder to come is not unread");
    app.click("snoozed-change-n2");
    app.type_in("snooze-day", "2001-01-01");
    app.click("snooze-set");
    assert!(app.0.find("snooze-error").is_some() && app.field_state("snooze-day").0);
    app.type_in("snooze-day", "2999-01-31");
    app.type_in("snooze-time", "08:15");
    app.press(Key::Enter);
    let sent = app.answer(&format!("PUT {inbox}/n2/snooze"), Ok(&json(&[list[1].clone()])));
    assert!(sent.starts_with(r#"{"until":"2999-01-3"#), "{sent}");
    let snoozed = Notification { snoozed_until: Some("2999-01-31T08:15:00.000Z".into()), ..list[0].clone() };
    app.answer(&format!("GET {inbox}/snoozed"), Ok(&json(&[snoozed, reminder.clone()])));

    // Taken back: a notification returns to the inbox, a reminder is cancelled.
    app.click("snoozed-undo-n2");
    app.answer(&format!("DELETE {inbox}/n2/snooze"), Ok(&json(&list)));
    app.answer(&format!("GET {inbox}/snoozed"), Ok(&json(&[reminder])));
    app.click("snoozed-undo-n3");
    app.answer(&format!("DELETE {inbox}/n3"), Ok(&json(&list)));
    app.answer(&format!("GET {inbox}/snoozed"), Ok("[]"));
    assert!(app.0.find("empty-state").is_some());
    app.click("inbox-snoozed");
    assert!(app.0.find("inbox-list").is_some());
    app.click("inbox-snoozed");
    app.answer(&format!("GET {inbox}/snoozed"), Ok("[]"));
    app.click("nav-inbox");
    assert!(app.0.find("inbox-list").is_some(), "the sidebar leads to the inbox itself");
}

#[test]
fn a_snooze_that_is_refused_puts_the_notification_back() {
    let list = [told("n1", NotificationKind::Assigned, true)];
    let mut app = App::signed_in_told(Route::Inbox, account(false), &list);
    let inbox = "/api/v1/workspaces/a/notifications";
    app.0.state.client.sent.clear();
    app.press(Key::Text("j".into()));
    app.click("inbox-snooze");
    app.click("snooze-next-week");
    assert_eq!(app.0.state.inbox.list.as_ref().map(Vec::len), Some(0));
    app.answer(&format!("PUT {inbox}/n1/snooze"), Err(500));
    app.answer(&format!("GET {inbox}"), Ok(&json(&list)));
    assert_eq!(app.0.state.inbox.list.as_ref().map(Vec::len), Some(1));
}

#[test]
fn what_came_back_says_since_when() {
    let back =
        |id: &str, kind| Notification { returned_at: Some("2027-01-05T09:00:00.000Z".into()), ..told(id, kind, false) };
    let reminder = Notification { actor: None, ..back("n2", NotificationKind::Reminder) };
    assert_eq!(crate::inbox::summary(&reminder), "Bento reminds you of this issue");
    let snoozed = back("n1", NotificationKind::Assigned);
    let list = [snoozed, reminder, told("n0", NotificationKind::Assigned, true)];
    let mut app = App::signed_in_told(Route::Inbox, account(false), &list);
    for (shown, why) in [(true, "snoozed"), (false, "a reminder arrives once"), (false, "never snoozed")] {
        app.press(Key::Text("j".into()));
        assert_eq!(app.0.find("inbox-returned").is_some(), shown, "{why}");
    }
}

#[test]
fn a_reminder_is_set_on_an_issue_with_shift_h_or_its_menu() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    app.0.state.client.sent.clear();
    app.shortcut("H", true);
    app.frame();
    app.shortcut("c", false);
    assert!(!app.0.state.compose.open, "keys wait while it asks when");
    app.click("snooze-tomorrow");
    let sent = app.answer(&format!("POST {ISSUE}/reminders"), Ok("[]"));
    assert!(sent.starts_with(r#"{"until":"20"#), "{sent}");
    app.click("issue-more-button");
    app.click("issue-remind");
    assert!(app.0.find("snooze-panel").is_some());

    // Both keys are listed under ?.
    app.press(Key::Escape);
    app.shortcut("?", false);
    let listed = format!("{:?}", app.0.accessibility_tree());
    assert!(listed.contains("H: Snooze the notification") && listed.contains("⇧ H: Remind me of the issue"));
}

#[test]
fn what_needs_them_is_answered_dismissed_and_opened_with_the_keyboard() {
    use bento_api::{AttentionItem, AttentionKind, AttentionPage, ToReview};
    let item = |id: &str, kind| {
        let of = told(id, NotificationKind::Assigned, false);
        AttentionItem {
            id: id.into(),
            kind,
            since: of.created_at,
            issue: of.issue.unwrap(),
            session: Some(format!("run-{id}")),
            agent: of.actor,
            question: (kind == AttentionKind::Answer).then(|| "Which one?".into()),
            choices: if kind == AttentionKind::Answer { vec!["A".into(), "B".into()] } else { vec![] },
            summary: None,
            review: (kind == AttentionKind::Review).then(|| ToReview {
                url: "https://g.example/1".into(),
                title: None,
                head: "abc".into(),
                ci_status: bento_api::CiStatus::Failure,
                ci_url: None,
                diff_bytes: Some(2048),
            }),
            criteria: 3,
            proved: 2,
            cost_micros: 450_000,
        }
    };
    let page = |items: Vec<AttentionItem>| AttentionPage { count: items.len(), items, next: None };
    let all =
        vec![item("q", AttentionKind::Answer), item("r", AttentionKind::Review), item("f", AttentionKind::Failed)];
    let queue = "/api/v1/workspaces/a/attention";
    let mut app = App::signed_in(Route::Attention, account(false));
    app.answer(&format!("GET {queue}"), Ok(&json(&page(all.clone()))));
    assert!(app.0.find("nav-attention-count").is_some());
    let key = |app: &mut App, text: &str| {
        let event = KeyEvent { key: Key::Text(text.into()), mods: Mods::default() };
        app.0.update(|s, tx| _ = crate::shell::on_key(s, &event, tx));
        app.frame();
    };
    key(&mut app, "j");
    assert!(app.focused().ends_with("/attention-open-q"), "{}", app.focused());

    // Answered from the list: it leaves at once, and the next one takes the focus.
    app.click("attention-choice-q-1");
    let sent = app.answer("POST /api/v1/workspaces/a/issues/1/agent-sessions/run-q/answer", Ok("[]"));
    assert_eq!(sent, r#"{"answer":"B"}"#);
    assert!(app.0.find("attention-q").is_none());
    assert!(app.focused().ends_with("/attention-open-r"), "{}", app.focused());
    app.answer(&format!("GET {queue}"), Ok(&json(&page(all[1..].to_vec()))));
    key(&mut app, "j");
    assert!(app.focused().ends_with("/attention-open-f"));
    app.click("attention-dismiss-f");
    app.answer(&format!("DELETE {queue}/run-f"), Ok(&json(&page(all[1..2].to_vec()))));
    assert!(app.0.find("attention-f").is_none() && app.0.find("attention-r").is_some());

    // Someone else reviewed it: it goes without a reload.
    app.changes(9, vec![Change::Attention]);
    app.answer(&format!("GET {queue}"), Ok(&json(&page(vec![]))));
    assert!(app.0.find("empty-state").is_some() && app.0.find("nav-attention-count").is_none());

    app.changes(10, vec![Change::Attention]);
    app.answer(&format!("GET {queue}"), Ok(&json(&page(all))));
    key(&mut app, "j");
    app.press(Key::Enter);
    assert_eq!(app.route(), &Route::Issue { workspace: "team-a".into(), identifier: "ENG-1".into() });
}

#[test]
fn an_issue_is_linked_by_identifier_and_unlinked() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    let links = bento_api::IssueLinks {
        parent: Some(issue("7", "eng-todo", Priority::None)),
        children: vec![issue("8", "eng-todo", Priority::None)],
        relations: vec![bento_api::RelatedIssue {
            kind: bento_api::RelationKind::Blocks,
            issue: issue("9", "eng-todo", Priority::None),
        }],
    };
    let shown = links.clone();
    app.0.update(move |s, _| s.detail.links.links = shown);
    app.frame();
    for key in ["link-parent", "sub-issue-8", "link-blocks-9", "add-sub-issue"] {
        assert!(app.0.find(key).is_some(), "{key}");
    }
    app.click("link-button");
    app.click("link-as-blocked_by");
    app.type_in("link-issue", "ENG-4");
    app.press(Key::Enter);
    let sent = app.answer(&format!("POST {ISSUE}/relations"), Ok(&json(&links)));
    assert_eq!(sent, r#"{"kind":"blocked_by","issue":"ENG-4"}"#);
    assert!(app.0.find("link-issue").is_none(), "the form closes");
    app.click("unlink-blocks-9");
    app.answer(&format!("DELETE {ISSUE}/relations/blocks/9"), Ok(&json(&links)));
    app.click("unlink-parent");
    assert_eq!(
        app.answer(&format!("PATCH {ISSUE}"), Ok(&json(&issue("1", "eng-todo", Priority::None)))),
        r#"{"parent":null}"#
    );
}

fn project(id: &str, name: &str) -> bento_api::Project {
    bento_api::Project {
        id: id.into(),
        name: name.into(),
        summary: "The big one".into(),
        color: "#5e6ad2".into(),
        status: bento_api::ProjectStatus::Started,
        lead: Some("m1".into()),
        start_date: None,
        target_date: Some("2027-03-31".into()),
        teams: vec!["eng".into()],
        repositories: vec![],
        creator: Some("m1".into()),
        progress: bento_api::Progress { issues: 10, started: 2, completed: 3 },
        health: None,
        description: None,
        description_version: None,
        milestones: None,
        initiative: None,
        created_at: String::new(),
        updated_at: String::new(),
        started_at: None,
        completed_at: None,
        canceled_at: None,
    }
}

fn milestone(id: &str, name: &str, issues: u32) -> bento_api::Milestone {
    let progress = bento_api::Progress { issues, started: 0, completed: 1 };
    bento_api::Milestone { id: id.into(), name: name.into(), target_date: None, progress }
}

#[test]
fn a_project_is_created_and_its_page_says_what_deleting_keeps() {
    const PROJECTS: &str = "GET /api/v1/workspaces/a/projects";
    let mut app = App::signed_in(Route::Projects, account(false));
    app.answer(PROJECTS, Ok(&json(&vec![project("p1", "Launch")])));
    app.answer(PEOPLE, Ok(&people()));
    assert!(app.0.find("project-p1").is_some());
    app.click("projects-tab-closed");
    assert!(app.0.find("project-p1").is_none(), "a started one is not closed");
    app.click("projects-tab-all-projects");

    // The dialog refuses an empty name, then creates in the first of their teams.
    app.click("projects-new");
    app.click("project-new-create");
    assert!(app.0.find("project-new-error").is_some() && app.0.state.client.sent.is_empty());
    app.0.update(|s, _| s.projects.form.name = rune::TextEdit::new(" Billing "));
    app.frame();
    app.click("project-new-create");
    let made = project("p2", "Billing");
    let sent: bento_api::NewProject =
        serde_json::from_str(&app.answer("POST /api/v1/workspaces/a/projects", Ok(&json(&made)))).unwrap();
    assert_eq!((sent.name.as_str(), sent.teams.as_slice()), ("Billing", &["eng".to_owned()][..]));
    let page = Route::Project { workspace: "team-a".into(), id: "p2".into(), issues: false };
    assert_eq!(app.route(), &page);
    let full = bento_api::Project {
        description: Some("# Plan".into()),
        description_version: Some(1),
        milestones: Some(vec![milestone("m1", "Beta", 4), milestone("m2", "GA", 0)]),
        ..made.clone()
    };
    app.answer("GET /api/v1/workspaces/a/projects/p2", Ok(&json(&full)));
    assert!(app.0.find("project-percent").is_some() && app.0.find("milestone-m2").is_some());

    // A milestone's target date is typed in place.
    app.type_in("milestone-date-m2", "2027-01-31");
    app.press(Key::Enter);
    let ga = bento_api::Milestone { target_date: Some("2027-01-31".into()), ..milestone("m2", "GA", 0) };
    let full = bento_api::Project { milestones: Some(vec![milestone("m1", "Beta", 4), ga]), ..full };
    let dated = app.answer("PATCH /api/v1/workspaces/a/milestones/m2", Ok(&json(&full)));
    assert!(dated.contains("2027-01-31"), "{dated}");

    // A milestone opens the project's issues, only its own, until the filter is taken off.
    app.click("milestone-open-m2");
    assert_eq!(app.route(), &Route::Project { workspace: "team-a".into(), id: "p2".into(), issues: true });
    let of = |id: &str, milestone: Option<&str>| Issue {
        project: Some("p2".into()),
        milestone: milestone.map(Into::into),
        ..issue(id, "eng-todo", Priority::None)
    };
    app.answer("GET /api/v1/workspaces/a/projects/p2", Ok(&json(&full)));
    app.answer(
        "GET /api/v1/workspaces/a/projects/p2/issues",
        Ok(&self::page(vec![of("1", Some("m2")), of("2", Some("m1")), of("3", None)], None)),
    );
    app.answer(PEOPLE, Ok(&people()));
    app.answer(STATES, Ok(&json(&states("eng"))));
    assert_eq!(app.0.state.issues.order().collect::<Vec<_>>(), ["1"]);
    app.click("project-milestone-filter-clear");
    assert_eq!(app.0.state.issues.order().count(), 3);
    app.click("project-tab-overview");
    app.answer("GET /api/v1/workspaces/a/projects/p2", Ok(&json(&full)));
    assert_eq!(app.0.state.issues.milestone, None, "the overview shows them all");

    app.click("project-initiative-button");
    app.press(Key::Escape);

    // A milestone that goes hands its issues to another.
    app.click("milestone-more-m1");
    app.click("milestone-delete-m1");
    assert!(app.0.find("milestone-move-none").is_some());
    app.click("milestone-move-m2");
    app.click("milestone-confirm-delete");
    let left = bento_api::Project { milestones: Some(vec![milestone("m2", "GA", 4)]), ..full.clone() };
    app.answer("DELETE /api/v1/workspaces/a/milestones/m1?move_to=m2", Ok(&json(&left)));
    assert!(app.0.find("milestone-m1").is_none());

    // Deleting the project says its issues stay.
    app.0.update(|s, _| s.load_project_actions());
    let actions = json(&vec![extension_action(bento_api::ActionTarget::Project, "p2")]);
    app.answer("GET /api/v1/workspaces/a/projects/p2/extension-actions", Ok(&actions));
    app.click("project-more-button");
    app.click("extension-action-0");
    assert_eq!(app.0.take_url_requests().len(), 1);
    app.click("project-more-button");
    app.click("project-delete");
    assert!(app.0.find("project-delete-dialog").is_some());
    app.click("project-confirm-delete");
    app.answer("DELETE /api/v1/workspaces/a/projects/p2", Ok(&json(&vec![project("p1", "Launch")])));
    assert_eq!(app.route(), &Route::Projects);
    assert!(matches!(&app.0.state.notice, Some(Notice::Done(words)) if words.contains("stay")));
}

#[test]
fn the_repositories_of_a_project_are_added_opened_changed_and_removed_by_keyboard() {
    const PROJECT: &str = "GET /api/v1/workspaces/a/projects/p1";
    const CHANGE: &str = "PATCH /api/v1/workspaces/a/projects/p1";
    let with = |all: &[(&str, bento_api::LinkProvider)]| {
        let one = |(address, provider): &(&str, _)| bento_api::ProjectRepository {
            address: (*address).to_owned(),
            provider: *provider,
        };
        json(&bento_api::Project { repositories: all.iter().map(one).collect(), ..project("p1", "Launch") })
    };
    let github = ("https://github.com/acme/app", bento_api::LinkProvider::Github);
    let forge = ("ssh://git@code.acme.dev:2222/acme/api.git", bento_api::LinkProvider::Other);
    let route = Route::Project { workspace: "team-a".into(), id: "p1".into(), issues: false };
    let mut app = App::signed_in(route, account(false));
    app.answer(PROJECT, Ok(&with(&[])));
    app.answer(PEOPLE, Ok(&people()));
    assert!(app.0.find("project-repositories").is_none(), "a project without one looks as it did");

    // A token never leaves the app, and what was typed stays.
    app.0.update(|_, tx| tx.focus("repository-add", false));
    app.press(Key::Enter);
    app.type_in("repository-address", "https://me:token@github.com/acme/app");
    app.press(Key::Enter);
    let (invalid, why) = app.field_state("repository-address");
    assert!(invalid && why.is_some_and(|why| why.contains("token")));
    assert!(!app.0.state.client.sent.iter().any(|(sent, _)| sent.method == "PATCH"));
    app.type_in("repository-address", " https://github.com/acme/app ");
    app.press(Key::Enter);
    let sent = app.answer(CHANGE, Ok(&with(&[github])));
    assert_eq!(sent, r#"{"repositories":["https://github.com/acme/app"]}"#);
    assert!(app.0.find("repository-address").is_none() && app.focused().contains("repository-add"));

    // The same one by SSH is refused; Escape gives up.
    app.press(Key::Enter);
    app.type_in("repository-address", "git@github.com:acme/app.git");
    app.press(Key::Enter);
    assert!(app.0.find("repository-error").is_some());
    app.press(Key::Escape);
    assert!(app.0.find("repository-address").is_none() && app.focused().contains("repository-add"));

    // An SSH address opens its page in the browser, and is copied as it was given.
    app.0.update(|s, _| s.hear_projects());
    app.answer(PROJECT, Ok(&with(&[github, forge])));
    app.0.update(|_, tx| tx.focus(format!("repository-open-{}", forge.0), false));
    app.press(Key::Enter);
    let opened: Vec<String> = app.0.take_url_requests().iter().map(ToString::to_string).collect();
    assert_eq!(opened, ["https://code.acme.dev/acme/api"]);
    app.click(&format!("repository-more-{}", forge.0));
    app.click("repository-copy");
    assert!(matches!(&app.0.state.notice, Some(Notice::Done(_))));

    // Changed in place, then removed.
    app.click(&format!("repository-more-{}", forge.0));
    app.click("repository-change");
    app.type_in("repository-address", "https://codeberg.org/acme/api");
    app.press(Key::Enter);
    let codeberg = ("https://codeberg.org/acme/api", bento_api::LinkProvider::Forgejo);
    let sent = app.answer(CHANGE, Ok(&with(&[github, codeberg])));
    assert_eq!(sent, r#"{"repositories":["https://github.com/acme/app","https://codeberg.org/acme/api"]}"#);
    app.0.update(|_, tx| tx.focus(format!("repository-more-{}", github.0), false));
    for key in [Key::Enter, Key::End, Key::Enter] {
        app.press(key);
    }
    let sent = app.answer(CHANGE, Ok(&with(&[codeberg])));
    assert_eq!(sent, r#"{"repositories":["https://codeberg.org/acme/api"]}"#);
    assert!(app.focused().contains("repository-add"));
}

fn extension_action(on: bento_api::ActionTarget, object: &str) -> bento_api::ObjectAction {
    bento_api::ObjectAction {
        extension: "Shell".into(),
        on,
        object: object.into(),
        label: [("en".to_owned(), "Open in browser".to_owned()), ("fr".to_owned(), "Ouvrir".to_owned())].into(),
        url: format!("https://shell.example/{object}"),
        open: bento_api::ActionOpen::Panel,
    }
}

fn cycle(id: &str, number: u32, state: bento_api::CycleState, moved: u32) -> bento_api::Cycle {
    bento_api::Cycle {
        id: id.into(),
        team: "eng".into(),
        number,
        name: None,
        starts_at: format!("2026-12-{:02}T00:00:00Z", number.saturating_mul(7)),
        ends_at: format!("2026-12-{:02}T00:00:00Z", number.saturating_mul(7).saturating_add(7)),
        starts_on: format!("2026-12-{:02}", number.saturating_mul(7)),
        ends_on: format!("2026-12-{:02}", number.saturating_mul(7).saturating_add(6)),
        state,
        days_left: if state == bento_api::CycleState::Current { 4 } else { 0 },
        closed_at: None,
        moved,
        progress: bento_api::Progress { issues: 4, started: 1, completed: 2 },
    }
}

#[test]
fn cycles_are_enabled_listed_and_each_opens_its_issues() {
    use bento_api::{CycleSettings, CycleState, TeamCycles};
    const CYCLES: &str = "GET /api/v1/workspaces/a/teams/eng/cycles";
    let route = Route::Cycles { workspace: "team-a".into(), key: "ENG".into() };
    let mut app = App::signed_in(route, account(false));
    app.answer(CYCLES, Ok(&json(&TeamCycles { settings: None, cycles: vec![] })));
    assert!(app.0.find("empty-state").is_some() && app.0.find("team-eng-cycles").is_some());

    // Enabled with one-week cycles.
    app.click("cycles-enable");
    app.0.update(|s, _| s.cycles.settings.as_mut().unwrap().settings.weeks = 1);
    app.frame();
    app.click("cycles-settings-save");
    let planned = vec![
        cycle("c1", 1, CycleState::Past, 2),
        cycle("c2", 2, CycleState::Current, 0),
        cycle("c3", 3, CycleState::Upcoming, 0),
    ];
    let settings = CycleSettings { weeks: 1, ..CycleSettings::default() };
    let told = TeamCycles { settings: Some(settings), cycles: planned.clone() };
    let sent = app.answer("PUT /api/v1/workspaces/a/teams/eng/cycles", Ok(&json(&told)));
    assert_eq!(serde_json::from_str::<Option<CycleSettings>>(&sent).unwrap(), Some(settings));
    assert!(app.0.state.cycles.settings.is_none(), "the dialog closed");
    assert!(["cycle-c1", "cycle-c2", "cycle-c3", "cycle-days-left"].iter().all(|key| app.0.find(key).is_some()));
    assert!(app.0.state.teams.list.iter().flatten().any(|team| team.id == "eng" && team.cycles));

    // The one that runs opens its issues, and is named in place.
    app.click("cycle-c2");
    assert_eq!(app.route(), &Route::Cycle { workspace: "team-a".into(), key: "ENG".into(), number: 2 });
    let of = |id: &str| Issue { cycle: Some("c2".into()), ..issue(id, "eng-todo", Priority::None) };
    let day = |day: &str, done| bento_api::BurnupDay {
        day: day.into(),
        tally: bento_api::Tally { issues: 2, points: 0, done, done_points: 0 },
    };
    let burnup = bento_api::Burnup { days: vec![day("2026-12-14", 0), day("2026-12-15", 1)] };
    app.answer("GET /api/v1/workspaces/a/cycles/c2/burnup", Ok(&json(&burnup)));
    app.answer("GET /api/v1/workspaces/a/cycles/c2/issues", Ok(&self::page(vec![of("1"), of("2")], None)));
    app.answer(PEOPLE, Ok(&people()));
    app.answer(STATES, Ok(&json(&states("eng"))));
    assert_eq!(app.0.state.issues.order().count(), 2);
    assert!(app.0.find("burnup-issues-chart").is_some(), "its burn-up, by count");
    assert!(app.0.find("burnup-points").is_none(), "nothing estimated");
    assert!(app.0.find("cycle-name").is_some() && app.0.find("cycles-crumb").is_some());
    app.type_in("cycle-name", "Polish");
    app.press(Key::Enter);
    let named = bento_api::Cycle { name: Some("Polish".into()), ..planned[1].clone() };
    let told = TeamCycles { cycles: vec![planned[0].clone(), named, planned[2].clone()], ..told };
    let sent = app.answer("PATCH /api/v1/workspaces/a/cycles/c2", Ok(&json(&told)));
    assert_eq!(sent, r#"{"name":"Polish"}"#);
    assert_eq!(app.0.state.cycles.get("c2").and_then(|c| c.name.as_deref()), Some("Polish"));

    // An issue taken out of the cycle leaves its list, and the cycles are read again for their progress.
    let out = Issue { cycle: None, ..of("2") };
    app.changes(8, vec![upsert(out)]);
    assert_eq!(app.0.state.issues.order().count(), 1);
    app.answer(CYCLES, Ok(&json(&told)));

    // Turned off: the past stays.
    let list = Route::Cycles { workspace: "team-a".into(), key: "ENG".into() };
    app.0.update(move |s, tx| s.go(list, tx));
    app.frame();
    app.answer(CYCLES, Ok(&json(&told)));
    app.click("cycles-settings");
    app.click("cycles-settings-off");
    let off = TeamCycles { settings: None, cycles: vec![planned[0].clone()] };
    assert_eq!(app.answer("PUT /api/v1/workspaces/a/teams/eng/cycles", Ok(&json(&off))), "null");
    assert!(app.0.find("cycles-off").is_some() && app.0.find("cycle-c1").is_some());
}

#[test]
fn a_team_shows_its_charts_and_says_what_they_hold() {
    use bento_api::{CreatedClosed, CycleTime, CycleTimeWeek, CycleVelocity, FlowWeek, Tally, Velocity};
    const CHARTS: &str = "GET /api/v1/workspaces/a/teams/eng/insights";
    let route = Route::Insights { workspace: "team-a".into(), key: "ENG".into() };
    let mut app = App::signed_in(route, account(false));
    let flow = CreatedClosed {
        weeks: vec![
            FlowWeek { week: "2026-12-14".into(), created: 3, closed: 1 },
            FlowWeek { week: "2026-12-21".into(), created: 1, closed: 2 },
        ],
    };
    app.answer(&format!("{CHARTS}/created-closed"), Ok(&json(&flow)));
    let result = |name: &str, finished, merged| {
        serde_json::json!({
            "agent": name, "name": name, "model": null, "enough": finished >= 10, "open": 0, "succeeded": finished,
            "failed": 0, "canceled": 0, "without_cost": 2, "issues": finished, "finished": finished, "merged": merged,
            "without_request": 0, "reviewed": 0, "approved_first": 0, "rounds": null,
            "cost_per_merged_micros": 420_000, "review_hours": 2.5, "waited_hours": 0.5, "undone": 1,
            "labels": [{ "label": "l", "name": "deps", "finished": finished, "merged": merged }]
        })
    };
    let results = serde_json::json!({ "days": 90, "agents": [result("Coder", 11, 8), result("Fixer", 4, 3)] });
    app.answer(&format!("{CHARTS}/agents"), Ok(&results.to_string()));
    let week =
        |week: &str, days| CycleTimeWeek { week: week.into(), closed: 1, cycle_days: days, lead_days: Some(4.0) };
    let times = CycleTime { weeks: vec![week("2026-12-14", None), week("2026-12-21", Some(1.5))] };
    app.answer(&format!("{CHARTS}/cycle-time"), Ok(&json(&times)));
    assert!(app.0.find("insights-charts").is_none(), "until all are read");
    let tally = Tally { issues: 5, points: 8, done: 4, done_points: 6 };
    let velocity = Velocity { cycles: vec![CycleVelocity { cycle: "c1".into(), number: 1, tally }] };
    app.answer(&format!("{CHARTS}/velocity"), Ok(&json(&velocity)));
    for key in ["insights-velocity", "insights-cycle-time", "insights-created-closed"] {
        assert!(app.0.find(key).is_some(), "{key}");
    }
    let said = app.0.elements().into_iter().find(|e| e.path.to_string().ends_with("insights-cycle-time-chart"));
    let said = said.and_then(|e| e.label).unwrap_or_default();
    assert!(said.contains("Cycle time: Dec 14 none, Dec 21 1.5"), "{said}");

    let labels: Vec<String> = app.0.elements().into_iter().filter_map(|e| e.label).collect();
    let says = |words: &str| labels.iter().any(|label| label.contains(words));
    assert!(says("Merged: Coder 8, Fixer 3"), "{labels:?}");
    assert!(says("Coder: 8 of 11 (73%)") && says("Fixer: 3 of 4"), "by label, a share only from 10");
    assert!(says("failures included: $0.42") && says("not counted in it: 2"));
    assert!(app.0.find("insights-agent-0-few").is_none() && app.0.find("insights-agent-1-few").is_some());
    assert!(says("Approved at the first review: Not known"), "none was reviewed");

    // Refused: said, and tried again.
    let team = Route::TeamIssues { workspace: "team-a".into(), key: "ENG".into() };
    app.0.update(move |s, tx| s.go(team, tx));
    app.frame();
    assert!(app.0.find("team-insights").is_some(), "the team's header opens them");
    app.0.state.client.sent.clear();
    app.click("team-insights");
    app.answer(&format!("{CHARTS}/created-closed"), Err(500));
    assert!(app.0.find("insights-retry").is_some());
}

#[test]
fn the_board_shows_a_column_by_status_and_moves_a_card_from_the_keyboard() {
    let mut app = App::with_issues(vec![
        issue("1", "eng-todo", Priority::None),
        issue("2", "eng-doing", Priority::High),
        issue("3", "eng-todo", Priority::Low),
    ]);
    app.0.update(|s, _| s.issues.board = true);
    app.frame();
    for key in ["column-state-0-Doing", "column-state-1-Todo", "card-1", "card-2"] {
        assert!(app.0.find(key).is_some(), "{key}");
    }
    for _ in 0..40 {
        if app.focused().contains("card-1") {
            break;
        }
        app.press(Key::Tab);
    }
    assert!(app.focused().contains("card-1"));
    app.0.key(KeyEvent { key: Key::Right, mods: Mods { alt: true, ..Mods::default() } });
    app.frame();
    assert!(app.0.state.client.sent.is_empty(), "no column after the last one");
    app.0.key(KeyEvent { key: Key::Left, mods: Mods { alt: true, ..Mods::default() } });
    app.frame();
    assert!(app.focused().contains("column-state-0-Doing"), "moved at once, with the focus");
    let doing = assigned(issue("1", "eng-doing", Priority::None));
    assert_eq!(app.answer(&format!("PATCH {ISSUE}"), Ok(&json(&doing))), r#"{"state":"eng-doing"}"#);
    assert!(app.focused().contains("card-1"), "the focus follows the card: {}", app.focused());

    // Refused: the card goes back.
    app.0.key(KeyEvent { key: Key::Right, mods: Mods { alt: true, ..Mods::default() } });
    app.frame();
    app.answer(&format!("PATCH {ISSUE}"), Err(422));
    assert!(app.focused().contains("column-state-0-Doing") || app.0.find("card-1").is_some());
    let back =
        app.0.elements().into_iter().find(|e| e.path.to_string().ends_with("card-1")).map(|e| e.path.to_string());
    assert!(back.is_some_and(|path| path.contains("column-state-0-Doing")), "back in its column");
}

fn result(kind: SearchKind, id: &str, title: &str) -> SearchResult {
    let issue = kind == SearchKind::Issue;
    let state = SearchState { name: "Todo".into(), category: StateCategory::Unstarted, color: "#e2e2e2".into() };
    SearchResult {
        kind,
        id: id.into(),
        title: title.into(),
        identifier: issue.then(|| format!("ENG-{id}")),
        state: issue.then_some(state),
    }
}

fn found(results: Vec<SearchResult>, next: Option<&str>) -> String {
    json(&SearchPage { results, next: next.map(Into::into) })
}

#[test]
fn the_palette_finds_what_the_lists_do_not_hold() {
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    app.0.update(|s, tx| s.open_palette(tx));
    // One known already, which the search finds again.
    app.answer("GET /api/v1/workspaces/a/projects", Ok(&json(&vec![project("p0", "Comma splices")])));
    app.frame();
    app.type_in("palette-query", "comma");
    assert!(app.0.find("palette-issue-7").is_none(), "nothing known holds it");
    let far = result(SearchKind::Issue, "7", "Quote the cells");
    let all = vec![
        result(SearchKind::Project, "p0", "Comma splices"),
        result(SearchKind::Project, "p1", "Comma project"),
        far.clone(),
        result(SearchKind::Doc, "d1", "Commas"),
        result(SearchKind::Initiative, "i1", "Fewer commas"),
    ];
    app.answer("GET /api/v1/workspaces/a/search/all?q=comma", Ok(&found(all, None)));
    for (key, kind) in [
        ("issue-7", "Issue"),
        ("project-p0", "Project"),
        ("project-p1", "Project"),
        ("doc-d1", "Doc"),
        ("initiative-i1", "Initiative"),
    ] {
        let row = format!("palette-{key}");
        let said = app.0.elements().into_iter().find(|e| e.path.to_string().ends_with(&row)).and_then(|e| e.label);
        assert!(said.as_deref().is_some_and(|said| said.ends_with(&format!(", {kind}"))), "{key}: {said:?}");
    }
    assert!(app.0.find("palette-search-all").is_some());

    // An answer late for what is no longer typed is dropped.
    app.type_in("palette-query", "quote cells");
    app.type_in("palette-query", "nothing");
    app.answer("GET /api/v1/workspaces/a/search/all?q=quote%20cells", Ok(&found(vec![far], None)));
    assert!(app.0.find("palette-issue-7").is_none());
    app.answer("GET /api/v1/workspaces/a/search/all?q=nothing", Ok(&found(vec![], None)));
    assert!(app.0.find("palette-empty").is_some());
}

#[test]
fn a_link_to_a_search_shows_what_it_finds() {
    let mut app = App::signed_in(Route::Search("rocket".into()), account(false));
    app.answer("GET /api/v1/workspaces/a/projects", Ok("[]"));
    let results = vec![result(SearchKind::Doc, "d1", "Rocket")];
    app.answer("GET /api/v1/workspaces/a/search/all?q=rocket", Ok(&found(results, None)));
    assert!(app.0.find("found-doc-d1").is_some());
}

#[test]
fn the_search_page_opens_each_kind_and_keeps_its_words_in_the_url() {
    const SEARCH: &str = "GET /api/v1/workspaces/a/search/all?q=";
    let mut app = App::signed_in(Route::Search(String::new()), account(false));
    app.answer("GET /api/v1/workspaces/a/projects", Ok("[]"));
    app.answer("GET /api/v1/workspaces/a/teams/eng/members", Ok("[]"));
    assert!(app.0.find("empty-state").is_some(), "nothing asked yet");
    app.type_in("search-query", "rocket");
    assert_eq!(app.route(), &Route::Search("rocket".into()));
    app.answer(&format!("{SEARCH}rocket"), Err(500));
    app.click("projects-retry");
    let first = vec![result(SearchKind::Issue, "7", "Rocket"), result(SearchKind::Project, "p1", "Rocket")];
    app.answer(&format!("{SEARCH}rocket"), Ok(&found(first, Some("p1"))));
    assert!(app.0.find("found-issue-7").is_some() && app.0.find("found-project-p1").is_some());

    app.click("search-more");
    app.click("search-more");
    let rest = vec![result(SearchKind::Doc, "d1", "Fuel"), result(SearchKind::Initiative, "i1", "Launch")];
    app.answer(&format!("{SEARCH}rocket&before=p1"), Ok(&found(rest, None)));
    assert!(app.0.find("search-more").is_none() && app.0.find("found-issue-7").is_some(), "added to the first ones");
    assert!(!app.0.state.client.sent.iter().any(|(sent, _)| sent.path.contains("before=p1")), "asked once");

    let team = || "team-a".to_owned();
    for (key, to) in [
        ("found-issue-7", issue_route("ENG-7")),
        ("found-project-p1", Route::Project { workspace: team(), id: "p1".into(), issues: false }),
        ("found-doc-d1", Route::Doc { workspace: team(), id: "d1".into() }),
        ("found-initiative-i1", Route::Initiative { workspace: team(), id: "i1".into() }),
    ] {
        app.click(key);
        assert_eq!(app.route(), &to);
        app.0.update(|s, tx| s.go(Route::Search("rocket".into()), tx));
        app.frame();
    }
    app.0.state.client.sent.clear();

    // From the palette, with its words. What answers the words before is dropped.
    app.0.update(|s, tx| s.open_palette(tx));
    app.frame();
    app.type_in("palette-query", "fuel");
    app.answer(&format!("{SEARCH}fuel"), Ok(&found(vec![result(SearchKind::Doc, "d1", "Fuel")], None)));
    app.click("palette-search-all");
    assert_eq!(app.route(), &Route::Search("fuel".into()));
    app.type_in("search-query", "gone");
    app.answer(&format!("{SEARCH}fuel"), Ok(&found(vec![result(SearchKind::Doc, "d9", "Fuel")], None)));
    assert!(app.0.find("found-doc-d9").is_none());
    app.answer(&format!("{SEARCH}gone"), Ok(&found(vec![], None)));
    assert!(app.0.find("empty-state").is_some());
}

#[test]
fn s_p_a_open_the_menus_of_an_issue_and_of_the_list() {
    // On its page, as Tab then Enter on the property would.
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    app.shortcut("s", false);
    for key in [Key::Down, Key::Enter] {
        app.press(key);
    }
    let done = issue("1", "eng-doing", Priority::None);
    assert_eq!(app.answer(&format!("PATCH {ISSUE}"), Ok(&json(&done))), r#"{"state":"eng-doing"}"#);

    // In a list, for the issue the keyboard is on.
    let mut app =
        App::with_issues(vec![issue("1", "eng-todo", Priority::None), issue("2", "eng-todo", Priority::None)]);
    app.click("issue-list");
    app.press(Key::Down);
    app.shortcut("p", false);
    let on: Vec<String> = app.0.state.issues.checked.iter().cloned().collect();
    assert_eq!(on.len(), 1, "the issue the keyboard is on gets checked");
    assert!(app.0.find("bulk-priority-high").is_some(), "the priority menu is open");
    app.click("bulk-priority-high");
    let high = assigned(issue(&on[0], "eng-todo", Priority::High));
    let sent = app.answer(&format!("PATCH /api/v1/workspaces/a/issues/{}", on[0]), Ok(&json(&high)));
    assert_eq!(sent, r#"{"priority":"high"}"#);
    assert!(app.0.state.client.sent.is_empty(), "only the one the keyboard was on");
}

#[test]
fn question_mark_lists_the_shortcuts_and_slash_searches() {
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    app.shortcut("?", true);
    assert!(app.0.find("shortcuts").is_some() && app.focused().contains("shortcuts-close"), "{}", app.focused());
    let bottom = |key: &str| {
        let shown = app.0.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap();
        shown.rect[1] + shown.rect[3]
    };
    assert!(bottom("shortcuts-list") <= bottom("shortcuts") + 0.5, "it scrolls rather than leave the panel");
    app.shortcut("c", false);
    assert!(!app.0.state.compose.open, "keys wait while the list is open");
    app.press(Key::Escape);
    app.frame();
    assert!(app.0.find("shortcuts").is_none());
    app.shortcut("/", false);
    assert!(app.0.find("palette").is_some() && app.focused().contains("palette-query"));
}

#[test]
fn attachments_are_listed_sent_and_deleted() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    let file = |id: &str, name: &str| bento_api::Attachment {
        id: id.into(),
        issue: "1".into(),
        comment: None,
        file_name: name.into(),
        content_type: "text/csv".into(),
        size: 2048,
        uploaded_by: "m1".into(),
        created_at: "2026-12-21T08:00:00.000Z".into(),
    };
    // Read with the links: here again, with one file.
    app.0.update(|s, _| s.load_attachments());
    app.answer("GET /api/v1/workspaces/a/issues/1/attachments", Ok(&json(&vec![file("f1", "plan.csv")])));
    assert!(app.0.find("attachment-f1").is_some() && app.0.find("attach-file").is_some());

    app.0.update(|s, _| s.send_attachment("1", "a b&c.csv", None, Ok(b"x,y".to_vec())));
    app.answer(
        "POST /api/v1/workspaces/a/issues/1/attachments?name=a%20b%26c.csv",
        Ok(&json(&file("f2", "a b&c.csv"))),
    );
    app.frame();
    assert!(app.0.find("attachment-f2").is_some());

    app.click("delete-attachment-f1");
    app.answer("DELETE /api/v1/workspaces/a/attachments/f1", Ok(&json(&file("f1", "plan.csv"))));
    app.frame();
    assert!(app.0.find("attachment-f1").is_none() && app.0.find("attachment-f2").is_some());

    // Files held for a comment go once it is saved, with its id, and show under it.
    app.0.update(|s, _| s.detail.attachments.held.push(rune::FileHandle::from_bytes("log.txt", b"x".to_vec())));
    app.frame();
    assert!(app.0.find("held-0").is_some() && app.0.find("comment-attach").is_some());
    app.type_in("comment-new", "See the log");
    app.click("comment-new-send");
    app.answer(&format!("POST {ISSUE}/comments"), Ok(&json(&said("c1", None, "m1", "See the log"))));
    let page = &app.0.state.detail.attachments;
    assert!(page.held.is_empty() && page.sending == 1, "read, then sent");
    app.0.update(|s, _| s.send_attachment("1", "log.txt", Some("c1"), Ok(b"x".to_vec())));
    let on_comment = bento_api::Attachment { comment: Some("c1".into()), ..file("f3", "log.txt") };
    app.answer("POST /api/v1/workspaces/a/issues/1/attachments?name=log.txt&comment=c1", Ok(&json(&on_comment)));
    app.frame();
    assert!(app.0.find("comment-files-c1").is_some());
    let (said, file) = (app.0.find("comment-c1-markdown").unwrap(), app.0.find("attachment-f3").unwrap());
    assert!(file.1 > said.1, "under its comment, not among the issue's own: {said:?} {file:?}");
}

#[test]
fn a_change_shows_at_once_and_goes_back_when_refused() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    let urgent = bento_api::IssueChange { priority: Some(Priority::Urgent), ..bento_api::IssueChange::default() };
    app.0.update(|s, _| s.save(&urgent));
    app.frame();
    assert_eq!(app.0.state.detail.issue().map(|issue| issue.priority), Some(Priority::Urgent), "before the answer");
    assert_eq!(app.0.state.issues.known_one("1").map(|issue| issue.priority), Some(Priority::Urgent));

    // Another change goes through meanwhile: only the refused one is undone.
    let titled = bento_api::IssueChange { title: Some("Better".into()), ..bento_api::IssueChange::default() };
    app.0.update(|s, _| s.patch_issue("1", &titled));
    let patch = format!("PATCH {ISSUE}");
    assert_eq!(app.answer(&patch, Err(422)), r#"{"priority":"urgent"}"#);
    let shown = app.0.state.detail.issue().cloned().unwrap();
    assert_eq!((shown.priority, shown.title.as_str()), (Priority::None, "Better"));
    assert_eq!(app.0.state.notice, Some(Notice::Error("Not saved: refused with 422".into())));
}

#[test]
fn a_diagram_or_code_draws_under_its_source_while_written() {
    let (mut app, _room) = Room::with("Plan.\n\n```mermaid\ngraph TD\n  A --> B\n```");
    assert!(app.0.find("block-1-markdown").is_some(), "drawn while closed");
    app.click("edit-1");
    assert!(app.0.find("block-open").is_some() && app.0.find("block-preview-markdown").is_some());
    app.click("edit-0");
    assert!(app.0.find("block-open").is_some() && app.0.find("block-preview-markdown").is_none(), "only for fences");
}

#[test]
fn a_mention_completes_while_typed_and_shows_a_name() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    app.type_in("comment-new", "Ask @person m2");
    assert!(app.0.find("suggest").is_none(), "a space ends the word");
    app.type_in("comment-new", "Ask @pers");
    let shown: Vec<String> =
        app.0.state.detail.suggest.iter().flat_map(|open| open.choices.iter().map(|c| c.name.clone())).collect();
    assert_eq!(shown, ["Person m1", "Person m2", "Person m3"]);
    app.press(Key::Down);
    app.press(Key::Enter);
    assert!(app.0.state.detail.suggest.is_none() && app.0.find("suggest").is_none());
    assert_eq!(app.0.state.detail.thread.draft(&crate::comments::Draft::New).unwrap().text, "Ask @Person m2 ");
    assert!(app.0.state.client.sent.iter().all(|(sent, _)| sent.method != "POST"), "Return picked, it did not send");
}

#[test]
fn an_identifier_completes_from_the_search() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    app.type_in("comment-new", "Fixed by eng-");
    let found = IssuePage { issues: vec![issue("2", "eng-todo", Priority::None)], next: None };
    app.answer("GET /api/v1/workspaces/a/search?q=ENG-", Ok(&json(&found)));
    assert!(app.0.find("suggest-0").is_some());
    app.press(Key::Tab);
    assert_eq!(app.0.state.detail.thread.draft(&crate::comments::Draft::New).unwrap().text, "Fixed by ENG-2 ");
}

#[test]
fn a_members_page_shows_their_teams_and_their_issues() {
    let person = |tab| Route::Person { workspace: "team-a".into(), member: "m2".into(), tab };
    let mut app = App::signed_in(person(crate::route::PersonTab::Assigned), account(true));
    let theirs = Issue { assignee: Some("m2".into()), ..issue("7", "eng-todo", Priority::None) };
    app.answer_any("GET /api/v1/workspaces/a/members/m2/issues?role=assignee", &page(vec![theirs], None));
    app.answer_any("GET /api/v1/workspaces/a/teams/ops/members", "[]");
    app.answer_any(PEOPLE, &people());
    app.answer_any(STATES, &json(&states("eng")));
    let member = bento_api::Member {
        id: "m2".into(),
        user: "u2".into(),
        name: "Person m2".into(),
        email: "m2@bento.local".into(),
        create_agents: false,
        avatar: None,
        role: Role::Admin,
        joined_at: "2026-12-20T08:00:00Z".into(),
    };
    app.answer_any("GET /api/v1/workspaces/a/members", &json(&vec![member]));
    assert_eq!(app.0.state.person.teams, ["Team eng"], "m2 is in eng, not in ops");
    assert_eq!(app.0.state.person.role, Some(Role::Admin));
    assert!(app.0.find("person-assignee").is_some() && app.0.find("person-about").is_some());
    assert!(app.0.find("issue-7").is_some());

    app.click("person-mentioned");
    assert_eq!(app.route(), &person(crate::route::PersonTab::Mentioned));
    let mentions = Issue { assignee: None, ..issue("8", "eng-todo", Priority::None) };
    app.answer_any("GET /api/v1/workspaces/a/members/m2/issues?role=mentioned", &page(vec![mentions], None));
    assert!(app.0.find("issue-8").is_some() && app.0.find("issue-7").is_none(), "only what the server found");
}

#[test]
fn the_place_of_the_activity_is_kept_while_it_loads() {
    let issue = issue("1", "eng-todo", Priority::None);
    let mut app = App::signed_in(issue_route("ENG-1"), account(false));
    app.answer("GET /api/v1/workspaces/a/issues/ENG-1", Ok(&json(&issue)));
    assert!(app.0.find("activity-waiting").is_some(), "the comment box does not move when it comes");
    let composer = app.0.find("comment-composer");
    app.answer("GET /api/v1/workspaces/a/teams/eng/states", Ok(&json(&states("eng"))));
    app.answer("GET /api/v1/workspaces/a/teams/eng/members", Ok(&people()));
    app.answer(&format!("GET {ISSUE}/activity"), Ok(&happened("e1", Action::Created)));
    assert!(app.0.find("activity-waiting").is_none());
    assert_eq!(app.0.find("comment-composer"), composer, "same place");
}

#[test]
fn who_did_something_opens_their_page() {
    let issue = issue("1", "eng-todo", Priority::None);
    let mut app = App::signed_in(issue_route("ENG-1"), account(false));
    app.answer("GET /api/v1/workspaces/a/issues/ENG-1", Ok(&json(&issue)));
    app.answer("GET /api/v1/workspaces/a/teams/eng/states", Ok(&json(&states("eng"))));
    app.answer("GET /api/v1/workspaces/a/teams/eng/members", Ok(&people()));
    app.answer(&format!("GET {ISSUE}/activity"), Ok(&happened("e1", Action::Created)));
    app.click("actor-e1-0");
    assert!(matches!(app.route(), Route::Person { member, .. } if member == "m1"));
    assert_eq!(app.route().window_title(), "Member · Bento", "not a page of the settings");
}

/// Not a check: how long a view takes to build and lay out. `cargo test --release -p bento-app bench -- --ignored --nocapture`
#[test]
#[ignore = "a measure, not a check"]
fn bench_views() {
    use std::time::Instant;
    let time = |name: &str, app: &mut App, rounds: u32, change: &dyn Fn(&mut State, u32)| {
        for n in 0..5 {
            app.0.update(|s, _| change(s, n));
            app.frame();
        }
        let start = Instant::now();
        for n in 0..rounds {
            app.0.update(|s, _| change(s, n));
            app.frame();
        }
        let each = start.elapsed() / rounds;
        println!("{name}: {:.2} ms a frame", each.as_secs_f64() * 1000.0);
    };
    for size in [200, 2000] {
        let many: Vec<Issue> = (1..=size).map(|n| issue(&n.to_string(), "eng-todo", Priority::None)).collect();
        let mut list = App::with_issues(many);
        time(&format!("list of {size}"), &mut list, 200, &|s, n| s.issues.select(&(n % 200 + 1).to_string()));
    }

    let text: Vec<String> = (0..300)
        .map(|n| match n % 4 {
            0 => format!("## Part {n}"),
            1 => format!("Some **text** with `code`, ENG-{n} and a [link](https://example.com/{n})."),
            2 => format!("- one\n- two {n}\n- three"),
            _ => format!("```rust\nfn f{n}() -> u32 {{ {n} }}\n```"),
        })
        .collect();
    let (mut empty, _blank) = Room::with("");
    time("issue page, empty", &mut empty, 100, &|s, n| s.detail.subscribed = Some(n % 2 == 0));
    let names = [("m1", "Person m1"), ("m2", "Person m2")];
    let keys = ["ENG".to_owned()];
    let joined = text.join("\n\n");
    let start = Instant::now();
    for _ in 0..100 {
        std::hint::black_box(crate::refs::linked(&joined, "/w/issue", &keys, &names));
    }
    println!("linked() on 300 blocks: {:.3} ms", start.elapsed().as_secs_f64() * 10.0);
    let theme = crate::theme::Theme::new(true);
    let start = Instant::now();
    for block in text.iter().cycle().take(3000) {
        std::hint::black_box(rune_kit::Markdown::new(block).build(&theme.kit));
    }
    println!("Markdown build, 300 blocks: {:.3} ms", start.elapsed().as_secs_f64() * 100.0);
    let (mut page, _room) = Room::with(&joined);
    time("description of 300 blocks", &mut page, 100, &|s, n| s.detail.subscribed = Some(n % 2 == 0));

    let comments: Vec<Comment> = (0..100)
        .map(|n| said(&format!("c{n:03}"), None, "m1", &format!("Comment {n}, about ENG-{n}, **done**.")))
        .collect();
    page.0.update(|s, _| s.detail.thread.put(comments));
    time("and 100 comments", &mut page, 100, &|s, n| s.detail.subscribed = Some(n % 2 == 0));
}

/// The login screen of `https://b.c`, which sends email or not.
fn login_at(password_reset: bool) -> App {
    login_signing_up(password_reset, false)
}

fn login_signing_up(password_reset: bool, sign_up: bool) -> App {
    let mut app = App::open(Route::Login);
    app.0.update(|s, tx| s.sign_out(tx));
    app.frame();
    let instance =
        Instance { version: "1".into(), host: "b.c/".into(), providers: Vec::new(), password_reset, sign_up };
    app.answer("GET /api/v1/instance", Ok(&json(&instance)));
    app.0.state.client.session.server = "https://b.c".into();
    app.0.update(|s, _| s.login.server = rune::TextEdit::new("b.c"));
    app.frame();
    app
}

#[test]
fn a_forgotten_password_is_asked_by_email_when_the_server_sends_it() {
    assert!(login_at(false).0.find("forgot").is_none(), "no email, no link");
    let mut app = login_at(true);
    app.click("forgot");
    assert_eq!(app.route(), &Route::ForgotPassword);
    app.0.update(|s, _| s.login.email = rune::TextEdit::new("ada"));
    app.frame();
    app.click("send-link");
    assert!(app.0.state.client.sent.is_empty(), "refused before it is sent");
    assert_eq!(app.0.state.login.error.as_deref(), Some(bento_api::rules::EMAIL_INVALID));
    assert_eq!(app.field_state("email"), (true, Some(bento_api::rules::EMAIL_INVALID.to_owned())));
    assert!(app.focused().ends_with("email"), "{}", app.focused());

    app.0.update(|s, _| s.login.email = rune::TextEdit::new(" Ada@bento.local "));
    app.frame();
    app.click("send-link");
    let sent = app.answer("POST /api/v1/password-resets", Err(429));
    assert_eq!(sent, r#"{"email":"ada@bento.local"}"#);
    assert_eq!(app.0.state.login.error.as_deref(), Some("refused with 429"), "how long to wait, from the server");
    app.click("send-link");
    app.answer("POST /api/v1/password-resets", Ok(""));
    assert!(app.0.find("sent").is_some() && app.0.find("email").is_none());
    app.click("back-to-login");
    assert_eq!(app.route(), &Route::Login);
}

#[test]
fn a_sign_up_sends_a_link_and_the_link_signs_in() {
    assert!(login_at(true).0.find("sign-up").is_none(), "closed, no link");
    let mut app = login_signing_up(true, true);
    app.click("sign-up");
    assert_eq!(app.route(), &Route::SignUp);
    app.0.update(|s, _| {
        s.login.name = rune::TextEdit::new(" Ada ");
        s.login.email = rune::TextEdit::new("Ada@Bento.local");
    });
    app.frame();
    assert!(app.0.find("new-password").is_none(), "chosen by who opens the link");
    app.click("create-account");
    let sent = app.answer("POST /api/v1/sign-ups", Ok(""));
    assert_eq!(sent, r#"{"name":"Ada","email":"ada@bento.local","language":"en"}"#);
    assert!(app.0.find("sent").is_some() && app.0.find("email").is_none());

    let mut app = App::open(Route::ConfirmSignUp("tok".into()));
    app.0.update(|s, tx| s.sign_out(tx));
    app.frame();
    assert_eq!(app.route(), &Route::ConfirmSignUp("tok".into()), "it opens signed out");
    assert!(app.0.state.client.sent.is_empty(), "opening the link makes nothing yet");
    app.0.update(|s, _| s.login.password = rune::SecretInput::new("short"));
    app.frame();
    app.click("create-account");
    assert!(app.0.state.client.sent.is_empty(), "refused before it is sent");
    assert_eq!(app.field_state("new-password"), (true, Some(bento_api::rules::PASSWORD_INVALID.to_owned())));
    app.0.update(|s, _| s.login.password = rune::SecretInput::new("long enough"));
    app.frame();
    app.click("create-account");
    app.answer("PUT /api/v1/sign-ups/tok", Err(404));
    assert_eq!(app.0.state.login.error.as_deref(), Some("refused with 404"));
    app.click("create-account");
    let sent = app.answer("PUT /api/v1/sign-ups/tok", Ok(&json(&account(false))));
    assert_eq!(sent, r#"{"password":"long enough"}"#);
    assert_eq!(app.route(), &Route::Issues);
    assert!(app.0.state.account().is_some());
}

#[test]
fn a_sign_in_that_takes_an_account_says_what_is_lost_first() {
    let open = |asks_password: bool| {
        let mut app = App::open(Route::LinkAccount);
        app.0.update(|s, tx| s.sign_out(tx));
        app.frame();
        assert_eq!(app.route(), &Route::LinkAccount, "it opens signed out");
        let link =
            bento_api::PendingLink { provider: "Keycloak".into(), email: "ada@bento.local".into(), asks_password };
        app.answer("GET /api/v1/session/link", Ok(&json(&link)));
        app
    };
    let mut app = open(false);
    assert!(app.0.find("loses").is_some() && app.0.find("password").is_none());
    app.click("link-cancel");
    assert_eq!(app.answer("DELETE /api/v1/session/link", Err(404)), "");
    assert_eq!(app.0.state.login.error.as_deref(), Some("refused with 404"));
    app.click("link-accept");
    assert_eq!(app.answer("POST /api/v1/session/link", Err(500)), "{}");

    let mut app = open(true);
    assert!(app.0.find("loses").is_none(), "an instance admin loses nothing");
    app.0.update(|s, _| s.login.password = rune::SecretInput::new("hers"));
    app.frame();
    app.click("link-accept");
    assert_eq!(app.answer("POST /api/v1/session/link", Err(401)), r#"{"password":"hers"}"#);
    assert_eq!(app.0.state.login.error.as_deref(), Some("refused with 401"));
}

#[test]
fn a_reset_link_sets_a_new_password_and_signs_in() {
    let open = |answer: Result<&str, u16>| {
        let mut app = App::open(Route::ResetPassword("tok".into()));
        app.0.update(|s, tx| s.sign_out(tx));
        app.frame();
        assert_eq!(app.route(), &Route::ResetPassword("tok".into()), "it opens signed out");
        app.answer("GET /api/v1/password-resets/tok", answer);
        app
    };
    let gone = open(Err(404));
    assert!(gone.0.find("back-to-login").is_some() && gone.0.find("new-password").is_none());

    let mut app = open(Ok(r#"{"email":"ada@bento.local"}"#));
    assert!(app.0.find("reset-email").is_some());
    app.0.update(|s, _| s.login.password = rune::SecretInput::new("short"));
    app.frame();
    app.click("set-password");
    assert!(app.0.state.client.sent.is_empty());
    assert_eq!(app.0.state.login.error.as_deref(), Some(bento_api::rules::PASSWORD_INVALID));
    app.0.update(|s, _| s.login.password = rune::SecretInput::new("a new one"));
    app.frame();
    app.click("set-password");
    let sent = app.answer("PUT /api/v1/password-resets/tok", Ok(&json(&account(false))));
    assert_eq!(sent, r#"{"password":"a new one"}"#);
    assert_eq!(app.route(), &Route::Issues);
    assert!(app.0.state.account().is_some() && app.0.state.login.password.is_empty());
}

#[test]
fn the_environment_and_an_untouched_password_stay_out_of_an_email_change() {
    // Tall enough for the whole form: nothing to scroll to.
    let mut app = App::open_sized(Route::Email, 1200.0);
    app.0.update(|s, tx| s.sign_in(account(true), tx));
    app.frame();
    app.0.state.client.sent.retain(|(r, _)| r.path.ends_with("/email"));
    let setting = |key: &str, value: &str, set_by: Option<&str>| StorageSetting {
        key: key.into(),
        value: value.into(),
        is_set: !value.is_empty() || set_by.is_some(),
        set_by: set_by.map(Into::into),
    };
    let email = Email {
        configured: true,
        error: None,
        settings: vec![
            setting("smtp_host", "smtp.b.c", None),
            setting("smtp_port", "587", None),
            setting("smtp_security", "starttls", None),
            setting("smtp_username", "bento", None),
            setting("smtp_password", "", Some("SMTP_PASSWORD")),
            setting("smtp_from", "", None),
        ],
    };
    app.answer("GET /api/v1/admin/email", Ok(&json(&email)));
    app.0.update(|s, _| s.email.fields[3] = rune::TextEdit::new("Bento <bento@b.c>"));
    app.frame();
    app.click("save");
    let sent: serde_json::Value =
        serde_json::from_str(&app.answer("PUT /api/v1/admin/email", Ok(&json(&email)))).unwrap();
    assert_eq!(sent["smtp_from"], "Bento <bento@b.c>");
    assert_eq!(
        (&sent["smtp_host"], &sent["smtp_password"]),
        (&serde_json::json!("smtp.b.c"), &serde_json::Value::Null)
    );
    assert_eq!(app.0.state.notice, Some(Notice::Done("Email saved and tested.".into())));
}

#[test]
fn the_login_screen_offers_the_providers_of_the_server() {
    let mut app = App::open(Route::Login);
    app.0.update(|s, tx| s.sign_out(tx));
    app.frame();
    let provider = SignInProvider { id: "p1".into(), name: "Keycloak".into() };
    let instance = Instance {
        version: "1".into(),
        host: "b.c/".into(),
        providers: vec![provider],
        password_reset: false,
        sign_up: false,
    };
    app.answer("GET /api/v1/instance", Ok(&json(&instance)));
    app.0.state.client.session.server = "https://b.c".into();
    app.0.update(|s, _| s.login.server = rune::TextEdit::new("b.c"));
    app.frame();

    // The system's browser opens the provider, with the way back to here.
    use std::io::{Read as _, Write as _};
    let opens = |app: &mut App| {
        app.click("provider-p1");
        let urls: Vec<String> = app.0.take_url_requests().iter().map(ToString::to_string).collect();
        let (port, challenge) =
            urls[0].strip_prefix("https://b.c/auth/start/p1?port=").unwrap().split_once("&challenge=").unwrap();
        (port.parse::<u16>().unwrap(), challenge.to_owned())
    };
    let comes_back = |app: &mut App, port: u16, query: &str| {
        let mut browser = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(browser, "GET /?{query} HTTP/1.1\r\n\r\n").unwrap();
        browser.read_to_end(&mut Vec::new()).unwrap();
        for _ in 0..100 {
            app.0.update(|s, tx| _ = crate::state::poll(s, 0.0, tx));
            app.frame();
            if app.0.state.login.away.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("the app still waits");
    };
    let (port, challenge) = opens(&mut app);
    assert!(app.0.find("away").is_some() && app.0.find("provider-p1").is_none());
    comes_back(&mut app, port, &format!("problem=no_account&state={challenge}"));
    assert_eq!(app.0.state.login.error.as_deref(), bento_api::rules::sign_in_problem("no_account"));
    // Given up, then tried again.
    opens(&mut app);
    app.click("away-cancel");
    assert!(app.0.find("provider-p1").is_some());
    let (port, challenge) = opens(&mut app);
    comes_back(&mut app, port, &format!("code=abc&state={challenge}"));
    app.frame();
    let sent = app.answer("POST /api/v1/session/code", Ok(&json(&account(false))));
    let sent: bento_api::SignInCode = serde_json::from_str(&sent).unwrap();
    assert_eq!((sent.code.as_str(), sent.secret.len()), ("abc", 64));
    assert!(app.0.state.account().is_some());
}

#[test]
fn the_providers_follow_the_server_typed_and_the_token_does_not() {
    let mut app = App::open(Route::Login);
    app.0.update(|s, tx| s.sign_out(tx));
    app.frame();
    app.answer("GET /api/v1/instance", Err(500));
    app.0.state.client.session = crate::client::Session { server: "https://one.b.c".into(), token: Some("t".into()) };
    let of = |id: &str| {
        let provider = SignInProvider { id: id.into(), name: id.into() };
        json(&Instance {
            version: "1".into(),
            host: "b.c/".into(),
            providers: vec![provider],
            password_reset: false,
            sign_up: false,
        })
    };
    app.0.update(|s, _| s.login.server = rune::TextEdit::new("one.b.c"));
    app.0.update(|s, _| s.find_server());
    assert!(app.0.state.client.session.token.is_some());
    app.0.update(|s, _| s.login.server = rune::TextEdit::new("two.b.c"));
    app.0.update(|s, _| s.find_server());
    assert!(app.0.state.client.session.token.is_none(), "it stays with its server");
    // The first answers late: nothing of it shows.
    app.answer("GET /api/v1/instance", Ok(&of("one")));
    assert!(app.0.find("provider-one").is_none());
    app.answer("GET /api/v1/instance", Ok(&of("two")));
    assert!(app.0.find("provider-two").is_some());
    app.0.update(|s, _| s.login.server = rune::TextEdit::new("three.b.c"));
    app.frame();
    assert!(app.0.find("provider-two").is_none(), "gone as soon as the address changes");
}

#[test]
fn an_instance_admin_opens_sign_up_to_some_domains() {
    use bento_api::{SignUpMode, SignUpSettings};
    let mut app = App::open_sized(Route::SignIn, 1600.0);
    app.0.update(|s, tx| s.sign_in(account(true), tx));
    app.frame();
    app.0.state.client.sent.retain(|(r, _)| r.path.starts_with("/api/v1/admin/"));
    let none = IdentityProviders { redirect_uri: "https://b.c/auth/callback".into(), providers: vec![] };
    app.answer("GET /api/v1/admin/identity-providers", Ok(&json(&none)));
    app.answer("GET /api/v1/admin/sign-up", Ok(&json(&SignUpSettings::default())));
    assert!(app.0.find("sign-up-domains").is_none(), "only for some domains");
    app.0.update(|s, _| s.providers.sign_up.mode = SignUpMode::Domains);
    app.frame();
    app.type_in("sign-up-domains", "nope");
    app.click("sign-up-save");
    assert_eq!(app.0.state.notice, Some(Notice::Error(bento_api::rules::DOMAIN_INVALID.into())));
    app.type_in("sign-up-domains", "@Acme.test");
    app.click("sign-up-save");
    let saved = SignUpSettings { mode: SignUpMode::Domains, domains: vec!["acme.test".into()] };
    let sent = app.answer("PUT /api/v1/admin/sign-up", Ok(&json(&saved)));
    assert_eq!(sent, r#"{"mode":"domains","domains":["acme.test"]}"#);
    assert_eq!(app.0.state.notice, Some(Notice::Done("Sign-up saved.".into())));
}

#[test]
fn an_instance_admin_adds_changes_and_removes_a_provider() {
    let path = "/api/v1/admin/identity-providers";
    // Tall enough for the whole form: nothing to scroll to.
    let mut app = App::open_sized(Route::SignIn, 1600.0);
    app.0.update(|s, tx| s.sign_in(account(true), tx));
    app.frame();
    app.0.state.client.sent.retain(|(r, _)| r.path.ends_with("identity-providers"));
    let none = IdentityProviders { redirect_uri: "https://b.c/auth/callback".into(), providers: vec![] };
    app.answer(&format!("GET {path}"), Ok(&json(&none)));
    app.type_in("provider-name", "Keycloak");
    app.type_in("provider-issuer", "http://id.b.c");
    app.type_in("provider-client-id", "bento");
    app.click("save");
    assert_eq!(app.0.state.notice, Some(Notice::Error(bento_api::rules::ISSUER_INVALID.into())));

    app.0.update(|s, _| s.open_providers());
    app.answer(&format!("GET {path}"), Ok(&json(&none)));
    app.answer("GET /api/v1/admin/sign-up", Ok(&json(&bento_api::SignUpSettings::default())));
    for (key, text) in [
        ("provider-name", "Keycloak"),
        ("provider-issuer", "https://id.b.c"),
        ("provider-client-id", "bento"),
        ("provider-secret", "hush"),
    ] {
        app.type_in(key, text);
    }
    assert!(app.0.find("provider-role-trigger").is_none(), "only when it creates accounts");
    app.click("provider-create");
    assert!(app.0.find("provider-role-trigger").is_some());
    app.click("provider-role-trigger");
    let open: Vec<_> = app.0.state.selects.iter().filter(|(_, s)| s.is_open()).map(|(key, _)| key.as_str()).collect();
    assert_eq!(open, ["provider-role"], "one list opens at a time");
    app.press(Key::Escape);
    app.click("save");
    let provider = IdentityProvider {
        id: "p1".into(),
        name: "Keycloak".into(),
        issuer: "https://id.b.c".into(),
        client_id: "bento".into(),
        link_by_email: false,
        create_accounts: true,
        workspace: None,
        workspace_name: None,
        role: Role::Member,
        password_off: false,
    };
    let one = IdentityProviders { providers: vec![provider], ..none.clone() };
    let sent = app.answer(&format!("POST {path}"), Ok(&json(&one)));
    let expected = r#"{"name":"Keycloak","issuer":"https://id.b.c","client_id":"bento","client_secret":"hush","link_by_email":false,"create_accounts":true,"workspace":null,"role":"member","password_off":false}"#;
    assert_eq!(sent, expected);

    // Changing it says nothing of the secret, which stays.
    app.click("provider-edit-p1");
    app.click("provider-password-off");
    app.click("save");
    let sent = app.answer(&format!("PUT {path}/p1"), Err(422));
    assert!(sent.contains(r#""client_secret":"","#) && sent.contains(r#""password_off":true"#), "{sent}");
    app.click("provider-remove-p1");
    app.answer(&format!("DELETE {path}/p1"), Ok(&json(&none)));
    assert!(app.0.find("provider-edit-p1").is_none());
}

#[test]
fn a_text_shows_as_typed_until_the_code_of_markdown_is_there() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    let said = said("c1", None, "m1", "**Done**, see ENG-2");
    app.0.update(|s, _| s.detail.thread.put(vec![said]));
    app.frame();
    assert!(app.0.find("comment-c1-markdown").is_some());
    app.0.update(|s, _| s.prose = crate::prose::Prose::default());
    app.frame();
    assert!(app.0.find("comment-c1-markdown").is_none());
    assert!(app.0.find("comment-c1-plain").is_some(), "nothing is hidden meanwhile");
}

/// `App::frame` audits them.
#[test]
fn the_pages_no_other_test_opens_are_accessible() {
    for route in [Route::Profile, Route::Preferences, Route::Workspaces, Route::NewWorkspace, Route::NewTeam] {
        let mut app = App::signed_in(route, account(true));
        app.frame();
    }
}

#[test]
fn a_key_is_made_shown_once_and_revoked() {
    let mut app = App::open_sized(Route::ApiKeys, 1400.0);
    app.0.update(|s, tx| s.sign_in(account(false), tx));
    app.frame();
    app.0.state.client.sent.retain(|(r, _)| r.path.ends_with("/api-keys"));
    let path = app.0.state.client.sent[0].0.path.clone();
    let key = |id: &str, name: &str, member: &str| ApiKey {
        id: id.into(),
        name: name.into(),
        scope: KeyScope::Write,
        errors: None,
        member: member.into(),
        owner: "Bob".into(),
        created_at: "2026-12-21T10:00:00Z".into(),
        expires_at: Some("2027-03-21T10:00:00Z".into()),
        expired: false,
        last_used_at: None,
    };
    app.answer(&format!("GET {path}"), Ok(&json(&[key("k1", "Bot", "someone")])));
    assert!(app.0.find("api-key-k1").is_some());
    app.click("save");
    assert_eq!(app.0.state.notice, Some(Notice::Error(bento_api::rules::NAME_INVALID.into())));
    app.type_in("key-name", "CI");
    app.click("save");
    let mine = app.0.state.account().unwrap().current().unwrap().member.clone();
    let made = ApiKeyCreated { key: key("k2", "CI", &mine), token: "bento_abc".into() };
    let sent = app.answer(&format!("POST {path}"), Ok(&json(&made)));
    assert_eq!(sent, r#"{"name":"CI","scope":"read","days":90}"#);
    assert!(app.0.find("new-key").is_some());
    app.click("key-done");
    assert!(app.0.find("new-key").is_none() && app.0.find("revoke-key-k2").is_some());

    app.click("revoke-key-k2");
    app.answer(&format!("DELETE {path}/k2"), Ok(&json(&[key("k1", "Bot", "someone")])));
    assert!(app.0.find("revoke-key-k2").is_none() && app.0.find("revoke-key-k1").is_some());
}

#[test]
fn a_key_that_reports_errors_names_its_project() {
    let mut app = App::signed_in_at(App::open_sized(Route::ApiKeys, 1400.0), account(false), &[]);
    let ws = app.0.state.workspace_path().unwrap();
    app.answer_any(&format!("GET {ws}/api-keys"), "[]");
    app.type_in("key-name", "sync");
    assert!(app.0.find("key-errors-trigger").is_none());
    app.click("key-scope-trigger");
    app.click("key-scope-option-errors");
    app.click("save");
    assert_eq!(app.0.state.notice, Some(Notice::Error("Create a project in one of your teams first.".into())));
    let projects = [project("p1", "Theirs"), project("p2", "Workers")];
    let [mut theirs, mut ours] = projects;
    (theirs.teams, ours.teams) = (vec!["ops".into()], vec!["ops".into(), "eng".into()]);
    app.answer_any(&format!("GET {ws}/projects"), &json(&[theirs, ours]));
    assert!(app.0.find("key-errors-trigger").is_some());
    app.click("save");
    let made = ApiKeyCreated {
        key: ApiKey {
            id: "k1".into(),
            name: "sync".into(),
            scope: KeyScope::Errors,
            errors: Some(bento_api::ErrorTarget { team: "eng".into(), project: "p2".into() }),
            member: "someone".into(),
            owner: "Bob".into(),
            created_at: "2026-12-21T10:00:00Z".into(),
            expires_at: None,
            expired: false,
            last_used_at: None,
        },
        token: "bento_err_abc".into(),
    };
    let sent = app.answer_last(&format!("POST {ws}/api-keys"), &json(&made));
    assert_eq!(sent, r#"{"name":"sync","scope":"errors","days":90,"errors":{"team":"eng","project":"p2"}}"#);
    assert!(app.0.find("api-key-k1").is_some());
}

#[test]
fn a_newer_desktop_app_is_offered_above_who_is_signed_in() {
    let mut app = App::signed_in(Route::Issues, account(false));
    assert!(app.0.find("update").is_none());
    app.0.update(|s, _| s.update = Some(crate::update::offered("0.2.0")));
    app.frame();
    // Not signed with a key this copy knows: the button opens the release page, and the offer stays.
    app.click("update");
    assert_eq!(app.0.state.update.as_ref().map(|update| update.step.clone()), Some(crate::update::Step::Offered));
}

#[test]
fn what_an_agent_says_of_the_criteria_shows_on_its_run() {
    use bento_api::{Criterion, Evidence, EvidenceKind, EvidenceResult};
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    let run = |id: &str, evidence: Vec<Evidence>| -> bento_api::AgentSession {
        serde_json::from_value(serde_json::json!({
            "id": id, "issue": "1", "agent": "a1", "invited": [], "status": "succeeded", "runs_on": [],
            "input_tokens": 0, "output_tokens": 0, "cost_micros": 0, "created_at": "2026-12-23T10:00:00.000Z",
            "updated_at": "2026-12-23T10:01:00.000Z", "evidence": evidence,
        }))
        .unwrap()
    };
    let said = |criterion: &str, result, outdated| Evidence {
        criterion: criterion.into(),
        wording: "It saves".into(),
        result,
        kind: EvidenceKind::Test,
        text: "3 passed".into(),
        attachment: None,
        url: Some("https://ci.example/1".into()),
        head: Some("abc1234def".into()),
        reworded: false,
        outdated,
        updated_at: "2026-12-23T10:01:00.000Z".into(),
    };
    let criterion = |id: &str, text: &str| Criterion { id: id.into(), text: text.into(), author: None };
    let show = |app: &mut App, runs: Vec<bento_api::AgentSession>| {
        app.0.update(|s, _| {
            s.detail.criteria.list = Some(vec![criterion("c1", "It saves"), criterion("c2", "It says so")]);
            s.detail.sessions.list = runs;
        });
        app.frame();
    };

    // The last run succeeded and proved nothing: each criterion says so. An older one stays as it was.
    show(&mut app, vec![run("s2", vec![]), run("s1", vec![])]);
    assert!(app.0.find("proof-s2-c1").is_some() && app.0.find("proof-s2-c2").is_some());
    assert!(app.0.find("proofs-s1").is_none());
    assert!(app.0.find("proof-s2-c1-toggle").is_none(), "nothing to unfold");

    // Each proof unfolds on its line; the one of a criterion taken off stays.
    let proofs = vec![said("c1", EvidenceResult::Met, true), said("gone", EvidenceResult::NotMet, false)];
    show(&mut app, vec![run("s2", vec![]), run("s1", proofs)]);
    assert!(app.0.find("proof-s1-c2").is_some() && app.0.find("proof-s1-gone").is_some());
    app.click("proof-s1-c1-toggle");
    assert!(app.0.find("proof-s1-c1-details").is_some() && app.0.find("proof-s1-c1-open").is_some());
    app.click("proof-s1-c1-toggle");
    assert!(app.0.find("proof-s1-c1-details").is_none());

    // A push may leave it behind: the runs are read again with the links.
    app.changes(9, vec![Change::Links { issue: "1".into() }]);
    app.answer(&format!("GET {ISSUE}/external_links"), Ok("[]"));
    app.answer(&format!("GET {ISSUE}/agent-sessions"), Ok("[]"));
    assert!(app.0.find("proofs-s1").is_none());
}

#[test]
fn what_was_decided_shows_on_its_run() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    let run = |id: &str, decisions: serde_json::Value| -> bento_api::AgentSession {
        serde_json::from_value(serde_json::json!({
            "id": id, "issue": "1", "agent": "a1", "invited": [], "status": "succeeded", "runs_on": [],
            "input_tokens": 0, "output_tokens": 0, "cost_micros": 0, "created_at": "2026-12-23T10:00:00.000Z",
            "updated_at": "2026-12-23T10:01:00.000Z", "decisions": decisions,
        }))
        .unwrap()
    };
    let at = "2026-12-23T10:01:00.000Z";
    let decided = serde_json::json!([
        { "what": "Yes", "question": "Local storage?", "answered_by": "m1", "created_at": at },
        { "what": "Retry only on 503", "why": "A 500 is not safe to repeat", "created_at": at },
    ]);
    app.0.update(|s, _| s.detail.sessions.list = vec![run("s2", serde_json::json!([])), run("s1", decided)]);
    app.frame();
    assert!(app.0.find("decisions-s1").is_some());
    assert!(app.0.find("decisions-s2").is_none(), "nothing to say");
}

#[test]
fn an_agent_is_told_what_to_do_and_goes_on_from_an_earlier_run() {
    let mut app = App::signed_in(issue_route("ENG-1"), account(false));
    let open = issue("1", "eng-todo", Priority::None);
    app.answer("GET /api/v1/workspaces/a/issues/ENG-1", Ok(&json(&open)));
    app.answer("GET /api/v1/workspaces/a/teams/eng/states", Ok(&json(&states("eng"))));
    let mut team: Vec<TeamPerson> = serde_json::from_str(&people()).unwrap();
    team.push(TeamPerson { id: "a1".into(), user: None, name: "Fixer".into(), avatar: None, joined: true });
    app.answer("GET /api/v1/workspaces/a/teams/eng/members", Ok(&json(&team)));
    app.answer(&format!("GET {ISSUE}/activity"), Ok(&happened("e1", Action::Created)));
    app.answer(&format!("GET {ISSUE}/comments"), Ok("[]"));
    app.answer(&format!("GET {ISSUE}/subscription"), Ok(r#"{"subscribed":true}"#));
    let run = |id: &str, follows: Option<&str>, status: &str| -> bento_api::AgentSession {
        serde_json::from_value(serde_json::json!({
            "id": id, "issue": "1", "agent": "a1", "invited": [], "status": status, "runs_on": [], "follows": follows,
            "input_tokens": 600, "output_tokens": 0, "cost_micros": 250_000, "created_at": "2026-12-23T10:00:00.000Z",
            "updated_at": "2026-12-23T10:01:00.000Z",
        }))
        .unwrap()
    };
    let sent = |app: &mut App, back: Vec<bento_api::AgentSession>| -> serde_json::Value {
        serde_json::from_str(&app.answer(&format!("POST {ISSUE}/agent-sessions"), Ok(&json(&back)))).unwrap()
    };

    // From the menu: the field comes with the menu at its end, and Escape gives it up.
    app.click("agent-launch-button");
    app.click("agent-launch-write");
    assert!(app.focused().ends_with("/agent-instructions"));
    app.press(Key::Escape);
    assert!(app.0.find("agent-order").is_none());
    app.click("agent-launch-button");
    app.click("agent-launch-write");
    app.type_in("agent-instructions", " Handle the empty case ");
    app.click("agent-launch-button");
    app.click("agent-launch-a1");
    let body = sent(&mut app, vec![run("s1", None, "succeeded")]);
    assert_eq!(body, serde_json::json!({ "agent": "a1", "runs_on": [], "instructions": "Handle the empty case" }));
    assert!(app.0.find("agent-order").is_none(), "sent");

    // From an ended run: a second round, by the same agent. Not while it runs.
    app.click("agent-follow-s1");
    app.type_in("agent-instructions", "Add a test");
    // A model may write the rest of it, from what they began.
    model_on(&mut app);
    app.click("draft-order");
    let draft = bento_api::Draft { text: "Add a test of the empty case".into(), ..bento_api::Draft::default() };
    let asked: bento_api::NewDraft = serde_json::from_str(&app.answer(DRAFTS, Ok(&json(&draft)))).unwrap();
    assert_eq!((asked.about.as_deref(), asked.text.as_str()), (Some("1"), "Add a test"));
    app.click("draft-take");
    app.click("agent-instructions-launch");
    let body = sent(&mut app, vec![run("s2", Some("s1"), "running"), run("s1", None, "succeeded")]);
    let expected = serde_json::json!({ "agent": "a1", "runs_on": [], "instructions": draft.text, "follows": "s1" });
    assert_eq!(body, expected);
    assert!(app.0.find("agent-follow-s1").is_none() && app.0.find("agent-follow-s2").is_none());

    // The rounds of a thread stay together, where the last of them is.
    let list = [
        run("s4", Some("s1"), "failed"),
        run("s3", None, "failed"),
        run("s2", Some("s1"), "failed"),
        run("s1", None, "succeeded"),
    ];
    let ids = |thread: &Vec<&bento_api::AgentSession>| thread.iter().map(|run| run.id.clone()).collect::<Vec<_>>();
    let threads: Vec<_> = crate::rounds::threads(&list).iter().map(ids).collect();
    assert_eq!(threads, [vec!["s4", "s2", "s1"], vec!["s3"]]);
    let rounds: Vec<_> = list.iter().map(|run| crate::rounds::round(&list, run)).collect();
    assert_eq!(rounds, [Some("Round 2".into()), None, Some("Round 2".into()), Some("Round 1".into())]);
}

#[test]
fn the_runs_of_agents_show_on_the_issue_and_members_launch_and_cancel_them() {
    let mut app = App::signed_in(issue_route("ENG-1"), account(false));
    let open = issue("1", "eng-todo", Priority::None);
    app.answer("GET /api/v1/workspaces/a/issues/ENG-1", Ok(&json(&open)));
    app.answer("GET /api/v1/workspaces/a/teams/eng/states", Ok(&json(&states("eng"))));
    let agent = TeamPerson { id: "a1".into(), user: None, name: "Reviewer".into(), avatar: None, joined: true };
    let mut team: Vec<TeamPerson> = serde_json::from_str(&people()).unwrap();
    team.push(agent);
    app.answer("GET /api/v1/workspaces/a/teams/eng/members", Ok(&json(&team)));
    app.answer(&format!("GET {ISSUE}/activity"), Ok(&happened("e1", Action::Created)));
    app.answer(&format!("GET {ISSUE}/comments"), Ok("[]"));
    app.answer(&format!("GET {ISSUE}/subscription"), Ok(r#"{"subscribed":true}"#));

    let run = bento_api::AgentSession {
        id: "s1".into(),
        issue: "1".into(),
        agent: "a1".into(),
        started_by: Some("m1".into()),
        owner: Some("m1".into()),
        invited: vec![],
        suggest: false,
        status: bento_api::SessionStatus::Waiting,
        runs_on: vec![],
        instructions: None,
        from_branch: None,
        follows: None,
        runner: Some("big".into()),
        external_url: Some("https://hooked.example/s/1".into()),
        input_tokens: 1200,
        output_tokens: 34,
        cost_micros: 420_000,
        summary: None,
        branch: Some("fix/it".into()),
        pull_request: None,
        waiting_for: Some("A plan to approve".into()),
        choices: vec!["Approve".into(), "Reject".into()],
        answer: None,
        lease_until: None,
        created_at: "2026-12-23T10:00:00.000Z".into(),
        updated_at: "2026-12-23T10:01:00.000Z".into(),
        ended_at: None,
        evidence: vec![],
        decisions: vec![],
    };
    let runner = bento_api::Runner {
        agent: "a1".into(),
        name: "big".into(),
        labels: vec!["gpu".into()],
        last_seen_at: "2026-12-23T10:01:00.000Z".into(),
        running: 1,
        online: true,
    };
    let old = bento_api::Runner { name: "old-box".into(), online: false, ..runner.clone() };
    // Read with the issue: here again, with one run.
    app.0.update(|s, _| {
        s.load_sessions();
        s.load_runners();
    });
    app.answer(&format!("GET {ISSUE}/agent-sessions"), Ok(&json(&vec![run.clone()])));
    app.answer("GET /api/v1/workspaces/a/runners", Ok(&json(&vec![runner, old])));
    let step = |id: &str, kind: &str, text: &str| bento_api::SessionLogEntry {
        id: id.into(),
        at: "2026-12-23T10:00:30.000Z".into(),
        kind: kind.into(),
        text: Some(text.into()),
        tool: None,
    };
    let log = bento_api::SessionLogPage {
        earlier: Some("e1".into()),
        entries: vec![step("e1", "status", "running"), step("e2", "message", "Reading")],
        next: None,
    };
    app.answer(&format!("GET {ISSUE}/agent-sessions/s1/log"), Ok(&json(&log)));
    assert!(app.0.find("agent-session-s1").is_some() && app.0.find("agent-step-e2").is_some(), "the last run, open");
    assert!(app.0.find("agent-open-s1").is_some() && app.0.find("agent-cancel-s1").is_some());

    // What extensions add, each on its object: a page of its own, never one drawn here.
    app.0.update(|s, _| s.load_issue_actions());
    let on = [(bento_api::ActionTarget::Issue, "1"), (bento_api::ActionTarget::AgentSession, "s1")];
    let actions = on.map(|(on, object)| extension_action(on, object)).to_vec();
    app.answer(&format!("GET {ISSUE}/extension-actions"), Ok(&json(&actions)));
    app.click("agent-action-s1-0");
    app.click("issue-more-button");
    assert!(app.0.find("extension-action-0").is_some() && app.0.find("extension-action-1").is_none());
    app.click("extension-action-0");
    let opened: Vec<String> = app.0.take_url_requests().iter().map(ToString::to_string).collect();
    assert_eq!(opened, ["https://shell.example/s1", "https://shell.example/1"]);

    // Live: a step arrives, and only what follows the last one known is asked.
    app.changes(9, vec![Change::AgentSessions { issue: "1".into() }]);
    app.answer(&format!("GET {ISSUE}/agent-sessions"), Ok(&json(&vec![run.clone()])));
    let more = bento_api::SessionLogPage {
        entries: vec![step("e3", "message", "Writing the fix")],
        next: None,
        earlier: None,
    };
    app.answer(&format!("GET {ISSUE}/agent-sessions/s1/log?after=e2"), Ok(&json(&more)));
    assert!(app.0.find("agent-step-e3").is_some());

    // Only the last page comes first: the ones before, when asked.
    app.click("agent-earlier-s1");
    let before =
        bento_api::SessionLogPage { entries: vec![step("e0", "message", "Cloning")], next: None, earlier: None };
    app.answer(&format!("GET {ISSUE}/agent-sessions/s1/log?before=e1"), Ok(&json(&before)));
    let log: Vec<&str> = app.0.state.detail.sessions_log("s1").iter().map(|e| e.id.as_str()).collect();
    assert_eq!(log, ["e0", "e1", "e2", "e3"]);
    assert!(app.0.find("agent-earlier-s1").is_none(), "nothing before");

    // Its owner, or an admin, invites a member of the team to answer it too, and takes them off.
    assert!(app.0.find("agent-invite-button-s1").is_some());
    app.click("agent-invite-button-s1");
    let bob = team.iter().find(|p| p.user.is_some() && p.id != "m1").map(|p| p.id.clone()).unwrap();
    app.click(&format!("agent-invite-s1-{bob}"));
    let with_bob = bento_api::AgentSession { invited: vec![bob.clone()], ..run.clone() };
    let sent = app.answer(&format!("POST {ISSUE}/agent-sessions/s1/invited"), Ok(&json(&vec![with_bob])));
    assert_eq!(serde_json::from_str::<serde_json::Value>(&sent).unwrap(), serde_json::json!({ "member": bob }));
    app.click(&format!("agent-uninvite-s1-{bob}"));
    app.answer(&format!("DELETE {ISSUE}/agent-sessions/s1/invited/{bob}"), Ok(&json(&vec![run.clone()])));
    assert!(app.0.find(&format!("agent-uninvite-s1-{bob}")).is_none());

    // An admin answers it: one of its choices, then the answer shows until the agent takes it up.
    app.click("agent-choice-s1-0");
    let answered = bento_api::AgentSession { answer: Some("Approve".into()), ..run.clone() };
    let sent = app.answer(&format!("POST {ISSUE}/agent-sessions/s1/answer"), Ok(&json(&vec![answered])));
    assert_eq!(serde_json::from_str::<serde_json::Value>(&sent).unwrap(), serde_json::json!({ "answer": "Approve" }));
    assert!(app.0.find("agent-answered-s1").is_some() && app.0.find("agent-choice-s1-0").is_none());
    // A question with no choices: any text.
    let asked = bento_api::AgentSession { choices: vec![], waiting_for: Some("Which branch?".into()), ..run.clone() };
    app.changes(10, vec![Change::AgentSessions { issue: "1".into() }]);
    app.answer(&format!("GET {ISSUE}/agent-sessions"), Ok(&json(&vec![asked.clone()])));
    app.answer(&format!("GET {ISSUE}/agent-sessions/s1/log?after=e3"), Ok(&json(&more)));
    app.type_in("agent-reply-s1", "main");
    app.click("agent-send-s1");
    let sent = app.answer(&format!("POST {ISSUE}/agent-sessions/s1/answer"), Ok(&json(&vec![asked])));
    assert_eq!(serde_json::from_str::<serde_json::Value>(&sent).unwrap(), serde_json::json!({ "answer": "main" }));

    app.click("agent-cancel-s1");
    let canceled = bento_api::AgentSession { status: bento_api::SessionStatus::Canceled, ..run.clone() };
    app.answer(&format!("POST {ISSUE}/agent-sessions/s1/cancel"), Ok(&json(&vec![canceled])));
    assert!(app.0.find("agent-cancel-s1").is_none(), "nothing left to cancel");

    app.click("agent-launch-button");
    assert!(app.0.find("agent-launch-a1-old-box").is_none(), "offline: hidden");
    app.click("agent-launch-offline");
    assert!(app.0.find("agent-launch-a1-old-box").is_some(), "shown when asked, the menu still open");
    app.click("agent-launch-a1-big");
    let sent = app.answer(&format!("POST {ISSUE}/agent-sessions"), Ok(&json(&vec![run])));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&sent).unwrap(),
        serde_json::json!({ "agent": "a1", "runs_on": ["big"] })
    );

    // Or on a label: once in the menu, however many runners carry it.
    app.click("agent-launch-button");
    app.click("agent-launch-a1-label-gpu");
    let sent = app.answer(&format!("POST {ISSUE}/agent-sessions"), Ok("[]"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&sent).unwrap(),
        serde_json::json!({ "agent": "a1", "runs_on": ["gpu"] })
    );
}

#[test]
fn pickers_offer_only_the_agents_they_may_start() {
    let mut app = App::signed_in(issue_route("ENG-1"), account(false));
    app.2 = vec!["a2".into()];
    app.answer("GET /api/v1/workspaces/a/issues/ENG-1", Ok(&json(&issue("1", "eng-todo", Priority::None))));
    app.answer("GET /api/v1/workspaces/a/teams/eng/states", Ok(&json(&states("eng"))));
    let agent =
        |id: &str, name: &str| TeamPerson { id: id.into(), user: None, name: name.into(), avatar: None, joined: true };
    let mut team: Vec<TeamPerson> = serde_json::from_str(&people()).unwrap();
    team.extend([agent("a1", "Reviewer"), agent("a2", "Bob's")]);
    app.answer("GET /api/v1/workspaces/a/teams/eng/members", Ok(&json(&team)));
    app.answer(&format!("GET {ISSUE}/activity"), Ok(&happened("e1", Action::Created)));
    app.answer(&format!("GET {ISSUE}/comments"), Ok("[]"));
    app.answer(&format!("GET {ISSUE}/subscription"), Ok(r#"{"subscribed":true}"#));

    let offered: Vec<String> = app.0.state.detail.startable(&app.0.state.issues).map(|a| a.id.clone()).collect();
    assert_eq!(offered, ["a1"], "Bob's agent is not granted to them");
    let people = app.0.state.issues.people();
    let assignable: Vec<&str> =
        people.iter().filter(|p| app.0.state.issues.assignable(p)).map(|p| p.id.as_str()).collect();
    assert!(assignable.contains(&"a1") && !assignable.contains(&"a2") && assignable.contains(&"m1"), "{assignable:?}");
    app.click("agent-launch-button");
    assert!(app.0.find("agent-launch-a1").is_some() && app.0.find("agent-launch-a2").is_none());
}

#[test]
fn a_member_let_make_agents_manages_theirs_and_who_may_start_them() {
    let mut me = account(false);
    me.workspaces = vec![Workspace { create_agents: true, ..workspace("a", Role::Member) }];
    let mut app = App::signed_in(Route::Agents, me);
    assert_eq!(*app.route(), Route::Agents, "let in, a member");
    let mine = Agent { owner: Some("m1".into()), grants: vec![], ..agent("a1", "Mine", true) };
    let theirs = Agent { owner: Some("m2".into()), ..agent("a2", "Theirs", false) };
    app.answer("GET /api/v1/workspaces/a/agents", Ok(&json(&vec![mine.clone(), theirs])));
    let people = vec![member("m1", "Ada", Role::Member), member("m2", "Bob", Role::Member)];
    app.answer("GET /api/v1/workspaces/a/members", Ok(&json(&people)));
    assert!(app.0.find("agent-a1").is_some() && app.0.find("agent-a2").is_none(), "theirs only");

    app.click("edit-agent-a1");
    assert!(app.0.find("agent-grant-button").is_some(), "who may start it, once it is open");
    app.click("agent-grant-button");
    app.click("agent-grant-member-m2");
    let granted =
        Agent { grants: vec![bento_api::AgentGrant { member: Some("m2".into()), team: None }], ..mine.clone() };
    let sent = app.answer("POST /api/v1/workspaces/a/agents/a1/grants", Ok(&json(&granted)));
    assert_eq!(sent, r#"{"member":"m2"}"#);
    assert!(app.0.find("agent-grant-0").is_some());
    app.click("agent-ungrant-0");
    app.answer("DELETE /api/v1/workspaces/a/agents/a1/grants?member=m2", Ok(&json(&mine)));
    assert!(app.0.find("agent-grant-0").is_none());
}

/// Their workspace, empty: it shows the way to a first agent.
fn starting() -> Account {
    let mut me = account(false);
    me.workspaces = vec![Workspace { first_steps: true, ..workspace("a", Role::Admin) }];
    me
}

#[test]
fn the_first_steps_go_from_nothing_to_an_agent_at_work() {
    const WS: &str = "/api/v1/workspaces/a";
    let look = |app: &mut App, got: &bento_api::FirstSteps, now: f64| {
        app.0.update(move |s, tx| s.check_first_steps(now, tx));
        app.answer_any(&format!("GET {WS}/first-steps"), &json(got));
    };
    let mut app = App::signed_in(Route::FirstSteps, starting());
    let mut got = bento_api::FirstSteps { url: "https://b.example".into(), ..Default::default() };
    look(&mut app, &got, 1.0);
    app.0.update(|s, tx| s.check_first_steps(2.0, tx));
    assert!(!app.0.state.client.sent.iter().any(|(r, _)| r.path.ends_with("/first-steps")), "not before its time");

    // The agent is made, but not put in its team: only that is tried again.
    app.type_in("steps-agent", "Fixer");
    app.click("steps-make-agent");
    let key = bento_api::AgentKey { agent: agent("a1", "Fixer", true), token: "bento_agent".into() };
    let sent = app.answer_last(&format!("POST {WS}/agents"), &json(&key));
    assert!(sent.contains(r#""name":"Fixer","mode":"interactive""#), "{sent}");
    app.answer(&format!("PUT {WS}/teams/eng/members/a1"), Err(500));
    app.click("steps-make-agent");
    app.answer_any(&format!("PUT {WS}/teams/eng/members/a1"), "[]");

    app.type_in("steps-machine", "my laptop");
    app.click("steps-register");
    assert!(matches!(app.0.state.notice, Some(Notice::Error(_))), "no space in its name");
    app.type_in("steps-machine", "laptop");
    app.click("steps-register");
    let runner = bento_api::RegisteredRunner {
        id: "r1".into(),
        name: "laptop".into(),
        labels: vec![],
        agents: vec!["a1".into()],
        created_at: "2026-12-28T10:00:00Z".into(),
        last_seen_at: None,
        online: false,
    };
    let made = bento_api::RunnerCreated { runner, token: "bento_run_abc".into() };
    let sent = app.answer_last(&format!("POST {WS}/registered-runners"), &json(&made));
    assert_eq!(sent, r#"{"name":"laptop","labels":[],"agents":["a1"]}"#);
    assert!(app.0.find("steps-copy-url").is_some() && app.0.find("steps-copy").is_some());

    // Registered, then seen: only a call of the machine ticks the step.
    got.agent = Some(bento_api::FirstAgent { id: "a1".into(), name: "Fixer".into(), team: Some("eng".into()) });
    got.runner = Some(bento_api::FirstRunner { name: "laptop".into(), seen: false });
    look(&mut app, &got, 7.0);
    assert!(app.0.find("steps-copy").is_some() && app.0.find("steps-send").is_none(), "its key stays");
    got.runner = Some(bento_api::FirstRunner { name: "laptop".into(), seen: true });
    look(&mut app, &got, 13.0);
    app.click("steps-send");
    let sent = app.answer_last(&format!("POST {WS}/teams/eng/issues"), &json(&issue("1", "eng-todo", Priority::None)));
    let sent: bento_api::NewIssue = serde_json::from_str(&sent).unwrap();
    assert_eq!((sent.assignee.as_deref(), sent.criteria.len()), (Some("a1"), 3));
    assert!(app.0.find("steps-open-issue").is_some());

    // All done: it is not asked again, and goes for good.
    (got.issue, got.approved) = (Some("ENG-1".into()), true);
    look(&mut app, &got, 19.0);
    app.0.update(|s, tx| s.check_first_steps(100.0, tx));
    assert!(!app.0.state.client.sent.iter().any(|(r, _)| r.path.ends_with("/first-steps")));
    app.click("steps-end");
    let mut me = starting();
    me.workspaces[0].first_steps = false;
    app.answer_any(&format!("DELETE {WS}/first-steps"), &json(&me));
    assert_eq!(*app.route(), Route::Issues);
    assert!(app.0.find("nav-first-steps").is_none());
}

#[test]
fn an_agent_is_set_up_in_one_dialog_that_ends_when_it_did_an_issue() {
    const WS: &str = "/api/v1/workspaces/a";
    let mut app = App::signed_in(Route::Agents, account(false));
    app.answer_any(&format!("GET {WS}/agents"), &json(&vec![agent("a0", "Alone", true)]));
    app.answer_any(&format!("GET {WS}/members"), "[]");
    // The tests skip it with the teams: asked again.
    app.0.update(|s, _| s.load_agent_machines());
    app.answer_any(&format!("GET {WS}/runners"), "[]");
    assert!(app.0.find("agent-machine-a0").is_some() && app.0.find("set-up-agent-a0").is_some(), "it has no machine");
    assert!(app.0.find("agent-form").is_none(), "the dialog makes them");

    app.click("enroll-open");
    app.answer_any(&format!("GET {WS}/registered-runners"), "[]");
    let got = bento_api::FirstSteps { url: "https://b.example".into(), ..Default::default() };
    app.answer_any(&format!("GET {WS}/first-steps"), &json(&got));
    app.type_in("enroll-name", "Fixer");
    app.click("enroll-next");
    let made = bento_api::AgentKey {
        agent: Agent { mode: bento_api::LaunchMode::Interactive, ..agent("a1", "Fixer", true) },
        token: "bento_abc".into(),
    };
    app.answer_any(&format!("POST {WS}/agents"), &json(&made));
    app.answer_any(&format!("PUT {WS}/teams/eng/members/a1"), "[]");

    app.type_in("enroll-machine", "laptop");
    app.click("enroll-next");
    let mut runner = bento_api::RegisteredRunner {
        id: "r1".into(),
        name: "laptop".into(),
        labels: vec![],
        agents: vec!["a1".into()],
        created_at: "2026-12-28T10:00:00Z".into(),
        last_seen_at: None,
        online: false,
    };
    let key = bento_api::RunnerCreated { runner: runner.clone(), token: "bento_run_abc".into() };
    let sent = app.answer_last(&format!("POST {WS}/registered-runners"), &json(&key));
    assert_eq!(sent, r#"{"name":"laptop","labels":[],"agents":["a1"]}"#);
    assert!(app.0.find("enroll-copy-key").is_some());

    // Nothing goes on before the machine called.
    let called = |online| bento_api::Runner {
        agent: "a1".into(),
        name: "laptop".into(),
        labels: vec![],
        last_seen_at: "2026-12-28T10:00:00Z".into(),
        running: 0,
        online,
    };
    let look = |app: &mut App, now: f64, online| {
        app.0.update(|s, tx| s.check_enroll(now, tx));
        app.answer_any(&format!("GET {WS}/runners"), &json(&vec![called(online)]));
    };
    look(&mut app, 100.0, false);
    app.click("enroll-next");
    assert!(app.0.find("enroll-try").is_none(), "not connected yet");
    look(&mut app, 200.0, true);
    app.click("enroll-next");

    app.click("enroll-try");
    let sent = app.answer_last(&format!("POST {WS}/teams/eng/issues"), &json(&issue("1", "eng-todo", Priority::None)));
    let sent: bento_api::NewIssue = serde_json::from_str(&sent).unwrap();
    assert_eq!((sent.assignee.as_deref(), sent.criteria.len()), (Some("a1"), 3));
    let sessions = |status: &str, by: Option<&str>| {
        json(&serde_json::json!([{
            "id": "s1", "issue": "1", "agent": "a1", "invited": [], "status": status, "runs_on": [], "runner": by,
            "input_tokens": 0, "output_tokens": 0, "cost_micros": 0, "created_at": "2026-12-23T10:00:00.000Z",
            "updated_at": "2026-12-23T10:00:00.000Z",
        }]))
    };
    let mut now = 300.0;
    let mut told = |app: &mut App, status, by| {
        now += 100.0;
        look(app, now, true);
        app.answer_any(&format!("GET {WS}/issues/1/agent-sessions"), &sessions(status, by));
    };
    told(&mut app, "failed", Some("laptop"));
    app.click("enroll-next");
    assert!(app.0.state.enroll.open && app.0.find("enroll-try").is_some(), "a failure ends nothing: try again");
    app.click("enroll-try");
    let again = sessions("pending", None);
    app.answer_last(&format!("POST {WS}/issues/1/agent-sessions"), &again);
    told(&mut app, "running", Some("laptop"));
    app.click("enroll-next");
    assert!(app.0.state.enroll.open, "not before it is done");
    told(&mut app, "succeeded", Some("laptop"));
    app.click("enroll-next");
    assert!(!app.0.state.enroll.open);
    assert!(app.0.find("agent-a1").is_some() && app.0.find("set-up-agent-a1").is_none(), "it is at work");

    // One whose key was lost before its machine ever called: registered again, under the same name.
    app.click("set-up-agent-a0");
    runner.agents = vec!["a0".into()];
    app.answer_any(&format!("GET {WS}/registered-runners"), &json(&vec![runner.clone()]));
    app.click("enroll-next");
    app.answer_any(&format!("PUT {WS}/teams/eng/members/a0"), "[]");
    app.type_in("enroll-repository", "git@b.example:me/site.git");
    app.type_in("enroll-check", "make test");
    app.click("enroll-next");
    assert!(app.0.find("enroll-copy-key").is_none());
    app.click("enroll-again");
    app.answer_any(&format!("DELETE {WS}/registered-runners/r1"), "[]");
    let key = bento_api::RunnerCreated { runner, token: "bento_run_new".into() };
    let sent = app.answer_last(&format!("POST {WS}/registered-runners"), &json(&key));
    assert_eq!(sent, r#"{"name":"laptop","labels":[],"agents":["a0"]}"#);
    assert!(app.0.find("enroll-copy-key").is_some());
}

#[test]
fn an_agent_for_a_connector_needs_no_machine_only_its_key() {
    const WS: &str = "/api/v1/workspaces/a";
    let mut app = App::signed_in(Route::Agents, account(false));
    app.answer_any(&format!("GET {WS}/agents"), "[]");
    app.click("enroll-open");
    app.type_in("enroll-name", "Slack");
    app.click("enroll-with-trigger");
    app.click("enroll-with-option-key");
    app.click("enroll-next");
    let made = bento_api::AgentKey { agent: agent("a1", "Slack", true), token: "bento_abc".into() };
    let sent = app.answer_last(&format!("POST {WS}/agents"), &json(&made));
    assert!(sent.contains(r#""mode":"headless""#), "{sent}");
    app.answer_any(&format!("PUT {WS}/teams/eng/members/a1"), "[]");
    assert!(!app.0.state.enroll.open && app.0.find("copy-agent-key").is_some(), "its key is all there is to copy");
}

#[test]
fn the_first_steps_take_the_place_of_an_empty_list_for_admins_only() {
    let mut app = App::signed_in(Route::Issues, starting());
    assert!(!app.0.state.shows_first_steps(), "not before the list came");
    app.answer_any(MINE, &page(vec![], None));
    assert!(app.0.state.shows_first_steps() && app.0.find("nav-first-steps").is_some());

    // The server says it to admins only.
    let app = App::signed_in(Route::FirstSteps, account(false));
    assert_eq!(*app.route(), Route::Issues, "nothing to show");
    assert!(app.0.find("nav-first-steps").is_none());
}

#[test]
fn an_admin_registers_a_runner_changes_it_and_removes_it() {
    const PATH: &str = "/api/v1/workspaces/a/registered-runners";
    let mut member = account(false);
    member.workspaces = vec![workspace("a", Role::Member)];
    assert_eq!(*App::signed_in(Route::Runners, member).route(), Route::Workspaces, "admins only");

    let mut app = App::signed_in(Route::Runners, account(false));
    app.answer(&format!("GET {PATH}"), Ok("[]"));
    let agents = vec![agent("a1", "Reviewer", true), agent("a2", "Fixer", true)];
    app.answer("GET /api/v1/workspaces/a/agents", Ok(&json(&agents)));
    app.type_in("runner-name", "gpu-box");
    app.type_in("runner-labels", "gpu, linux");
    app.click("runner-agent-a1");
    app.click("runner-agent-a2");
    app.click("runner-agent-a2");
    app.click("save");
    let runner = bento_api::RegisteredRunner {
        id: "r1".into(),
        name: "gpu-box".into(),
        labels: vec!["gpu".into(), "linux".into()],
        agents: vec!["a1".into()],
        created_at: "2026-12-27T10:00:00Z".into(),
        last_seen_at: None,
        online: false,
    };
    let made = bento_api::RunnerCreated { runner: runner.clone(), token: "bento_run_abc".into() };
    let sent = app.answer(&format!("POST {PATH}"), Ok(&json(&made)));
    assert_eq!(sent, r#"{"name":"gpu-box","labels":["gpu","linux"],"agents":["a1"]}"#);
    assert!(app.0.find("copy-runner-key").is_some() && app.0.find("runner-r1").is_some());

    app.click("runner-key-done");
    app.click("edit-runner-r1");
    app.click("runner-agent-a2");
    app.click("save");
    let changed = bento_api::RegisteredRunner { agents: vec!["a1".into(), "a2".into()], ..runner };
    let sent = app.answer(&format!("PATCH {PATH}/r1"), Ok(&json(&changed)));
    assert_eq!(sent, r#"{"name":"gpu-box","labels":["gpu","linux"],"agents":["a1","a2"]}"#);
    app.click("remove-runner-r1");
    app.answer(&format!("DELETE {PATH}/r1"), Ok("[]"));
    assert!(app.0.find("runner-r1").is_none());
}

#[test]
fn an_admin_lets_a_member_make_agents() {
    let mut app = App::signed_in(Route::Members, account(false));
    let bob = member("m2", "Bob", Role::Member);
    app.answer("GET /api/v1/workspaces/a/members", Ok(&json(&vec![member("m1", "Ada", Role::Admin), bob.clone()])));
    app.answer("GET /api/v1/workspaces/a/invitations", Ok("[]"));
    assert!(app.0.find("create-agents-m1").is_none(), "an admin always may");
    app.click("create-agents-m2");
    let let_in = bento_api::Member { create_agents: true, ..bob };
    let sent = app.answer("PUT /api/v1/workspaces/a/members/m2/permissions", Ok(&json(&vec![let_in])));
    assert_eq!(sent, r#"{"create_agents":true}"#);
}

#[test]
fn its_owner_an_admin_or_who_they_invited_answers_a_run() {
    let run = |owner: Option<&str>, invited: &[&str]| bento_api::AgentSession {
        id: "s1".into(),
        issue: "1".into(),
        agent: "a1".into(),
        started_by: None,
        owner: owner.map(Into::into),
        invited: invited.iter().map(|&m| m.into()).collect(),
        suggest: false,
        status: bento_api::SessionStatus::Waiting,
        runs_on: vec![],
        instructions: None,
        from_branch: None,
        follows: None,
        runner: None,
        external_url: None,
        input_tokens: 0,
        output_tokens: 0,
        cost_micros: 0,
        summary: None,
        branch: None,
        pull_request: None,
        waiting_for: Some("Approve?".into()),
        choices: vec![],
        answer: None,
        lease_until: None,
        created_at: "2026-12-23T10:00:00.000Z".into(),
        updated_at: "2026-12-23T10:00:00.000Z".into(),
        ended_at: None,
        evidence: vec![],
        decisions: vec![],
    };
    // `m1` is who signs in.
    for (role, admin) in [(Role::Admin, true), (Role::Member, false), (Role::Guest, false)] {
        let account = Account { workspaces: vec![workspace("a", role)], ..account(false) };
        let app = App::signed_in(Route::Inbox, account);
        let s = &app.0.state;
        assert!(s.may_answer(&run(Some("m1"), &[])) && s.may_invite(&run(Some("m1"), &[])), "the owner, {role:?}");
        assert_eq!(s.may_answer(&run(Some("m2"), &[])), admin, "{role:?}");
        assert_eq!(s.may_answer(&run(None, &[])), admin, "no owner: the admins only, {role:?}");
        assert!(s.may_answer(&run(None, &["m1"])), "invited, {role:?}");
        assert_eq!(s.may_invite(&run(Some("m2"), &["m1"])), admin, "invited is not owning, {role:?}");
        assert!(s.may_cancel(&run(Some("m1"), &[])), "the owner cancels, {role:?}");
        assert_eq!(s.may_cancel(&run(Some("m2"), &["m1"])), admin, "invited answers, does not cancel, {role:?}");
        assert_eq!(s.may_cancel(&run(None, &[])), admin, "no owner: the admins only, {role:?}");
    }
}

#[test]
fn only_its_owner_or_an_admin_sees_cancel_on_a_run() {
    let run = |owner: &str| bento_api::AgentSession {
        id: "s1".into(),
        issue: "1".into(),
        agent: "a1".into(),
        started_by: Some(owner.into()),
        owner: Some(owner.into()),
        invited: vec!["m1".into()],
        suggest: false,
        status: bento_api::SessionStatus::Running,
        runs_on: vec![],
        instructions: None,
        from_branch: None,
        follows: None,
        runner: Some("big".into()),
        external_url: None,
        input_tokens: 0,
        output_tokens: 0,
        cost_micros: 0,
        summary: None,
        branch: None,
        pull_request: None,
        waiting_for: None,
        choices: vec![],
        answer: None,
        lease_until: None,
        created_at: "2026-12-23T10:00:00.000Z".into(),
        updated_at: "2026-12-23T10:00:00.000Z".into(),
        ended_at: None,
        evidence: vec![],
        decisions: vec![],
    };
    // `m1` signs in, a plain member of the team, invited to answer a run of `m2`'s.
    for (role, owner, shown) in [(Role::Member, "m2", false), (Role::Member, "m1", true), (Role::Admin, "m2", true)] {
        let account = Account { workspaces: vec![workspace("a", role)], ..account(false) };
        let mut app = App::signed_in(issue_route("ENG-1"), account);
        app.answer("GET /api/v1/workspaces/a/issues/ENG-1", Ok(&json(&issue("1", "eng-todo", Priority::None))));
        app.answer("GET /api/v1/workspaces/a/teams/eng/states", Ok(&json(&states("eng"))));
        app.answer("GET /api/v1/workspaces/a/teams/eng/members", Ok(&people()));
        app.answer(&format!("GET {ISSUE}/activity"), Ok(&happened("e1", Action::Created)));
        app.answer(&format!("GET {ISSUE}/comments"), Ok("[]"));
        app.answer(&format!("GET {ISSUE}/subscription"), Ok(r#"{"subscribed":true}"#));
        app.0.update(|s, _| s.load_sessions());
        app.answer(&format!("GET {ISSUE}/agent-sessions"), Ok(&json(&vec![run(owner)])));
        assert!(app.0.find("agent-session-s1").is_some(), "{role:?} {owner}");
        assert_eq!(app.0.find("agent-cancel-s1").is_some(), shown, "{role:?}, owned by {owner}");
    }
}

fn oauth_request() -> bento_api::OAuthRequest {
    bento_api::OAuthRequest {
        client_id: "https://claude.ai/oauth/claude-code-client-metadata".into(),
        client_name: "Claude Code".into(),
        client_site: Some("https://claude.ai/code".into()),
        redirect_uri: "http://127.0.0.1:33418/callback".into(),
        access: true,
        sessions: false,
        review: false,
        workspaces: vec![workspace("a", Role::Admin), workspace("b", Role::Member)],
    }
}

/// Signed in on the consent page, with only its own requests left to answer.
fn consent_at(token: &str) -> App {
    let mut app = App::open_sized(Route::Consent(token.into()), 1000.0);
    app.0.update(|s, tx| s.sign_in(account(false), tx));
    app.frame();
    app.0.state.client.sent.retain(|(r, _)| r.path.starts_with("/api/v1/oauth/"));
    app
}

#[test]
fn an_application_is_allowed_in_the_chosen_workspace_and_the_browser_goes_back_to_it() {
    let mut app = consent_at("ab12");
    let path = "/api/v1/oauth/requests/ab12";
    app.answer(&format!("GET {path}"), Ok(&json(&oauth_request())));
    let consent = &app.0.state.consent;
    assert_eq!((consent.workspaces.len(), consent.scope), (0, KeyScope::Read), "none chosen for them, read only");
    assert!(app.0.find("consent-allow").is_some() && app.0.find("consent-deny").is_some());

    app.click("consent-workspace-b");
    app.click("consent-scope-write");
    app.click("consent-allow");
    let back = "http://127.0.0.1:33418/callback?code=c0de&state=xyz";
    let sent =
        app.answer(&format!("POST {path}/allow"), Ok(&json(&bento_api::OAuthRedirect { redirect_to: back.into() })));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&sent).unwrap(),
        serde_json::json!({ "workspaces": ["b"], "scope": "write", "sessions": false, "review": false })
    );
    assert_eq!(app.0.take_url_requests(), [back]);
    assert!(app.0.state.busy && app.0.find("consent-leaving").is_some(), "answered: nothing left to press");

    let mut app = consent_at("ab12");
    app.answer(&format!("GET {path}"), Ok(&json(&oauth_request())));
    app.click("consent-deny");
    let back = "http://127.0.0.1:33418/callback?error=access_denied";
    app.answer(&format!("DELETE {path}"), Ok(&json(&bento_api::OAuthRedirect { redirect_to: back.into() })));
    assert_eq!(app.0.take_url_requests(), [back]);
}

#[test]
fn several_workspaces_are_chosen_with_the_keyboard_alone() {
    let mut app = consent_at("ab12");
    let path = "/api/v1/oauth/requests/ab12";
    app.answer(&format!("GET {path}"), Ok(&json(&oauth_request())));
    app.press(Key::Enter);
    assert!(app.0.find("consent-choose").is_some());
    app.click("consent-allow");
    assert!(app.0.state.client.sent.is_empty(), "nothing chosen, nothing to allow");

    let to = |app: &mut App, key: &str| {
        for _ in 0..20 {
            if app.focused().ends_with(key) {
                return;
            }
            app.press(Key::Tab);
        }
        panic!("Tab does not reach {key}");
    };
    let chosen = |app: &App| app.0.state.consent.workspaces.clone();
    to(&mut app, "consent-every-workspace");
    app.press(Key::Text(" ".into()));
    assert_eq!(chosen(&app), ["a", "b"]);
    assert!(app.0.find("consent-choose").is_none());
    app.press(Key::Text(" ".into()));
    assert!(chosen(&app).is_empty(), "again: none");
    to(&mut app, "consent-workspace-a");
    app.press(Key::Text(" ".into()));
    to(&mut app, "consent-workspace-b");
    app.press(Key::Text(" ".into()));
    to(&mut app, "consent-allow");
    app.press(Key::Enter);
    let back = bento_api::OAuthRedirect { redirect_to: "http://127.0.0.1:33418/callback?code=c".into() };
    let sent = app.answer(&format!("POST {path}/allow"), Ok(&json(&back)));
    let sent: bento_api::OAuthConsent = serde_json::from_str(&sent).unwrap();
    assert_eq!((sent.workspaces, sent.scope, sent.review), (vec!["a".into(), "b".into()], Some(KeyScope::Read), false));

    // In a single one, there is nothing to choose.
    let mut app = consent_at("ab12");
    let asked = bento_api::OAuthRequest { workspaces: vec![workspace("b", Role::Member)], ..oauth_request() };
    app.answer(&format!("GET {path}"), Ok(&json(&asked)));
    assert!(app.0.find("consent-every-workspace").is_none());
    app.click("consent-allow");
    let sent = app.answer(&format!("POST {path}/allow"), Ok(&json(&back)));
    assert!(sent.contains(r#""workspaces":["b"]"#), "{sent}");
}

#[test]
fn an_application_that_only_runs_sessions_gets_nothing_else() {
    let mut app = consent_at("ab12");
    let path = "/api/v1/oauth/requests/ab12";
    app.answer(&format!("GET {path}"), Ok(&json(&oauth_request())));
    assert!(app.0.find("consent-sessions").is_none(), "not asked for");

    let mut app = consent_at("ab12");
    let asked = bento_api::OAuthRequest { access: false, sessions: true, ..oauth_request() };
    app.answer(&format!("GET {path}"), Ok(&json(&asked)));
    assert!(app.0.find("consent-sessions").is_some() && app.0.find("consent-scope-read").is_none());
    app.click("consent-workspace-a");
    app.click("consent-allow");
    let back = bento_api::OAuthRedirect { redirect_to: "http://127.0.0.1:33418/callback?code=c".into() };
    let sent = app.answer(&format!("POST {path}/allow"), Ok(&json(&back)));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&sent).unwrap(),
        serde_json::json!({ "workspaces": ["a"], "scope": null, "sessions": true, "review": false })
    );
}

#[test]
fn approving_code_is_ticked_by_the_person_and_no_one_else() {
    let path = "/api/v1/oauth/requests/ab12";
    let asked = bento_api::OAuthRequest { review: true, ..oauth_request() };
    for ticks in [0, 1, 2] {
        let mut app = consent_at("ab12");
        app.answer(&format!("GET {path}"), Ok(&json(&asked)));
        app.click("consent-every-workspace");
        assert!(!app.0.state.consent.review, "every workspace is not every right");
        for _ in 0..ticks {
            app.click("consent-review");
        }
        app.click("consent-allow");
        let back = bento_api::OAuthRedirect { redirect_to: "http://127.0.0.1:33418/callback?code=c".into() };
        let sent = app.answer(&format!("POST {path}/allow"), Ok(&json(&back)));
        let sent: bento_api::OAuthConsent = serde_json::from_str(&sent).unwrap();
        assert_eq!((sent.review, sent.scope), (ticks == 1, Some(KeyScope::Read)), "{ticks} ticks");
    }
}

#[test]
fn an_expired_or_made_up_request_says_so_and_asks_nothing() {
    let mut app = consent_at("ab12");
    app.answer("GET /api/v1/oauth/requests/ab12", Err(404));
    assert!(app.0.find("consent-gone").is_some() && app.0.find("consent-allow").is_none());

    // Answered meanwhile, in another tab.
    let mut app = consent_at("ab12");
    app.answer("GET /api/v1/oauth/requests/ab12", Ok(&json(&oauth_request())));
    app.click("consent-workspace-a");
    app.click("consent-allow");
    app.answer("POST /api/v1/oauth/requests/ab12/allow", Err(404));
    assert!(app.0.find("consent-gone").is_some());

    // Into the path of the API, it would be another request.
    let app = consent_at("../../me");
    assert!(app.0.state.client.sent.is_empty() && app.0.find("consent-gone").is_some());
}

#[test]
fn signing_in_comes_back_to_the_page_of_this_site_it_was_asked_for() {
    let signed_in = |route: Route, next: Option<&str>| {
        let mut app = App::open(route);
        app.0.update(|s, _| s.login.next = next.map(Into::into));
        app.0.update(|s, tx| s.sign_in(account(false), tx));
        app.frame();
        app.route().clone()
    };
    assert_eq!(signed_in(Route::Login, Some("/oauth/consent?request=ab12")), Route::Consent("ab12".into()));
    assert_eq!(signed_in(Route::Login, None), Route::Issues);
    assert_eq!(signed_in(Route::Inbox, Some("/settings/api-keys")), Route::Inbox, "only from the login");

    // The session ended on the consent page: it is where signing in again leads.
    let mut app = consent_at("ab12");
    app.answer("GET /api/v1/oauth/requests/ab12", Err(401));
    app.0.update(|s, tx| s.sign_out(tx));
    app.frame();
    assert_eq!((app.route(), app.0.state.login.next.as_deref()), (&Route::Login, Some("/oauth/consent?request=ab12")));
}

#[test]
fn a_connected_app_is_listed_and_revoked_once_confirmed() {
    let mut app = App::open_sized(Route::ConnectedApps, 1000.0);
    app.0.update(|s, tx| s.sign_in(account(false), tx));
    app.frame();
    app.0.state.client.sent.retain(|(r, _)| r.path.ends_with("/oauth-grants"));
    let grant = |id: &str, name: &str| bento_api::OAuthGrant {
        id: id.into(),
        client_name: name.into(),
        client_site: Some("https://cursor.com".into()),
        others: Vec::new(),
        scope: Some(KeyScope::Read),
        sessions: false,
        review: false,
        created_at: "2026-12-21T10:00:00Z".into(),
        last_used_at: Some("2026-12-23T09:30Z".into()),
    };
    let path = "/api/v1/workspaces/a/oauth-grants";
    app.answer(&format!("GET {path}"), Ok(&json(&[grant("g1", "Cursor"), grant("g2", "Claude Code")])));
    assert!(app.0.find("app-g1").is_some() && app.0.find("app-g2").is_some());

    app.click("revoke-app-g1");
    assert!(app.0.state.client.sent.is_empty(), "nothing yet");
    app.click("cancel-revoke-app-g1");
    assert!(app.0.find("confirm-revoke-app-g1").is_none() && app.0.find("revoke-app-g1").is_some());
    app.click("revoke-app-g1");
    app.click("confirm-revoke-app-g1");
    app.answer(&format!("DELETE {path}/g1"), Ok(&json(&[grant("g2", "Claude Code")])));
    assert!(app.0.find("app-g1").is_none() && app.0.find("app-g2").is_some());
    assert_eq!(app.0.state.notice, Some(Notice::Done("Cursor can no longer use Bento as you.".into())));

    app.click("revoke-app-g2");
    app.click("confirm-revoke-app-g2");
    app.answer(&format!("DELETE {path}/g2"), Ok("[]"));
    assert!(app.0.find("no-apps").is_some());
}

#[test]
fn open_sessions_are_listed_and_closed_once_confirmed() {
    // In no workspace: it is about the account.
    let mut me = account(false);
    (me.workspaces, me.current_workspace) = (Vec::new(), None);
    let mut app = App::open_sized(Route::OpenSessions, 1000.0);
    app.0.update(|s, tx| s.sign_in(me, tx));
    app.frame();
    let path = "/api/v1/me/sessions";
    app.0.state.client.sent.retain(|(r, _)| r.path == path);
    let session = |id: &str, current| bento_api::OpenSession {
        id: id.into(),
        app: Some("Firefox".into()),
        system: Some("Linux".into()),
        opened_at: Some("2026-12-21T10:00:00Z".into()),
        last_used_at: None,
        current,
    };
    let list = [session("s1", true), session("s2", false), session("s3", false), session("s4", false)];
    app.answer(&format!("GET {path}"), Ok(&json(&list)));
    assert!(app.0.find("session-s1").is_some() && app.0.find("session-s4").is_some());
    assert!(app.0.find("close-s1").is_none(), "the one in use closes from the menu");

    app.click("close-s2");
    assert!(app.0.state.client.sent.is_empty(), "nothing yet");
    app.click("cancel-close-s2");
    app.click("close-s2");
    app.click("confirm-close-s2");
    app.answer(&format!("DELETE {path}/s2"), Err(404));
    assert!(matches!(&app.0.state.notice, Some(Notice::Error(_))) && app.0.find("session-s2").is_some());
    app.click("close-s2");
    app.click("confirm-close-s2");
    app.answer(
        &format!("DELETE {path}/s2"),
        Ok(&json(&[session("s1", true), session("s3", false), session("s4", false)])),
    );
    assert!(app.0.find("session-s2").is_none() && app.0.find("session-s3").is_some());
    assert_eq!(app.0.state.notice, Some(Notice::Done("Signed out of that session.".into())));

    app.click("close-others");
    app.click("confirm-close-others");
    app.answer(&format!("DELETE {path}"), Ok(&json(&[session("s1", true)])));
    assert!(app.0.find("no-other-session").is_some() && app.0.find("close-others").is_none());

    // Closed from elsewhere meanwhile: the next request says so.
    app.0.update(|s, _| s.load_open_sessions());
    app.answer(&format!("GET {path}"), Ok(&json(&[session("s1", true), session("s5", false)])));
    app.click("close-s5");
    app.click("confirm-close-s5");
    app.answer(&format!("DELETE {path}/s5"), Err(401));
    assert_eq!(app.route(), &Route::Login);
}

#[test]
fn criteria_are_written_moved_and_removed_on_the_issue() {
    let description = "- [ ] It saves\n- [x] It says so";
    let open = issue("1", "eng-todo", Priority::None);
    let mut app = App::with_issue("ENG-1", &open);
    app.skip_links();
    app.0.update(move |s, _| {
        // As before the code that draws Markdown is there: the text shows as it was typed.
        s.prose = crate::prose::Prose::default();
        s.detail.issue.as_mut().unwrap().description = Some(description.into());
    });
    app.frame();
    let path = format!("PUT /api/v1/workspaces/a/issues/{}/criteria", open.id);
    let one = |id: &str, text: &str| bento_api::Criterion { id: id.into(), text: text.into(), author: None };
    // What was sent, answered as the server would.
    let save = |app: &mut App, saved: &[bento_api::Criterion]| {
        let at = app.0.state.client.sent.iter().position(|(r, _)| r.method == "PUT").unwrap();
        let sent = app.0.state.client.sent.remove(at);
        app.0.state.client.sent.insert(0, sent);
        app.answer(&path, Ok(&json(&saved)))
    };

    app.click("take-tasks");
    let (a, b) = (one("c1", "It saves"), one("c2", "It says so"));
    assert_eq!(save(&mut app, &[a.clone(), b.clone()]), r#"[{"text":"It saves"},{"text":"It says so"}]"#);
    assert!(app.0.find("criterion-c1").is_some() && app.0.find("take-tasks").is_none());

    app.click("down-criterion-c1");
    let moved = save(&mut app, &[b.clone(), a.clone()]);
    assert_eq!(moved, r#"[{"id":"c2","text":"It says so"},{"id":"c1","text":"It saves"}]"#);
    app.frame();
    assert!(app.focused().contains("up-criterion-c1"), "at the end, only up is left: {}", app.focused());

    app.click("add-criterion");
    app.type_in("criterion-field", "It is quick");
    app.press(Key::Enter);
    let added = save(&mut app, &[b.clone(), a.clone(), one("c3", "It is quick")]);
    assert!(added.ends_with(r#"{"text":"It is quick"}]"#), "{added}");
    assert!(app.focused().contains("criterion-field"), "ready for the next one: {}", app.focused());
    app.press(Key::Escape);
    assert!(app.0.find("criterion-field").is_none(), "Escape closes it");
    assert!(app.focused().contains("add-criterion"), "{}", app.focused());

    app.click("remove-criterion-c2");
    assert!(!save(&mut app, &[a, one("c3", "It is quick")]).contains("c2"));
    assert!(app.0.find("criterion-c2").is_none());
}

fn recurring_task(id: &str, name: &str, paused: bool) -> bento_api::RecurringTask {
    let runs: Vec<String> =
        if paused { vec![] } else { vec!["2026-12-28T08:00:00Z".into(), "2027-01-04T08:00:00Z".into()] };
    bento_api::RecurringTask {
        id: id.into(),
        team: "eng".into(),
        name: name.into(),
        projects: vec![],
        template: bento_api::IssueTemplate {
            title: "Bump the dependencies".into(),
            description: String::new(),
            labels: vec![],
            priority: Priority::Low,
            assignee: Some("m2".into()),
            criteria: vec!["CI is green".into()],
        },
        schedule: bento_api::Schedule { cron: "0 9 * * 1".into(), time_zone: "Europe/Paris".into() },
        paused,
        next_run_at: runs.first().cloned(),
        next_runs: runs,
        subscribers: vec!["m1".into()],
        created_by: "m1".into(),
        created_at: "2026-12-20T10:00:00Z".into(),
    }
}

#[test]
fn recurring_tasks_are_listed_written_with_a_preview_run_and_deleted_once_confirmed() {
    let mut app = App::open_sized(Route::RecurringTasks("eng".into()), 1600.0);
    let ws = "/api/v1/workspaces/a";
    let path = format!("{ws}/teams/eng/recurring-tasks");
    app.0.update(|s, tx| s.sign_in(account(false), tx));
    app.frame();
    app.answer(&format!("GET {ws}/teams"), Ok(&json(&vec![team("eng", false, true)])));
    app.0.state.client.sent.retain(|(r, _)| !r.path.ends_with("/notifications"));
    app.answer(&format!("GET {ws}/projects"), Ok("[]"));
    app.answer(&format!("GET {path}"), Ok(&json(&[recurring_task("t1", "Deps", false)])));
    let agent = TeamPerson { id: "m2".into(), user: None, name: "Deps bot".into(), avatar: None, joined: true };
    app.answer(&format!("GET {ws}/teams/eng/members"), Ok(&json(&[agent])));
    app.answer(&format!("GET {path}/t1/subscription"), Ok(r#"{"subscribed":true,"occurrences":false}"#));
    assert!(app.0.find("task-t1").is_some() && app.0.find("task-follow-t1-trigger").is_some());
    // They follow it for themselves: its every issue too, then not at all.
    app.0.update(|s, _| s.follow_task("t1", "every"));
    let sent = app.answer(&format!("PUT {path}/t1/subscription"), Ok(r#"{"subscribed":true,"occurrences":true}"#));
    assert_eq!(sent, r#"{"occurrences":true}"#);
    app.0.update(|s, _| s.follow_task("t1", "none"));
    app.answer(&format!("DELETE {path}/t1/subscription"), Ok(r#"{"subscribed":false,"occurrences":false}"#));
    app.0.update(|s, _| s.follow_task("t1", "closes"));
    let sent = app.answer(&format!("PUT {path}/t1/subscription"), Ok(r#"{"subscribed":true,"occurrences":false}"#));
    assert_eq!(sent, r#"{"occurrences":false}"#);
    let line = app.0.state.recurring_line("t1");
    assert!(line.contains("Every Monday at 09:00, Europe/Paris") && line.contains("Assigned to Deps bot"), "{line}");

    // A schedule as typed is previewed; one that is not says why, next to it.
    app.click("new-task");
    let next = format!("GET {path}/next-runs?cron=0%209%20%2A%20%2A%201&time_zone=UTC");
    app.answer(&next, Ok(r#"["2026-12-28T09:00:00Z"]"#));
    assert!(app.0.find("task-next-runs").is_some());
    app.0.update(|s, tx| s.type_task(["Audit", "Run the audit", "0 9 * *", "UTC"], tx));
    app.frame();
    app.answer(&format!("GET {path}/next-runs?cron=0%209%20%2A%20%2A&time_zone=UTC"), Err(422));
    assert!(app.0.find("task-schedule-error").is_some());
    app.0.update(|s, tx| s.type_task(["Audit", "Run the audit", "0 6 * * *", "UTC"], tx));
    app.frame();
    app.answer(&format!("GET {path}/next-runs?cron=0%206%20%2A%20%2A%20%2A&time_zone=UTC"), Ok("[]"));
    app.click("save");
    let sent = app.answer(&format!("POST {path}"), Ok(&json(&recurring_task("t2", "Audit", false))));
    assert!(sent.contains(r#""cron":"0 6 * * *""#) && sent.contains(r#""title":"Run the audit""#), "{sent}");
    assert!(app.0.find("task-t2").is_some() && app.0.find("task-next-runs").is_none(), "the form closed");

    // A change sends it whole, and keeps it where it was.
    app.click("edit-task-t2");
    assert!(app.0.find("task-next-runs").is_some(), "its runs are known");
    app.click("save");
    let sent = app.answer(&format!("PATCH {path}/t2"), Ok(&json(&recurring_task("t2", "Audit", false))));
    assert!(sent.contains(r#""name":"Audit""#) && sent.contains(r#""schedule""#), "{sent}");
    assert_eq!(app.0.state.notice, Some(Notice::Done("Recurring task saved.".into())));

    // Run now says what it did, and opens the history with that run on top.
    app.click("run-task-t1");
    let run = bento_api::RecurringTaskRun {
        at: "2026-12-24T10:00:00Z".into(),
        trigger: bento_api::RunTrigger::RunNow,
        by: Some("m1".into()),
        created: vec![bento_api::RunIssue {
            project: "p1".into(),
            issue: "i1".into(),
            identifier: Some("ENG-12".into()),
            title: Some("Bump the dependencies".into()),
        }],
        skipped: vec![],
    };
    app.answer(&format!("POST {path}/t1/run"), Ok(&json(&run)));
    assert_eq!(app.0.state.notice, Some(Notice::Done("Created ENG-12.".into())));
    app.answer(&format!("GET {path}/t1/runs"), Ok(&json(&[run])));
    assert!(app.0.find("run-0").is_some());
    app.click("task-runs-t1");
    assert!(app.0.find("run-0").is_none(), "hidden");

    app.click("pause-task-t1");
    let sent = app.answer(&format!("PATCH {path}/t1"), Ok(&json(&recurring_task("t1", "Deps", true))));
    assert_eq!(sent, r#"{"paused":true}"#);
    assert!(app.0.state.recurring_line("t1").starts_with("Every Monday"), "no next run when paused");

    app.click("delete-task-t1");
    assert!(app.0.state.client.sent.is_empty(), "nothing yet");
    app.click("cancel-delete-task-t1");
    app.click("delete-task-t1");
    app.click("confirm-delete-task-t1");
    app.answer(&format!("DELETE {path}/t1"), Ok(&json(&[recurring_task("t2", "Audit", false)])));
    assert!(app.0.find("task-t1").is_none() && app.0.find("task-t2").is_some());
}

#[test]
fn a_guest_reads_the_recurring_tasks_without_changing_them() {
    let guest = Account { workspaces: vec![workspace("a", Role::Guest)], ..account(false) };
    let mut app = App::signed_in(Route::RecurringTasks("eng".into()), guest);
    let path = "/api/v1/workspaces/a/teams/eng/recurring-tasks";
    app.answer("GET /api/v1/workspaces/a/projects", Ok("[]"));
    app.answer(&format!("GET {path}"), Ok(&json(&[recurring_task("t1", "Deps", false)])));
    assert!(app.0.find("task-t1").is_some() && app.0.find("task-runs-t1").is_some());
    assert!(app.0.find("new-task").is_none() && app.0.find("run-task-t1").is_none());
}

#[test]
fn the_settings_of_a_team_lead_to_its_recurring_tasks() {
    let app = App::signed_in(Route::Team("eng".into()), account(false));
    assert!(app.0.find("team-recurring-tasks").is_some());
    assert_eq!(Route::parse("/settings/teams/eng/recurring-tasks"), Route::RecurringTasks("eng".into()));
}

/// The recurring tasks of the team `eng`, by id and name.
fn recurring_tasks(tasks: &[(&str, &str)]) -> String {
    let task = |(id, name): &(&str, &str)| bento_api::RecurringTask {
        id: (*id).into(),
        team: "eng".into(),
        name: (*name).into(),
        projects: Vec::new(),
        template: bento_api::IssueTemplate { title: (*name).into(), ..bento_api::IssueTemplate::default() },
        schedule: bento_api::Schedule { cron: "0 9 * * 1".into(), time_zone: "UTC".into() },
        paused: false,
        next_run_at: None,
        next_runs: Vec::new(),
        subscribers: Vec::new(),
        created_by: "m1".into(),
        created_at: String::new(),
    };
    json(&tasks.iter().map(task).collect::<Vec<_>>())
}

#[test]
fn the_list_is_filtered_by_recurring_task() {
    let made = |id: &str, task: Option<&str>| Issue {
        recurring_task: task.map(Into::into),
        ..issue(id, "eng-todo", Priority::None)
    };
    let mut app = App::with_issues(vec![made("3", Some("deps")), made("2", Some("audit")), made("1", None)]);
    app.answer(
        "GET /api/v1/workspaces/a/teams/eng/recurring-tasks",
        Ok(&recurring_tasks(&[("deps", "Weekly deps"), ("audit", "Audit")])),
    );
    app.click("filter-menu-trigger");
    app.click("filter-tasks");
    assert!(
        app.0.find("filter-task-deps").is_some() && app.0.find("filter-task-gone").is_none(),
        "those that made some"
    );
    app.click("filter-task-any");
    assert!(app.0.find("issue-3").is_some() && app.0.find("issue-2").is_some() && app.0.find("issue-1").is_none());
    app.click("filter-task-deps");
    assert!(app.0.find("issue-3").is_some() && app.0.find("issue-2").is_none(), "one task instead of any");
    app.click("filter-task-deps");
    assert!(app.0.find("issue-1").is_some(), "picked again: all of them");

    // Typed, the tasks are found by name.
    app.type_in("filter-query", "weekly");
    assert!(app.0.find("filter-task-deps").is_some() && app.0.find("filter-task-audit").is_none());
}

#[test]
fn an_issue_of_a_recurring_task_names_it_and_shows_those_it_made_before() {
    let deps =
        |id: &str, state: &str| Issue { recurring_task: Some("deps".into()), ..issue(id, state, Priority::None) };
    let mut app = App::with_issue("ENG-1", &deps("1", "eng-todo"));
    app.answer_any("GET /api/v1/workspaces/a/teams/eng/recurring-tasks", &recurring_tasks(&[("deps", "Weekly deps")]));
    assert!(app.0.find("occurrences").is_some(), "loading");
    app.answer_any(
        "GET /api/v1/workspaces/a/teams/eng/issues?recurring_task=deps&before=1",
        &page(vec![deps("0", "eng-done")], None),
    );
    assert!(app.0.find("issue-recurring-task").is_some());
    assert!(app.0.find("occurrence-0").is_some());
    app.click("occurrence-0");
    assert_eq!(app.route(), &issue_route("ENG-0"));
}

#[test]
fn an_issue_a_schedule_made_was_created_by_its_task() {
    let made = Issue { creator: None, recurring_task: Some("deps".into()), ..issue("1", "eng-todo", Priority::None) };
    let mut app = App::with_issue("ENG-1", &made);
    let by_no_one = |action| Activity {
        id: "e1".into(),
        at: "2026-12-20T08:05:00.000Z".into(),
        actor: None,
        action,
        changes: Vec::new(),
        pull_request: None,
    };
    assert_eq!(crate::issue::no_one(&app.0.state, &by_no_one(Action::Created)), "A recurring task", "not read yet");
    app.answer_any("GET /api/v1/workspaces/a/teams/eng/recurring-tasks", &recurring_tasks(&[("deps", "Weekly deps")]));
    assert_eq!(crate::issue::no_one(&app.0.state, &by_no_one(Action::Created)), "Weekly deps");
    assert_eq!(crate::issue::no_one(&app.0.state, &by_no_one(Action::Trashed)), "Bento");
    // Its task deleted, the issue has none any more.
    let gone = Issue { recurring_task: None, ..made };
    let app = App::with_issue("ENG-1", &gone);
    assert_eq!(crate::issue::no_one(&app.0.state, &by_no_one(Action::Created)), "Bento");
}

#[test]
fn the_recurring_task_of_an_issue_leads_to_the_tasks_of_its_team() {
    let deps = Issue { recurring_task: Some("deps".into()), ..issue("1", "eng-todo", Priority::None) };
    let mut app = App::with_issue("ENG-1", &deps);
    app.answer_any("GET /api/v1/workspaces/a/teams/eng/recurring-tasks", &recurring_tasks(&[("deps", "Weekly deps")]));
    app.click("issue-recurring-task");
    assert_eq!(app.route(), &Route::RecurringTasks("eng".into()));
}

#[test]
fn an_issue_made_by_hand_shows_no_occurrences() {
    let app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    assert!(app.0.find("occurrences").is_none() && app.0.find("issue-recurring-task").is_none());
    assert!(!app.0.state.client.sent.iter().any(|(r, _)| r.path.contains("recurring")));
}

const TEAM_ISSUES: &str = "GET /api/v1/workspaces/a/teams/eng/issues";
const VIEWS: &str = "/api/v1/workspaces/a/views";

fn saved_view(id: &str, name: &str, shared: bool, filter: bento_api::ViewFilter) -> bento_api::SavedView {
    bento_api::SavedView {
        id: id.into(),
        team: "eng".into(),
        name: name.into(),
        owner: "m1".into(),
        shared,
        filter,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

/// Its one condition: `property` is `value`.
fn only(property: bento_api::Property, op: bento_api::Operator, value: Option<&str>) -> bento_api::ViewFilter {
    let one = bento_api::Condition { property, op, values: value.map(|v| Some(v.into())).into_iter().collect() };
    let group = bento_api::ConditionGroup { join: bento_api::Join::And, conditions: vec![one] };
    let conditions = bento_api::Conditions { join: bento_api::Join::And, groups: vec![group] };
    bento_api::ViewFilter { conditions, ..bento_api::ViewFilter::default() }
}

fn two_issues() -> String {
    page(vec![issue("2", "eng-doing", Priority::High), issue("1", "eng-todo", Priority::Low)], None)
}

#[test]
fn the_filter_of_a_team_is_saved_as_a_view_that_opens_with_it() {
    let mut app = App::signed_in(team_issues("team-a", "ENG"), account(false));
    app.answer(TEAM_ISSUES, Ok(&two_issues()));
    app.answer(PEOPLE, Ok("[]"));
    app.answer(STATES, Ok(&json(&states("eng"))));
    app.click("filter-menu-trigger");
    app.click("filter-priority");
    app.click("filter-priority-1");
    app.press(Key::Escape);
    app.press(Key::Escape);
    app.click("save-view");
    app.press(Key::Text(" ".into()));
    app.click("view-save");
    assert!(app.0.find("view-error").is_some() && app.0.state.client.sent.is_empty(), "a name first");
    app.click("view-name");
    app.press(Key::Text("Hot".into()));
    app.click("view-shared");
    app.click("view-save");
    let filter = only(bento_api::Property::Priority, bento_api::Operator::Is, Some("high"));
    let hot = saved_view("v1", "Hot", true, filter.clone());
    let sent = app.answer(&format!("POST {VIEWS}?format=2"), Ok(&json(&hot)));
    let sent: bento_api::NewSavedView = serde_json::from_str(&sent).unwrap();
    assert_eq!((sent.name.as_str(), sent.shared, &sent.team, &sent.filter), ("Hot", true, &"eng".into(), &filter));
    let view = Route::View { workspace: "team-a".into(), id: "v1".into() };
    assert_eq!(app.route(), &view);
    assert!(app.0.find("view-v1").is_some(), "in the sidebar, under its team");
    app.answer(TEAM_ISSUES, Ok(&two_issues()));
    assert!(app.0.find("issue-2").is_some() && app.0.find("issue-1").is_none());
    assert!(app.0.find("save-view-changes").is_none(), "as it was saved");
}

#[test]
fn a_view_opens_from_its_link_and_its_owner_changes_renames_and_deletes_it() {
    let view = Route::View { workspace: "team-a".into(), id: "v1".into() };
    let mut app = App::open(view.clone());
    app.0.update(|s, tx| s.sign_in(account(false), tx));
    app.frame();
    app.answer("GET /api/v1/workspaces/a/teams", Ok(&json(&vec![team("eng", false, true)])));
    app.answer("GET /api/v1/workspaces/a/notifications", Ok("[]"));
    app.answer("GET /api/v1/workspaces/a/labels", Ok(&json(&labels())));
    let filter = bento_api::ViewFilter {
        group: bento_api::IssueGrouping::None,
        ..only(bento_api::Property::Priority, bento_api::Operator::Is, Some("low"))
    };
    app.answer(&format!("GET {VIEWS}?format=2"), Ok(&json(&vec![saved_view("v1", "Calm", false, filter)])));
    app.answer(TEAM_ISSUES, Ok(&two_issues()));
    app.answer(PEOPLE, Ok("[]"));
    app.answer(STATES, Ok(&json(&states("eng"))));
    assert_eq!(app.route(), &view);
    assert!(app.0.find("issue-1").is_some() && app.0.find("issue-2").is_none());
    assert!(app.0.find("group-state-1-Todo").is_none(), "its grouping too");
    assert!(app.0.find("view-whose").is_some());

    // A filter changed is saved in it.
    app.click("clear-filters");
    app.click("save-view-changes");
    let calm = saved_view(
        "v1",
        "Calm",
        false,
        bento_api::ViewFilter { group: bento_api::IssueGrouping::None, ..Default::default() },
    );
    let sent = app.answer(&format!("PATCH {VIEWS}/v1?format=2"), Ok(&json(&calm)));
    assert_eq!(sent, r#"{"filter":{"tab":"all","hide_closed":false,"group":"none","order":"priority","board":false}}"#);
    assert!(app.0.find("save-view-changes").is_none());

    app.click("view-more-button");
    app.click("view-rename");
    assert_eq!(app.0.state.views.form.as_ref().map(|form| form.name_text()), Some("Calm"));
    app.press(Key::Text("er".into()));
    app.press(Key::Enter);
    let calmer = saved_view("v1", "Calmer", false, calm.filter.clone());
    let sent = app.answer(&format!("PATCH {VIEWS}/v1?format=2"), Ok(&json(&calmer)));
    assert_eq!(sent, r#"{"name":"Calmer","shared":false}"#);
    assert!(app.0.state.views.form.is_none() && app.0.find("view-v1").is_some());

    app.click("view-more-button");
    app.click("view-delete");
    app.click("view-confirm-delete");
    app.answer(&format!("DELETE {VIEWS}/v1?format=2"), Ok("[]"));
    assert_eq!(app.route(), &team_issues("team-a", "ENG"));
    assert!(app.0.find("view-v1").is_none());
}

/// The ids of the issues listed.
fn listed(app: &App) -> Vec<String> {
    app.0.state.issues.order().map(str::to_owned).collect()
}

#[test]
fn groups_of_conditions_are_made_joined_and_removed_from_the_list() {
    use bento_api::{Join, Operator};
    let of = |id: &str, project: Option<&str>, assignee: Option<&str>, due: Option<&str>| Issue {
        project: project.map(Into::into),
        assignee: assignee.map(Into::into),
        due_date: due.map(Into::into),
        ..issue(id, "eng-todo", if id == "1" { Priority::Urgent } else { Priority::None })
    };
    let issues = vec![
        of("5", Some("web"), Some("m2"), Some("2026-12-30")),
        of("4", Some("web"), Some("m1"), Some("2026-12-30")),
        of("3", Some("web"), None, Some("2026-12-31")),
        of("2", Some("web"), None, None),
        of("1", None, None, None),
    ];
    let mut app = App::signed_in(team_issues("team-a", "ENG"), account(false));
    app.answer(TEAM_ISSUES, Ok(&page(issues, None)));
    app.answer(PEOPLE, Ok("[]"));
    app.answer(STATES, Ok(&json(&states("eng"))));
    // Of a project, not assigned to someone, due before a date.
    app.click("filter-menu-trigger");
    let projects = "GET /api/v1/workspaces/a/projects";
    let web = project("web", "Web");
    app.answer_any(projects, &json(&vec![web]));
    app.click("filter-project");
    app.click("filter-project-web");
    app.press(Key::Escape);
    app.click("filter-assignee");
    app.click("filter-assignee-m2");
    app.press(Key::Escape);
    app.press(Key::Escape);
    assert_eq!(listed(&app), ["5"]);
    app.click("filter-op-0-1");
    assert_eq!(listed(&app), ["4", "3", "2"], "not them, nobody included");
    app.click("filter-menu-trigger");
    app.click("filter-due-date");
    app.click("filter-due-date-before");
    assert!(app.focused().contains("filter-day"), "{}", app.focused());
    app.press(Key::Text("2026-02-30".into()));
    app.press(Key::Enter);
    assert!(app.0.find("filter-day-error").is_some(), "no such day");
    app.type_in("filter-day", "2026-12-31");
    app.press(Key::Enter);
    assert_eq!(listed(&app), ["4"]);
    // The day is changed from its chip, and how it compares.
    app.click("filter-op-0-2");
    app.click("filter-day-op-1");
    app.click("filter-day-save");
    assert!(listed(&app).is_empty(), "none after the last day");
    app.click("filter-op-0-2");
    app.click("filter-day-op-0");
    app.click("filter-day-save");

    // Or urgent: a second group.
    app.click("filter-add-group");
    app.click("filter-priority");
    app.click("filter-priority-0");
    app.press(Key::Escape);
    app.press(Key::Escape);
    assert_eq!(listed(&app), ["1", "4"]);
    assert!(app.0.find("filter-group-0").is_some() && app.0.find("filter-group-1").is_some());
    app.click("join-groups-1");
    assert!(listed(&app).is_empty(), "both at once");
    app.click("join-groups-1");
    // A condition more in the first group, joined by or.
    app.click("filter-group-add-0");
    app.click("filter-state");
    app.click("filter-state-1-Todo");
    app.press(Key::Escape);
    app.press(Key::Escape);
    app.click("join-0-1");
    assert_eq!(listed(&app).len(), 5);
    let filter = app.0.state.issues.filter().conditions;
    let shape: Vec<_> = filter.groups.iter().map(|group| (group.join, group.conditions.len())).collect();
    assert_eq!((filter.join, shape), (Join::Or, vec![(Join::Or, 4), (Join::And, 1)]));
    assert_eq!(
        filter.all().map(|one| one.op).collect::<Vec<_>>()[..3],
        [Operator::Is, Operator::IsNot, Operator::Before]
    );

    // Each chip lets its condition go; the last of a group takes the group with it.
    app.click("unfilter-0-3");
    app.click("unfilter-0-1");
    app.click("unfilter-1-0");
    assert!(app.0.find("filter-group-0").is_none(), "one group needs no frame");
    app.click("unfilter-0-0");
    app.click("unfilter-0-0");
    assert!(app.0.find("filter-chips").is_none() && listed(&app).len() == 5);
}

#[test]
fn a_view_made_by_another_program_shows_every_condition() {
    use bento_api::{Condition, ConditionGroup, Conditions, Join, Operator, Property};
    let one = |property, op, values: &[Option<&str>]| Condition {
        property,
        op,
        values: values.iter().map(|value| value.map(Into::into)).collect(),
    };
    // What the menus do not make, or what is gone since, has its chip too: nothing filters unseen.
    let conditions = vec![
        one(Property::State, Operator::NoneOf, &[Some("gone"), Some("eng-done")]),
        one(Property::Label, Operator::Is, &[Some("gone")]),
        one(Property::Milestone, Operator::IsNot, &[Some("gone")]),
        one(Property::Creator, Operator::AnyOf, &[Some("m1"), Some("gone"), None]),
        one(Property::Estimate, Operator::NoneOf, &[Some("3"), None, Some("5")]),
        one(Property::DueDate, Operator::Empty, &[]),
        one(Property::Completed, Operator::IsNot, &[None]),
        one(Property::Updated, Operator::NoneOf, &[Some("2026-12-31"), Some("2027-01-01")]),
        one(Property::Ci, Operator::Is, &[Some("failure")]),
        one(Property::RecurringTask, Operator::Is, &[Some("gone")]),
    ];
    let conditions = Conditions { join: Join::And, groups: vec![ConditionGroup { join: Join::Or, conditions }] };
    let filter = bento_api::ViewFilter { conditions: conditions.clone(), ..Default::default() };
    let mut app = App::signed_in(team_issues("team-a", "ENG"), account(false));
    app.answer(TEAM_ISSUES, Ok(&two_issues()));
    app.answer(PEOPLE, Ok("[]"));
    app.answer(STATES, Ok(&json(&states("eng"))));
    app.0.update(|s, _| s.views.list = Some(vec![saved_view("v1", "Api", false, filter)]));
    app.0.update(|s, tx| s.go(Route::View { workspace: "team-a".into(), id: "v1".into() }, tx));
    app.frame();
    for at in 0..conditions.all().count() {
        assert!(app.0.find(&format!("unfilter-0-{at}")).is_some(), "the condition {at}");
    }
    assert!(app.0.find("save-view-changes").is_none(), "as it was saved");
    app.click("filter-op-0-5");
    assert_eq!(app.0.state.issues.conditions.all().nth(5).unwrap().op, Operator::NotEmpty);
}

#[test]
fn an_app_too_old_for_the_views_says_what_the_server_answers() {
    let mut app = App::open(team_issues("team-a", "ENG"));
    app.0.update(|s, tx| s.sign_in(account(false), tx));
    app.frame();
    app.answer("GET /api/v1/workspaces/a/teams", Ok(&json(&vec![team("eng", false, true)])));
    app.answer("GET /api/v1/workspaces/a/notifications", Ok("[]"));
    app.answer("GET /api/v1/workspaces/a/labels", Ok(&json(&labels())));
    app.answer(&format!("GET {VIEWS}?format=2"), Err(426));
    assert_eq!(app.0.state.issues.error.as_deref(), Some("refused with 426"));
    assert!(app.0.find("retry").is_some());
}

#[test]
fn a_view_keeps_how_its_issues_are_shown_and_leaves_the_other_lists_alone() {
    use crate::issues::GroupBy;
    let mut app = App::signed_in(team_issues("team-a", "ENG"), account(false));
    app.answer(TEAM_ISSUES, Ok(&two_issues()));
    app.answer(PEOPLE, Ok("[]"));
    app.answer(STATES, Ok(&json(&states("eng"))));
    let filter = bento_api::ViewFilter {
        group: bento_api::IssueGrouping::Cycle,
        sub_group: Some(bento_api::IssueGrouping::Label),
        reverse: true,
        empty_groups: true,
        ..Default::default()
    };
    app.0.update(|s, _| s.views.list = Some(vec![saved_view("v1", "Shown", false, filter.clone())]));
    app.0.update(|s, tx| s.go(Route::View { workspace: "team-a".into(), id: "v1".into() }, tx));
    app.frame();
    let list = &app.0.state.issues;
    assert_eq!(
        (list.group, list.sub, list.reverse, list.empty_groups),
        (GroupBy::Cycle, Some(GroupBy::Label), true, true)
    );
    assert_eq!(list.filter(), filter);
    assert!(app.0.find("save-view-changes").is_none(), "as it was saved");
    let cycles = "/api/v1/workspaces/a/teams/eng/cycles";
    assert!(app.0.state.client.sent.iter().any(|(r, _)| r.path == cycles), "for the names of its groups");

    app.0.update(|s, _| s.issues.toggle_reverse());
    app.frame();
    assert!(app.0.find("save-view-changes").is_some(), "a change of order is one to save");
    app.0.update(|s, tx| s.go(team_issues("team-a", "ENG"), tx));
    app.frame();
    let list = &app.0.state.issues;
    assert_eq!((list.sub, list.reverse, list.empty_groups), (None, false, false), "as this device shows lists");

    // Grouped by project, from the menu too, the projects are read for their names.
    let asks = |app: &App| app.0.state.client.sent.iter().any(|(r, _)| r.path == "/api/v1/workspaces/a/projects");
    assert!(!asks(&app));
    app.shortcut("V", true);
    app.click("grouping");
    app.click("group-by-project");
    assert!(asks(&app));

    // Each grouping comes back as it was saved.
    for (by, _) in GroupBy::all() {
        app.0.update(|s, _| s.issues.group_by(by));
        let saved = app.0.state.issues.filter();
        app.0.update(|s, _| s.issues.apply(&saved));
        assert_eq!(app.0.state.issues.group, by);
    }
}

#[test]
fn someone_elses_shared_view_is_only_read_and_an_unknown_one_is_not_found() {
    let mut app = App::signed_in(team_issues("team-a", "ENG"), account(false));
    app.answer(TEAM_ISSUES, Ok(&two_issues()));
    let theirs = bento_api::SavedView { owner: "m2".into(), ..saved_view("v2", "Theirs", false, Default::default()) };
    app.0.update(|s, _| s.views.list = Some(vec![theirs]));
    app.0.update(|s, tx| s.go(Route::View { workspace: "team-a".into(), id: "v2".into() }, tx));
    app.frame();
    assert!(app.0.find("view-whose").is_some() && app.0.find("view-more-button").is_none());
    app.0.update(|s, tx| s.go(Route::View { workspace: "team-a".into(), id: "gone".into() }, tx));
    app.frame();
    assert_eq!(app.route(), &Route::NotFound);
}

#[test]
fn the_issues_of_any_recurring_task_are_saved_as_the_maintenance_view() {
    let made = |id: &str, task: Option<&str>| Issue {
        recurring_task: task.map(Into::into),
        ..issue(id, "eng-todo", Priority::None)
    };
    let issues = page(vec![made("2", Some("deps")), made("1", None)], None);
    let tasks = "GET /api/v1/workspaces/a/teams/eng/recurring-tasks";
    let mut app = App::signed_in(team_issues("team-a", "ENG"), account(false));
    app.answer(TEAM_ISSUES, Ok(&issues));
    app.answer(PEOPLE, Ok("[]"));
    app.answer(STATES, Ok(&json(&states("eng"))));
    app.answer(tasks, Ok(&recurring_tasks(&[("deps", "Weekly deps")])));
    app.click("filter-menu-trigger");
    app.click("filter-tasks");
    app.click("filter-task-any");
    app.press(Key::Escape);
    app.press(Key::Escape);
    app.click("save-view");
    assert_eq!(app.0.state.views.form.as_ref().map(crate::views::ViewForm::name_text), Some("Maintenance"));
    app.click("view-save");
    let filter = only(bento_api::Property::RecurringTask, bento_api::Operator::NotEmpty, None);
    let maintenance = saved_view("v1", "Maintenance", true, filter.clone());
    let sent: bento_api::NewSavedView =
        serde_json::from_str(&app.answer(&format!("POST {VIEWS}?format=2"), Ok(&json(&maintenance)))).unwrap();
    assert_eq!((sent.shared, &sent.filter), (true, &filter), "shared with the team");

    // Opened again, it keeps them only.
    app.answer(TEAM_ISSUES, Ok(&issues));
    assert!(app.0.find("issue-2").is_some() && app.0.find("issue-1").is_none());
    assert!(app.0.find("save-view-changes").is_none(), "as it was saved");
}

#[test]
fn what_waits_in_triage_is_accepted_and_a_suggestion_is_applied() {
    let waiting = Issue { triage: true, sla_due_at: None, ..issue("1", "eng-todo", Priority::None) };
    let mut app = App::with_issue("ENG-1", &waiting);
    assert!(app.0.find("triage").is_some(), "the issue says it waits in triage");
    app.click("triage-decline");
    assert!(app.0.state.client.sent.is_empty(), "no canceled state in this team: nothing is sent");
    app.click("triage-accept");
    let accepted = Issue { triage: false, ..waiting.clone() };
    assert_eq!(app.answer(&format!("PATCH {ISSUE}"), Ok(&json(&accepted))), r#"{"triage":false}"#);
    assert!(app.0.find("triage").is_none());
    app.answer(&format!("GET {ISSUE}/activity?after=e1"), Ok("[]"));

    let ready = bento_api::Suggestion {
        issue: "1".into(),
        status: bento_api::SuggestionStatus::Ready,
        via: bento_api::AiMode::Llm,
        session: None,
        asked_by: Some("m1".into()),
        asked_at: "2026-12-24T10:00:00Z".into(),
        summary: Some("The login page fails on Safari.".into()),
        duplicates: vec!["9".into()],
        priority: Some(Priority::High),
        labels: vec!["bug".into()],
        assignee: Some("m2".into()),
        criteria: Vec::new(),
        error: None,
    };
    app.0.update(move |s, _| s.detail.assist.suggestion = Some(Some(ready)));
    app.frame();
    for key in ["ai-summary", "ai-properties", "ai-duplicate-0"] {
        assert!(app.0.find(key).is_some(), "{key}");
    }
    app.click("ai-mark-duplicate-0");
    let sent = app.answer(&format!("POST {ISSUE}/relations"), Ok(&json(&bento_api::IssueLinks::default())));
    assert_eq!(sent, r#"{"kind":"duplicates","issue":"9"}"#);
    app.click("ai-apply");
    let sent = app.answer(&format!("PATCH {ISSUE}"), Ok(&json(&accepted)));
    assert_eq!(sent, r#"{"priority":"high","assignee":"m2","labels":["bug"]}"#);
    app.0.state.client.sent.retain(|(r, _)| !(r.method == "DELETE" && r.path == format!("{ISSUE}/suggestion")));
    assert!(app.0.find("ai").is_none(), "applied, it is dismissed");
}

/// An issue of a team they are in, where a model writes.
fn with_model() -> App {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    model_on(&mut app);
    app
}

fn model_on(app: &mut App) {
    let ai = bento_api::WorkspaceAi { mode: bento_api::AiMode::Llm, ..bento_api::WorkspaceAi::default() };
    app.0.update(|s, _| s.load_ai(Some("eng")));
    app.answer("GET /api/v1/workspaces/a/teams/eng/flow", Ok(&json(&bento_api::TeamFlow::default())));
    app.answer("GET /api/v1/workspaces/a/ai", Ok(&json(&ai)));
    app.0.state.client.sent.clear();
}

const DRAFTS: &str = "POST /api/v1/workspaces/a/ai/drafts";

#[test]
fn a_comment_is_said_better_only_once_the_draft_is_taken() {
    let mut app = with_model();
    assert!(app.0.find("draft-comment-new").is_none(), "nothing written");
    app.0.update(|s, _| {
        *crate::comments::draft_mut(s, &crate::comments::Draft::New).unwrap() = rune::TextEdit::new("it brok");
    });
    app.frame();
    app.click("draft-comment-new");
    let draft = bento_api::Draft { text: "It broke.".into(), ..bento_api::Draft::default() };
    assert!(app.focused().contains("draft-dismiss"), "{}", app.focused());
    let sent: bento_api::NewDraft = serde_json::from_str(&app.answer(DRAFTS, Ok(&json(&draft)))).unwrap();
    assert!(app.focused().contains("draft-dismiss"), "kept when the answer comes: {}", app.focused());
    assert_eq!((sent.kind, sent.text.as_str()), (bento_api::DraftKind::Text, "it brok"));
    assert_eq!(sent.team.as_deref(), Some("eng"));
    let typed = |app: &App| app.0.state.detail.thread.draft(&crate::comments::Draft::New).unwrap().text.clone();
    assert_eq!(typed(&app), "it brok", "still theirs");
    app.click("draft-take");
    assert_eq!(typed(&app), "It broke.");
    assert!(app.0.find("draft").is_none() && app.0.state.client.sent.is_empty(), "taken, and nothing sent");

    // Refused, it says why and changes nothing.
    app.click("draft-comment-new");
    app.answer(DRAFTS, Err(422));
    assert!(app.0.find("draft-take").is_none());
    app.click("draft-dismiss");
    assert!(app.0.find("draft").is_none());
}

#[test]
fn an_issue_is_split_in_the_sub_issues_they_keep() {
    let mut app = with_model();
    app.click("draft-split");
    let part = |title: &str| bento_api::DraftIssue { title: title.into(), description: "Why.".into() };
    let draft = bento_api::Draft { issues: vec![part("One"), part("Two"), part("Three")], ..Default::default() };
    app.answer(DRAFTS, Ok(&json(&draft)));
    app.click("draft-issue-1");
    app.click("draft-take");
    let path = "POST /api/v1/workspaces/a/teams/eng/issues";
    let sent = app.answer(path, Ok(&json(&issue("11", "eng-todo", Priority::None))));
    let sent: bento_api::NewIssue = serde_json::from_str(&sent).unwrap();
    assert_eq!((sent.title.as_str(), sent.parent.as_deref()), ("One", Some("1")));
    let sent = app.answer(path, Err(500));
    assert!(sent.contains("Three"), "the one not ticked is left: {sent}");
    app.frame();
    assert!(app.0.find("draft-issue-1").is_some(), "what is left, and what failed");
    assert!(app.0.find("draft-take").is_none(), "nothing ticked");
}

#[test]
fn suggested_criteria_are_added_apart_from_the_rest() {
    let mut app = with_model();
    let own = bento_api::Criterion { id: "c1".into(), text: "It saves.".into(), author: None };
    let suggestion = bento_api::Suggestion {
        issue: "1".into(),
        status: bento_api::SuggestionStatus::Ready,
        via: bento_api::AiMode::Llm,
        session: None,
        asked_by: None,
        asked_at: "2026-12-24T10:00:00Z".into(),
        summary: None,
        duplicates: vec![],
        priority: None,
        labels: vec![],
        assignee: None,
        criteria: vec!["It saves.".into(), "It says so.".into()],
        error: None,
    };
    let known = vec![own.clone()];
    app.0.update(move |s, _| {
        s.detail.criteria.list = Some(known);
        s.detail.assist.suggestion = Some(Some(suggestion));
    });
    app.frame();
    assert!(app.0.find("ai-apply").is_none(), "nothing else to take");
    app.click("ai-add-criteria");
    let added = bento_api::Criterion { id: "c2".into(), text: "It says so.".into(), ..own.clone() };
    let sent = app.answer(&format!("PUT {ISSUE}/criteria"), Ok(&json(&vec![own, added])));
    assert_eq!(sent, r#"[{"id":"c1","text":"It saves."},{"text":"It says so."}]"#);
    assert!(app.0.find("ai-ask").is_some(), "all taken, it is dismissed");
}

fn initiative(id: &str, name: &str, projects: Vec<String>) -> bento_api::Initiative {
    bento_api::Initiative {
        id: id.into(),
        name: name.into(),
        status: bento_api::InitiativeStatus::Active,
        owner: None,
        target_date: Some("2027-06-30".into()),
        creator: Some("m1".into()),
        projects,
        progress: bento_api::Progress { issues: 4, started: 1, completed: 2 },
        description: None,
        description_version: None,
        created_at: "2026-12-25T10:00:00Z".into(),
        updated_at: "2026-12-25T10:00:00Z".into(),
    }
}

fn doc(id: &str, title: &str, initiative: Option<&str>) -> bento_api::Doc {
    bento_api::Doc {
        id: id.into(),
        title: title.into(),
        project: None,
        initiative: initiative.map(Into::into),
        creator: Some("m1".into()),
        content: None,
        content_version: None,
        created_at: "2026-12-25T10:00:00Z".into(),
        updated_at: "2026-12-25T10:00:00Z".into(),
    }
}

#[test]
fn an_initiative_shows_its_projects_and_docs_and_a_new_doc_opens_at_once() {
    const WS: &str = "/api/v1/workspaces/a";
    let mut app = App::signed_in(Route::Initiatives, account(false));
    let goal = initiative("i1", "Launch v1", vec!["p1".into()]);
    app.answer_any(&format!("GET {WS}/projects"), &json(&vec![project("p1", "Launch")]));
    app.0.state.client.sent.clear();
    let (list, docs) = (vec![goal.clone()], vec![doc("d1", "Plan", Some("i1")), doc("d2", "Guide", None)]);
    app.0.update(move |s, _| (s.initiatives.list, s.initiatives.docs) = (Some(list), Some(docs)));
    app.frame();
    assert!(app.0.find("initiative-i1").is_some());

    app.click("initiative-i1");
    assert_eq!(app.route(), &Route::Initiative { workspace: "team-a".into(), id: "i1".into() });
    let full = bento_api::Initiative { description: Some("Ship it".into()), description_version: Some(1), ..goal };
    app.answer_any(&format!("GET {WS}/initiatives/i1"), &json(&full));
    app.0.state.client.sent.clear();
    app.frame();
    for key in ["initiative-progress", "initiative-project-p1", "doc-d1"] {
        assert!(app.0.find(key).is_some(), "{key}");
    }
    assert!(app.0.find("doc-d2").is_none(), "a doc of no initiative is not listed here");

    app.click("initiative-owner-button");
    app.press(Key::Escape);
    app.click("initiative-status-button");
    app.click("initiative-status-completed");
    let done = bento_api::Initiative { status: bento_api::InitiativeStatus::Completed, ..full.clone() };
    assert_eq!(app.answer(&format!("PATCH {WS}/initiatives/i1"), Ok(&json(&done))), r#"{"status":"completed"}"#);

    app.click("docs-of-new");
    let made = doc("d3", "Untitled", Some("i1"));
    let sent: bento_api::NewDoc =
        serde_json::from_str(&app.answer(&format!("POST {WS}/docs"), Ok(&json(&made)))).unwrap();
    assert_eq!((sent.title.as_str(), sent.initiative.as_deref()), ("Untitled", Some("i1")));
    assert_eq!(app.route(), &Route::Doc { workspace: "team-a".into(), id: "d3".into() });
    let written = bento_api::Doc { content: Some(String::new()), content_version: Some(0), ..made };
    app.answer_any(&format!("GET {WS}/docs/d3"), &json(&written));
    app.0.state.client.sent.clear();
    app.frame();
    assert!(app.0.find("doc-title").is_some() && app.0.find("doc-parent").is_some());

    app.click("doc-parent-button");
    app.press(Key::Escape);
    app.click("doc-delete");
    app.click("doc-delete-sure");
    app.answer(&format!("DELETE {WS}/docs/d3"), Ok(""));
    assert_eq!(app.route(), &Route::Docs);
}

#[test]
fn on_a_phone_the_sidebar_opens_over_the_page_and_closes_on_the_way() {
    let mut app = App::phone(Route::Projects, account(false));
    app.answer("GET /api/v1/workspaces/a/projects", Ok(&json(&vec![project("p1", "Launch")])));
    app.answer(PEOPLE, Ok(&people()));
    assert!(app.0.find("project-p1").is_some() && app.0.find("projects-tabs").is_some());
    assert!(app.0.find("nav-docs").is_none(), "the sidebar waits behind its button");
    app.click("drawer-open");
    assert!(app.0.find("drawer").is_some());
    app.click("nav-docs");
    assert_eq!(app.route(), &Route::Docs);
    assert!(app.0.find("drawer").is_none(), "going somewhere closes it");
    app.click("drawer-open");
    app.click("drawer-scrim");
    assert!(app.0.find("drawer").is_none(), "and so does a tap beside it");
}

#[test]
fn a_dialog_opened_from_the_sidebar_of_a_phone_takes_its_place() {
    let open = |size: (f32, f32)| App::signed_in_at(App::open_at(Route::Docs, size), account(false), &[]);
    for (entry, field) in [("compose", "compose-title"), ("search", "palette-query")] {
        let mut app = open((390.0, 844.0));
        app.click("drawer-open");
        app.click(entry);
        assert!(app.0.find(field).is_some());
        assert!(app.0.find("drawer").is_none(), "{entry} closes the sidebar");
        assert!(app.focused().contains(field), "{}", app.focused());
        app.press(Key::Escape);
        assert!(app.0.find(field).is_none() && app.0.find("drawer").is_none());
        app.click("drawer-open");
        assert!(app.0.find("drawer").is_some(), "the page answers again");

        let mut app = open((1280.0, 800.0));
        app.click(entry);
        assert!(app.0.find(field).is_some() && app.0.find("nav-docs").is_some(), "on a desktop it stays");
    }
    let mut app = open((390.0, 844.0));
    app.click("drawer-open");
    app.0.update(|s, tx| {
        crate::shell::on_key(s, &KeyEvent { key: Key::Text("?".into()), mods: Mods::default() }, tx);
    });
    app.frame();
    assert!(app.0.find("shortcuts-close").is_some() && app.0.find("drawer").is_none(), "nor over the shortcuts");
}

#[test]
fn what_the_device_saved_says_so() {
    let mut app = App::signed_in(Route::Projects, account(false));
    assert!(app.0.find("offline").is_none());
    app.0.update(|s, _| s.client.offline.store(true, std::sync::atomic::Ordering::Relaxed));
    app.frame();
    assert!(app.0.find("offline").is_some(), "the sidebar tells the server is out of reach");
    app.0.update(|s, tx| s.sign_out(tx));
    app.frame();
    assert!(!app.0.state.client.offline(), "signing out forgets it, with what was saved");
}

fn forge_link(url: &str, kind: bento_api::LinkKind, ci: bento_api::CiStatus) -> bento_api::ExternalLink {
    bento_api::ExternalLink {
        issue: "1".into(),
        session: None,
        kind,
        provider: bento_api::LinkProvider::Forgejo,
        url: url.into(),
        title: Some(format!("Title of {url}")),
        state: Some(bento_api::LinkState::Open),
        head: None,
        ci_status: ci,
        ci_url: None,
        attachment: None,
        attachment_at: None,
        mergeable: false,
        merge: None,
        updated_at: "2026-12-25T10:00:00Z".into(),
    }
}

#[test]
fn the_code_of_an_issue_shows_only_when_a_forge_wrote_some() {
    use bento_api::{CiStatus, LinkKind};
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    assert!(app.0.find("code").is_none(), "without an integration, no Code section");
    let page = bento_api::ExternalLink {
        state: None,
        ..forge_link("https://pages.example/p", LinkKind::Page, CiStatus::None)
    };
    app.0.update(move |s, _| s.detail.code.list = vec![page]);
    app.frame();
    assert!(app.0.find("code").is_none(), "a page is not code");
    app.changes(9, vec![Change::Links { issue: "1".into() }]);
    app.answer(
        &format!("GET {ISSUE}/external_links"),
        Ok(&json(&vec![forge_link("https://git.example/o/r/pulls/3", LinkKind::MergeRequest, CiStatus::Failure)])),
    );
    assert!(app.0.find("code-0").is_some(), "a change of its links reads them again");
}

#[test]
fn a_merge_request_shows_its_diff_file_by_file_and_hides_it_from_the_attachments() {
    use bento_api::{CiStatus, LinkKind};
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    let diff = "diff --git a/src/tax.rs b/src/tax.rs\n--- a/src/tax.rs\n+++ b/src/tax.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n+more\n same\n\
                diff --git a/logo.png b/logo.png\nBinary files a/logo.png and b/logo.png differ\n";
    let held = bento_api::ExternalLink {
        attachment: Some("f1".into()),
        ..forge_link("https://git.example/o/r/pulls/3", LinkKind::MergeRequest, CiStatus::Success)
    };
    let file: bento_api::Attachment = serde_json::from_value(serde_json::json!({
        "id": "f1", "issue": "1", "comment": null, "file_name": "diff-0123456789abcdef.diff", "content_type": "text/x-diff",
        "size": 120, "uploaded_by": "u1", "created_at": "2026-12-25T10:00:00Z"
    }))
    .unwrap();
    app.0.update(move |s, _| {
        s.detail.code.list = vec![held];
        s.detail.attachments.list = vec![file];
    });
    app.frame();
    assert!(app.0.find("attachment-f1").is_none(), "the diff is under its merge request, not an attachment");
    app.click("code-0-changes");
    app.answer("GET /api/v1/workspaces/a/attachments/f1", Ok(diff));
    let changes = app.0.state.detail.code.changes.as_ref().unwrap();
    let diff = changes.diff.as_ref().unwrap();
    assert_eq!(diff.files.len(), 2);
    assert_eq!((diff.files[0].path.as_str(), diff.files[0].added, diff.files[0].removed), ("src/tax.rs", 2, 1));
    assert!(diff.files[1].binary && diff.files[1].hunks.is_empty());
    assert!(app.0.find("code-0-file-0").is_some() && app.0.find("code-0-hunks-0").is_none(), "folded at first");
    app.click("code-0-file-0");
    assert!(app.0.find("code-0-hunks-0").is_some());
    app.click("code-0-file-1");
    assert!(!app.0.state.detail.code.changes.as_ref().unwrap().open.contains(&1), "a binary file only shows its name");
    app.click("code-0-changes");
    assert!(app.0.find("code-0-diff").is_none(), "folded away");
}

#[test]
fn linked_pages_show_with_their_capture_or_as_a_card_and_not_among_the_files() {
    use bento_api::{CiStatus, LinkKind, LinkProvider};
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    assert!(app.0.find("pages").is_none(), "no page, no section");
    let page = |url: &str, attachment: Option<&str>| bento_api::ExternalLink {
        state: None,
        provider: LinkProvider::Vitrine,
        attachment: attachment.map(Into::into),
        attachment_at: attachment.map(|_| "2026-12-25T10:00:00Z".into()),
        ..forge_link(url, LinkKind::Page, CiStatus::None)
    };
    let capture: bento_api::Attachment = serde_json::from_value(serde_json::json!({
        "id": "f1", "issue": "1", "comment": null, "file_name": "capture.webp", "content_type": "image/webp",
        "size": 120, "uploaded_by": "u1", "created_at": "2026-12-25T10:00:00Z"
    }))
    .unwrap();
    app.0.update(move |s, _| s.detail.attachments.list = vec![capture]);
    app.changes(9, vec![Change::Links { issue: "1".into() }]);
    let pages = vec![page("https://pages.example/p/1", Some("f1")), page("https://pages.example/p/2", None)];
    app.answer(&format!("GET {ISSUE}/external_links"), Ok(&json(&pages)));
    // The capture is read through the preview route: a reply that is no image leaves a card.
    app.answer("GET /api/v1/workspaces/a/attachments/f1/preview", Ok("not an image"));
    assert!(app.0.find("pages").is_some() && app.0.find("code").is_none(), "pages are not code");
    assert!(app.0.find("page-0").is_some() && app.0.find("page-1").is_some());
    app.click("page-1");
    let opened: Vec<String> = app.0.take_url_requests().iter().map(ToString::to_string).collect();
    assert_eq!(opened, ["https://pages.example/p/2"], "a press opens the page");
    assert!(app.0.find("attachment-f1").is_none(), "its capture is not listed among the files");
}

const MR: &str = "https://git.example/o/r/pulls/3";

fn diff_file(id: &str, sha: &str) -> bento_api::Attachment {
    serde_json::from_value(serde_json::json!({
        "id": id, "issue": "1", "comment": null, "file_name": format!("diff-{sha}.diff"), "content_type": "text/x-diff",
        "size": 120, "uploaded_by": "u1", "created_at": "2026-12-25T10:00:00Z"
    }))
    .unwrap()
}

fn reviewed(author: &str, sha: &str, diff: &str) -> bento_api::Review {
    bento_api::Review {
        id: format!("review-{sha}"),
        url: MR.into(),
        session: None,
        head: sha.into(),
        diff: Some(diff.into()),
        author: Some(author.into()),
        rule: None,
        verdict: bento_api::Verdict::ChangesRequested,
        text: "Not yet".into(),
        notes: vec![],
        created_at: "2026-12-25T10:00:00Z".into(),
        outdated: true,
        replaced: false,
        via: None,
    }
}

fn pushed(sha: &str, attachment: Option<&str>) -> bento_api::ExternalLink {
    bento_api::ExternalLink {
        head: Some(sha.into()),
        attachment: attachment.map(Into::into),
        ..forge_link(MR, bento_api::LinkKind::MergeRequest, bento_api::CiStatus::Success)
    }
}

impl App {
    /// Opens the page of the review, up to the diffs it asks for.
    fn reviewing(
        link: bento_api::ExternalLink,
        files: &[bento_api::Attachment],
        reviews: &[bento_api::Review],
    ) -> Self {
        let route = Route::Review { workspace: "team-a".into(), identifier: "ENG-1".into(), url: MR.into() };
        let mut app = Self::signed_in(route, account(false));
        app.answer_any("GET /api/v1/workspaces/a/issues/ENG-1", &json(&issue("1", "eng-todo", Priority::None)));
        app.answer_any(&format!("GET {ISSUE}/attachments"), &json(&files));
        app.answer_any(&format!("GET {ISSUE}/external_links"), &json(&vec![link]));
        app.answer_any(&format!("GET {ISSUE}/reviews"), &json(&reviews));
        app
    }

    fn diff(&mut self, id: &str, text: &str) {
        self.answer_any(&format!("GET /api/v1/workspaces/a/attachments/{id}"), text);
    }
}

const ONE: &str = "diff --git a/src/a.rs b/src/a.rs\n@@ -1,2 +1,3 @@\n x\n+first\n y\n\
                   diff --git a/src/b.rs b/src/b.rs\n@@ -7 +7 @@\n-old\n+new\n";
const TWO: &str = "diff --git a/src/a.rs b/src/a.rs\n@@ -1,2 +1,4 @@\n x\n+zero\n+first\n y\n\
                   diff --git a/src/b.rs b/src/b.rs\n@@ -7 +7 @@\n-old\n+new\n";

#[test]
fn the_code_of_a_merge_request_is_colored() {
    let mut app = App::reviewing(pushed("aaaaaaa1", Some("f1")), &[diff_file("f1", "aaaaaaa1")], &[]);
    let diff = "diff --git a/a.rs b/a.rs\n@@ -1,2 +1,4 @@\n /* long\n+still */ fn x() {}\n-gone */\n y\n\
                diff --git a/LICENSE b/LICENSE\n@@ -1 +1 @@\n+fn\n";
    app.diff("f1", diff);
    let colored = app.0.state.review_colored(&crate::theme::Theme::new(true));
    // The comment goes on from one line to the next, each with its own part of it.
    assert_eq!(colored[2], [(0, 7)]);
    assert_eq!(colored[3][..2], [(0, 9), (9, 12)], "{colored:?}");
    assert_eq!(colored[4], [(0, 7)], "before the change, the comment ended here");
    assert_eq!(colored[8], [], "not a language");
}

#[test]
fn a_merge_request_is_read_noted_and_sent_back_with_the_keyboard() {
    use bento_api::{AttentionKind, AttentionPage};
    let mut app = App::reviewing(pushed("aaaaaaa1", Some("f1")), &[diff_file("f1", "aaaaaaa1")], &[]);
    app.0.find("review-approve").expect("the decision is in sight from the start");
    assert!(app.focused().ends_with("/issue-page"), "{}", app.focused());
    app.shortcut("j", false);
    app.click("review-approve");
    assert!(!app.0.state.client.sent.iter().any(|(r, _)| r.method == "POST"), "nothing to approve before it is read");
    app.diff("f1", ONE);

    // The file, its hunk, its three lines.
    for _ in 0..3 {
        app.shortcut("j", false);
    }
    assert!(app.focused().ends_with("/review-diff"), "{}", app.focused());
    app.shortcut("c", false);
    assert!(app.focused().ends_with("/review-note"), "{}", app.focused());
    app.press(Key::Text("Why first?".into()));
    app.click("review-note-keep");
    assert!(app.0.find("review-note-0").is_some(), "under its line");
    // Without a keyboard, and a note begun on another line stays.
    app.click("review-line-0-3");
    app.click("review-write-note");
    app.press(Key::Text("For later".into()));
    app.click("review-line-0-2");
    app.shortcut("c", false);
    assert_eq!(app.0.state.review_notes(), ["Why first?", "For later"]);
    app.click("review-note-cancel");
    app.click("review-line-0-3");
    app.click("review-write-note");
    app.0.key(KeyEvent { key: Key::Text("a".into()), mods: Mods { cmd: true, ..Mods::default() } });
    app.press(Key::Backspace);
    app.click("review-note-keep");
    assert_eq!(app.0.state.review_notes(), ["Why first?"], "an empty note goes away");
    assert!(app.focused().ends_with("/review-diff"));
    // Of a line that was there before the change.
    app.shortcut("J", true);
    app.shortcut("j", false);
    app.shortcut("j", false);
    app.shortcut("c", false);
    app.press(Key::Text("Keep it".into()));
    app.0.key(KeyEvent { key: Key::Enter, mods: Mods { cmd: true, ..Mods::default() } });
    app.frame();

    app.click("review-ask");
    let sent = app.answer_sent(&format!("POST {ISSUE}/reviews"));
    let sent: bento_api::NewReview = serde_json::from_str(&sent).unwrap();
    assert_eq!((sent.url.as_str(), sent.head.as_str()), (MR, "aaaaaaa1"));
    let notes: Vec<_> = sent.notes.iter().map(|n| (n.path.as_str(), n.line, n.side, n.text.as_str())).collect();
    use bento_api::Side::{New, Old};
    assert_eq!(notes, [("src/a.rs", 2, New, "Why first?"), ("src/b.rs", 7, Old, "Keep it")]);
    assert_eq!(app.route(), &Route::Attention, "nothing else waits");

    // The next of the queue comes by itself.
    let next = bento_api::AttentionItem {
        id: "q".into(),
        kind: AttentionKind::Failed,
        since: "2026-12-25T10:00:00Z".into(),
        issue: NotificationIssue {
            identifier: "ENG-2".into(),
            ..told("x", NotificationKind::Assigned, false).issue.unwrap()
        },
        session: None,
        agent: None,
        question: None,
        choices: vec![],
        summary: None,
        review: None,
        criteria: 0,
        proved: 0,
        cost_micros: 0,
    };
    app.0.update(move |s, tx| {
        s.attention.page = Some(AttentionPage { items: vec![next], count: 1, next: None });
        s.next_attention(MR, tx);
    });
    app.frame();
    assert_eq!(app.route(), &Route::Issue { workspace: "team-a".into(), identifier: "ENG-2".into() });
}

#[test]
fn a_second_round_opens_on_what_changed_since_the_first() {
    let files = [diff_file("f1", "aaaaaaa1"), diff_file("f2", "bbbbbbb2")];
    let me = account(false).workspaces[0].member.clone();
    let mut app = App::reviewing(pushed("bbbbbbb2", Some("f2")), &files, &[reviewed(&me, "aaaaaaa1", "f1")]);
    app.diff("f2", TWO);
    app.diff("f1", ONE);
    // Its file, the hunk, x, zero, first, y: the other file did not change.
    assert!(app.0.find("review-line-0-4").is_some() && app.0.find("review-file-1").is_none());
    app.click("review-since");
    assert!(app.0.find("review-file-1").is_some(), "all of it");

    // Someone else's review says nothing of what they read.
    let mut app = App::reviewing(pushed("bbbbbbb2", Some("f2")), &files, &[reviewed("someone", "aaaaaaa1", "f1")]);
    app.diff("f2", TWO);
    assert!(app.0.find("review-since").is_none() && app.0.find("review-file-1").is_some());
}

#[test]
fn a_push_blocks_the_decision_until_the_new_diff_is_read() {
    let mut app = App::reviewing(pushed("aaaaaaa1", Some("f1")), &[diff_file("f1", "aaaaaaa1")], &[]);
    app.diff("f1", ONE);
    let note = |app: &mut App, down: usize, text: &str| {
        for _ in 0..down {
            app.shortcut("j", false);
        }
        app.shortcut("c", false);
        app.press(Key::Text(text.into()));
        app.click("review-note-keep");
    };
    note(&mut app, 3, "On first");
    note(&mut app, 5, "On new");
    let push = |app: &mut App, link: bento_api::ExternalLink| {
        app.changes(9, vec![Change::Links { issue: "1".into() }]);
        app.answer_any(&format!("GET {ISSUE}/external_links"), &json(&vec![link]));
    };
    let posts = |app: &App| app.0.state.client.sent.iter().filter(|(r, _)| r.method == "POST").count();

    // The link moved, and its diff did not come yet.
    push(&mut app, pushed("bbbbbbb2", Some("f1")));
    assert!(app.0.find("review-load").is_some());
    app.click("review-approve");
    assert_eq!(posts(&app), 0);
    app.click("review-load");
    app.diff("f1", ONE);
    assert!(app.0.find("review-load").is_none());
    app.click("review-approve");
    assert_eq!(posts(&app), 0, "what is shown is of the commit before");

    let gone = "diff --git a/src/a.rs b/src/a.rs\n@@ -1,2 +1,4 @@\n x\n+zero\n+first\n y\n";
    app.0.update(|s, _| s.detail.attachments.list.push(diff_file("f2", "bbbbbbb2")));
    push(&mut app, pushed("bbbbbbb2", Some("f2")));
    app.click("review-load");
    app.diff("f2", gone);
    app.click("review-approve");
    let sent: bento_api::NewReview = serde_json::from_str(&app.answer_sent(&format!("POST {ISSUE}/reviews"))).unwrap();
    assert_eq!((sent.head.as_str(), sent.notes.len()), ("bbbbbbb2", 1));
    assert_eq!((sent.notes[0].line, sent.notes[0].text.as_str()), (3, "On first"), "it followed its line");
    assert_eq!(sent.text, "`src/b.rs`:\n\n> new\n\nOn new", "its line is gone, not what was said");
}

#[test]
fn a_diff_that_is_not_there_never_looks_complete_and_a_draft_is_kept() {
    let large = "bento: too large, only its files are listed\ndiff --git a/x b/x\n";
    let mut app = App::reviewing(pushed("aaaaaaa1", Some("f1")), &[diff_file("f1", "aaaaaaa1")], &[]);
    app.diff("f1", large);
    assert!(app.0.find("review-read").is_some() && app.0.find("review-file-0").is_some());
    app.type_in("review-text", "Half a thought");
    app.0.update(|s, tx| s.go(Route::Attention, tx));
    app.frame();
    assert!(app.0.state.review_drafts.contains_key(MR));
    let app = App::reviewing(pushed("aaaaaaa1", None), &[], &[]);
    assert!(app.0.find("review-read").is_some(), "no diff: the forge has it");
}

#[test]
fn a_diff_reads_file_by_file() {
    let diff = crate::code::parse(
        "diff --git a/old.rs b/new.rs\nsimilarity index 90%\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/x b/x\n",
    );
    assert_eq!(
        diff.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        ["new.rs", "x"],
        "a rename shows its new name"
    );
    assert_eq!(diff.files[0].hunks, "@@ -1 +1 @@\n-a\n+b\n");
    let large = crate::code::parse("bento: too large, only its files are listed\ndiff --git a/x b/x\n");
    assert!(large.too_large && large.files.len() == 1);
}

#[test]
fn ci_shows_in_the_list_and_its_menus_only_once_an_issue_has_some() {
    let plain = issue("1", "eng-todo", Priority::None);
    let app = App::with_issues(vec![plain.clone()]);
    assert!(app.0.find("ci-1").is_none());
    assert!(!app.0.state.issues.has_ci(), "no forge: no CI filter nor grouping");
    let failing = Issue { ci_status: bento_api::CiStatus::Failure, ..issue("2", "eng-todo", Priority::None) };
    let mut app = App::with_issues(vec![plain, failing]);
    assert!(app.0.find("ci-2").is_some() && app.0.find("ci-1").is_none(), "a dot on the issue whose MR has a CI");
    assert!(app.0.state.issues.has_ci());
    app.0.update(|s, _| s.issues.group_by(crate::issues::GroupBy::Ci));
    app.frame();
    let groups: Vec<String> =
        app.0.state.issues.choices(crate::issues::GroupBy::Ci).iter().map(|of| of.key()).collect();
    assert_eq!(groups, ["ci-0", "ci-5"], "failed first, those without last");
    let filter = app.0.state.issues.filter();
    assert_eq!(filter.group, bento_api::IssueGrouping::Ci);
}

#[test]
fn closing_a_dialog_gives_the_focus_back_to_where_it_was() {
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    app.click("compose");
    app.0.state.client.sent.clear();
    app.press(Key::Escape);
    assert!(app.focused().ends_with("/compose"), "the button that opened it: {}", app.focused());
    let back_to_the_list = |app: &mut App, open: &dyn Fn(&mut App)| {
        app.click("issue-list");
        open(app);
        assert!(!app.focused().ends_with("issue-list"), "the dialog takes the focus");
        app.press(Key::Escape);
        assert!(app.focused().ends_with("issue-list"), "{}", app.focused());
    };
    back_to_the_list(&mut app, &|app| app.shortcut("c", false));
    back_to_the_list(&mut app, &|app| app.shortcut("?", true));
    back_to_the_list(&mut app, &|app| app.shortcut("/", false));
    // From the palette, past it.
    back_to_the_list(&mut app, &|app| {
        app.shortcut("/", false);
        app.click("palette-compose");
        app.0.state.client.sent.clear();
    });
}

#[test]
fn a_login_error_is_told_on_its_field_which_takes_the_focus() {
    let mut app = login_at(false);
    app.0.update(|s, _| s.login.email = rune::TextEdit::new("ada@bento.local"));
    app.frame();
    app.click("submit");
    assert!(app.0.state.client.sent.iter().all(|(r, _)| r.path != "/api/v1/session"), "refused before it is sent");
    let words = Some("Enter your email address and your password.".to_owned());
    assert_eq!(app.field_state("password"), (true, words));
    assert!(!app.field_state("email").0, "the email is there");
    assert!(app.focused().ends_with("password"), "{}", app.focused());
}

#[test]
fn single_key_shortcuts_can_be_turned_off_but_not_the_palette() {
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    app.0.update(|s, tx| s.go(Route::Preferences, tx));
    app.frame();
    app.click("single-keys");
    assert!(!app.0.state.single_keys);
    app.0.update(|s, tx| s.go(Route::Issues, tx));
    app.frame();
    app.0.state.client.sent.clear();
    app.shortcut("c", false);
    assert!(!app.0.state.compose.open, "C is a letter again");
    app.shortcut("?", true);
    assert!(app.0.find("shortcuts").is_none());
    let cmd_k = KeyEvent { key: Key::Command('k'), mods: Mods { cmd: true, ..Mods::default() } };
    app.0.update(|s, tx| {
        crate::shell::on_key(s, &cmd_k, tx);
    });
    app.frame();
    assert!(app.0.find("palette").is_some());
}

#[test]
fn what_was_saved_or_refused_is_read_aloud_each_time() {
    let mut app = App::open(Route::Issues);
    app.frame();
    app.0.take_announcements();
    for _ in 0..2 {
        app.0.update(|s, _| s.fail("Not saved"));
        app.frame();
        assert_eq!(app.0.take_announcements(), vec![("Not saved".to_owned(), rune::LiveRegion::Assertive)]);
    }
    app.0.update(|s, _| s.done("Saved"));
    app.frame();
    assert_eq!(app.0.take_announcements(), vec![("Saved".to_owned(), rune::LiveRegion::Polite)]);
}

#[test]
fn the_activity_says_who_decided_and_through_what() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    app.changes(9, vec![Change::Links { issue: "1".into() }]);
    app.answer_any(&format!("GET {ISSUE}/external_links"), &json(&vec![pushed("aaaaaaa1", None)]));
    let through = bento_api::Review {
        verdict: bento_api::Verdict::Approved,
        via: Some("Claude Code".into()),
        ..reviewed("m1", "aaaaaaa1", "f1")
    };
    app.answer_any(&format!("GET {ISSUE}/reviews"), &json(&vec![through, reviewed("m1", "bbbbbbb2", "f2")]));
    let said = |app: &App, sha: &str| app.0.find(&format!("activity-review-{sha}")).is_some();
    assert!(said(&app, "aaaaaaa1") && said(&app, "bbbbbbb2"));
    let words: Vec<_> = crate::issue::decisions(&app.0.state).into_iter().map(|(_, _, words, _)| words).collect();
    assert_eq!(words, ["approved the code at aaaaaaa, through Claude Code", "asked for changes at bbbbbbb"]);
}

#[test]
fn an_approved_merge_request_is_merged_from_bento_and_the_forge_s_words_show() {
    use bento_api::{LinkMerge, MergeState};
    let link = |state: Option<(MergeState, Option<&str>)>| bento_api::ExternalLink {
        mergeable: true,
        merge: state.map(|(state, refusal)| LinkMerge {
            head: "aaaaaaa1".into(),
            by: Some("m1".into()),
            rule: None,
            diff_sha256: None,
            at: "2026-12-27T10:00:00Z".into(),
            message: String::new(),
            state,
            refusal: refusal.map(Into::into),
            via: Some("Claude Code".into()),
        }),
        ..pushed("aaaaaaa1", Some("f1"))
    };
    let mut app = App::reviewing(pushed("aaaaaaa1", Some("f1")), &[diff_file("f1", "aaaaaaa1")], &[]);
    app.diff("f1", ONE);
    assert!(app.0.find("review-approve-merge").is_none(), "nothing merges there");

    let mut app = App::reviewing(link(None), &[diff_file("f1", "aaaaaaa1")], &[]);
    app.diff("f1", ONE);
    assert!(app.0.find("review-merge").is_none(), "not approved");
    app.click("review-approve-merge");
    let review = bento_api::Review {
        id: "r1".into(),
        url: MR.into(),
        session: None,
        head: "aaaaaaa1".into(),
        diff: None,
        author: Some("m1".into()),
        rule: None,
        verdict: bento_api::Verdict::Approved,
        text: String::new(),
        notes: vec![],
        created_at: "2026-12-27T10:00:00Z".into(),
        outdated: false,
        replaced: false,
        via: None,
    };
    let done = bento_api::ReviewSubmitted { reviews: vec![review.clone()], session: None, not_sent_back: None };
    app.answer_any(&format!("POST {ISSUE}/reviews"), &json(&done));
    let asked = app.answer_sent(&format!("POST {ISSUE}/external_links/merge"));
    let asked: bento_api::AskMerge = serde_json::from_str(&asked).unwrap();
    assert_eq!((asked.url.as_str(), asked.head.as_str()), (MR, "aaaaaaa1"));

    // Asked for: no button. Refused: why, and another try. Called off, then approved again: only the button.
    for (state, refusal, button) in [
        (MergeState::Asked, None, false),
        (MergeState::Refused, Some("Not enough approvals"), true),
        (MergeState::Outdated, None, true),
    ] {
        let approved = std::slice::from_ref(&review);
        let mut app = App::reviewing(link(Some((state, refusal))), &[diff_file("f1", "aaaaaaa1")], approved);
        app.diff("f1", ONE);
        assert_eq!(app.0.find("review-merge").is_some(), button, "{state:?}");
        if button {
            app.click("review-merge");
            app.answer_sent(&format!("POST {ISSUE}/external_links/merge"));
        }
    }
}

#[test]
fn an_admin_sets_what_the_agents_of_a_team_may_spend() {
    let mut app = App::signed_in(Route::Team("ops".into()), account(false));
    app.frame();
    app.0.state.client.sent.clear();
    app.0.update(|s, _| s.load_budget());
    const BUDGET: &str = "/api/v1/workspaces/a/teams/ops/budget";
    let read = |month: Option<i64>| {
        serde_json::json!({
            "budget": { "session_micros": null, "month_micros": month, "running": 2, "priced_only": false },
            "spent_micros": 41_300_000, "running": 1
        })
        .to_string()
    };
    app.answer(&format!("GET {BUDGET}"), Ok(&read(Some(50_000_000))));
    assert!(app.0.find("budget-now").is_some() && app.0.find("budget-save").is_some());
    let plain = || Account { current_workspace: Some("b".into()), ..account(false) };
    let mut member = App::signed_in(Route::Team("ops".into()), plain());
    member.frame();
    assert!(member.0.find("budget-now").is_some() && member.0.find("budget-save").is_none(), "they only read it");
    // Under the fold of the test's window.
    app.0.update(|s, tx| {
        s.budget.typed("2,50");
        s.save_budget(tx);
    });
    let sent = app.answer(&format!("PUT {BUDGET}"), Ok(&read(Some(50_000_000))));
    assert_eq!(sent, r#"{"session_micros":2500000,"month_micros":50000000,"running":2,"priced_only":false}"#);
}

#[test]
fn an_admin_writes_a_rule_and_turns_it_on_once_it_agreed_with_people() {
    const PATH: &str = "/api/v1/workspaces/a/merge-rules";
    let mut plain = account(false);
    plain.workspaces = vec![workspace("a", Role::Member)];
    assert_eq!(*App::signed_in(Route::MergeRules, plain).route(), Route::Workspaces, "admins only");

    let mut app = App::signed_in(Route::MergeRules, account(false));
    let rules = |tried: Option<i64>, on: bool| {
        let rule = |tried| bento_api::MergeRule {
            id: "r1".into(),
            details: bento_api::MergeRuleDetails {
                name: "Docs".into(),
                agents: vec!["a1".into()],
                labels: vec!["l1".into()],
                paths: vec!["docs/**".into()],
                max_lines: 50,
                lock_files: false,
            },
            on,
            author: "m1".into(),
            tried,
            agreed: tried,
        };
        let ruling =
            bento_api::MergeRuling { stopped: false, forge: Some("a2".into()), person_paths: vec![".github".into()] };
        json(&bento_api::MergeRules { ruling, rules: tried.map(rule).into_iter().collect(), trials: 20 })
    };
    app.answer_any(&format!("GET {PATH}"), &rules(None, false));
    let agents = vec![agent("a1", "Fixer", true), agent("a2", "Forge", true)];
    app.answer_any("GET /api/v1/workspaces/a/agents", &json(&agents));
    app.answer_any("GET /api/v1/workspaces/a/members", &json(&vec![member("m1", "Alice", Role::Owner)]));
    app.0.update(|s, tx| s.write_test_rule(tx));
    let sent = app.answer(&format!("POST {PATH}"), Ok(&rules(Some(3), false)));
    assert_eq!(
        sent,
        r#"{"name":"Docs","agents":["a1"],"labels":["l1"],"paths":["docs/**"],"max_lines":50,"lock_files":false}"#
    );
    assert_eq!(app.0.state.rules.name_of("m1"), "Alice");
    assert!(app.0.find("rule-agent-a1").is_some() && app.0.find("rule-agent-a2").is_none(), "not the one of the forge");
    app.click("rule-on-r1");
    assert!(app.0.state.client.sent.iter().all(|(sent, _)| sent.method != "PATCH"), "compared to 3 reviews only");
    app.0.update(|s, _| s.open_merge_rules());
    app.answer_any(&format!("GET {PATH}"), &rules(Some(20), false));
    app.click("rule-on-r1");
    let on = app.answer_last(&format!("PATCH {PATH}/r1"), &rules(Some(20), true));
    assert_eq!(on, r#"{"on":true}"#);
}

#[test]
fn a_rule_says_what_it_would_do_and_signs_what_it_did() {
    let mut app = App::reviewing(pushed("aaaaaaa1", Some("f1")), &[diff_file("f1", "aaaaaaa1")], &[]);
    app.diff("f1", ONE);
    let said = |head: &str, rule: &str| bento_api::MergeRuleSaid {
        rule: rule.into(),
        name: "Docs".into(),
        url: MR.into(),
        head: head.into(),
        doubt: Some(bento_api::MergeDoubt::PersonPath),
        about: Some(".github/ci.yml".into()),
    };
    app.0.update(move |s, _| s.detail.review.rules = vec![said("aaaaaaa1", "r1"), said("old", "r2")]);
    app.frame();
    assert!(app.0.find("rule-says-r1").is_some() && app.0.find("rule-says-r2").is_none(), "of this commit");

    let rule = bento_api::RuleSignature { name: "Docs".into(), author: "m1".into() };
    let mut review = reviewed("m1", "aaaaaaa1", "f1");
    (review.author, review.rule, review.verdict) = (None, Some(rule), bento_api::Verdict::Approved);
    app.0.update(move |s, _| s.detail.review.reviews = Some(vec![review]));
    let (_, who, words, _) = crate::issue::decisions(&app.0.state).remove(0);
    let who = who.unwrap_err();
    assert!(who.starts_with("The rule \"Docs\", written by") && words.starts_with("approved the code"), "{who}");
}

#[test]
fn an_admin_looks_at_an_extension_adds_it_approves_more_and_removes_it() {
    const PATH: &str = "/api/v1/workspaces/a/extensions";
    let mut member = account(false);
    member.workspaces = vec![workspace("a", Role::Member)];
    assert_eq!(*App::signed_in(Route::Extensions, member).route(), Route::Workspaces, "admins only");

    let mut app = App::signed_in(Route::Extensions, account(false));
    app.answer(&format!("GET {PATH}"), Ok("[]"));
    app.type_in("extension-address", " https://shell.example ");
    app.click("save");
    let manifest = bento_api::ExtensionManifest {
        url: "https://shell.example/.well-known/bento-extension.json".into(),
        name: "Shell".into(),
        site: "https://shell.example".into(),
        version: "1.2.0".into(),
        scopes: vec![bento_api::ExtensionScope::Sessions],
        actions: vec![],
    };
    let sent = app.answer(&format!("POST {PATH}/read"), Ok(&json(&manifest)));
    assert_eq!(sent, r#"{"url":"https://shell.example"}"#);
    app.click("extension-add");
    let mut extension = bento_api::Extension {
        id: "e1".into(),
        manifest: manifest.clone(),
        waiting: vec![],
        read_at: "2026-12-28T10:00:00Z".into(),
        problem: None,
    };
    let sent = app.answer(&format!("POST {PATH}"), Ok(&json(&vec![extension.clone()])));
    assert_eq!(sent, format!(r#"{{"url":"{}","scopes":["sessions"]}}"#, manifest.url), "what was seen");
    assert!(app.0.find("extension-seen").is_none() && app.0.find("approve-extension-e1").is_none());

    // It asks for more: that waits.
    app.click("refresh-extension-e1");
    extension.manifest.scopes.push(bento_api::ExtensionScope::Review);
    extension.waiting = vec![bento_api::ExtensionScope::Review];
    app.answer(&format!("POST {PATH}/e1/refresh"), Ok(&json(&vec![extension.clone()])));
    app.click("approve-extension-e1");
    extension.waiting.clear();
    let sent = app.answer(&format!("POST {PATH}/e1/scopes"), Ok(&json(&vec![extension.clone()])));
    assert_eq!(sent, r#"{"scopes":["review"]}"#);

    // It cannot be read: its line says so, not that it is up to date.
    app.click("refresh-extension-e1");
    extension.problem = Some("It cannot be read.".into());
    app.answer(&format!("POST {PATH}/e1/refresh"), Ok(&json(&vec![extension])));
    assert!(app.0.state.notice.is_none());

    app.click("remove-extension-e1");
    app.click("confirm-remove-extension-e1");
    app.answer(&format!("DELETE {PATH}/e1"), Ok("[]"));
    assert!(app.0.find("extension-e1").is_none());
}

#[test]
fn an_admin_connects_github_and_sees_each_step_checked() {
    use bento_api::{GitHubProblem as Problem, GitHubStatus as Status, GitHubStep as Step};
    const PATH: &str = "/api/v1/workspaces/a/github";
    let look = |app: &mut App, now: f64| app.0.update(|s, tx| s.check_github(now, tx));
    let mut member = account(false);
    member.workspaces = vec![workspace("a", Role::Member)];
    assert_eq!(*App::signed_in(Route::GitHub, member).route(), Route::Workspaces, "admins only");

    let none = bento_api::GitHub { ready: false, app: None, checks: vec![], accounts: vec![] };
    let mut app = App::signed_in(Route::GitHub, account(false));
    look(&mut app, 0.0);
    app.answer(&format!("GET {PATH}"), Ok(&json(&none)));
    assert!(app.0.find("github-no-key").is_some() && app.0.find("github-new").is_none(), "the server has no key");
    look(&mut app, 9.0);
    assert!(app.0.state.client.sent.is_empty(), "not so soon");
    look(&mut app, 10.0);
    app.answer(&format!("GET {PATH}"), Ok(&json(&bento_api::GitHub { ready: true, ..none.clone() })));

    app.type_in("github-organization", "not a name");
    app.click("save");
    assert!(app.0.find("notice").is_some() && app.0.state.client.sent.is_empty());
    app.type_in("github-organization", " umami ");
    app.click("save");
    let start = "http://localhost/api/v1/github/new?state=x";
    let sent = app.answer(&format!("POST {PATH}/setup"), Ok(&format!(r#"{{"url":"{start}"}}"#)));
    assert_eq!(sent, r#"{"organization":"umami"}"#);
    let opened = |app: &mut App| app.0.take_url_requests().iter().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(opened(&mut app), [start]);

    // Made, and not installed yet: the way there is a button, and Bento looks again.
    let check = |step, status, problem| bento_api::GitHubCheck { step, status, problem, detail: None };
    let install = "https://github.com/apps/bento/installations/new";
    let mut got = bento_api::GitHub {
        ready: true,
        app: Some(bento_api::GitHubApp {
            name: "Bento".into(),
            url: "https://github.com/apps/bento".into(),
            install_url: install.into(),
            created_at: "2026-12-31T10:00:00Z".into(),
        }),
        checks: vec![
            check(Step::App, Status::Done, None),
            check(Step::Installed, Status::Waiting, None),
            check(Step::Webhooks, Status::Waiting, None),
        ],
        accounts: vec![],
    };
    look(&mut app, 20.0);
    app.answer(&format!("GET {PATH}"), Ok(&json(&got)));
    app.click("github-there");
    assert_eq!(opened(&mut app), [install]);
    look(&mut app, 21.0);
    got.checks[1] = check(Step::Installed, Status::Failed, Some(Problem::Suspended));
    app.answer(&format!("GET {PATH}"), Ok(&json(&got)));
    assert!(app.0.find("github-there").is_some());

    got.checks[1] = check(Step::Installed, Status::Done, None);
    got.checks[2] = check(Step::Webhooks, Status::Skipped, Some(Problem::NoWebhook));
    got.accounts = vec![bento_api::GitHubAccount {
        login: "umami".into(),
        url: "https://github.com/x".into(),
        total: 1,
        repositories: vec![bento_api::GitHubRepository { name: "umami/tea".into(), private: true }],
    }];
    look(&mut app, 31.0);
    app.answer(&format!("GET {PATH}"), Ok(&json(&got)));
    assert!(app.0.find("github-there").is_none() && app.0.find("github-account-umami").is_some());
    look(&mut app, 99.0);
    assert!(app.0.state.client.sent.is_empty(), "all is done: it stops looking");

    app.click("github-leave");
    app.click("github-leave-confirm");
    app.answer(&format!("DELETE {PATH}"), Ok(""));
    look(&mut app, 100.0);
    app.answer(&format!("GET {PATH}"), Ok(&json(&bento_api::GitHub { ready: true, ..none })));
    assert!(app.0.find("github-new").is_some());
}

#[test]
fn an_admin_brings_the_issues_of_a_repository_into_a_project_and_sees_them_come() {
    use bento_api::{GitHubSyncProblem as Problem, GitHubSyncStatus as Status};
    const PROJECT: &str = "/api/v1/workspaces/a/projects/p1";
    const ADDRESS: &str = "https://github.com/acme/app";
    let github = format!("{PROJECT}/github");
    let (get, post) = (format!("GET {github}"), format!("POST {github}"));
    let with = |all: &[&str]| {
        let one = |address: &&str| bento_api::ProjectRepository {
            address: (*address).to_owned(),
            provider: bento_api::LinkProvider::Github,
        };
        json(&bento_api::Project { repositories: all.iter().map(one).collect(), ..project("p1", "Launch") })
    };
    let look = |app: &mut App, now: f64| app.0.update(|s, tx| s.check_project_github(now, tx));
    let sync = bento_api::GitHubSync {
        address: ADDRESS.into(),
        repository: "acme/app".into(),
        team: "eng".into(),
        follow: true,
        status: Status::Waiting,
        problem: None,
        total: None,
        issues: 0,
        skipped: 0,
        read_at: None,
    };
    let says =
        |sync: &bento_api::GitHubSync| json(&bento_api::ProjectGitHub { connected: true, syncs: vec![sync.clone()] });
    let route = || Route::Project { workspace: "team-a".into(), id: "p1".into(), issues: false };

    // Just added, its issues are proposed. Without an app, the dialog leads to the assistant.
    let mut app = App::signed_in(route(), account(false));
    app.answer(&format!("GET {PROJECT}"), Ok(&with(&[])));
    app.answer(PEOPLE, Ok(&people()));
    look(&mut app, 0.0);
    assert!(!app.0.state.client.sent.iter().any(|(sent, _)| sent.path == github), "nothing to look at");
    app.click("repository-add");
    app.type_in("repository-address", ADDRESS);
    app.press(Key::Enter);
    app.answer(&format!("PATCH {PROJECT}"), Ok(&with(&[ADDRESS])));
    app.click("project-github-offer");
    look(&mut app, 1.0);
    app.answer(&get, Ok(&json(&bento_api::ProjectGitHub::default())));
    assert!(app.0.find("project-github-connect").is_some() && app.0.find("project-github-start").is_none());
    app.click("project-github-cancel");

    // From its menu, once connected. What is refused is said there.
    app.click(&format!("repository-more-{ADDRESS}"));
    app.click("repository-issues");
    look(&mut app, 2.0);
    app.answer(&get, Ok(&json(&bento_api::ProjectGitHub { connected: true, syncs: vec![] })));
    app.click("project-github-once");
    app.click("project-github-start");
    app.answer(&post, Err(409));
    assert!(app.0.find("project-github-refused").is_some() && app.0.find("project-github-connect").is_some());
    app.click("project-github-follow");
    app.click("project-github-start");
    let sent = app.answer(&post, Ok(&says(&sync)));
    assert!(sent.contains(&format!(r#""address":"{ADDRESS}""#)) && sent.contains(r#""follow":true"#), "{sent}");
    assert!(app.0.find("project-github-dialog").is_none() && app.0.find("project-github-acme/app").is_some());

    // It looks often while they come, then now and then.
    look(&mut app, 3.0);
    let running = bento_api::GitHubSync { status: Status::Running, total: Some(4), issues: 1, ..sync.clone() };
    app.answer(&get, Ok(&says(&running)));
    look(&mut app, 4.0);
    assert!(app.0.state.client.sent.is_empty(), "not so soon");
    look(&mut app, 5.0);
    let done = bento_api::GitHubSync {
        status: Status::Done,
        issues: 4,
        skipped: 1,
        read_at: Some("2026-12-31T10:00:00Z".into()),
        ..running
    };
    app.answer(&get, Ok(&says(&done)));
    look(&mut app, 30.0);
    assert!(app.0.state.client.sent.is_empty());
    look(&mut app, 65.0);
    let failed = bento_api::GitHubSync { status: Status::Failed, problem: Some(Problem::NoAccess), ..done };
    app.answer(&get, Ok(&says(&failed)));
    assert!(app.0.find("project-github-retry-acme/app").is_some());

    app.click("project-github-stop-acme/app");
    app.click("project-github-stop-confirm-acme/app");
    let none = json(&bento_api::ProjectGitHub { connected: true, syncs: vec![] });
    app.answer(&format!("DELETE {github}?address=https%3A%2F%2Fgithub.com%2Facme%2Fapp"), Ok(&none));
    assert!(app.0.find("project-github-acme/app").is_none());

    // A member sees how it goes, and changes nothing.
    let mut member = account(false);
    member.workspaces = vec![workspace("a", Role::Member)];
    let mut app = App::signed_in(route(), member);
    app.answer(&format!("GET {PROJECT}"), Ok(&with(&[ADDRESS])));
    app.answer(PEOPLE, Ok(&people()));
    look(&mut app, 0.0);
    app.answer(&get, Ok(&says(&failed)));
    assert!(app.0.find("project-github-acme/app").is_some() && app.0.find("project-github-stop-acme/app").is_none());
}

#[test]
fn what_an_extension_adds_to_the_menu_of_an_issue_opens_from_the_keyboard() {
    let mut app = App::with_issue("ENG-1", &issue("1", "eng-todo", Priority::None));
    app.0.update(|s, _| s.detail.actions = vec![extension_action(bento_api::ActionTarget::Issue, "1")]);
    app.frame();
    app.click("issue-more-button");
    app.frame();
    assert!(app.focused().ends_with("issue-copy-id"), "{}", app.focused());
    // Opened with the pointer: the first arrow only shows where one is.
    for key in [Key::Down, Key::Down, Key::Down, Key::Enter] {
        app.press(key);
    }
    let opened: Vec<String> = app.0.take_url_requests().iter().map(ToString::to_string).collect();
    assert_eq!(opened, ["https://shell.example/1"], "{}", app.focused());
}

#[test]
fn a_model_is_picked_from_its_provider_and_tried_before_it_is_saved() {
    let mut app = App::signed_in(Route::Ai, account(false));
    let kept = bento_api::WorkspaceAi {
        mode: bento_api::AiMode::Llm,
        llm_url: Some("https://api.openai.com/v1/chat/completions".into()),
        llm_model: Some("gpt".into()),
        llm_key_set: true,
        ..Default::default()
    };
    app.0.update(|s, _| s.show_ai(&kept));
    app.frame();
    assert!(app.0.find("ai-key-remove").is_some(), "a key is kept for this provider");
    app.click("ai-provider-mistral");
    assert!(app.0.find("ai-key-remove").is_none(), "but not for this one");
    app.click("save");
    assert!(app.0.find("notice").is_some(), "no model yet");

    app.click("ai-models");
    let sent = app.answer_last("POST /api/v1/workspaces/a/ai/models", r#"["large","small"]"#);
    assert!(sent.contains("https://api.mistral.ai/v1/chat/completions"), "{sent}");
    app.click("ai-model-small");
    assert!(app.0.find("ai-models-found").is_none(), "picked");

    app.click("save");
    let tried = app.answer_last("POST /api/v1/workspaces/a/ai/test", "");
    assert!(tried.contains(r#""llm_model":"small""#), "{tried}");
    app.frame();
    assert_eq!(app.answer_last("PUT /api/v1/workspaces/a/ai", &json(&kept)), tried, "what was tried is what is saved");
}

#[test]
fn the_menus_of_the_ai_settings_work_from_the_keyboard() {
    let mut app = App::signed_in(Route::Ai, account(false));
    app.answer_any("GET /api/v1/workspaces/a/agents", &json(&vec![agent("a1", "Fixer", true)]));
    app.skip_links();
    // Opened with the pointer: the first arrow only shows where one is.
    let pick = |app: &mut App, menu: &str, downs: usize| {
        app.click(menu);
        for _ in 0..downs {
            app.press(Key::Down);
        }
        app.press(Key::Enter);
    };
    pick(&mut app, "ai-mode", 2);
    pick(&mut app, "ai-agent", 1);
    app.click("save");
    let sent = app.answer_last("PUT /api/v1/workspaces/a/ai", &json(&bento_api::WorkspaceAi::default()));
    assert!(sent.starts_with(r#"{"mode":"agent","agent":"a1""#), "{sent}");

    let mut app = App::signed_in(Route::Team("eng".into()), account(false));
    app.answer_any("GET /api/v1/workspaces/a/teams/eng/members", "[]");
    app.skip_links();
    app.0.update(|_, tx| tx.focus("team-ai", true));
    app.frame();
    for key in [Key::Enter, Key::Down, Key::Enter] {
        app.press(key);
    }
    app.0.update(|s, tx| s.save_flow(tx));
    let sent = app.answer_last("PUT /api/v1/workspaces/a/teams/eng/flow", &json(&bento_api::TeamFlow::default()));
    assert!(sent.contains(r#""ai":"off""#), "{sent}");
}

#[test]
fn a_team_chooses_where_its_pull_requests_move_its_issues() {
    const PATH: &str = "/api/v1/workspaces/a/teams/eng/pull_requests";
    let chosen = |draft: &str, open: &str, merged: &str, completes: bool| {
        let id = |id: &str| Some(id.to_owned()).filter(|id| !id.is_empty());
        bento_api::PullRequestStates {
            draft: id(draft),
            open: id(open),
            merged: id(merged),
            merged_completes: completes,
        }
    };
    let mut app = App::signed_in(Route::Team("eng".into()), account(false));
    app.answer_any("GET /api/v1/workspaces/a/teams/eng/members", "[]");
    app.answer_any("GET /api/v1/workspaces/a/teams/eng/states", &json(&states("eng")));
    app.skip_links();
    // By the keyboard: the settings are longer than the window.
    let press = |app: &mut App, key: &str| {
        let key = key.to_owned();
        app.0.update(move |_, tx| tx.focus(&key, true));
        app.frame();
        app.press(Key::Enter);
    };
    let pick = |app: &mut App, step: &str, item: &str| {
        press(app, &format!("team-pr-{step}"));
        assert_eq!(app.0.find(&format!("team-pr-{step}-completes")).is_some(), step == "merged", "only a merge closes");
        press(app, &format!("team-pr-{step}-{item}"));
    };
    pick(&mut app, "draft", "eng-doing");
    pick(&mut app, "open", "eng-doing");
    pick(&mut app, "merged", "eng-done");
    let save = |app: &mut App, answer: &bento_api::PullRequestStates| {
        app.0.update(|s, tx| s.save_pull_requests(tx));
        let sent = app.answer_last(&format!("PUT {PATH}"), &json(answer));
        serde_json::from_str::<bento_api::PullRequestStates>(&sent).unwrap()
    };
    let all = chosen("eng-doing", "eng-doing", "eng-done", false);
    assert_eq!(save(&mut app, &all), all);
    assert!(app.0.find("notice").is_some(), "saved");
    pick(&mut app, "draft", "nothing");
    pick(&mut app, "merged", "completes");
    let back = chosen("", "eng-doing", "", true);
    assert_eq!(save(&mut app, &back), back);
    pick(&mut app, "merged", "nothing");
    assert_eq!(save(&mut app, &back), chosen("", "eng-doing", "", false));

    // Someone deletes a state that a step moves to: it has nothing left to do, and saving sends no state that is gone.
    let left = states("eng").into_iter().filter(|state| state.id != "eng-doing").collect();
    app.0.update(move |s, _| s.issues.put_states("eng".into(), left));
    app.frame();
    assert!(app.0.find("team-pr-open").is_some());
    assert_eq!(save(&mut app, &chosen("", "", "", true)), chosen("", "", "", true));
}

#[test]
fn a_list_turns_upside_down_and_shows_the_states_no_issue_is_in() {
    let mut app =
        App::with_issues(vec![issue("2", "eng-doing", Priority::Low), issue("1", "eng-doing", Priority::High)]);
    let order = |app: &App| app.0.state.issues.order().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(order(&app), ["1", "2"], "by priority");
    assert!(app.0.find("group-state-1-Todo").is_none());
    // F and Shift+V open the menus of the list.
    app.shortcut("V", true);
    app.click("reverse-order");
    assert_eq!(order(&app), ["2", "1"]);
    app.click("empty-groups");
    assert!(app.0.find("group-state-1-Todo").is_some(), "no issue is to do, and its group shows");
    app.click("show-closed");
    assert!(app.0.find("group-state-3-Done").is_none(), "closed states stay hidden with their issues");
    app.press(Key::Escape);
    app.shortcut("f", false);
    assert!(app.focused().contains("filter-query"), "{}", app.focused());
    // What is filtered by shows as a chip, whose cross lets it go.
    app.press(Key::Escape);
    app.0.update(|s, _| s.issues.pick(bento_api::Property::Priority, &[Some("low".into())]));
    app.frame();
    assert_eq!(order(&app), ["2"]);
    app.click("unfilter-0-0");
    assert!(app.0.find("filter-chips").is_none() && order(&app).len() == 2);
}

#[test]
fn the_look_is_chosen_in_the_preferences_and_the_sidebar_folds() {
    use crate::theme::{Accent, Density};
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    assert!(app.0.find("nav-projects").is_some());
    app.click("fold-workspace");
    assert!(app.0.find("nav-projects").is_none() && app.0.find("fold-teams").is_some());
    app.click("fold-workspace");
    assert!(app.0.find("nav-projects").is_some());
    app.0.update(|s, tx| s.go(Route::Preferences, tx));
    app.frame();
    app.click("accent-matcha");
    app.click("contrast");
    assert_eq!((app.0.state.look.accent, app.0.state.look.contrast), (Accent::Matcha, true));
    // Under the fold of the page: the keyboard brings it on screen, as Tab would.
    app.0.update(|_, tx| tx.focus("reduce-motion", true));
    app.frame();
    app.press(Key::Text(" ".into()));
    assert!(app.0.state.still && app.0.reduced_motion(), "nothing moves once they ask");
    app.0.update(|s, _| s.set_density(Density::Compact));
    app.0.update(|s, tx| s.go(Route::Issues, tx));
    app.frame();
    assert!((crate::ui::row_height() - 30.0).abs() < 0.5, "a compact line is 30px");
}

#[test]
fn a_page_is_kept_as_a_favorite_and_an_issue_is_peeked_at() {
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    app.click("favorite");
    assert_eq!(app.0.state.favorites, [Route::Issues.url()]);
    assert!(app.0.find("favorite-0").is_some(), "it is in the sidebar");
    app.click("favorite");
    assert!(app.0.find("favorites").is_none(), "and out of it again");
    // Space shows the issue of the keyboard's line beside the list; Escape hides it.
    // J brings the keyboard in the list, which then takes its own keys.
    app.shortcut("j", false);
    app.press(Key::Text(" ".into()));
    assert!(app.0.find("peek").is_some());
    app.press(Key::Escape);
    assert!(app.0.find("peek").is_none());
    // T folds the group the keyboard is in.
    app.press(Key::Text("t".into()));
    assert!(app.0.state.issues.order().next().is_none() && app.0.find("group-state-1-Todo").is_some());
    // Each theme keeps its accent, and the whole interface is drawn larger.
    app.0.update(|s, _| {
        s.set_accent(crate::theme::Accent::Sky, false);
        s.set_text_size(crate::theme::TextSize::Larger);
    });
    app.frame();
    let s = &app.0.state;
    assert_eq!((s.look_in(false).accent, s.look_in(true).accent), (crate::theme::Accent::Sky, s.look.accent));
}

mod notify;
mod project_updates;
mod states;
