//! Templates of issues (#405): in the form of a new issue, and in the settings.

use bento_api::{IssueTemplate, NamedTemplate, NewIssue};

use super::*;

const TEMPLATES: &str = "/api/v1/workspaces/a/issue-templates";

fn saved(id: &str, team: Option<&str>, default_for: &[&str], template: IssueTemplate) -> NamedTemplate {
    NamedTemplate {
        id: id.into(),
        team: team.map(Into::into),
        name: format!("Template {id}"),
        template,
        default_for: default_for.iter().map(ToString::to_string).collect(),
    }
}

/// `bug` of the team `eng`, `plain` of the workspace, `ops` of a team they are not in.
fn three(default: &[&str]) -> Vec<NamedTemplate> {
    let bug = IssueTemplate {
        title: "Bug: ".into(),
        description: "## Steps".into(),
        labels: vec!["backend".into()],
        priority: Priority::High,
        assignee: Some("m1".into()),
        criteria: vec!["It is fixed".into()],
    };
    let plain = IssueTemplate { title: "Task: ".into(), assignee: Some("m3".into()), ..IssueTemplate::default() };
    let ops = IssueTemplate { title: "Ops: ".into(), ..IssueTemplate::default() };
    vec![saved("bug", Some("eng"), default, bug), saved("plain", None, &[], plain), saved("ops", Some("ops"), &[], ops)]
}

impl App {
    /// Answers the list of templates, wherever it was asked.
    fn give(&mut self, list: &[NamedTemplate]) {
        let sent = &self.0.state.client.sent;
        let at = sent.iter().position(|(r, _)| r.method == "GET" && r.path == TEMPLATES).expect("asked");
        let (_, then) = self.0.state.client.sent.remove(at);
        let reply = json(&list).into_bytes();
        self.0.update(move |s, tx| then(s, Ok(reply), tx));
        self.frame();
    }

    fn composing(list: &[NamedTemplate]) -> Self {
        let mut app = Self::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
        app.click("compose");
        app.give(list);
        app.answer(PEOPLE, Ok(&people()));
        app
    }

    fn pick(&mut self, id: &str) {
        self.click("compose-template-trigger");
        self.click(&format!("compose-template-{id}"));
    }

    fn written(&self) -> IssueTemplate {
        self.0.state.compose.content()
    }
}

#[test]
fn the_form_opens_with_the_default_template_of_its_team() {
    let list = three(&["eng"]);
    let mut app = App::composing(&list);
    assert_eq!(app.written(), list[0].template);
    assert!(app.0.find("compose-criteria").is_some());
    assert!(app.focused().contains("compose-title"), "{}", app.focused());
    app.press(Key::Text("crash".into()));
    app.click("compose-create");
    let sent: NewIssue = serde_json::from_str(&app.answer(CREATE, Err(500))).unwrap();
    assert_eq!((sent.title.as_str(), sent.description.as_str()), ("Bug: crash", "## Steps"));
    assert_eq!((sent.priority, sent.assignee.as_deref()), (Priority::High, Some("m1")));
    assert_eq!((sent.labels, sent.criteria), (vec!["backend".to_owned()], vec!["It is fixed".to_owned()]));
    assert_eq!(sent.template, None, "what is on screen is what is sent");
}

#[test]
fn what_is_typed_before_the_templates_come_stays() {
    let list = three(&["eng"]);
    let mut app = App::with_issues(vec![issue("1", "eng-todo", Priority::None)]);
    app.click("compose");
    app.press(Key::Text("It crashes".into()));
    app.give(&list);
    assert_eq!(app.written(), IssueTemplate { title: "It crashes".into(), ..list[0].template.clone() });
    assert!(app.0.find("template-question").is_none(), "nothing to ask");
}

#[test]
fn the_form_offers_those_of_its_team_and_of_the_workspace() {
    let list = three(&[]);
    let mut app = App::composing(&list);
    assert_eq!(app.written(), IssueTemplate::default(), "no default: an empty issue");
    app.click("compose-template-trigger");
    for (id, offered) in [("bug", true), ("plain", true), ("ops", false)] {
        assert_eq!(app.0.find(&format!("compose-template-{id}")).is_some(), offered, "{id}");
    }
    app.click("compose-template-bug");
    assert_eq!(app.written(), list[0].template);
    // Nothing was typed: another one takes its place, without asking, and none takes it back.
    app.pick("plain");
    let plain = IssueTemplate { assignee: None, ..list[1].template.clone() };
    assert_eq!(app.written(), plain, "m3 is not in the team");
    app.pick("none");
    assert_eq!(app.written(), IssueTemplate::default());

    let mut app = App::composing(&list[2..]);
    assert!(app.0.find("compose-template-trigger").is_none(), "none to offer");
    app.press(Key::Escape);
}

#[test]
fn a_template_asks_before_it_replaces_what_was_typed() {
    let list = three(&[]);
    let typed = || {
        let mut app = App::composing(&list);
        app.press(Key::Text("Mine".into()));
        app.pick("bug");
        assert!(app.0.find("template-question").is_some());
        assert_eq!(app.written(), IssueTemplate { title: "Mine".into(), ..IssueTemplate::default() }, "not yet");
        app
    };
    let mut app = typed();
    app.click("template-cancel");
    assert_eq!(app.written(), IssueTemplate { title: "Mine".into(), ..IssueTemplate::default() });
    assert!(app.0.find("template-question").is_none());
    assert!(app.focused().contains("compose-title"), "{}", app.focused());

    let mut app = typed();
    app.click("template-keep");
    assert_eq!(app.written(), IssueTemplate { title: "Mine".into(), ..list[0].template.clone() });

    let mut app = typed();
    app.click("template-replace");
    assert_eq!(app.written(), list[0].template);
    // And undo brings it back.
    app.0.key(KeyEvent { key: Key::Text("z".into()), mods: Mods { cmd: true, ..Mods::default() } });
    app.frame();
    assert_eq!(app.written().title, "Mine");
}

#[test]
fn a_form_only_a_template_wrote_closes_without_a_draft_and_create_more_starts_again() {
    let list = three(&["eng"]);
    let mut app = App::composing(&list);
    app.press(Key::Text("one".into()));
    app.click("compose-more");
    app.click("compose-create");
    let first = app.answer(CREATE, Ok(&json(&issue("2", "eng-todo", Priority::High))));
    assert!(first.contains(r#""title":"Bug: one""#), "{first}");
    assert_eq!(app.written(), list[0].template, "the next one starts the same way");

    // Nobody wrote anything: opened again, it starts anew.
    app.press(Key::Escape);
    assert!(!app.0.state.compose.open);
    app.click("compose");
    app.give(&three(&[]));
    assert_eq!(app.written(), IssueTemplate::default());
}

#[test]
fn the_settings_manage_the_templates_they_may_change() {
    let list = three(&["eng"]);
    let mut app = App::open_sized(Route::Templates, 1600.0);
    app = App::signed_in_at(app, account(false), &[]);
    app.0.update(|s, _| s.open_templates());
    app.give(&list);
    // A member of eng only: theirs change, the others are read.
    for (id, may) in [("bug", true), ("plain", true), ("ops", true)] {
        assert!(app.0.find(&format!("template-{id}")).is_some(), "{id}");
        assert_eq!(app.0.find(&format!("edit-template-{id}")).is_some(), may, "an admin of the workspace: {id}");
    }
    app.click("new-template");
    app.answer("GET /api/v1/workspaces/a/teams/eng/members", Ok(&people()));
    app.click("save");
    assert!(app.0.state.client.sent.iter().all(|(r, _)| r.method == "GET"), "a name is missing: nothing sent");
    for (key, text) in [("template-name", "Crash"), ("template-title", "Crash: "), ("template-criteria", "One\n Two ")]
    {
        app.click(key);
        app.press(Key::Text(text.into()));
    }
    app.click("template-labels-trigger");
    assert!(app.0.find("template-labels-backend").is_none(), "the workspace has shared labels only");
    // Two of a group: the last one.
    app.click("template-labels-bug");
    app.click("template-labels-feature");
    app.press(Key::Escape);
    app.click("save");
    let made = saved("new", None, &[], IssueTemplate::default());
    let sent = app.answer(&format!("POST {TEMPLATES}"), Ok(&json(&made)));
    let sent: bento_api::NewNamedTemplate = serde_json::from_str(&sent).unwrap();
    assert_eq!((sent.name.as_str(), sent.team, sent.template.title.as_str()), ("Crash", None, "Crash:"));
    assert_eq!(
        (sent.template.labels, sent.template.criteria),
        (vec!["feature".to_owned()], vec!["One".to_owned(), "Two".to_owned()])
    );
    app.give(&list);
    assert!(app.0.find("template-name").is_none(), "the form closed");

    app.click("edit-template-bug");
    app.answer("GET /api/v1/workspaces/a/teams/eng/members", Ok(&people()));
    assert!(app.0.find("template-scope-trigger").is_none(), "it stays in its team");
    app.click("save");
    let sent = app.answer(&format!("PATCH {TEMPLATES}/bug"), Ok(&json(&list[0])));
    let sent: bento_api::NamedTemplateChange = serde_json::from_str(&sent).unwrap();
    assert_eq!(sent.template, Some(IssueTemplate { title: "Bug:".into(), ..list[0].template.clone() }));
    app.give(&list);

    app.click("delete-template-bug");
    assert!(app.0.state.client.sent.is_empty(), "nothing yet");
    app.click("cancel-delete-template-bug");
    app.click("delete-template-bug");
    app.click("confirm-delete-template-bug");
    app.answer(&format!("DELETE {TEMPLATES}/bug"), Ok(&json(&list[1..].to_vec())));
    assert!(app.0.find("template-bug").is_none() && app.0.find("template-plain").is_some());
}

#[test]
fn a_member_changes_those_of_their_teams_and_a_guest_none() {
    for (role, may) in [(Role::Member, ["bug"].as_slice()), (Role::Guest, &[])] {
        let theirs = Account { workspaces: vec![workspace("a", role)], ..account(false) };
        let mut app = App::signed_in(Route::Templates, theirs);
        app.0.update(|s, _| s.open_templates());
        app.give(&three(&[]));
        for id in ["bug", "plain", "ops"] {
            assert!(app.0.find(&format!("template-{id}")).is_some(), "{id}");
            assert_eq!(app.0.find(&format!("edit-template-{id}")).is_some(), may.contains(&id), "{role:?} {id}");
        }
        assert_eq!(app.0.find("new-template").is_some(), !may.is_empty());
    }
}

#[test]
fn the_settings_of_a_team_choose_what_its_issues_start_from() {
    let app = App::open_sized(Route::Team("eng".into()), 1800.0);
    let mut app = App::signed_in_at(app, account(false), &[]);
    app.0.update(|s, _| s.load_templates());
    app.give(&three(&[]));
    assert!(app.0.find("team-templates").is_some());
    app.0.update(|s, _| s.set_default_template("eng", "bug"));
    app.0.state.client.sent.retain(|(r, _)| r.method != "GET");
    let sent = app.answer("PUT /api/v1/workspaces/a/teams/eng/default-template", Ok(&json(&three(&["eng"]))));
    assert_eq!(sent, r#"{"template":"bug"}"#);
    app.0.update(|s, _| s.set_default_template("eng", "none"));
    let sent = app.answer("PUT /api/v1/workspaces/a/teams/eng/default-template", Ok(&json(&three(&[]))));
    assert_eq!(sent, r#"{"template":null}"#);
}
