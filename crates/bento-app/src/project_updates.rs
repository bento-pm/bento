//! How a project goes, as its people say it: a health and a text, the latest first (ADR-0056).

use bento_api::{Health, NewProjectUpdate, Project, ProjectUpdate, ProjectUpdateChange, rules};
use rune::{Color, El, TextEdit, Tx, col, icon, row, spacer};

use crate::blocks::markdown;
use crate::client::{Body, Failure};
use crate::comments::author;
use crate::drafts::{self, Place};
use crate::icons;
use crate::projects::section_title;
use crate::state::{State, request};
use crate::theme::{HAIRLINE, MINI, MINI_MEDIUM, Theme, UI, UI_MEDIUM, hue, radius};
use crate::ui::{Tone, bare_field, icon_button, label, small_button, small_photo};

const WRITE: &str = "update-write";
pub const FIELD: &str = "update-text";

/// What the page of the open project holds of its updates.
#[derive(Default)]
pub struct Updates {
    /// The latest first. `None` until the server answers.
    list: Option<Vec<ProjectUpdate>>,
    error: Option<String>,
    form: Option<Form>,
    /// Sent and not answered yet: pressing again sends nothing.
    sending: bool,
    /// Whether those before the latest show.
    earlier: bool,
    /// The one they asked to delete, until they confirm.
    deleting: Option<String>,
}

struct Form {
    /// The one being changed. None: a new one.
    of: Option<String>,
    health: Health,
    text: TextEdit,
    error: Option<String>,
}

impl Updates {
    pub fn text_mut(&mut self) -> Option<&mut TextEdit> {
        self.form.as_mut().map(|form| &mut form.text)
    }
}

pub fn health_name(health: Health) -> &'static str {
    match health {
        Health::OnTrack => t!("updates.on-track"),
        Health::AtRisk => t!("updates.at-risk"),
        Health::OffTrack => t!("updates.off-track"),
    }
}

/// Each has its own shape: the color only repeats it.
pub fn health_icon(t: &Theme, health: Health) -> El {
    let (glyph, color): (&'static rune::Icon, Color) = match health {
        Health::OnTrack => (&icons::STATE_COMPLETED, Color::srgb(hue::DONE)),
        Health::AtRisk => (&icons::ATTENTION, t.paused),
        Health::OffTrack => (&icons::STATE_CANCELED, t.danger_text),
    };
    icon(glyph, 16.0).color(t.ink(color)).a11y_hidden()
}

impl State {
    /// Reads those of the project whose page opens, or is open: they may come before it.
    pub fn load_project_updates(&mut self, project: &str) {
        let Some(path) = self.workspace_path() else { return };
        let asked = self.projects.open_asked;
        self.get(
            &format!("{path}/projects/{project}/updates"),
            move |s, read: Result<Vec<ProjectUpdate>, Failure>, _| {
                if s.projects.open_asked != asked {
                    return;
                }
                match read {
                    Ok(list) => {
                        s.projects.updates.error = None;
                        s.projects.updates.list = Some(list);
                    }
                    Err(failure) => s.projects.updates.error = Some(failure.message),
                }
            },
        );
    }

    fn is_open_project(&self, id: &str) -> bool {
        self.projects.open.as_ref().is_some_and(|open| open.id == id)
    }

    /// Members do, and the lead even as a guest.
    fn may_post_update(&self, project: &Project) -> bool {
        self.may_change_projects() || project.lead.as_deref().is_some_and(|lead| self.own_member() == Some(lead))
    }

    fn own_member(&self) -> Option<&str> {
        Some(self.account()?.current()?.member.as_str())
    }

    fn write_update(&mut self, change: Option<&ProjectUpdate>, tx: &mut Tx) {
        self.drop_draft(&Place::Project);
        let health = match change {
            Some(update) => update.health,
            // Most often, it goes as it went.
            None => self.projects.open.as_ref().and_then(|open| open.health).unwrap_or_default(),
        };
        self.projects.updates.form = Some(Form {
            of: change.map(|update| update.id.clone()),
            health,
            text: TextEdit::new(change.map(|update| update.body.clone()).unwrap_or_default()),
            error: None,
        });
        tx.focus_when_shown(FIELD, true);
    }

    fn close_update(&mut self, tx: &mut Tx) {
        self.drop_draft(&Place::Project);
        self.projects.updates.form = None;
        tx.focus_when_shown(WRITE, true);
    }

    fn send_update(&mut self) {
        let (Some(path), Some(project)) = (self.workspace_path(), self.projects.open.as_ref()) else { return };
        let project = project.id.clone();
        let updates = &mut self.projects.updates;
        let Some(form) = updates.form.as_mut().filter(|_| !updates.sending) else { return };
        let (health, body) = (form.health, form.text.text.trim().to_owned());
        if !rules::valid_comment(&body) {
            form.error = Some(rules::PROJECT_UPDATE_INVALID.to_owned());
            return;
        }
        form.error = None;
        let sent = match &form.of {
            None => request(
                "POST",
                &format!("{path}/projects/{project}/updates"),
                Body::json(&NewProjectUpdate { health, body }),
            ),
            Some(id) => request(
                "PATCH",
                &format!("{path}/project-updates/{id}"),
                Body::json(&ProjectUpdateChange { health: Some(health), body: Some(body) }),
            ),
        };
        updates.sending = true;
        self.change(sent, move |s, saved: Result<ProjectUpdate, Failure>, tx| {
            if !s.is_open_project(&project) {
                return;
            }
            let updates = &mut s.projects.updates;
            updates.sending = false;
            match saved {
                Ok(saved) => {
                    let list = updates.list.get_or_insert_default();
                    match list.iter_mut().find(|known| known.id == saved.id) {
                        Some(known) => *known = saved,
                        None => list.insert(0, saved),
                    }
                    s.close_update(tx);
                    // Its health may have changed.
                    s.refresh_project();
                    s.say(t!("updates.saved").to_owned(), rune::LiveRegion::Polite);
                }
                // What they wrote stays, with why it was refused beside it.
                Err(failure) => {
                    if let Some(form) = &mut updates.form {
                        form.error = Some(failure.message);
                    }
                }
            }
        });
    }

    fn delete_update(&mut self, id: &str) {
        let (Some(path), Some(project)) = (self.workspace_path(), self.projects.open.as_ref()) else { return };
        let (project, gone) = (project.id.clone(), id.to_owned());
        self.projects.updates.deleting = None;
        self.change(
            request("DELETE", &format!("{path}/project-updates/{id}"), Body::None),
            move |s, left: Result<Vec<ProjectUpdate>, Failure>, tx| match left {
                Ok(left) => {
                    if !s.is_open_project(&project) {
                        return;
                    }
                    if s.projects.updates.form.as_ref().is_some_and(|form| form.of.as_ref() == Some(&gone)) {
                        s.projects.updates.form = None;
                    }
                    s.projects.updates.list = Some(left);
                    tx.focus_when_shown(WRITE, true);
                    s.refresh_project();
                    s.say(t!("updates.deleted").to_owned(), rune::LiveRegion::Polite);
                }
                Err(failure) => s.fail(failure.message),
            },
        );
    }
}

/// The updates on the page of a project: the latest, those before it, and where to write one.
pub fn view(s: &State, t: &Theme, project: &Project) -> El {
    let page = &s.projects.updates;
    let may = s.may_post_update(project);
    let mut head = row().center_y().gap(8.0).child(section_title(t, t!("updates.title"))).child(spacer());
    if may && page.form.is_none() {
        let write = small_button(t, t!("updates.write"), Tone::Secondary).key(WRITE);
        head = head.child(write.on_press(|s: &mut State, tx: &mut Tx| s.write_update(None, tx)));
    }
    let mut part = col().key("project-updates").w_full().gap(8.0).child(head);
    if let Some(form) = page.form.as_ref().filter(|form| form.of.is_none()) {
        part = part.child(writer(s, t, form));
    }
    if let Some(error) = &page.error {
        let id = project.id.clone();
        let retry = small_button(t, t!("comments.try-again"), Tone::Secondary).key("updates-retry");
        return part
            .child(label(error.clone(), MINI, t.danger_text).wrap().role("alert"))
            .child(row().child(retry.on_press(move |s: &mut State| s.load_project_updates(&id))));
    }
    let Some(list) = &page.list else {
        return part.child(label(t!("common.loading"), UI, t.text_secondary).role("status"));
    };
    let Some((latest, earlier)) = list.split_first() else {
        if page.form.is_some() {
            return part;
        }
        return part.child(label(t!("updates.none"), UI, t.text_tertiary).wrap().key("updates-none"));
    };
    let mut cards = col().key("updates-list").w_full().gap(8.0).role("list").label(t!("updates.title"));
    cards = cards.child(card(s, t, latest));
    if page.earlier {
        cards = cards.children(earlier.iter().map(|update| card(s, t, update)));
    }
    part = part.child(cards);
    if !earlier.is_empty() {
        let name =
            if page.earlier { t!("updates.hide-earlier").to_owned() } else { tn!("updates.earlier", earlier.len()) };
        let fold = small_button(t, &name, Tone::Ghost).key("updates-earlier").expanded(page.earlier);
        let fold = fold.on_press(|s: &mut State| s.projects.updates.earlier = !s.projects.updates.earlier);
        part = part.child(row().ml(-8.0).child(fold));
    }
    part
}

fn card(s: &State, t: &Theme, update: &ProjectUpdate) -> El {
    let page = &s.projects.updates;
    if let Some(form) = page.form.as_ref().filter(|form| form.of.as_ref() == Some(&update.id)) {
        return col().key(format!("update-{}", update.id)).role("listitem").child(writer(s, t, form));
    }
    let id = &update.id;
    let who = s.issues.person_name(Some(&update.author));
    let photo = s.issues.person(&update.author).and_then(|person| s.images.get(person.avatar.as_deref()?));
    let mut when = crate::issue::moment(&update.created_at);
    if update.edited_at.is_some() {
        when = t!("comments.edited", when = when);
    }
    let health = health_name(update.health);
    let name = author(s, label(who.clone(), UI_MEDIUM, t.text), format!("update-author-{id}"), &update.author, &who);
    let mut head = row()
        .min_h(24.0)
        .gap(8.0)
        .center_y()
        .child(health_icon(t, update.health))
        .child(label(health, UI_MEDIUM, t.text).key(format!("update-health-{id}")))
        .child(small_photo(&who, photo))
        .child(name)
        .child(label(when.clone(), MINI, t.text_secondary).grow(1.0).min_w(0.0).truncate());
    let mine = s.own_member() == Some(update.author.as_str());
    let deleting = page.deleting.as_ref() == Some(id);
    if mine && !deleting {
        let action = |glyph, name: &str, key: String| {
            icon_button(t, glyph, name).size(24.0, 24.0).key(key).hover_fill(t.tertiary_hover)
        };
        let (change, gone) = (update.clone(), id.clone());
        head = head
            .child(
                action(&icons::EDIT, t!("updates.edit"), format!("update-edit-{id}"))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.write_update(Some(&change), tx)),
            )
            .child(action(&icons::TRASH, t!("updates.delete"), format!("update-delete-{id}")).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    tx.focus_when_shown(format!("update-keep-{gone}"), true);
                    s.projects.updates.deleting = Some(gone.clone());
                },
            ));
    }
    let card = col()
        .key(format!("update-{id}"))
        .w_full()
        .gap(6.0)
        .px(12.0)
        .py(10.0)
        .radius(radius::FLOATING)
        .fill(t.card)
        .border(HAIRLINE, t.border_solid)
        .role("listitem")
        .label(format!("{health}, {who}, {when}"))
        .child(head)
        .child(markdown(s, t, &format!("update-body-{id}"), &update.body));
    if !(mine && deleting) {
        return card;
    }
    let (gone, kept) = (id.clone(), format!("update-delete-{id}"));
    let keep = small_button(t, t!("common.cancel"), Tone::Ghost).key(format!("update-keep-{id}"));
    let delete = small_button(t, t!("common.delete"), Tone::Danger).key(format!("update-confirm-{id}"));
    card.child(
        row()
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .child(label(t!("updates.delete-sure"), UI, t.text_secondary).wrap().role("status").grow(1.0))
            .child(keep.on_press(move |s: &mut State, tx: &mut Tx| {
                tx.focus_when_shown(kept.clone(), true);
                s.projects.updates.deleting = None;
            }))
            .child(delete.on_press(move |s: &mut State| s.delete_update(&gone))),
    )
}

/// Where an update is written. Control (or ⌘) and Return sends it too.
fn writer(s: &State, t: &Theme, form: &Form) -> El {
    let group = row().gap(6.0).flex_wrap().role("radiogroup").label(t!("updates.health")).focus_group();
    let choices = Health::ALL.into_iter().fold(group, |group, health| {
        let (on, name) = (form.health == health, health_name(health));
        let choice = row()
            .key(format!("health-{}", health_key(health)))
            .h(28.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(radius::CONTROL)
            .border(HAIRLINE, if on { t.accent } else { t.border_solid })
            .hover_fill(t.tertiary_hover)
            .focus_ring(1.0, 1.0, t.accent)
            .role("radio")
            .checked(on)
            .label(name)
            .child(health_icon(t, health))
            .child(label(name, MINI_MEDIUM, if on { t.text } else { t.text_secondary }));
        let choice = if on { choice.fill(t.translucent_strong) } else { choice };
        group.child(choice.on_press(move |s: &mut State| {
            if let Some(form) = &mut s.projects.updates.form {
                form.health = health;
            }
        }))
    });
    let mut field = bare_field(t, FIELD, t!("updates.text"), &form.text)
        .w_full()
        .min_h(72.0)
        .max_len(40_000)
        .placeholder(t!("updates.placeholder"), t.text_tertiary)
        .on_edit_opt(|s: &mut State| s.projects.updates.text_mut())
        .on_input_change(|s: &mut State, _: &mut Tx| {
            if let Some(form) = &mut s.projects.updates.form {
                form.error = None;
            }
        })
        .on_submit(|s: &mut State, _: &mut Tx| s.send_update());
    if let Some(error) = &form.error {
        field = field.invalid(true).description(error.clone());
    }
    let error = form.error.as_ref();
    let error = error.map(|why| label(why.clone(), MINI, t.danger_text).wrap().role("alert").key("update-error"));
    // What the model writes is of today: it is for a new one.
    let draft = form.of.is_none();
    let send = if draft { t!("updates.post") } else { t!("common.save") };
    let cancel = small_button(t, t!("common.cancel"), Tone::Ghost).key("update-cancel");
    let buttons = row()
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .children(draft.then(|| drafts::button(s, t, Place::Project)).flatten())
        .child(spacer())
        .child(cancel.on_press(State::close_update))
        .child(small_button(t, send, Tone::Primary).key("update-send").on_press(|s: &mut State| s.send_update()));
    col()
        .key("update-writer")
        .w_full()
        .gap(10.0)
        .padding(12.0)
        .radius(radius::FLOATING)
        .fill(t.card)
        .border(HAIRLINE, t.border_solid)
        .focus_within_ring(1.0, -1.0, t.accent)
        .child(choices)
        .child(field)
        .children(error)
        .children(draft.then(|| drafts::panel(s, t, &Place::Project)).flatten())
        .child(buttons)
}

fn health_key(health: Health) -> &'static str {
    match health {
        Health::OnTrack => "on-track",
        Health::AtRisk => "at-risk",
        Health::OffTrack => "off-track",
    }
}
