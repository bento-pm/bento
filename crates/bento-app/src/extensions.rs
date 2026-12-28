//! The extensions of the workspace (#284): an admin looks at one, adds it, and approves what it asks for later.

use bento_api::{
    ActionTarget, ApproveScopes, Extension, ExtensionAction, ExtensionManifest, ExtensionScope, NewExtension,
    ReadExtension,
};
use rune::{Autofill, El, TextEdit, Tx, col, row};

use crate::client::{Body, Failure};
use crate::list::day;
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, field, label, section, setting, small_button};

#[derive(Default)]
pub struct Extensions {
    /// `None` until the server answers.
    list: Option<Vec<Extension>>,
    address: TextEdit,
    /// The one looked at, before it is added.
    seen: Option<ExtensionManifest>,
    /// Id of the one whose removal waits for a yes.
    removing: Option<String>,
}

impl State {
    fn extensions_path(&self) -> Option<String> {
        Some(format!("{}/extensions", self.workspace_path()?))
    }

    pub fn open_extensions(&mut self) {
        self.extensions = Extensions::default();
        let Some(path) = self.extensions_path() else { return };
        self.get(&path, |s, list: Result<Vec<Extension>, Failure>, _| {
            s.got_extensions(list, None);
        });
    }

    /// The list after a change, and what to say of it.
    fn got_extensions(&mut self, list: Result<Vec<Extension>, Failure>, said: Option<String>) {
        if self.route != Route::Extensions {
            return;
        }
        match list {
            Ok(list) => {
                self.extensions.list = Some(list);
                self.extensions.removing = None;
                if let Some(said) = said {
                    self.done(said);
                }
            }
            Err(failure) => self.fail(failure.message),
        }
    }

    fn look_at_extension(&mut self, _: &mut Tx) {
        let Some(path) = self.extensions_path() else { return };
        let sent = ReadExtension { url: self.extensions.address.text.trim().to_owned() };
        let then = |s: &mut State, seen: Result<ExtensionManifest, Failure>, tx: &mut Tx| match seen {
            Ok(seen) if s.route == Route::Extensions => {
                s.extensions.seen = Some(seen);
                s.notice = None;
                tx.focus_when_shown("extension-add", true);
            }
            Ok(_) => {}
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("POST", &format!("{path}/read"), Body::json(&sent)), then);
    }

    fn add_extension(&mut self) {
        let (Some(path), Some(seen)) = (self.extensions_path(), &self.extensions.seen) else { return };
        // What was seen, whatever was typed since.
        let sent = NewExtension { url: seen.url.clone(), scopes: seen.scopes.clone() };
        let said = t!("extensions.added", name = seen.name);
        let then = move |s: &mut State, list: Result<Vec<Extension>, Failure>, _: &mut Tx| {
            if list.is_ok() {
                (s.extensions.seen, s.extensions.address) = (None, TextEdit::default());
            }
            s.got_extensions(list, Some(said));
        };
        self.change(request("POST", &path, Body::json(&sent)), then);
    }

    /// A change of one extension, which answers with the list.
    fn change_extension(&mut self, method: &'static str, rest: &str, body: Body, said: String) {
        let Some(path) = self.extensions_path() else { return };
        self.change(
            request(method, &format!("{path}/{rest}"), body),
            move |s: &mut State, list: Result<Vec<Extension>, Failure>, _: &mut Tx| s.got_extensions(list, Some(said)),
        );
    }

    fn refresh_extension(&mut self, id: &str, name: &str) {
        let Some(path) = self.extensions_path() else { return };
        let (wanted, name) = (id.to_owned(), name.to_owned());
        let then = move |s: &mut State, list: Result<Vec<Extension>, Failure>, _: &mut Tx| {
            // Its line says what went wrong: it is not up to date then.
            let fine = list.as_ref().is_ok_and(|l| l.iter().any(|e| e.id == wanted && e.problem.is_none()));
            s.notice = None;
            s.got_extensions(list, fine.then(|| t!("extensions.refreshed", name = name)));
        };
        self.change(request("POST", &format!("{path}/{id}/refresh"), Body::None), then);
    }
}

impl Page<'_> {
    pub fn extensions(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let mut page = col().child(label(t!("extensions.intro"), UI, t.text_secondary).wrap().mb(24.0));
        page = page.child(match &s.extensions.seen {
            Some(seen) => self.seen_extension(seen),
            None => self.extension_form(),
        });
        let Some(list) = &s.extensions.list else {
            return page.child(label(t!("extensions.loading"), UI, t.text_secondary).mt(24.0).role("status"));
        };
        page = page.child(section(t, t!("extensions.extensions"), false));
        if list.is_empty() {
            return page.child(label(t!("extensions.none"), UI, t.text_secondary));
        }
        page.child(card(t, list.iter().map(|extension| self.extension_row(extension))))
    }

    fn extension_form(&mut self) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let help = t!("extensions.address-help");
        let address = field(t, "extension-address", t!("extensions.address"), &s.extensions.address)
            .w(self.control_width())
            .max_len(2000)
            .required(true)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.extensions.address)
            .on_submit(State::look_at_extension);
        col()
            .key("extension-form")
            .child(section(t, t!("extensions.new"), true))
            .child(card(t, [setting(t, t!("extensions.address"), help, address, narrow)]))
            .child(actions().child(self.submit(t!("extensions.look"), State::look_at_extension)))
    }

    /// What it is, before it is added.
    fn seen_extension(&self, seen: &ExtensionManifest) -> El {
        let (t, busy) = (self.t, self.s.busy);
        let line = |text: String| label(text, UI, t.text).wrap();
        let title = |text: &str| label(text.to_owned(), MINI, t.text_secondary);
        let mut asks = col().gap(4.0).child(title(t!("extensions.asks")));
        for scope in &seen.scopes {
            asks = asks.child(line(scope_words(*scope).to_owned()));
        }
        if seen.scopes.is_empty() {
            asks = asks.child(line(t!("extensions.asks-nothing").to_owned()));
        }
        let mut shows = col().gap(4.0).child(title(t!("extensions.actions")));
        for action in &seen.actions {
            shows = shows.child(line(action_words(action)));
        }
        if seen.actions.is_empty() {
            shows = shows.child(line(t!("extensions.shows-nowhere").to_owned()));
        }
        let version = t!("extensions.version", version = seen.version);
        let body = col()
            .w_full()
            .py(16.0)
            .px(16.0)
            .gap(16.0)
            .child(label(format!("{} · {version}", seen.site), UI, t.text_secondary).wrap())
            .child(asks)
            .child(shows);
        let cancel = button(t, t!("common.cancel"), Tone::Ghost, true)
            .key("extension-cancel")
            .on_press(|s: &mut State| s.extensions.seen = None);
        let add = button(t, &t!("extensions.add", name = seen.name), Tone::Primary, !busy)
            .key("extension-add")
            .on_press(|s: &mut State| s.add_extension());
        col()
            .key("extension-seen")
            .child(section(t, &seen.name, true))
            .child(card(t, [body]))
            .child(actions().child(cancel).child(add))
    }

    fn extension_row(&self, extension: &Extension) -> El {
        let (t, busy) = (self.t, self.s.busy);
        let (id, name) = (&extension.id, &extension.manifest.name);
        let small = |text: String| label(text, MINI, t.text_secondary).wrap();
        let button = |text: &str, tone: Tone, key: &str, what: String| {
            small_button(t, text, tone).key(format!("{key}-{id}")).label(what).disabled(busy)
        };
        let mut words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(name.clone(), UI_MEDIUM, t.text).truncate())
            .child(small(details(extension)));
        if let Some(why) = &extension.problem {
            words = words.child(small(t!("extensions.problem", why = why)));
        }
        let mut line = col().key(format!("extension-{id}")).w_full().py(10.0).px(16.0).gap(8.0);
        let mut top = row().w_full().min_h(40.0).gap(8.0).center_y().child(words);
        let (its, called) = (id.clone(), name.clone());
        if self.s.extensions.removing.as_ref() == Some(id) {
            let cancel = button(t!("common.cancel"), Tone::Ghost, "keep-extension", t!("common.cancel").to_owned())
                .on_press(|s: &mut State| s.extensions.removing = None);
            let what = t!("extensions.remove-confirm", name = name);
            let remove = button(t!("common.remove"), Tone::Danger, "confirm-remove-extension", what).on_press(
                move |s: &mut State| {
                    let said = t!("extensions.removed", name = called);
                    s.change_extension("DELETE", &its, Body::None, said);
                },
            );
            let what = t!("extensions.remove-confirm", name = name);
            return line.child(top.child(cancel).child(remove)).child(small(what).role("alert"));
        }
        let what = t!("extensions.refresh-of", name = name);
        let refresh = button(t!("extensions.refresh"), Tone::Ghost, "refresh-extension", what)
            .on_press(move |s: &mut State| s.refresh_extension(&its, &called));
        let its = id.clone();
        let what = t!("extensions.remove-of", name = name);
        let remove = button(t!("common.remove"), Tone::Ghost, "remove-extension", what).on_press(
            move |s: &mut State, tx: &mut Tx| {
                tx.focus_when_shown(format!("confirm-remove-extension-{its}"), true);
                s.extensions.removing = Some(its.clone());
            },
        );
        top = top.child(refresh).child(remove);
        line = line.child(top);
        if extension.waiting.is_empty() {
            return line;
        }
        let (rest, scopes) = (format!("{id}/scopes"), extension.waiting.clone());
        let what = t!("extensions.approve-of", name = name);
        let approve = button(t!("extensions.approve"), Tone::Secondary, "approve-extension", what).on_press(
            move |s: &mut State| {
                let body = Body::json(&ApproveScopes { scopes: scopes.clone() });
                s.change_extension("POST", &rest, body, t!("extensions.approved").to_owned());
            },
        );
        let asked = t!("extensions.waiting", what = all_words(&extension.waiting));
        line.child(row().w_full().gap(8.0).center_y().child(small(asked).grow(1.0).min_w(0.0)).child(approve))
    }
}

fn scope_words(scope: ExtensionScope) -> &'static str {
    match scope {
        ExtensionScope::Read => t!("extensions.read"),
        ExtensionScope::Write => t!("extensions.write"),
        ExtensionScope::Sessions => t!("extensions.sessions"),
        ExtensionScope::Review => t!("extensions.act"),
    }
}

fn all_words(scopes: &[ExtensionScope]) -> String {
    scopes.iter().map(|scope| scope_words(*scope)).collect::<Vec<_>>().join(" · ")
}

/// `“Open in browser” on agent sessions, opens https://shell.example`.
fn action_words(action: &ExtensionAction) -> String {
    let what = match action.on {
        ActionTarget::Issue => t!("extensions.on-issue"),
        ActionTarget::AgentSession => t!("extensions.on-session"),
        ActionTarget::Project => t!("extensions.on-project"),
    };
    let own = action.label.get(crate::i18n::current()).or_else(|| action.label.get("en"));
    // The server checked that nothing fills the name of the site.
    let site = action.url.split('/').take(3).collect::<Vec<_>>().join("/");
    t!("extensions.action", label = own.map_or("", String::as_str), what = what, site = site)
}

/// `https://shell.example · Version 1.2.0 · Runs the agent sessions a person starts · Read on Dec 28, 2026`.
fn details(extension: &Extension) -> String {
    let manifest = &extension.manifest;
    let has: Vec<_> = manifest.scopes.iter().copied().filter(|scope| !extension.waiting.contains(scope)).collect();
    let mut parts = vec![manifest.site.clone(), t!("extensions.version", version = manifest.version)];
    if !has.is_empty() {
        parts.push(all_words(&has));
    }
    if let Some(on) = extension.read_at.get(..10) {
        parts.push(t!("extensions.read-on", day = day(on)));
    }
    parts.join(" · ")
}
