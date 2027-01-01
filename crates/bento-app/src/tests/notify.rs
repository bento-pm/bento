//! What the inbox tells outside the app (#407).

use rune_notify::Permission;

use super::*;
use crate::notify::system::{BADGE, PERMISSION, SHOWS, TOLD, Told};

const INBOX: &str = "GET /api/v1/workspaces/a/notifications";

/// Arrived at this minute, unread.
fn at(id: &str, minute: u32) -> Notification {
    Notification {
        created_at: format!("2026-12-20T10:{minute:02}:00.000Z"),
        ..told(id, NotificationKind::Commented, false)
    }
}

fn read(n: &Notification) -> Notification {
    Notification { read_at: Some("2026-12-20T11:00:00.000Z".into()), ..n.clone() }
}

/// What the system was asked since the last time.
fn asked() -> Vec<Told> {
    TOLD.take()
}

fn ids(told: &[Told]) -> Vec<&str> {
    told.iter().map(|told| if let Told::Post(id, ..) = told { id } else { "-" }).collect()
}

impl App {
    /// The server says the inbox moved, and this is what it holds now.
    fn inbox_moves(&mut self, list: &[Notification]) {
        self.0.state.client.sent.clear();
        self.changes(9, vec![Change::Inbox]);
        self.answer(INBOX, Ok(&json(&list)));
    }

    /// Runs what the system answered, as the next poll does.
    fn hear_system(&mut self) {
        while let Some(then) = self.0.state.client.next() {
            self.0.update(move |s, tx| then(s, tx));
        }
        self.frame();
    }
}

#[test]
fn a_new_item_is_told_once_and_read_elsewhere_it_goes() {
    let old = at("n1", 1);
    let mut app = App::signed_in_told(Route::Issues, account(false), std::slice::from_ref(&old));
    assert_eq!(asked(), [], "what was there on opening is not new");
    assert_eq!(BADGE.get(), 1);

    let new = at("n2", 2);
    app.inbox_moves(&[new.clone(), old.clone()]);
    let post = Told::Post(
        "n2".into(),
        "ENG-1 Ship the inbox".into(),
        "Grace Hopper: Looks good to me".into(),
        "/team-a/issue/ENG-1".into(),
    );
    assert_eq!(asked(), [post]);
    assert_eq!(BADGE.get(), 2);
    app.inbox_moves(&[new.clone(), old.clone()]);
    assert_eq!(asked(), [], "once");

    // Read on another device; then marked unread again, which is no news.
    app.inbox_moves(&[read(&new), old.clone()]);
    assert_eq!(asked(), [Told::Remove(vec!["n2".into()])]);
    assert_eq!(BADGE.get(), 1);
    app.inbox_moves(&[new, old]);
    assert_eq!((asked(), BADGE.get()), (vec![], 2));
}

#[test]
fn what_is_read_already_or_older_than_the_first_read_is_not_told() {
    let mut app = App::signed_in_told(Route::Issues, account(false), &[at("n5", 5)]);
    // The server gives the last ones only: an older one shows up once one above it is archived.
    app.inbox_moves(&[read(&at("n6", 6)), at("n1", 1)]);
    assert_eq!(asked(), []);
}

#[test]
fn what_was_snoozed_comes_back_once_and_a_reminder_arrives_once() {
    let mut app = App::signed_in_told(Route::Issues, account(false), &[at("n2", 2), at("n1", 1)]);
    // Snoozed on any device: out of the inbox, and of the count.
    app.inbox_moves(&[at("n1", 1)]);
    assert_eq!((asked(), BADGE.get()), (vec![], 1));

    let back = Notification { returned_at: Some("2026-12-20T10:30:00.000Z".into()), ..at("n2", 2) };
    let reminder = Notification {
        kind: NotificationKind::Reminder,
        actor: None,
        comment: None,
        returned_at: Some("2026-12-20T10:31:00.000Z".into()),
        // Asked for before the app opened.
        ..at("n0", 0)
    };
    let list = [reminder, back, at("n1", 1)];
    app.inbox_moves(&list);
    assert_eq!((ids(&asked()), BADGE.get()), (vec!["n2", "n0"], 3));
    app.inbox_moves(&list);
    assert_eq!(asked(), [], "once");
    // Snoozed again, and back again.
    app.inbox_moves(&list[2..]);
    assert_eq!(asked(), [Told::Remove(vec!["n0".into(), "n2".into()])]);
    let again = Notification { returned_at: Some("2026-12-20T10:45:00.000Z".into()), ..at("n2", 2) };
    app.inbox_moves(&[again, at("n1", 1)]);
    assert_eq!(ids(&asked()), ["n2"]);
}

#[test]
fn many_at_once_are_told_as_one() {
    let mut app = App::signed_in_told(Route::Issues, account(false), &[]);
    let five: Vec<_> = (1..=5).rev().map(|n| at(&format!("n{n}"), n)).collect();
    app.inbox_moves(&five);
    assert_eq!(ids(&asked()), ["n1", "n2", "n3", "n4", "n5"], "the newest on top");
    let mut more: Vec<_> = (6..=11).rev().map(|n| at(&format!("n{n}"), n)).collect();
    more.extend(five);
    app.inbox_moves(&more);
    let one = Told::Post("inbox".into(), "6 new notifications".into(), String::new(), "/inbox".into());
    assert_eq!(asked(), [one]);
    app.inbox_moves(&more.iter().map(read).collect::<Vec<_>>());
    assert_eq!(asked(), [Told::Remove(["inbox", "n1", "n2", "n3", "n4", "n5"].map(String::from).to_vec())]);
    assert_eq!(BADGE.get(), 0);
}

#[test]
fn a_press_opens_the_issue_and_reads_it() {
    let mut app = App::signed_in_told(Route::Issues, account(false), &[]);
    app.inbox_moves(&[at("n1", 1)]);
    app.0.state.client.sent.clear();
    app.0.update(|s, tx| s.pressed("n1", "/team-a/issue/ENG-1", tx));
    app.frame();
    assert_eq!(app.route(), &Route::Issue { workspace: "team-a".into(), identifier: "ENG-1".into() });
    let sent = &app.0.state.client.sent;
    assert!(sent.iter().any(|(r, _)| r.method == "PATCH" && r.path.ends_with("/notifications/n1")));

    // One left on screen by someone signed out since opens nothing.
    app.0.update(|s, tx| s.sign_out(tx));
    app.frame();
    let before = app.route().clone();
    app.0.update(|s, tx| s.pressed("n1", "/team-a/issue/ENG-1", tx));
    assert_eq!(app.route(), &before);
}

#[test]
fn signed_out_or_in_another_workspace_nothing_is_left() {
    let mut app = App::signed_in_told(Route::Issues, account(false), &[]);
    app.inbox_moves(&[at("n1", 1)]);
    asked();
    app.0.update(|s, _| s.follow_workspace());
    assert_eq!(asked(), [], "the same one");
    app.0.update(|s, tx| {
        let mut other = account(false);
        other.current_workspace = Some("b".into());
        other.workspaces.push(workspace("b", Role::Member));
        s.sign_in(other, tx);
    });
    assert_eq!((asked(), BADGE.get()), (vec![Told::Remove(vec!["n1".into()])], 0));
    let b = INBOX.replace("/a/", "/b/");
    app.answer_any(&b, &json(&[at("b1", 9)]));
    assert_eq!((asked(), BADGE.get()), (vec![], 1), "what waits in the other one is not new");

    app.0.update(|s, tx| s.sign_out(tx));
    assert_eq!(BADGE.get(), 0);
}

#[test]
fn what_the_device_kept_is_not_told() {
    let mut app = App::signed_in_told(Route::Issues, account(false), &[]);
    app.0.state.client.offline.store(true, std::sync::atomic::Ordering::Relaxed);
    app.inbox_moves(&[at("n1", 1)]);
    assert_eq!(asked(), []);
    app.0.state.client.offline.store(false, std::sync::atomic::Ordering::Relaxed);
    app.inbox_moves(&[at("n1", 1)]);
    assert_eq!(ids(&asked()), ["n1"], "told once the server says it");
}

#[test]
fn a_device_turns_them_off_and_on() {
    // Tall enough to see it all.
    let app = App::open_sized(Route::Preferences, 2400.0);
    let mut app = App::signed_in_at(app, account(false), &[]);
    app.hear_system();
    app.inbox_moves(&[at("n1", 1)]);
    assert_eq!((ids(&asked()), BADGE.get()), (vec!["n1"], 1));

    app.click("device-notifications");
    assert_eq!((asked(), BADGE.get()), (vec![Told::Remove(vec!["n1".into()])], 0));
    assert!(app.0.state.client.sent.iter().all(|(r, _)| r.method == "GET"), "the server knows nothing of it");
    app.inbox_moves(&[at("n2", 2), at("n1", 1)]);
    assert_eq!((asked(), BADGE.get()), (vec![], 0));

    // On again: one says so, and what came meanwhile is not told late.
    app.click("device-notifications");
    app.hear_system();
    let told = asked();
    assert!(matches!(&told[..], [Told::Asked, Told::Post(id, ..)] if id == "inbox"), "{told:?}");
    assert_eq!(BADGE.get(), 2);
    app.inbox_moves(&[at("n3", 3), at("n2", 2), at("n1", 1)]);
    assert_eq!(ids(&asked()), ["n3"]);
}

#[test]
fn refused_or_without_a_service_it_stays_off_and_says_why() {
    for (permission, shows) in
        [(Permission::Denied, true), (Permission::Unavailable, true), (Permission::Allowed, false)]
    {
        PERMISSION.set(permission);
        SHOWS.set(shows);
        let mut app = App::signed_in_told(Route::Preferences, account(false), &[]);
        app.hear_system();
        assert_eq!(asked(), [], "nothing is asked before a press");
        // Nothing breaks, and the app's own count stays.
        app.inbox_moves(&[at("n1", 1)]);
        assert_eq!(asked(), []);
        assert!(app.0.find("nav-inbox-count").is_some() || app.0.state.inbox.unread() == 1);

        app.0.update(|s, _| s.set_notify(true));
        app.hear_system();
        assert_eq!(asked(), [Told::Asked]);
        assert!(!app.0.state.notify.on, "{permission:?}");
        assert!(app.0.find("notify-trouble").is_some(), "{permission:?}");
    }
}
