//! The git repositories of a project: links to them, whatever forge they are on. Bento asks the forge nothing.

use std::collections::HashMap;

use bento_api::rules::{self, RepositoryRefusal};
use bento_api::{Project, ProjectChange, ProjectRepository};
use rune::{Autofill, El, Key, KeyEvent, TextEdit, Tx, col, icon, row, text_input};
use rune_kit::{MenuItem, MenuState};

use crate::project_github::{self, FromGitHub};
use crate::state::State;
use crate::theme::{HAIRLINE, MINI, MINI_MEDIUM, Theme, radius};
use crate::ui::{icon_button, label};
use crate::{forges, icons, projects};

const ADD: &str = "repository-add";
const INPUT: &str = "repository-address";

/// What the page of a project keeps for them.
#[derive(Default)]
pub struct Repositories {
    draft: Option<Draft>,
    /// The one asked to go: the focus moves once it is gone, its menu having given it back to it meanwhile.
    going: Option<String>,
    /// The menu of each, by address.
    menus: HashMap<String, MenuState>,
    pub github: FromGitHub,
}

/// An address being typed.
struct Draft {
    /// The one it replaces, if any.
    of: Option<String>,
    text: TextEdit,
    refused: Option<RepositoryRefusal>,
}

impl Repositories {
    /// What the server keeps now: the line typed into closes once its address is there.
    pub fn saved(&mut self, project: &Project, tx: &mut Tx) {
        let kept = |draft: &Draft| {
            let typed = draft.text.text.trim();
            draft.of.as_deref() != Some(typed) && project.repositories.iter().any(|one| one.address == typed)
        };
        if let Some(draft) = self.draft.take_if(|draft| kept(draft)) {
            let typed = draft.text.text.trim();
            self.github.offered = project_github::on_github(typed).map(|_| typed.to_owned());
            self.close(tx);
        }
        if self.going.take_if(|gone| project.repositories.iter().all(|one| one.address != *gone)).is_some() {
            tx.focus_when_shown(ADD, false);
        }
    }

    fn close(&mut self, tx: &mut Tx) {
        self.draft = None;
        tx.focus_when_shown(ADD, false);
    }
}

impl State {
    fn write_repository(&mut self, of: Option<String>, tx: &mut Tx) {
        let text = TextEdit::new(of.clone().unwrap_or_default());
        self.projects.repositories.draft = Some(Draft { of, text, refused: None });
        tx.focus_when_shown(INPUT, false);
    }

    fn save_repository(&mut self, tx: &mut Tx) {
        let (Some(project), Some(draft)) = (&self.projects.open, &mut self.projects.repositories.draft) else { return };
        let typed = draft.text.text.trim().to_owned();
        if typed.is_empty() || draft.of.as_ref() == Some(&typed) {
            self.projects.repositories.close(tx);
            return;
        }
        let mut all: Vec<String> = project.repositories.iter().map(|one| one.address.clone()).collect();
        match all.iter_mut().find(|one| draft.of.as_ref() == Some(*one)) {
            Some(one) => *one = typed,
            None => all.push(typed),
        }
        draft.refused = rules::repositories(&all).err();
        match draft.refused {
            Some(refused) => self.say(refusal(refused).to_owned(), rune::LiveRegion::Assertive),
            None => self.save_repositories(all),
        }
    }

    fn remove_repository(&mut self, address: &str) {
        let Some(project) = &self.projects.open else { return };
        let all = project.repositories.iter().map(|one| one.address.clone()).filter(|one| one != address).collect();
        self.projects.repositories.going = Some(address.to_owned());
        self.save_repositories(all);
    }

    fn save_repositories(&mut self, all: Vec<String>) {
        self.save_project(&ProjectChange { repositories: Some(all), ..ProjectChange::default() });
    }
}

fn refusal(why: RepositoryRefusal) -> &'static str {
    match why {
        RepositoryRefusal::TooLong => t!("projects.repository-too-long"),
        RepositoryRefusal::Spaces => t!("projects.repository-spaces"),
        RepositoryRefusal::Scheme => t!("projects.repository-scheme"),
        RepositoryRefusal::Credentials => t!("projects.repository-credentials"),
        RepositoryRefusal::Host => t!("projects.repository-host"),
        RepositoryRefusal::Path => t!("projects.repository-path"),
        RepositoryRefusal::Twice => t!("projects.repository-twice"),
        RepositoryRefusal::TooMany => t!("projects.repository-too-many"),
    }
}

/// The line that adds the first one, for the end of the properties. Nothing to those who may not.
pub fn add_first(s: &State, t: &Theme, project: &Project) -> Option<El> {
    (project.repositories.is_empty() && s.projects.repositories.draft.is_none()).then(|| {
        let mark = icon(&icons::GIT, 14.0).color(t.text_secondary).a11y_hidden();
        projects::chip(t, mark, t!("projects.add-repository"), false)
            .key(ADD)
            .role("button")
            .label(t!("projects.add-repository"))
            .on_press(|s: &mut State, tx: &mut Tx| s.write_repository(None, tx))
    })
}

/// Those of the project, on lines of their own under its properties. Nothing while it has none.
pub fn view(s: &State, t: &Theme, project: &Project, editable: bool, room: f32, layer: &mut Vec<El>) -> Option<El> {
    let draft = s.projects.repositories.draft.as_ref().filter(|_| editable);
    if project.repositories.is_empty() && draft.is_none() {
        return None;
    }
    let mut list = row()
        .key("project-repositories")
        .role("list")
        .label(t!("projects.repositories"))
        .gap(6.0)
        .flex_wrap()
        .mt(-14.0);
    let mut placed = false;
    for one in &project.repositories {
        match draft.filter(|draft| draft.of.as_ref() == Some(&one.address)) {
            Some(draft) => {
                placed = true;
                list = list.child(field(t, draft, room));
            }
            None => list = list.child(repository(s, t, one, editable, room, layer)),
        }
    }
    if let Some(draft) = draft.filter(|_| !placed) {
        list = list.child(field(t, draft, room));
    }
    if editable && draft.is_none() {
        let add = icon_button(t, &icons::PLUS, t!("projects.add-repository"))
            .key(ADD)
            .hover_fill(t.tertiary_hover)
            .focus_ring(1.0, -1.0, t.accent)
            .on_press(|s: &mut State, tx: &mut Tx| s.write_repository(None, tx));
        list = list.child(row().role("listitem").child(add));
    }
    Some(list)
}

fn repository(s: &State, t: &Theme, one: &ProjectRepository, editable: bool, room: f32, layer: &mut Vec<El>) -> El {
    let address = &one.address;
    // Only what is read again here is opened, never the text the server sent.
    let read = rules::repository(address).ok();
    let (host, name) = read.as_ref().map_or(("", address.as_str()), |read| (&read.host, &read.path));
    let forge = if forges::is_codeberg(host) { Some("Codeberg") } else { forges::name(one.provider) };
    let words = t!("projects.repository-label", name = name, forge = forge.unwrap_or(host));
    let web = read.as_ref().map(|read| read.web.clone());
    let open = move |s: &mut State, tx: &mut Tx| {
        if web.as_ref().is_none_or(|web| tx.open_url(web).is_err()) {
            s.fail(t!("projects.repository-unopenable"));
        }
    };
    let mut shown = row()
        .key(format!("repository-open-{address}"))
        .h(26.0)
        .pl(8.0)
        .pr(4.0)
        .gap(6.0)
        .min_w(0.0)
        .center_y()
        .radius(radius::CONTROL)
        .hover_fill(t.tertiary_hover)
        .focus_ring(1.0, -1.0, t.accent)
        .role("link")
        .label(words)
        .help(address.clone())
        .child(forges::logo(t, one.provider, host, 16.0))
        .child(label(name.to_owned(), MINI_MEDIUM, t.text).truncate().max_w(room.min(320.0) - 80.0));
    if forge.is_none() {
        shown = shown.child(label(host.to_owned(), MINI, t.text_tertiary).truncate().max_w(120.0));
    }
    let shown = shown.on_press(open.clone());

    let state = s.projects.repositories.menus.get(address).cloned().unwrap_or_default();
    let item = |name: &str, key: &str| MenuItem::new(name).key(format!("repository-{key}"));
    let (menu_of, copied) = (address.clone(), address.clone());
    let mut menu = crate::ui::menu(format!("repository-menu-{address}"))
        .label(t!("projects.repository-actions-of", name = name))
        .gutter(4.0)
        .min_width(200.0)
        .open_state(&state, move |s: &mut State| s.projects.repositories.menus.entry(menu_of.clone()).or_default())
        .item(item(t!("projects.repository-open"), "open").icon(&icons::OPEN_OUT).on_select_tx(open))
        .item(item(t!("projects.repository-copy"), "copy").icon(&icons::LINK).on_select_tx(
            move |s: &mut State, tx: &mut Tx| {
                tx.copy(copied.clone());
                s.done(t!("projects.repository-copied"));
            },
        ));
    if let Some(issues) = project_github::menu_item(s, address) {
        menu = menu.item(issues);
    }
    if editable {
        let (changed, removed) = (address.clone(), address.clone());
        menu = menu
            .item(
                item(t!("projects.repository-change"), "change")
                    .icon(&icons::EDIT)
                    .on_select_tx(move |s: &mut State, tx: &mut Tx| s.write_repository(Some(changed.clone()), tx)),
            )
            .separator()
            .item(
                item(t!("common.remove"), "remove")
                    .icon(&icons::TRASH)
                    .danger(true)
                    .on_select(move |s: &mut State| s.remove_repository(&removed)),
            );
    }
    let more = icon_button(t, &icons::MORE, t!("projects.repository-actions-of", name = name).as_str())
        .key(format!("repository-more-{address}"))
        .size(26.0, 26.0)
        .hover_fill(t.tertiary_hover);
    row()
        .key(format!("repository-{address}"))
        .role("listitem")
        .h(28.0)
        .center_y()
        .radius(radius::CONTROL)
        .border(HAIRLINE, t.border_solid)
        .hover_border(t.border_solid_hover)
        .child(shown)
        .child(menu.trigger(more).build(&t.kit, layer))
}

fn field(t: &Theme, draft: &Draft, room: f32) -> El {
    let why = draft.refused.map(refusal);
    let mut input = text_input(&draft.text, MINI_MEDIUM)
        .single_line()
        .key(INPUT)
        .label(t!("projects.repository-address"))
        .grow(1.0)
        .py(3.0)
        .max_len(rules::REPOSITORY_ADDRESS_MAX)
        .autofill(Autofill::Off)
        .autofocus()
        .color(t.text)
        .caret_color(t.text)
        .placeholder(t!("projects.repository-placeholder"), t.text_tertiary)
        .on_edit_opt(|s: &mut State| s.projects.repositories.draft.as_mut().map(|draft| &mut draft.text))
        .on_submit(State::save_repository)
        .on_input_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let out = event.key == Key::Escape;
            if out {
                s.projects.repositories.close(tx);
            }
            out
        });
    if let Some(why) = why {
        input = input.invalid(true).description(why);
    }
    let line = row()
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(radius::CONTROL)
        .border(HAIRLINE, t.border_solid)
        .hover_border(t.border_solid_hover)
        .focus_within_ring(1.0, -1.0, t.accent)
        .child(icon(&icons::GIT, 14.0).color(t.text_secondary).a11y_hidden())
        .child(input);
    let why = why.map(|why| label(why, MINI, t.danger_text).wrap().key("repository-error").a11y_hidden());
    col().role("listitem").w(room.min(360.0)).gap(4.0).child(line).children(why)
}
