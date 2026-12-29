//! The API keys of the current workspace: one's own, and everyone's for an admin (ADR-0009).

use bento_api::{ApiKey, ApiKeyCreated, ErrorTarget, KeyScope, NewApiKey, Workspace, rules};
use rune::{Autofill, El, TextEdit, Tx, col, row};
use rune_kit::SelectOption;

use crate::client::{Body, Failure};
use crate::list::day;
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, Theme, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, field, label, locked_field, section, select_look, setting, small_button};

fn scopes() -> [(&'static str, KeyScope, &'static str); 3] {
    [
        ("read", KeyScope::Read, t!("api-keys.read-only")),
        ("write", KeyScope::Write, t!("api-keys.read-write")),
        ("errors", KeyScope::Errors, t!("api-keys.errors")),
    ]
}

fn days() -> [(&'static str, Option<u16>, &'static str); 4] {
    [
        ("30", Some(30), t!("api-keys.days-30")),
        ("90", Some(90), t!("api-keys.days-90")),
        ("365", Some(365), t!("api-keys.year")),
        ("never", None, t!("api-keys.no-expiration")),
    ]
}

pub struct Keys {
    /// `None` until the server answers.
    list: Option<Vec<ApiKey>>,
    name: TextEdit,
    scope: KeyScope,
    /// Where it reports errors, as the id of an option of `error_targets`. None: the first.
    errors: Option<String>,
    days: Option<u16>,
    /// The one just made, with its token: the server gives it only once.
    made: Option<ApiKeyCreated>,
}

impl Default for Keys {
    fn default() -> Self {
        Self { list: None, name: TextEdit::default(), scope: KeyScope::Read, errors: None, days: Some(90), made: None }
    }
}

fn scope_name(scope: KeyScope) -> &'static str {
    scopes().iter().find(|(_, of, _)| *of == scope).map_or("", |(_, _, name)| *name)
}

impl State {
    fn keys_path(&self) -> Option<String> {
        Some(format!("{}/api-keys", self.workspace_path()?))
    }

    pub fn open_keys(&mut self) {
        self.keys = Keys::default();
        self.know_projects();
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

    /// Each project with each of its teams they are in: an issue is of one team. The id, where, and in words.
    fn error_targets(&self) -> Vec<(String, ErrorTarget, String)> {
        let projects = self.projects.list.iter().flatten();
        projects
            .flat_map(|project| {
                let teams = self.own_teams().filter(|team| project.teams.contains(&team.id));
                teams.map(|team| {
                    let to = ErrorTarget { team: team.id.clone(), project: project.id.clone() };
                    (format!("{}/{}", to.project, to.team), to, format!("{} · {}", project.name, team.name))
                })
            })
            .collect()
    }

    fn error_target(&self) -> Option<(String, ErrorTarget, String)> {
        let targets = self.error_targets();
        let chosen = targets.iter().position(|(id, ..)| Some(id) == self.keys.errors.as_ref());
        targets.into_iter().nth(chosen.unwrap_or(0))
    }

    fn create_key(&mut self, _: &mut Tx) {
        let Some(path) = self.keys_path() else { return };
        let form = &self.keys;
        let errors =
            if form.scope == KeyScope::Errors { self.error_target().map(|(_, target, _)| target) } else { None };
        let new = NewApiKey { name: form.name.text.trim().to_owned(), scope: form.scope, days: form.days, errors };
        if !rules::valid_name(&new.name) {
            return self.fail(rules::NAME_INVALID);
        }
        if new.scope == KeyScope::Errors && new.errors.is_none() {
            return self.fail(t!("api-keys.errors-no-project"));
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
                s.done(t!("api-keys.revoked"));
            }
        };
        self.change(request("DELETE", &format!("{path}/{id}"), Body::None), then);
    }
}

impl Page<'_> {
    pub fn api_keys(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let workspace = self.account.current().map_or("", |w| w.name.as_str());
        let intro = t!("api-keys.intro", workspace = workspace);
        let mut page = col().child(label(intro, UI, t.text_secondary).wrap().mb(24.0));
        if let Some(made) = &s.keys.made {
            page = page.child(made_card(t, made));
        }
        page = page.child(self.key_form(s.keys.made.is_none()));
        let Some(list) = &s.keys.list else {
            return page.child(label(t!("api-keys.loading"), UI, t.text_secondary).mt(24.0).role("status"));
        };
        if list.is_empty() {
            return page;
        }
        page.child(section(t, t!("api-keys.keys"), false)).child(card(t, list.iter().map(|key| self.key_row(key))))
    }

    fn key_form(&mut self, first: bool) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let help = t!("api-keys.name-help");
        let name = field(t, "key-name", t!("common.name"), &s.keys.name)
            .w(self.control_width())
            .max_len(64)
            .required(true)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.keys.name)
            .on_submit(State::create_key);
        let name = setting(t, t!("common.name"), help, name, narrow);

        let options = scopes().map(|(id, _, name)| SelectOption::new(id, name));
        let current = scopes().iter().find(|(_, of, _)| *of == s.keys.scope).map_or("read", |(id, _, _)| *id);
        let scope = self
            .select("key-scope", t!("api-keys.access"), &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.keys.scope =
                    scopes().iter().find(|(of, _, _)| *of == id).map_or(KeyScope::Read, |(_, scope, _)| *scope);
            })
            .build(&t.kit, self.layer);
        let help = t!("api-keys.access-help");
        let scope = setting(t, t!("api-keys.access"), help, select_look(t, scope), narrow);

        let errors = (s.keys.scope == KeyScope::Errors).then(|| {
            let options: Vec<_> =
                s.error_targets().into_iter().map(|(id, _, name)| SelectOption::new(id, name)).collect();
            let current = s.error_target().map(|(id, ..)| id).unwrap_or_default();
            let project = self
                .select("key-errors", t!("api-keys.errors-project"), &options, &current, options.is_empty())
                .on_choose(|s: &mut State, id, _: &mut Tx| s.keys.errors = Some(id.to_owned()))
                .build(&t.kit, self.layer);
            let help = if options.is_empty() { t!("api-keys.errors-no-project") } else { t!("api-keys.errors-help") };
            setting(t, t!("api-keys.errors-project"), help, select_look(t, project), narrow)
        });

        let options = days().map(|(id, _, name)| SelectOption::new(id, name));
        let current = days().iter().find(|(_, of, _)| *of == s.keys.days).map_or("90", |(id, _, _)| *id);
        let days = self
            .select("key-days", t!("api-keys.expiration"), &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.keys.days = days().iter().find(|(of, _, _)| *of == id).map_or(Some(90), |(_, days, _)| *days);
            })
            .build(&t.kit, self.layer);
        let help = t!("api-keys.expiration-help");
        let days = setting(t, t!("api-keys.expiration"), help, select_look(t, days), narrow);
        col()
            .child(section(t, t!("api-keys.new-key"), first))
            .child(card(t, [name, scope].into_iter().chain(errors).chain([days])))
            .child(actions().child(self.submit(t!("api-keys.create-key"), State::create_key)))
    }

    fn key_row(&self, key: &ApiKey) -> El {
        let t = self.t;
        let mine = self.account.current().is_some_and(|w: &Workspace| w.member == key.member);
        let mut details = details(key, mine);
        let project =
            key.errors.as_ref().and_then(|to| self.s.projects.list.iter().flatten().find(|p| p.id == to.project));
        if let Some(project) = project {
            details = format!("{} · {details}", project.name);
        }
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(key.name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(details, MINI, if key.expired { t.danger } else { t.text_secondary }).wrap());
        let revoke = small_button(t, t!("api-keys.revoke"), Tone::Ghost)
            .key(format!("revoke-key-{}", key.id))
            .label(t!("api-keys.revoke-name", name = key.name));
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
        (Some(on), true) => t!("api-keys.expired-on", day = on),
        (Some(on), false) => t!("api-keys.expires-on", day = on),
        (None, _) => t!("api-keys.no-expiration").to_owned(),
    };
    let used =
        date(&key.last_used_at).map_or(t!("api-keys.never-used").to_owned(), |on| t!("api-keys.last-used", day = on));
    let owner = if mine { String::new() } else { format!("{} · ", key.owner) };
    format!("{owner}{} · {ends} · {used}", scope_name(key.scope))
}

fn made_card(t: &Theme, made: &ApiKeyCreated) -> El {
    let token = made.token.clone();
    let copy = button(t, t!("api-keys.copy-key"), Tone::Primary, true).key("copy-key").on_press(
        move |s: &mut State, tx: &mut Tx| {
            tx.copy(token.clone());
            s.done(t!("api-keys.copied"));
        },
    );
    let done =
        button(t, t!("common.done"), Tone::Ghost, true).key("key-done").on_press(|s: &mut State| s.keys.made = None);
    let words = t!("api-keys.copy-help");
    let body = col()
        .w_full()
        .py(16.0)
        .px(16.0)
        .gap(12.0)
        .child(label(words, UI, t.text_secondary).wrap())
        .child(locked_field(t, "new-key", t!("api-keys.api-key"), &made.token).w_full())
        .child(actions().mt(0.0).child(done).child(copy));
    col().mb(24.0).child(section(t, &t!("api-keys.ready", name = made.key.name), true)).child(card(t, [body]))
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
            errors: None,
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
