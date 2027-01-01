//! The statuses of a team, in its settings and in the lists that show them (#403).

use bento_api::{Operator, Property, StateRole, WorkflowState};

use super::*;

const AT: &str = "/api/v1/workspaces/a/teams/eng/states";

/// Todo, Doing, Review (the one of reviews) and Done.
fn four() -> Vec<WorkflowState> {
    let mut all = states("eng");
    let review = WorkflowState {
        id: "eng-review".into(),
        name: "Review".into(),
        role: Some(StateRole::Review),
        ..all[1].clone()
    };
    all.insert(2, review);
    all
}

impl App {
    /// The settings of the team, tall enough to see it all.
    fn team_settings(account: Account) -> Self {
        let app = Self::open_sized(Route::Team("eng".into()), 2400.0);
        let mut app = Self::signed_in_at(app, account, &[]);
        app.answer("GET /api/v1/workspaces/a/teams/eng/members", Ok("[]"));
        app.answer(&format!("GET {AT}"), Ok(&json(&four())));
        app
    }

    fn off(&self, key: &str) -> bool {
        self.0.elements().into_iter().find(|e| e.path.to_string().ends_with(key)).unwrap().disabled
    }
}

#[test]
fn a_team_edits_its_statuses() {
    let mut app = App::team_settings(account(false));
    for (key, off) in [("state-up-eng-doing", true), ("state-down-eng-doing", false), ("state-down-eng-review", true)] {
        assert_eq!(app.off(key), off, "{key}");
    }
    assert!(app.off("state-delete-eng-todo"), "the only one of its category");

    // Added, in a category; what is not a name is refused here first.
    app.click("state-add-Started");
    app.click("state-save");
    assert!(app.0.find("state-error").is_some() && app.0.state.client.sent.iter().all(|(r, _)| r.method == "GET"));
    assert!(app.0.find("state-role").is_none(), "given once it is there");
    app.type_in("state-name", "QA");
    app.click("state-save");
    let sent = app.answer(&format!("POST {AT}"), Err(409));
    assert_eq!(sent, r##"{"name":"QA","category":"started","color":"#f2c94c"}"##);
    assert!(app.0.find("state-error").is_some(), "said where they type, which stays");
    app.click("state-save");
    let mut all = four();
    all.insert(3, WorkflowState { id: "eng-qa".into(), name: "QA".into(), role: None, ..all[1].clone() });
    app.answer(&format!("POST {AT}"), Ok(&json(&all)));
    assert!(app.0.find("state-eng-qa").is_some() && app.0.find("state-name").is_none());

    // Ordered.
    app.click("state-up-eng-review");
    let sent = app.answer(&format!("PATCH {AT}/eng-review"), Ok(&json(&all)));
    assert_eq!(sent, r#"{"place":0}"#);

    // Renamed, and given the reviews.
    app.click("state-edit-eng-qa");
    app.type_in("state-name", "Testing");
    app.click("state-role");
    app.click("state-save");
    let sent = app.answer(&format!("PATCH {AT}/eng-qa"), Ok(&json(&all)));
    assert_eq!(sent, r##"{"name":"Testing","color":"#f2c94c","role":"review"}"##);
    assert!(app.focused().ends_with("state-edit-eng-qa"), "{}", app.focused());

    // Deleted: its issues go to one of its category, unless they choose another.
    app.click("state-delete-eng-qa");
    app.click("state-cancel");
    assert!(app.0.find("state-to").is_none() && app.0.find("state-eng-qa").is_some());
    app.click("state-delete-eng-qa");
    app.click("state-confirm-delete");
    app.answer(&format!("DELETE {AT}/eng-qa?to=eng-doing"), Ok(&json(&four())));
    assert!(app.0.find("state-eng-qa").is_none());
}

#[test]
fn others_only_read_the_statuses() {
    let guest = Account { workspaces: vec![workspace("a", Role::Guest)], ..account(false) };
    let app = App::team_settings(guest);
    assert!(app.0.find("state-eng-review").is_some(), "a guest of the team");
    for key in ["state-add-Started", "state-edit-eng-doing", "state-delete-eng-doing", "state-up-eng-review"] {
        assert!(app.0.find(key).is_none(), "{key}");
    }
}

#[test]
fn a_status_changed_by_someone_else_shows_at_once() {
    let mut app = App::team_settings(account(false));
    app.changes(8, vec![Change::States { team: "ops".into() }]);
    assert!(app.0.state.client.sent.iter().all(|(r, _)| !r.path.ends_with("/ops/states")), "never looked at");
    app.changes(9, vec![Change::States { team: "eng".into() }]);
    let mut all = four();
    all.remove(2);
    app.answer(&format!("GET {AT}"), Ok(&json(&all)));
    assert!(app.0.find("state-eng-review").is_none());
}

#[test]
fn an_open_view_follows_a_renamed_and_a_deleted_status() {
    let on = |id: &str| only(Property::State, Operator::Is, Some(id));
    let view = |id: &str| json(&vec![saved_view("v1", "Mine", false, on(id))]);
    // Doing is renamed, and Review, which the view names, was deleted for it.
    let mut renamed = states("eng");
    renamed[1].name = "Building".into();
    // The view and the states come back in either order; then, the same once they changed the menus themselves.
    for (views_first, touched) in [(true, false), (false, false), (true, true)] {
        let mut app = App::signed_in(team_issues("team-a", "ENG"), account(false));
        app.answer(TEAM_ISSUES, Ok(&two_issues()));
        app.answer(PEOPLE, Ok("[]"));
        app.answer(STATES, Ok(&json(&four())));
        app.0.update(|s, _| s.views.list = Some(serde_json::from_str(&view("eng-review")).unwrap()));
        app.0.update(|s, tx| s.go(Route::View { workspace: "team-a".into(), id: "v1".into() }, tx));
        app.frame();
        app.0.state.client.sent.clear();
        if touched {
            app.0.update(|s, _| s.issues.toggle_reverse());
        }
        app.changes(8, vec![Change::Views, Change::States { team: "eng".into() }]);
        let asked = std::mem::take(&mut app.0.state.client.sent);
        let (views, states): (Vec<_>, Vec<_>) = asked.into_iter().partition(|(r, _)| r.path.starts_with(VIEWS));
        assert_eq!((views.len(), states.len()), (1, 1));
        let views = views.into_iter().map(|(_, then)| (then, view("eng-doing")));
        let states = states.into_iter().map(|(_, then)| (then, json(&renamed)));
        let all: Vec<_> = if views_first { views.chain(states).collect() } else { states.chain(views).collect() };
        for (then, reply) in all {
            app.0.update(move |s, tx| then(s, Ok(reply.into_bytes()), tx));
            app.frame();
        }
        let list = &app.0.state.issues;
        assert_eq!(list.filter().reverse, touched, "what they changed stays");
        assert_eq!(app.0.state.view_changed(), touched);
        if touched {
            assert_eq!(list.filter().conditions, on("eng-review").conditions, "its conditions too");
            continue;
        }
        assert_eq!(list.filter().conditions, on("eng-doing").conditions, "{views_first}");
        assert!(app.0.find("issue-2").is_some() && app.0.find("issue-1").is_none(), "it still finds its issues");
        assert!(
            app.0.elements().iter().any(|e| e.label.as_deref().is_some_and(|label| label.contains("Building"))),
            "its chip says the new name"
        );
    }
}
