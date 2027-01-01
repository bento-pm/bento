//! What the inbox tells outside the app (#407, ADR-0055): a notification of the system or of the browser for each new
//! item, and the count of what is unread on the app's icon. Only while Bento runs: phones wait for another way.

use std::collections::HashSet;

use bento_api::Notification;
use rune::{App, El, Tx};
use rune_kit::Switch;
use rune_notify::Permission;

use crate::inbox::{actor_name, sentence, summary};
use crate::preference;
use crate::route::Route;
use crate::state::{Session, State};
use crate::theme::{MINI, Theme};
use crate::ui::{label, setting};

/// Phones are told nothing yet: with the app closed, it takes what ADR-0055 proposes.
pub const HERE: bool = !cfg!(any(target_os = "android", target_os = "ios"));
const WEB: bool = cfg!(target_arch = "wasm32");
/// More at once, such as after a night asleep, are told as one.
const MANY: usize = 5;
/// The id of the one that speaks of the whole inbox.
const INBOX: &str = "inbox";
const PREFERENCE: &str = "notifications";

pub struct Notify {
    /// Their choice, on this device.
    pub on: bool,
    /// What the system or the browser last said of it.
    pub permission: Option<Permission>,
    known: Option<Known>,
    /// The ids of those on screen, or in the system's list.
    posted: HashSet<String>,
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    window: Option<rune::WindowHandle>,
}

/// What the inbox held since it was first read.
struct Known {
    seen: HashSet<(String, String)>,
    /// When the last one of the first read arrived. An older one shows up later too, once those above it are archived.
    since: Option<String>,
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            // A browser asks the person first, and only once they press something.
            on: preference::on(PREFERENCE, !WEB),
            permission: None,
            known: None,
            posted: HashSet::new(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
            window: None,
        }
    }
}

/// When it came into the inbox, or came back into it: one that was snoozed is told again.
fn arrived(n: &Notification) -> &String {
    n.returned_at.as_ref().unwrap_or(&n.created_at)
}

/// Gives the app its name in the system's notifications, and hears their presses.
pub fn attach(app: App<State>) -> App<State> {
    if !HERE || rune::is_headless() {
        return app;
    }
    // The id of the installer's shortcut on Windows, and of the `.desktop` file of the packages on Linux.
    let id = if cfg!(target_os = "linux") { "bento-app" } else { "dev.bento.client" };
    if let Err(e) = rune_notify::register(&rune_notify::Identity::new(id, "Bento").icon_name(id)) {
        eprintln!("notifications: {e}");
    }
    rune_notify::prepare();
    let handle = app.handle();
    rune_notify::on_click(move |click| {
        // In front, out of the taskbar if it was there. A browser does it itself.
        #[cfg(not(target_arch = "wasm32"))]
        match click.activation_token() {
            Some(token) => handle.activate(token),
            None => handle.open(),
        }
        handle.update(move |s, tx| s.pressed(&click.id, click.get("url").unwrap_or_default(), tx));
    });
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    let app = {
        rune::set_app_id(id);
        let handle = app.handle();
        app.on_window(move |window| {
            let window = window.clone();
            handle.update(move |s: &mut State, _| {
                s.notify.window = Some(window);
                s.show_badge();
            });
        })
    };
    app
}

impl State {
    /// The inbox was read: tells what is new in it, and takes back what was read, here or on another device.
    pub fn tell_inbox(&mut self) {
        // What this device kept is older than what it may have told.
        if !HERE || self.client.offline() {
            return;
        }
        let list = self.inbox.list.as_deref().unwrap_or_default();
        let first = self.notify.known.is_none();
        let known = self
            .notify
            .known
            .get_or_insert_with(|| Known { seen: HashSet::new(), since: list.iter().map(arrived).max().cloned() });
        let mut new = Vec::new();
        for n in list {
            let unseen = known.seen.insert((n.id.clone(), arrived(n).clone()));
            if unseen && !first && n.read_at.is_none() && Some(arrived(n)) >= known.since.as_ref() {
                new.push(n.clone());
            }
        }
        let unread: HashSet<&str> = list.iter().filter(|n| n.read_at.is_none()).map(|n| n.id.as_str()).collect();
        let over = |id: &String| if id == INBOX { unread.is_empty() } else { !unread.contains(id.as_str()) };
        let over: Vec<String> = self.notify.posted.extract_if(over).collect();
        system::remove(&over);
        self.show_badge();
        if !self.notify.on {
            return;
        }
        if new.len() > MANY {
            self.post(INBOX, &tn!("notify.many", new.len()), "", &Route::Inbox);
            return;
        }
        // The last one posted is the one on top.
        for n in new.iter().rev() {
            match &n.issue {
                Some(issue) => {
                    let title = format!("{} {}", issue.identifier, issue.title);
                    let workspace = self.account().and_then(|a| a.current()).map(|w| w.url_key.clone());
                    let (workspace, identifier) = (workspace.unwrap_or_default(), issue.identifier.clone());
                    self.post(&n.id, &title, &summary(n), &Route::Issue { workspace, identifier });
                }
                None => {
                    self.post(&n.id, actor_name(n), &sentence(n), &Route::Inbox);
                }
            }
        }
    }

    fn post(&mut self, id: &str, title: &str, body: &str, to: &Route) -> bool {
        let posted = system::post(id, title, body, &to.url());
        if posted {
            self.notify.posted.insert(id.to_owned());
        }
        posted
    }

    /// Another inbox, or none: what was told of the last one goes.
    pub fn forget_told(&mut self) {
        self.notify.known = None;
        self.remove_told();
        self.badge(0);
    }

    fn remove_told(&mut self) {
        let posted: Vec<String> = self.notify.posted.drain().collect();
        system::remove(&posted);
    }

    fn show_badge(&mut self) {
        let signed_in = matches!(self.session, Session::In(_));
        self.badge(if self.notify.on && signed_in { self.inbox.unread() } else { 0 });
    }

    fn badge(&self, count: usize) {
        if !HERE {
            return;
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        if let Some(window) = &self.notify.window {
            window.set_taskbar(
                rune::Taskbar::new().badge(u32::try_from(count).unwrap_or(u32::MAX), tn!("shell.inbox-unread", count)),
            );
        }
        system::badge(u32::try_from(count).unwrap_or(u32::MAX));
    }

    /// One was pressed: its issue opens, and it is read.
    pub fn pressed(&mut self, id: &str, url: &str, tx: &mut Tx) {
        self.notify.posted.remove(id);
        if self.account().is_none() {
            return;
        }
        if self.inbox.list.iter().flatten().any(|n| n.id == id) {
            self.select_notification(id.to_owned());
        }
        self.go(Route::parse(url), tx);
    }

    /// From the settings. A browser asks the person now, and never without this press.
    pub fn set_notify(&mut self, on: bool) {
        if on {
            let answer = self.client.answer();
            system::request(move |said| answer(Box::new(move |s, _| s.permitted(said))));
            return;
        }
        self.keep_notify(false);
        self.remove_told();
    }

    fn keep_notify(&mut self, on: bool) {
        self.notify.on = on;
        preference::set_on(PREFERENCE, on);
        self.show_badge();
    }

    /// What was said to `set_notify`. On only if one can be shown, which the first one tells.
    fn permitted(&mut self, said: Permission) {
        self.notify.permission = Some(said);
        if !said.is_allowed() {
            return self.keep_notify(false);
        }
        let shown = self.post(INBOX, t!("notify.on"), t!("notify.on-help"), &Route::Inbox);
        if !shown {
            // Such as Chrome on Android, which allows them and then refuses each one.
            self.notify.permission = Some(Permission::Unavailable);
        }
        self.keep_notify(shown);
    }

    /// On entering the settings, which say why none is shown.
    pub fn read_permission(&mut self) {
        let answer = self.client.answer();
        system::permission(move |said| answer(Box::new(move |s, _| s.notify.permission = Some(said))));
    }
}

/// Why none is shown, whatever the choice.
fn trouble(notify: &Notify) -> Option<&'static str> {
    match notify.permission? {
        Permission::Denied if WEB => Some(t!("notify.blocked-browser")),
        Permission::Denied => Some(t!("notify.blocked-system")),
        Permission::Unavailable if WEB => Some(t!("notify.none-browser")),
        Permission::Unavailable => Some(t!("notify.none-system")),
        // Allowed once, and the browser has forgotten it since.
        Permission::NotDetermined if WEB && notify.on => Some(t!("notify.not-asked")),
        _ => None,
    }
}

/// The line of the settings.
pub fn line(s: &State, t: &Theme, narrow: bool) -> El {
    let (name, help) = (t!("notify.device"), if WEB { t!("notify.device-help-web") } else { t!("notify.device-help") });
    let on = s.notify.on;
    let switch = Switch::new(on)
        .key("device-notifications")
        .label(name)
        .hide_label()
        .on_toggle(move |s: &mut State| s.set_notify(!on))
        .build(&t.kit)
        .min_h(24.0)
        .description(trouble(&s.notify).unwrap_or(help));
    let line = setting(t, name, help, switch, narrow);
    match trouble(&s.notify) {
        Some(why) => {
            let why = label(why, MINI, t.danger_text).wrap().grow(1.0).min_w(0.0).key("notify-trouble").role("status");
            rune::col().child(line).child(rune::row().px(16.0).pb(12.0).child(why))
        }
        None => line,
    }
}

#[cfg(not(test))]
mod system {
    pub use rune_notify::{permission, request_permission as request};

    pub fn post(id: &str, title: &str, body: &str, url: &str) -> bool {
        rune_notify::post(&rune_notify::Notification::new(id, title).body(body).info("url", url))
    }

    pub fn remove(ids: &[String]) {
        rune_notify::remove(&ids.iter().map(String::as_str).collect::<Vec<_>>());
    }

    /// On the icon of Bento installed from the browser. Elsewhere the window does it.
    pub fn badge(_count: u32) {
        #[cfg(target_arch = "wasm32")]
        {
            use wasm_bindgen::{JsCast, JsValue};
            let navigator = web_sys::window().and_then(|w| js_sys::Reflect::get(&w, &"navigator".into()).ok());
            let set = navigator.as_ref().and_then(|n| js_sys::Reflect::get(n, &"setAppBadge".into()).ok());
            // Firefox has none, nor does a page without HTTPS. Zero clears it.
            if let (Some(navigator), Some(Ok(set))) = (navigator, set.map(JsCast::dyn_into::<js_sys::Function>)) {
                set.call1(&navigator, &JsValue::from(_count)).ok();
            }
        }
    }
}

/// The system of a test: it notes what it is asked.
#[cfg(test)]
pub mod system {
    use std::cell::{Cell, RefCell};

    use rune_notify::Permission;

    #[derive(Debug, PartialEq, Eq)]
    pub enum Told {
        /// The id, the title, the body and the address.
        Post(String, String, String, String),
        Remove(Vec<String>),
        Asked,
    }

    thread_local! {
        pub static TOLD: RefCell<Vec<Told>> = const { RefCell::new(Vec::new()) };
        pub static BADGE: Cell<u32> = const { Cell::new(0) };
        pub static PERMISSION: Cell<Permission> = const { Cell::new(Permission::Allowed) };
        /// Whether one it allows is shown.
        pub static SHOWS: Cell<bool> = const { Cell::new(true) };
    }

    pub fn post(id: &str, title: &str, body: &str, url: &str) -> bool {
        let shown = PERMISSION.get().is_allowed() && SHOWS.get();
        if shown {
            TOLD.with_borrow_mut(|told| told.push(Told::Post(id.into(), title.into(), body.into(), url.into())));
        }
        shown
    }

    pub fn remove(ids: &[String]) {
        if !ids.is_empty() {
            let mut ids = ids.to_vec();
            ids.sort();
            TOLD.with_borrow_mut(|told| told.push(Told::Remove(ids)));
        }
    }

    pub fn badge(count: u32) {
        BADGE.set(count);
    }

    pub fn permission(then: impl FnOnce(Permission)) {
        then(PERMISSION.get());
    }

    pub fn request(then: impl FnOnce(Permission)) {
        TOLD.with_borrow_mut(|told| told.push(Told::Asked));
        then(PERMISSION.get());
    }
}
