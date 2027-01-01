//! What people say of how a project goes, on its page and in the list (#408).

use bento_api::{Health, ProjectUpdate};

use super::*;

const PROJECT: &str = "GET /api/v1/workspaces/a/projects/p1";
const UPDATES: &str = "GET /api/v1/workspaces/a/projects/p1/updates";

fn update(id: &str, author: &str, health: Health, body: &str) -> ProjectUpdate {
    ProjectUpdate {
        id: id.into(),
        project: "p1".into(),
        author: author.into(),
        health,
        body: body.into(),
        created_at: "2026-12-20T10:00:00.000Z".into(),
        edited_at: None,
    }
}

/// The page of a project led by m1, who is signed in as `role`, with these updates.
fn open(role: Role, lead: &str, list: &[ProjectUpdate]) -> App {
    let me = Account { workspaces: vec![workspace("a", role)], ..account(false) };
    let app = App::open_sized(Route::Project { workspace: "team-a".into(), id: "p1".into(), issues: false }, 2400.0);
    let mut app = App::signed_in_at(app, me, &[]);
    let shown = bento_api::Project { lead: Some(lead.into()), ..project("p1", "Launch") };
    app.answer(PROJECT, Ok(&json(&shown)));
    app.answer(PEOPLE, Ok(&people()));
    app.0.update(|s, _| s.load_project_updates("p1"));
    app.answer(UPDATES, Ok(&json(&list)));
    app
}

impl App {
    /// What a screen reader hears of it.
    fn heard(&self, key: &str) -> String {
        let tree = self.0.accessibility_tree();
        let node = tree.nodes.iter().map(|(_, node)| node).find(|node| node.author_id() == Some(key));
        node.and_then(|node| node.label().map(str::to_owned)).unwrap_or_default()
    }

    /// The server tells the project again, and its updates.
    fn told_again(&mut self, health: Option<Health>, list: &[ProjectUpdate]) {
        let now = bento_api::Project { health, ..project("p1", "Launch") };
        self.answer_any(UPDATES, &json(&list));
        self.answer(PROJECT, Ok(&json(&now)));
    }
}

#[test]
fn an_update_is_posted_changed_and_deleted_by_its_author() {
    let other = update("u1", "m2", Health::OnTrack, "We start.");
    let mut app = open(Role::Member, "m2", std::slice::from_ref(&other));
    assert!(app.0.find("update-u1").is_some() && app.0.find("updates-earlier").is_none());
    assert!(app.0.find("update-edit-u1").is_none() && app.0.find("update-delete-u1").is_none(), "not theirs");

    app.click("update-write");
    assert!(app.focused().contains("update-text"));
    // Nothing written: it says why, and nothing leaves.
    app.click("update-send");
    assert!(app.field_state("update-text").0 && app.0.find("update-error").is_some());
    assert!(!app.0.state.client.sent.iter().any(|(sent, _)| sent.method == "POST"));

    app.click("health-at-risk");
    app.type_in("update-text", "The **API** is late.");
    assert!(app.0.find("update-error").is_none(), "what was wrong is being put right");
    app.click("update-send");
    app.click("update-send");
    // Refused: what they wrote stays.
    let sent = app.answer("POST /api/v1/workspaces/a/projects/p1/updates", Err(500));
    assert_eq!(sent, r#"{"health":"at_risk","body":"The **API** is late."}"#);
    assert!(app.0.find("update-error").is_some() && app.0.state.client.sent.is_empty(), "sent once");
    app.click("update-send");
    let mine = update("u2", "m1", Health::AtRisk, "The **API** is late.");
    app.answer("POST /api/v1/workspaces/a/projects/p1/updates", Ok(&json(&mine)));
    assert!(app.0.find("update-writer").is_none() && app.focused().contains("update-write"));
    app.told_again(Some(Health::AtRisk), &[mine.clone(), other.clone()]);

    // The latest shows, the history on demand.
    assert!(app.heard("update-u2").starts_with("At risk, Person m1"), "{}", app.heard("update-u2"));
    assert!(app.0.find("update-u1").is_none());
    app.click("updates-earlier");
    assert!(app.0.find("update-u1").is_some());

    app.click("update-edit-u2");
    app.click("health-off-track");
    app.type_in("update-text", "Stopped.");
    app.click("update-send");
    let edited = ProjectUpdate {
        edited_at: Some("2026-12-21T10:00:00.000Z".into()),
        ..update("u2", "m1", Health::OffTrack, "Stopped.")
    };
    let sent = app.answer("PATCH /api/v1/workspaces/a/project-updates/u2", Ok(&json(&edited)));
    assert_eq!(sent, r#"{"health":"off_track","body":"Stopped."}"#);
    app.told_again(Some(Health::OffTrack), &[edited, other.clone()]);
    let heard = app.heard("update-u2");
    assert!(heard.starts_with("Off track") && heard.ends_with("(edited)"), "{heard}");

    // Deleting asks first, and the keyboard is on the way out.
    app.click("update-delete-u2");
    assert!(app.focused().contains("update-keep-u2"));
    app.press(Key::Enter);
    assert!(app.0.find("update-confirm-u2").is_none() && app.focused().contains("update-delete-u2"));
    app.click("update-delete-u2");
    app.click("update-confirm-u2");
    app.answer("DELETE /api/v1/workspaces/a/project-updates/u2", Ok(&json(&[&other])));
    app.told_again(Some(Health::OnTrack), std::slice::from_ref(&other));
    assert!(app.0.find("update-u2").is_none() && app.0.find("update-u1").is_some());
}

#[test]
fn a_guest_reads_the_updates_and_posts_as_the_lead_only() {
    let list = [update("u1", "m1", Health::OnTrack, "We start.")];
    let app = open(Role::Guest, "m2", &list);
    assert!(app.0.find("update-u1").is_some() && app.0.find("update-write").is_none());
    assert!(app.0.find("update-edit-u1").is_some(), "what they once posted stays theirs");

    let mut app = open(Role::Guest, "m1", &list);
    assert!(app.0.find("update-edit-u1").is_some());
    app.click("update-write");
    assert!(app.0.find("update-send").is_some());

    let app = open(Role::Member, "m2", &[]);
    assert!(app.0.find("updates-none").is_some() && app.0.find("update-write").is_some());
}

#[test]
fn a_draft_fills_the_text_and_posts_nothing() {
    let mut app = open(Role::Member, "m1", &[]);
    model_on(&mut app);
    assert!(app.0.find("draft-project").is_none(), "only where an update is written");
    app.click("update-write");
    app.type_in("update-text", "Mine");
    app.click("draft-project");
    let draft = bento_api::Draft { text: "3 of 10 issues are done.".into(), ..bento_api::Draft::default() };
    let asked = app.answer(DRAFTS, Ok(&json(&draft)));
    assert!(asked.contains(r#""kind":"project""#) && asked.contains(r#""about":"p1""#), "{asked}");
    let text = |app: &mut App| app.0.state.projects.updates.text_mut().unwrap().text.clone();
    assert_eq!(text(&mut app), "Mine", "until they take it");
    app.click("draft-take");
    assert_eq!(text(&mut app), "3 of 10 issues are done.");
    assert!(app.focused().contains("update-text") && app.0.find("draft").is_none());
    assert!(app.0.state.client.sent.is_empty(), "posted by them only");

    // Closing throws the draft away with the text.
    app.click("draft-project");
    app.click("update-cancel");
    assert!(
        app.0.find("draft").is_none() && app.0.state.client.sent.iter().all(|(sent, _)| sent.path.ends_with("/drafts"))
    );
}

#[test]
fn updates_that_come_before_their_project_show() {
    let route = Route::Project { workspace: "team-a".into(), id: "p1".into(), issues: false };
    let mut app = App::signed_in_at(App::open_sized(route, 2400.0), account(false), &[]);
    app.0.update(|s, tx| {
        s.client.sent.clear();
        s.open_project("p1", tx);
    });
    app.answer_any(UPDATES, &json(&[update("u1", "m2", Health::OnTrack, "We start.")]));
    app.answer_any(PROJECT, &json(&project("p1", "Launch")));
    assert!(app.0.find("update-u1").is_some());
}

fn list_tells(mut app: App) {
    let well = bento_api::Project { health: Some(Health::OnTrack), ..project("p1", "Launch") };
    let late = bento_api::Project { health: Some(Health::OffTrack), ..project("p2", "Billing") };
    app.answer("GET /api/v1/workspaces/a/projects", Ok(&json(&vec![well, late, project("p3", "New")])));
    assert!(app.heard("project-p1").contains("On track"), "{}", app.heard("project-p1"));
    assert!(app.heard("project-p2").contains("Off track"));
    assert!(!app.heard("project-p3").contains("track"), "nobody said");
}

#[test]
fn the_list_tells_the_health_of_each_project() {
    list_tells(App::signed_in(Route::Projects, account(false)));
}

#[test]
fn the_list_tells_it_on_a_phone_too() {
    list_tells(App::phone(Route::Projects, account(false)));
}
