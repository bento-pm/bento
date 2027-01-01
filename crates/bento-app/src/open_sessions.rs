//! Where the person is signed in, and signing out of it from here (ADR-0059). Not the sessions of agents, which are in
//! `sessions`.

use bento_api::OpenSession;
use rune::{El, Tx, col, row};

use crate::client::{Body, Failure};
use crate::route::Route;
use crate::settings::Page;
use crate::state::{State, request};
use crate::theme::{MINI, UI, UI_MEDIUM};
use crate::ui::{Tone, card, label, pill, section, small_button};
use crate::webhooks::moment;

const PATH: &str = "/api/v1/me/sessions";
/// The key of the button for all the others, where a session has its id.
const OTHERS: &str = "others";

#[derive(Default)]
pub struct OpenSessions {
    /// `None` until the server answers.
    list: Option<Vec<OpenSession>>,
    /// What was pressed, an id or `OTHERS`, waiting for a second press.
    closing: Option<String>,
}

impl State {
    pub fn load_open_sessions(&mut self) {
        self.open_sessions = OpenSessions::default();
        self.get(PATH, |s, list: Result<Vec<OpenSession>, Failure>, _| s.got_open_sessions(list));
    }

    fn got_open_sessions(&mut self, list: Result<Vec<OpenSession>, Failure>) {
        if self.route != Route::OpenSessions {
            return;
        }
        match list {
            Ok(list) => self.open_sessions.list = Some(list),
            Err(failure) => self.fail(failure.message),
        }
    }

    fn ask_to_close(&mut self, what: &str, tx: &mut Tx) {
        self.open_sessions.closing = Some(what.to_owned());
        tx.focus_when_shown(format!("confirm-close-{what}"), true);
    }

    fn close_sessions(&mut self, what: &str) {
        self.open_sessions.closing = None;
        let (path, done) = if what == OTHERS {
            (PATH.to_owned(), t!("open-sessions.closed-others"))
        } else {
            (format!("{PATH}/{what}"), t!("open-sessions.closed"))
        };
        let then = move |s: &mut State, left: Result<Vec<OpenSession>, Failure>, _: &mut Tx| {
            let ok = left.is_ok();
            s.got_open_sessions(left);
            if ok {
                s.done(done);
            }
        };
        self.change(request("DELETE", &path, Body::None), then);
    }
}

impl Page<'_> {
    pub fn open_sessions(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let page = col().child(label(t!("open-sessions.intro"), UI, t.text_secondary).wrap().mb(24.0));
        let Some(list) = &s.open_sessions.list else {
            return page.child(label(t!("open-sessions.loading"), UI, t.text_secondary).role("status"));
        };
        let (current, others): (Vec<_>, Vec<_>) = list.iter().partition(|session| session.current);
        let page = page
            .child(section(t, t!("open-sessions.this-one"), true))
            .child(card(t, current.into_iter().map(|session| self.session_line(session))));
        if others.is_empty() {
            let none = label(t!("open-sessions.no-other"), UI, t.text_secondary).key("no-other-session").mt(24.0);
            return page.child(none);
        }
        let all = row().mt(16.0).justify_end().gap(8.0).children(self.close_buttons(
            OTHERS,
            t!("open-sessions.close-others"),
            t!("open-sessions.close-others"),
            t!("open-sessions.close-others-confirm"),
        ));
        page.child(section(t, t!("open-sessions.others"), false))
            .child(card(t, others.into_iter().map(|session| self.session_line(session))))
            .child(all)
    }

    fn session_line(&self, session: &OpenSession) -> El {
        let t = self.t;
        let name = device(session);
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(details(session), MINI, t.text_secondary).wrap());
        let line = row()
            .key(format!("session-{}", session.id))
            .w_full()
            .min_h(60.0)
            .py(10.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(words);
        if session.current {
            return line.child(pill(t, t!("open-sessions.in-use")));
        }
        line.children(self.close_buttons(
            &session.id,
            t!("open-sessions.close"),
            &t!("open-sessions.close-name", name = name),
            &t!("open-sessions.close-confirm-name", name = name),
        ))
    }

    /// The button, or the two that ask again once it is pressed. `name` and `confirm` are what each is called aloud.
    fn close_buttons(&self, what: &str, words: &str, name: &str, confirm: &str) -> Vec<El> {
        let (t, what) = (self.t, what.to_owned());
        if self.s.open_sessions.closing.as_ref() != Some(&what) {
            let tone = if what == OTHERS { Tone::Secondary } else { Tone::Ghost };
            let close = small_button(t, words, tone).key(format!("close-{what}")).label(name);
            return vec![if self.s.busy {
                close.disabled(true)
            } else {
                close.on_press(move |s: &mut State, tx: &mut Tx| s.ask_to_close(&what, tx))
            }];
        }
        let cancel = small_button(t, t!("common.cancel"), Tone::Ghost)
            .key(format!("cancel-close-{what}"))
            .on_press(|s: &mut State| s.open_sessions.closing = None);
        let close = small_button(t, words, Tone::Danger)
            .key(format!("confirm-close-{what}"))
            .label(confirm)
            .on_press(move |s: &mut State| s.close_sessions(&what));
        vec![cancel, close]
    }
}

fn device(session: &OpenSession) -> String {
    match (&session.app, &session.system) {
        (Some(app), Some(system)) => t!("open-sessions.app-on-system", app = app, system = system),
        (Some(one), None) | (None, Some(one)) => one.clone(),
        (None, None) => t!("open-sessions.unknown-device").to_owned(),
    }
}

fn details(session: &OpenSession) -> String {
    let opened = session
        .opened_at
        .as_deref()
        .map_or_else(|| t!("open-sessions.opened-before").to_owned(), |at| t!("open-sessions.opened", at = moment(at)));
    // The one in use says so already.
    let used = session.last_used_at.as_deref().filter(|_| !session.current);
    match used {
        Some(at) => format!("{opened} · {}", t!("open-sessions.last-used", at = moment(at))),
        None => opened,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_which_device_and_when_as_far_as_it_is_known() {
        let mut session = OpenSession {
            id: "s1".into(),
            app: Some("Firefox".into()),
            system: Some("Linux".into()),
            opened_at: Some("2026-12-21T10:00:00Z".into()),
            last_used_at: Some("2026-12-23T08:15:00Z".into()),
            current: false,
        };
        assert_eq!(device(&session), "Firefox on Linux");
        assert_eq!(details(&session), "Signed in Dec 21, 2026 at 10:00 UTC · Last used Dec 23, 2026 at 08:15 UTC");
        session.current = true;
        assert_eq!(details(&session), "Signed in Dec 21, 2026 at 10:00 UTC");
        session.app = None;
        assert_eq!(device(&session), "Linux");
        (session.system, session.opened_at, session.last_used_at) = (None, None, None);
        assert_eq!(
            (device(&session).as_str(), details(&session).as_str()),
            ("Unknown device", "Signed in before Bento kept the date")
        );
    }
}
