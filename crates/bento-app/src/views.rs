//! Saved views: the filter of a team's issues, kept under a name, for oneself or for the team. The sidebar lists
//! them under their team; `list.rs` shows one with its filter.

use bento_api::{FILTER_FORMAT, NewSavedView, Operator, Property, SavedView, SavedViewChange, Team, rules};
use rune::{Autofill, El, TextEdit, Tx, col, el, row, spacer};
use rune_kit::{MenuItem, MenuState, Switch};

use crate::client::{Body, Failure};
use crate::icons;
use crate::route::Route;
use crate::state::{State, request};
use crate::theme::{HAIRLINE, MINI, SECTION, Theme, UI, radius};
use crate::ui::{Tone, button, field, icon_button, label, link, nav_icon, nav_item, pill};

#[derive(Default)]
pub struct Views {
    /// The workspace they are of: an answer about another one is ignored.
    workspace: Option<String>,
    /// Theirs and those shared in the teams they see, by name.
    pub list: Option<Vec<SavedView>>,
    pub form: Option<ViewForm>,
    pub deleting: bool,
    pub menu: MenuState,
}

/// Saves the filter of the list as a new view, or renames and shares the open one.
#[derive(Default)]
pub struct ViewForm {
    /// The view being changed; `None`: a new one.
    editing: Option<String>,
    team: String,
    name: TextEdit,
    shared: bool,
    error: Option<String>,
}

#[cfg(test)]
impl ViewForm {
    pub fn name_text(&self) -> &str {
        &self.name.text
    }
}

impl State {
    pub fn load_views(&mut self) {
        let Some(workspace) = self.workspace_path() else { return };
        self.views.workspace = Some(workspace.clone());
        self.get(
            &format!("{workspace}/views?format={FILTER_FORMAT}"),
            move |s, views: Result<Vec<SavedView>, Failure>, tx| {
                if s.views.workspace.as_deref() != Some(workspace.as_str()) {
                    return;
                }
                let first = s.views.list.is_none();
                let before = s.open_view().filter(|_| !s.view_changed()).map(|view| view.filter.clone());
                match views {
                    Ok(views) => {
                        s.views.list = Some(views);
                        // Saved anew by someone, or as a state it names was deleted: the list follows, unless they
                        // changed its menus.
                        let now = s.open_view().map(|view| view.filter.clone());
                        if let (Some(before), Some(now)) = (before, now)
                            && before != now
                        {
                            s.issues.apply(&now);
                        }
                    }
                    Err(failure) => {
                        s.views.list = Some(Vec::new());
                        s.issues.error = Some(failure.message);
                    }
                }
                // A view's page waits for them.
                if first && matches!(s.route, Route::View { .. }) {
                    s.open_issues(tx);
                }
            },
        );
    }

    /// The view whose issues are open.
    pub fn open_view(&self) -> Option<&SavedView> {
        let Route::View { id, .. } = &self.route else { return None };
        self.views.list.as_ref()?.iter().find(|view| view.id == *id)
    }

    pub fn me(&self) -> Option<&bento_api::Workspace> {
        self.account()?.current()
    }

    /// Its owner, and the admins once it is shared.
    pub fn may_edit_view(&self, view: &SavedView) -> bool {
        self.me().is_some_and(|me| me.member == view.owner || (view.shared && me.is_admin()))
    }

    /// Its members and the admins share with a team.
    fn may_share(&self, team: &str) -> bool {
        let joined = self.teams.list.iter().flatten().any(|of| of.id == team && of.joined);
        joined || self.me().is_some_and(bento_api::Workspace::is_admin)
    }

    /// Whether the open view's menus differ from what it saved.
    pub fn view_changed(&self) -> bool {
        self.open_view().is_some_and(|view| view.filter != self.issues.filter())
    }

    /// The dialog that saves the list's filter, or that renames the open view.
    pub fn open_view_form(&mut self, editing: bool, tx: &mut Tx) {
        self.views.menu.close();
        let form = match (editing, self.open_view()) {
            (true, Some(view)) => ViewForm {
                editing: Some(view.id.clone()),
                team: view.team.clone(),
                name: TextEdit::new(view.name.clone()),
                shared: view.shared,
                error: None,
            },
            _ => {
                let Some(team) = self.listed_team() else { return };
                // Any recurring task: the team's Maintenance view, shared when they may (#155).
                let mut conditions = self.issues.conditions.all();
                let any = conditions
                    .next()
                    .is_some_and(|one| one.property == Property::RecurringTask && one.op == Operator::NotEmpty);
                let maintenance = any && conditions.next().is_none();
                let name = if maintenance { TextEdit::new(t!("views.maintenance")) } else { TextEdit::default() };
                let shared = maintenance && self.may_share(&team.id);
                ViewForm { team: team.id.clone(), name, shared, ..ViewForm::default() }
            }
        };
        self.views.form = Some(form);
        tx.focus_when_shown("view-name", true);
    }

    pub fn save_view_form(&mut self, _: &mut Tx) {
        let (Some(workspace), Some(form)) = (self.workspace_path(), &mut self.views.form) else { return };
        let name = form.name.text.trim().to_owned();
        if !rules::valid_name(&name) {
            form.error = Some(rules::NAME_INVALID.to_owned());
            return;
        }
        let (method, path, body) = match &form.editing {
            Some(id) => {
                let change = SavedViewChange { name: Some(name), shared: Some(form.shared), filter: None };
                ("PATCH", format!("{workspace}/views/{id}?format={FILTER_FORMAT}"), Body::json(&change))
            }
            None => {
                let new =
                    NewSavedView { team: form.team.clone(), name, shared: form.shared, filter: self.issues.filter() };
                ("POST", format!("{workspace}/views?format={FILTER_FORMAT}"), Body::json(&new))
            }
        };
        let editing = form.editing.is_some();
        self.change(request(method, &path, body), move |s, saved: Result<SavedView, Failure>, tx| match saved {
            Ok(view) => {
                s.views.form = None;
                let to =
                    Route::View { workspace: s.route.workspace().unwrap_or_default().to_owned(), id: view.id.clone() };
                s.put_view(view);
                if !editing {
                    s.go(to, tx);
                    tx.focus_when_shown(crate::list::LIST, false);
                }
                s.done(t!("views.saved"));
            }
            Err(failure) => {
                if let Some(form) = &mut s.views.form {
                    form.error = Some(failure.message);
                }
            }
        });
    }

    /// Saves the menus of the list in the open view.
    pub fn save_view_filter(&mut self, tx: &mut Tx) {
        let (Some(workspace), Some(view)) = (self.workspace_path(), self.open_view()) else { return };
        let path = format!("{workspace}/views/{}?format={FILTER_FORMAT}", view.id);
        let change = SavedViewChange { filter: Some(self.issues.filter()), ..SavedViewChange::default() };
        self.change(
            request("PATCH", &path, Body::json(&change)),
            |s, saved: Result<SavedView, Failure>, _| match saved {
                Ok(view) => {
                    s.put_view(view);
                    s.done(t!("views.saved"));
                }
                Err(failure) => s.fail(t!("views.not-saved", error = failure.message)),
            },
        );
        // The button goes once it is saved.
        tx.focus_when_shown(crate::list::LIST, false);
    }

    pub fn delete_view(&mut self, tx: &mut Tx) {
        let (Some(workspace), Some(view)) = (self.workspace_path(), self.open_view()) else { return };
        let path = format!("{workspace}/views/{}?format={FILTER_FORMAT}", view.id);
        let team = self.listed_team().map(|team| team.key.clone());
        let to =
            team.map(|key| Route::TeamIssues { workspace: self.route.workspace().unwrap_or_default().into(), key });
        self.views.deleting = false;
        self.change(
            request("DELETE", &path, Body::None),
            move |s, left: Result<Vec<SavedView>, Failure>, tx| match left {
                Ok(left) => {
                    s.views.list = Some(left);
                    s.go(to.unwrap_or(Route::Issues), tx);
                    s.done(t!("views.deleted"));
                }
                Err(failure) => s.fail(t!("views.not-deleted", error = failure.message)),
            },
        );
        tx.focus_when_shown(crate::list::LIST, false);
    }

    fn put_view(&mut self, view: SavedView) {
        let list = self.views.list.get_or_insert_with(Vec::new);
        list.retain(|known| known.id != view.id);
        list.push(view);
        list.sort_by_key(|view| view.name.to_lowercase());
    }
}

/// The views of a team in the sidebar, under it.
pub fn sidebar_items(s: &State, t: &Theme, team: &Team, workspace: &str) -> Vec<El> {
    let views = s.views.list.iter().flatten().filter(|view| view.team == team.id);
    views
        .map(|view| {
            let to = Route::View { workspace: workspace.to_owned(), id: view.id.clone() };
            let item = nav_item(t, nav_icon(&icons::VIEWS), &view.name, s.route == to).pl(26.0);
            let item = item.key(format!("view-{}", view.id)).label(if view.shared {
                t!("views.shared-view", name = view.name, team = team.name)
            } else {
                t!("views.personal-view", name = view.name, team = team.name)
            });
            link(item, to)
        })
        .collect()
}

/// Beside the name of the open view: whom it is for, and what may be done with it.
pub fn header(s: &State, t: &Theme, header: El, layer: &mut Vec<El>) -> El {
    let Some(view) = s.open_view() else { return header };
    let header =
        header.child(pill(t, if view.shared { t!("views.shared") } else { t!("views.personal") }).key("view-whose"));
    if !s.may_edit_view(view) {
        return header;
    }
    let more = crate::ui::menu("view-more")
        .label(t!("views.actions"))
        .gutter(4.0)
        .min_width(200.0)
        .open_state(&s.views.menu, |s: &mut State| &mut s.views.menu)
        .item(
            MenuItem::new(t!("views.rename-view-menu"))
                .key("view-rename")
                .on_select_tx(|s: &mut State, tx: &mut Tx| s.open_view_form(true, tx)),
        )
        .separator()
        .item(
            MenuItem::new(t!("views.delete-view-menu"))
                .key("view-delete")
                .icon(&icons::TRASH)
                .danger(true)
                .on_select(|s: &mut State| s.views.deleting = true),
        );
    let trigger =
        icon_button(t, &icons::MORE, t!("views.actions")).key("view-more-button").hover_fill(t.tertiary_hover);
    header.child(more.trigger(trigger).build(&t.kit, layer))
}

/// The dialogs of views: to save one, and to delete one.
pub fn dialog(s: &State, t: &Theme, window: (f32, f32), layer: &mut Vec<El>) {
    if let Some(form) = &s.views.form {
        layer.push(form_dialog(s, t, form, window));
    } else if s.views.deleting
        && let Some(view) = s.open_view()
    {
        layer.push(delete_dialog(s, t, view, window));
    }
}

pub fn overlay(t: &Theme, key: &str, panel: El, window: (f32, f32)) -> El {
    el().key(key.to_owned())
        .absolute(crate::ui::origin().0, crate::ui::origin().1)
        .size(window.0, window.1)
        .center()
        .fill(t.overlay)
        .child(t.raise_high(panel))
}

fn form_dialog(s: &State, t: &Theme, form: &ViewForm, window: (f32, f32)) -> El {
    let close = |s: &mut State| s.views.form = None;
    let title = if form.editing.is_some() { t!("views.rename-view") } else { t!("views.save-view") };
    let name = field(t, "view-name", t!("common.name"), &form.name)
        .w_full()
        .max_len(64)
        .required(true)
        .autofill(Autofill::Off)
        .invalid(form.error.is_some())
        .on_edit(|s: &mut State| &mut s.views.form.get_or_insert_with(ViewForm::default).name)
        .on_submit(State::save_view_form);
    let team = s.teams.list.iter().flatten().find(|team| team.id == form.team).map_or("", |team| team.name.as_str());
    let may_share = s.may_share(&form.team);
    let help = if may_share { t!("views.share-help", team = team) } else { t!("views.no-share-help", team = team) };
    let mut body = col().gap(12.0).child(name);
    if may_share {
        let share = Switch::new(form.shared)
            .key("view-shared")
            .label(t!("views.share-with", team = team))
            .web()
            .flat()
            .track_on_color(t.primary)
            .on_toggle(|s: &mut State| {
                if let Some(form) = &mut s.views.form {
                    form.shared = !form.shared;
                }
            })
            .build(&t.kit)
            .min_h(24.0)
            .description(help.clone());
        body = body.child(share).child(label(help, MINI, t.text_secondary).wrap().a11y_hidden());
    } else {
        body = body.child(label(help, MINI, t.text_secondary).wrap().key("view-shared-help"));
    }
    if let Some(error) = &form.error {
        body = body.child(label(error.clone(), MINI, t.danger_text).wrap().key("view-error").role("alert"));
    }
    let cancel = button(t, t!("common.cancel"), Tone::Ghost, true).key("view-cancel").on_press(close);
    let save = button(t, t!("common.save"), Tone::Primary, !s.busy).key("view-save");
    let save = if s.busy { save } else { save.on_press(State::save_view_form) };
    let panel = col()
        .w(420.0_f32.min(window.0 - 32.0))
        .padding(20.0)
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("dialog")
        .label(title)
        .modal(true, close)
        .focus_return(if form.editing.is_some() { "view-more-button" } else { "save-view" })
        .child(label(title, SECTION, t.title).role("heading").level(2).mb(12.0))
        .child(body.mb(20.0))
        .child(row().gap(8.0).child(spacer()).child(cancel).child(save));
    overlay(t, "view-form-dialog", panel, window)
}

fn delete_dialog(s: &State, t: &Theme, view: &SavedView, window: (f32, f32)) -> El {
    let close = |s: &mut State| s.views.deleting = false;
    let title = t!("views.delete-title", name = view.name);
    let words = if view.shared { t!("views.delete-shared") } else { t!("views.delete-personal") };
    let cancel = button(t, t!("common.cancel"), Tone::Ghost, true).key("view-cancel-delete").on_press(close);
    let delete = button(t, t!("views.delete-view"), Tone::Danger, !s.busy).key("view-confirm-delete");
    let delete = delete.on_press(|s: &mut State, tx: &mut Tx| s.delete_view(tx));
    let panel = col()
        .w(420.0_f32.min(window.0 - 32.0))
        .padding(20.0)
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("alertdialog")
        .label(title.clone())
        .description(words)
        .modal(true, close)
        .focus_return("view-more-button")
        .child(label(title, SECTION, t.title).role("heading").level(2).mb(12.0))
        .child(label(words, UI, t.text_secondary).wrap().mb(20.0))
        .child(row().gap(8.0).child(spacer()).child(cancel).child(delete));
    overlay(t, "view-delete-dialog", panel, window)
}
