//! The API keys of the current workspace: one's own, and everyone's for an admin (ADR-0009).

use bento_api::{ApiKey, ApiKeyCreated, KeyScope, NewApiKey, Workspace, rules};
use rune::{Autofill, El, TextEdit, Tx, col, row};
use rune_kit::SelectOption;

use crate::client::{Body, Failure};
use crate::list::day;
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, Theme, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, field, label, locked_field, section, select_look, setting, small_button};

const SCOPES: [(&str, KeyScope, &str); 2] =
    [("read", KeyScope::Read, "Read only"), ("write", KeyScope::Write, "Read and write")];
const DAYS: [(&str, Option<u16>, &str); 4] = [
    ("30", Some(30), "30 days"),
    ("90", Some(90), "90 days"),
    ("365", Some(365), "1 year"),
    ("never", None, "No expiration"),
];

pub struct Keys {
    /// `None` until the server answers.
    list: Option<Vec<ApiKey>>,
    name: TextEdit,
    scope: KeyScope,
    days: Option<u16>,
    /// The one just made, with its token: the server gives it only once.
    made: Option<ApiKeyCreated>,
}

impl Default for Keys {
    fn default() -> Self {
        Self { list: None, name: TextEdit::default(), scope: KeyScope::Read, days: Some(90), made: None }
    }
}

fn scope_name(scope: KeyScope) -> &'static str {
    SCOPES.iter().find(|(_, of, _)| *of == scope).map_or("", |(_, _, name)| name)
}

impl State {
    fn keys_path(&self) -> Option<String> {
        Some(format!("{}/api-keys", self.workspace_path()?))
    }

    pub fn open_keys(&mut self) {
        self.keys = Keys::default();
        let Some(path) = self.keys_path() else { return };
        self.get(&path, |s, list: Result<Vec<ApiKey>, Failure>, _| s.got_keys(list));
    }

    fn got_keys(&mut self, list: Result<Vec<ApiKey>, Failure>) {
        // The token of a key just made does not wait on another screen.
        if self.route != Route::ApiKeys {
            return;
        }
        match list {
            Ok(list) => self.keys.list = Some(list),
            Err(failure) => self.fail(failure.message),
        }
    }

    fn create_key(&mut self, _: &mut Tx) {
        let Some(path) = self.keys_path() else { return };
        let form = &self.keys;
        let new = NewApiKey { name: form.name.text.trim().to_owned(), scope: form.scope, days: form.days };
        if !rules::valid_name(&new.name) {
            return self.fail(rules::NAME_INVALID);
        }
        let then = |s: &mut State, made: Result<ApiKeyCreated, Failure>, tx: &mut Tx| match made {
            Ok(made) if s.route == Route::ApiKeys => {
                let mut list = s.keys.list.take().unwrap_or_default();
                list.insert(0, made.key.clone());
                s.keys = Keys { list: Some(list), made: Some(made), ..Keys::default() };
                s.notice = None;
                tx.focus_when_shown("copy-key", true);
            }
            Ok(_) => {}
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("POST", &path, Body::json(&new)), then);
    }

    fn revoke_key(&mut self, id: &str) {
        let Some(path) = self.keys_path() else { return };
        let revoked = id.to_owned();
        let then = move |s: &mut State, left: Result<Vec<ApiKey>, Failure>, _: &mut Tx| {
            let ok = left.is_ok();
            s.got_keys(left);
            if ok {
                s.keys.made.take_if(|made| made.key.id == revoked);
                s.done("Key revoked. It no longer works.");
            }
        };
        self.change(request("DELETE", &format!("{path}/{id}"), Body::None), then);
    }
}

impl Page<'_> {
    pub fn api_keys(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let workspace = self.account.current().map_or("", |w| w.name.as_str());
        let intro = format!(
            "Let a program use the API of Bento as you, in the workspace {workspace} only. It cannot manage members, API keys, the \
             workspace or your account."
        );
        let mut page = col().child(label(intro, UI, t.text_secondary).wrap().mb(24.0));
        if let Some(made) = &s.keys.made {
            page = page.child(made_card(t, made));
        }
        page = page.child(self.key_form(s.keys.made.is_none()));
        let Some(list) = &s.keys.list else {
            return page.child(label("Loading the keys…", UI, t.text_secondary).mt(24.0).role("status"));
        };
        if list.is_empty() {
            return page;
        }
        page.child(section(t, "Keys", false)).child(card(t, list.iter().map(|key| self.key_row(key))))
    }

    fn key_form(&mut self, first: bool) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let help = "What will use it.";
        let name = field(t, "key-name", "Name", &s.keys.name)
            .w(self.control_width())
            .max_len(64)
            .required(true)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.keys.name)
            .on_submit(State::create_key);
        let name = setting(t, "Name", help, name, narrow);

        let options = SCOPES.map(|(id, _, name)| SelectOption::new(id, name));
        let current = SCOPES.iter().find(|(_, of, _)| *of == s.keys.scope).map_or("read", |(id, _, _)| id);
        let scope = self
            .select("key-scope", "Access", &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.keys.scope =
                    SCOPES.iter().find(|(of, _, _)| *of == id).map_or(KeyScope::Read, |(_, scope, _)| *scope);
            })
            .build(&t.kit, self.layer);
        let help = "Never more than you can do yourself.";
        let scope = setting(t, "Access", help, select_look(t, scope), narrow);

        let options = DAYS.map(|(id, _, name)| SelectOption::new(id, name));
        let current = DAYS.iter().find(|(_, of, _)| *of == s.keys.days).map_or("90", |(id, _, _)| id);
        let days = self
            .select("key-days", "Expiration", &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.keys.days = DAYS.iter().find(|(of, _, _)| *of == id).map_or(Some(90), |(_, days, _)| *days);
            })
            .build(&t.kit, self.layer);
        let help = "It also stops if you leave the workspace.";
        let days = setting(t, "Expiration", help, select_look(t, days), narrow);
        col()
            .child(section(t, "New key", first))
            .child(card(t, [name, scope, days]))
            .child(actions().child(self.submit("Create key", State::create_key)))
    }

    fn key_row(&self, key: &ApiKey) -> El {
        let t = self.t;
        let mine = self.account.current().is_some_and(|w: &Workspace| w.member == key.member);
        let details = details(key, mine);
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(key.name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(details, MINI, if key.expired { t.danger } else { t.text_secondary }).wrap());
        let revoke = small_button(t, "Revoke", Tone::Ghost)
            .key(format!("revoke-key-{}", key.id))
            .label(format!("Revoke {}", key.name));
        let id = key.id.clone();
        let revoke =
            if self.s.busy { revoke.disabled(true) } else { revoke.on_press(move |s: &mut State| s.revoke_key(&id)) };
        row()
            .key(format!("api-key-{}", key.id))
            .w_full()
            .min_h(60.0)
            .py(10.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(words)
            .child(revoke)
    }
}

fn details(key: &ApiKey, mine: bool) -> String {
    let date = |at: &Option<String>| at.as_deref().and_then(|at| at.get(..10)).map(day);
    let ends = match (date(&key.expires_at), key.expired) {
        (Some(on), true) => format!("Expired {on}"),
        (Some(on), false) => format!("Expires {on}"),
        (None, _) => "No expiration".to_owned(),
    };
    let used = date(&key.last_used_at).map_or("Never used".to_owned(), |on| format!("Last used {on}"));
    let owner = if mine { String::new() } else { format!("{} · ", key.owner) };
    format!("{owner}{} · {ends} · {used}", scope_name(key.scope))
}

fn made_card(t: &Theme, made: &ApiKeyCreated) -> El {
    let token = made.token.clone();
    let copy =
        button(t, "Copy key", Tone::Primary, true).key("copy-key").on_press(move |s: &mut State, tx: &mut Tx| {
            tx.copy(token.clone());
            s.done("Key copied.");
        });
    let done = button(t, "Done", Tone::Ghost, true).key("key-done").on_press(|s: &mut State| s.keys.made = None);
    let words = "Copy it now: it is not shown again. Whoever has it can use Bento as you.";
    let body = col()
        .w_full()
        .py(16.0)
        .px(16.0)
        .gap(12.0)
        .child(label(words, UI, t.text_secondary).wrap())
        .child(locked_field(t, "new-key", "API key", &made.token).w_full())
        .child(actions().mt(0.0).child(done).child(copy));
    col().mb(24.0).child(section(t, &format!("“{}” is ready", made.key.name), true)).child(card(t, [body]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_whose_it_is_what_it_may_do_and_until_when() {
        let mut key = ApiKey {
            id: "k1".into(),
            name: "CI".into(),
            scope: KeyScope::Write,
            member: "m1".into(),
            owner: "Bob".into(),
            created_at: "2026-12-21T10:00:00Z".into(),
            expires_at: Some("2027-03-21T10:00:00Z".into()),
            expired: false,
            last_used_at: None,
        };
        assert_eq!(details(&key, false), "Bob · Read and write · Expires Mar 21, 2027 · Never used");
        key.expired = true;
        key.last_used_at = Some("2026-12-22T10:00:00Z".into());
        assert_eq!(details(&key, true), "Read and write · Expired Mar 21, 2027 · Last used Dec 22, 2026");
        key.expires_at = None;
        assert!(details(&key, true).contains("No expiration"));
    }
}
