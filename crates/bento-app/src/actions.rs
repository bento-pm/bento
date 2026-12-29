//! What the extensions of the workspace add to a page (#286): links in the menu of an issue or a project, buttons on
//! its agent sessions. The server says which, with their address: nothing of an extension runs here.

use std::collections::BTreeMap;

use bento_api::{ActionOpen, ActionTarget, ObjectAction};
use rune::{El, Tx};
use rune_kit::{Menu, MenuItem};

use crate::client::Failure;
use crate::icons;
use crate::route::Route;
use crate::state::State;
use crate::theme::Theme;
use crate::ui::{Tone, small_button};

/// The label in the language spoken, or in English.
pub fn label_of(labels: &BTreeMap<String, String>) -> &str {
    labels.get(crate::i18n::current()).or_else(|| labels.get("en")).map_or("", String::as_str)
}

impl State {
    /// Those of the open issue and of its sessions.
    pub fn load_issue_actions(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        if !matches!(self.route, Route::Issue { .. }) {
            return;
        }
        let id = issue.id.clone();
        self.get(&format!("{workspace}/issues/{id}/extension-actions"), move |s, list, _| {
            // Without them the page still works: nothing to say.
            let list: Result<Vec<ObjectAction>, Failure> = list;
            if let (Ok(list), true) = (list, s.detail.issue().is_some_and(|open| open.id == id)) {
                s.detail.actions = list;
            }
        });
    }

    pub fn load_project_actions(&mut self) {
        let (Some(workspace), Some(open)) = (self.workspace_path(), self.projects.open.as_ref()) else { return };
        let id = open.id.clone();
        self.get(&format!("{workspace}/projects/{id}/extension-actions"), move |s, list, _| {
            let list: Result<Vec<ObjectAction>, Failure> = list;
            if let (Ok(list), true) = (list, s.projects.open.as_ref().is_some_and(|open| open.id == id)) {
                s.projects.actions = list;
            }
        });
    }
}

/// The dock of `web/boot.js`, outside Rune. False: this page has none, or the address is not Bento's own.
#[cfg(target_arch = "wasm32")]
fn in_dock(url: &str) -> bool {
    #[wasm_bindgen::prelude::wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(catch, js_name = bentoDock)]
        fn dock(url: &str, lang: &str) -> Result<bool, wasm_bindgen::JsValue>;
    }
    dock(url, crate::i18n::current()).unwrap_or(false)
}

#[cfg(not(target_arch = "wasm32"))]
fn in_dock(_: &str) -> bool {
    false
}

fn open(action: &ObjectAction) -> impl Fn(&mut State, &mut Tx) + Clone + 'static {
    let (url, panel) = (action.url.clone(), action.open == ActionOpen::Panel);
    move |s: &mut State, tx: &mut Tx| {
        if !(panel && in_dock(&url)) && tx.open_url(&url).is_err() {
            s.fail(t!("prose.link-unopenable", url = url));
        }
    }
}

/// `menu`, then what extensions add to it for this object, each with the name of its extension.
pub fn in_menu(mut menu: Menu, list: &[ObjectAction], object: &str) -> Menu {
    for (at, action) in list.iter().filter(|action| action.object == object).enumerate() {
        if at == 0 {
            menu = menu.separator();
        }
        let item = MenuItem::new(label_of(&action.label))
            .key(format!("extension-action-{at}"))
            .icon(&icons::LINK)
            .description(action.extension.clone());
        menu = menu.item(item.on_select_tx(open(action)));
    }
    menu
}

pub fn on_session(s: &State, t: &Theme, session: &str) -> Vec<El> {
    let its = |action: &&ObjectAction| action.on == ActionTarget::AgentSession && action.object == session;
    let button = |(at, action): (usize, &ObjectAction)| {
        small_button(t, label_of(&action.label), Tone::Secondary)
            .key(format!("agent-action-{session}-{at}"))
            .role("link")
            .help(action.extension.clone())
            .on_press(open(action))
    };
    s.detail.actions.iter().filter(its).enumerate().map(button).collect()
}
