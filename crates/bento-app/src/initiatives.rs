//! Above projects (#167): initiatives, the goals that group projects, and docs, the pages of the workspace. Their
//! text is written together, as a project's description is (ADR-0005).

use bento_api::{
    Doc, DocChange, Initiative, InitiativeChange, InitiativeStatus, NewDoc, NewInitiative, Project, ProjectChange,
    rules,
};
use rune::{Autofill, Color, El, ScrollSpec, TextEdit, Tx, col, icon, row, spacer, text_input};
use rune_kit::{MenuItem, MenuState};

use crate::blocks;
use crate::client::{Body, Failure};
use crate::drafts::Place;
use crate::icons;
use crate::projects::{
    LEAD, bar, chip, columns, failed, lead_photo, line, person_name, section_title, short_day, typed_day,
};
use crate::route::Route;
use crate::state::{State, request};
use crate::theme::{MINI, TITLE, Theme, UI, UI_MEDIUM, hue, radius};
use crate::ui::{Tone, empty_state, label, link, notice, small_button};

/// How the live connection names the description of an initiative, and the text of a doc.
pub const INITIATIVE: &str = "initiative:";
pub const DOC: &str = "doc:";
const TEXT: f32 = 720.0;

#[derive(Default)]
pub struct Initiatives {
    /// `None` until the server answers.
    pub list: Option<Vec<Initiative>>,
    pub error: Option<String>,
    pub open: Option<Initiative>,
    open_asked: u32,
    pub open_error: Option<String>,
    name: TextEdit,
    target: TextEdit,
    status_menu: MenuState,
    owner_menu: MenuState,
    /// The docs they see. `None` until the server answers.
    pub docs: Option<Vec<Doc>>,
    pub docs_error: Option<String>,
    pub doc: Option<Doc>,
    doc_asked: u32,
    pub doc_error: Option<String>,
    title: TextEdit,
    parent_menu: MenuState,
    /// The project page's menu of initiatives.
    pub project_menu: MenuState,
    /// They pressed delete once: the button asks again.
    deleting: bool,
}

/// The mark of an initiative, in the color of its status.
fn status_mark(t: &Theme, status: InitiativeStatus) -> El {
    let color = match status {
        InitiativeStatus::Planned | InitiativeStatus::Canceled => t.text_secondary,
        InitiativeStatus::Active => t.started,
        InitiativeStatus::Completed => t.ink(Color::srgb(hue::DONE)),
    };
    icon(&icons::INITIATIVE, 16.0).color(color).a11y_hidden()
}

fn status_name(status: InitiativeStatus) -> &'static str {
    match status {
        InitiativeStatus::Planned => t!("initiatives.status-planned"),
        InitiativeStatus::Active => t!("initiatives.status-active"),
        InitiativeStatus::Completed => t!("initiatives.status-completed"),
        InitiativeStatus::Canceled => t!("initiatives.status-canceled"),
    }
}

impl State {
    fn initiatives_path(&self) -> Option<String> {
        Some(format!("{}/initiatives", self.workspace_path()?))
    }

    fn docs_path(&self) -> Option<String> {
        Some(format!("{}/docs", self.workspace_path()?))
    }

    fn may_write(&self) -> bool {
        self.may_change_projects()
    }

    pub fn initiative_route(&self, id: &str) -> Option<Route> {
        let workspace = self.account()?.current()?.url_key.clone();
        Some(Route::Initiative { workspace, id: id.to_owned() })
    }

    pub fn doc_route(&self, id: &str) -> Option<Route> {
        let workspace = self.account()?.current()?.url_key.clone();
        Some(Route::Doc { workspace, id: id.to_owned() })
    }

    pub fn load_initiatives(&mut self) {
        let Some(path) = self.initiatives_path() else { return };
        self.get(&path, |s, list: Result<Vec<Initiative>, Failure>, _| match list {
            Ok(list) => (s.initiatives.list, s.initiatives.error) = (Some(list), None),
            Err(failure) => s.initiatives.error = Some(failure.message),
        });
    }

    pub fn know_initiatives(&mut self) {
        if self.initiatives.list.is_none() {
            self.load_initiatives();
        }
    }

    pub fn load_docs(&mut self) {
        let Some(path) = self.docs_path() else { return };
        self.get(&path, |s, list: Result<Vec<Doc>, Failure>, _| match list {
            Ok(list) => (s.initiatives.docs, s.initiatives.docs_error) = (Some(list), None),
            Err(failure) => s.initiatives.docs_error = Some(failure.message),
        });
    }

    /// What a page of initiatives or docs names besides: the projects, the people, and the other list.
    pub fn open_workspace_pages(&mut self) {
        self.load_ai(None);
        self.know_projects();
        if self.issues.people().is_empty() {
            self.load_people();
        }
        self.load_initiatives();
        self.load_docs();
    }

    /// After a change the live connection told: what is shown is read again.
    pub fn initiatives_changed(&mut self) {
        if self.initiatives.list.is_some() {
            self.load_initiatives();
        }
        if let Some(id) = self.initiatives.open.as_ref().map(|open| open.id.clone()) {
            self.read_initiative(id);
        }
    }

    pub fn docs_changed(&mut self) {
        if self.initiatives.docs.is_some() {
            self.load_docs();
        }
        if let Some(id) = self.initiatives.doc.as_ref().map(|doc| doc.id.clone()) {
            self.read_doc(id);
        }
    }

    pub fn open_initiative(&mut self, id: &str) {
        if self.initiatives.open.as_ref().is_none_or(|open| open.id != id) {
            self.initiatives.open = None;
            self.initiatives.deleting = false;
        }
        self.initiatives.open_error = None;
        self.open_workspace_pages();
        self.read_initiative(id.to_owned());
    }

    fn read_initiative(&mut self, id: String) {
        let Some(path) = self.initiatives_path() else { return };
        self.initiatives.open_asked = self.initiatives.open_asked.wrapping_add(1);
        let asked = self.initiatives.open_asked;
        self.get(&format!("{path}/{id}"), move |s, read: Result<Initiative, Failure>, tx| {
            if s.initiatives.open_asked != asked {
                return;
            }
            match read {
                Ok(initiative) => s.show_initiative(initiative, tx),
                Err(failure) if failure.status == 404 => s.show(Route::NotFound, tx),
                Err(failure) => s.initiatives.open_error = Some(failure.message),
            }
        });
    }

    /// Shows what the server has. What is being typed stays.
    fn show_initiative(&mut self, mut initiative: Initiative, tx: &mut Tx) {
        let name = format!("{INITIATIVE}{}", initiative.id);
        self.open_document(&name);
        initiative.description = self.written(&name).or(initiative.description);
        let page = &mut self.initiatives;
        let old = page.open.replace(initiative.clone());
        keep_typed(&mut page.name, &initiative.name, old.as_ref().map(|old| old.name.as_str()));
        let target = initiative.target_date.clone().unwrap_or_default();
        let before = old.as_ref().map(|old| old.target_date.clone().unwrap_or_default());
        keep_typed(&mut page.target, &target, before.as_deref());
        tx.set_title(format!("{} · Bento", initiative.name));
    }

    pub fn leave_initiative(&mut self) {
        if self.initiatives.open.is_none() {
            return;
        }
        if self.account().is_some() {
            self.save_initiative_name();
            self.save_initiative_target();
        }
        if let Some(id) = self.initiatives.open.take().map(|open| open.id) {
            self.leave_document(&format!("{INITIATIVE}{id}"));
        }
        self.initiatives.open_asked = self.initiatives.open_asked.wrapping_add(1);
    }

    fn create_initiative(&mut self) {
        let Some(path) = self.initiatives_path() else { return };
        let new = NewInitiative { name: t!("initiatives.untitled-initiative").into(), ..NewInitiative::default() };
        self.change(request("POST", &path, Body::json(&new)), |s, made: Result<Initiative, Failure>, tx| match made {
            Ok(made) => {
                s.load_initiatives();
                if let Some(to) = s.initiative_route(&made.id) {
                    s.go(to, tx);
                    tx.focus_when_shown("initiative-name", true);
                }
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    fn save_initiative(&mut self, change: &InitiativeChange) {
        let (Some(path), Some(open)) = (self.initiatives_path(), self.initiatives.open.as_ref()) else { return };
        let path = format!("{path}/{}", open.id);
        let asked = self.initiatives.open_asked;
        self.change(request("PATCH", &path, Body::json(change)), move |s, saved: Result<Initiative, Failure>, tx| {
            match saved {
                Ok(saved) if s.initiatives.open_asked == asked => {
                    s.notice = None;
                    s.show_initiative(saved, tx);
                }
                Ok(_) => {}
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn save_initiative_name(&mut self) {
        let Some(open) = self.initiatives.open.as_ref().filter(|_| self.may_write()) else { return };
        let text = self.initiatives.name.text.replace(['\r', '\n'], " ").trim().to_owned();
        if text == open.name {
            return;
        }
        if !rules::valid_title(&text) {
            return self.fail(rules::TITLE_INVALID);
        }
        self.save_initiative(&InitiativeChange { name: Some(text), ..InitiativeChange::default() });
    }

    fn save_initiative_target(&mut self) {
        let Some(open) = self.initiatives.open.as_ref().filter(|_| self.may_write()) else { return };
        let saved = open.target_date.clone().unwrap_or_default();
        if self.initiatives.target.text.trim() == saved {
            return;
        }
        match typed_day(&self.initiatives.target.text) {
            Ok(day) => {
                self.save_initiative(&InitiativeChange { target_date: Some(day), ..InitiativeChange::default() })
            }
            Err(message) => self.fail(message),
        }
    }

    fn delete_initiative(&mut self) {
        let (Some(path), Some(open)) = (self.initiatives_path(), self.initiatives.open.as_ref()) else { return };
        let path = format!("{path}/{}", open.id);
        self.client.send(request("DELETE", &path, Body::None), |s, gone, tx| match gone {
            Ok(_) => {
                s.load_initiatives();
                s.go(Route::Initiatives, tx);
                s.done(t!("initiatives.initiative-deleted"));
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    pub fn open_doc(&mut self, id: &str) {
        if self.initiatives.doc.as_ref().is_none_or(|doc| doc.id != id) {
            self.initiatives.doc = None;
            self.initiatives.deleting = false;
        }
        self.initiatives.doc_error = None;
        self.open_workspace_pages();
        self.read_doc(id.to_owned());
    }

    fn read_doc(&mut self, id: String) {
        let Some(path) = self.docs_path() else { return };
        self.initiatives.doc_asked = self.initiatives.doc_asked.wrapping_add(1);
        let asked = self.initiatives.doc_asked;
        self.get(&format!("{path}/{id}"), move |s, read: Result<Doc, Failure>, tx| {
            if s.initiatives.doc_asked != asked {
                return;
            }
            match read {
                Ok(doc) => s.show_doc(doc, tx),
                Err(failure) if failure.status == 404 => s.show(Route::NotFound, tx),
                Err(failure) => s.initiatives.doc_error = Some(failure.message),
            }
        });
    }

    fn show_doc(&mut self, mut doc: Doc, tx: &mut Tx) {
        let name = format!("{DOC}{}", doc.id);
        self.open_document(&name);
        doc.content = self.written(&name).or(doc.content);
        let page = &mut self.initiatives;
        let old = page.doc.replace(doc.clone());
        keep_typed(&mut page.title, &doc.title, old.as_ref().map(|old| old.title.as_str()));
        tx.set_title(format!("{} · Bento", doc.title));
    }

    pub fn leave_doc(&mut self) {
        if self.initiatives.doc.is_none() {
            return;
        }
        if self.account().is_some() {
            self.save_doc_title();
        }
        if let Some(id) = self.initiatives.doc.take().map(|doc| doc.id) {
            self.leave_document(&format!("{DOC}{id}"));
        }
        self.initiatives.doc_asked = self.initiatives.doc_asked.wrapping_add(1);
    }

    /// A new doc, of a project or an initiative or of neither, opened at once.
    pub fn create_doc(&mut self, project: Option<String>, initiative: Option<String>) {
        let title = t!("initiatives.untitled-doc").into();
        self.write_doc(&NewDoc { title, project, initiative, content: String::new() });
    }

    pub fn write_doc(&mut self, new: &NewDoc) {
        let Some(path) = self.docs_path() else { return };
        self.change(request("POST", &path, Body::json(new)), |s, made: Result<Doc, Failure>, tx| match made {
            Ok(made) => {
                // Made from a draft, it is in the doc now.
                s.drop_draft(&Place::Project);
                s.drop_draft(&Place::Cycle);
                s.load_docs();
                if let Some(to) = s.doc_route(&made.id) {
                    s.go(to, tx);
                    tx.focus_when_shown("doc-title", true);
                }
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    fn save_doc(&mut self, change: &DocChange) {
        let (Some(path), Some(doc)) = (self.docs_path(), self.initiatives.doc.as_ref()) else { return };
        let path = format!("{path}/{}", doc.id);
        let asked = self.initiatives.doc_asked;
        self.change(
            request("PATCH", &path, Body::json(change)),
            move |s, saved: Result<Doc, Failure>, tx| match saved {
                Ok(saved) if s.initiatives.doc_asked == asked => {
                    s.notice = None;
                    s.show_doc(saved, tx);
                }
                Ok(_) => {}
                Err(failure) => s.fail(failure.message),
            },
        );
    }

    fn save_doc_title(&mut self) {
        let Some(doc) = self.initiatives.doc.as_ref().filter(|_| self.may_write()) else { return };
        let text = self.initiatives.title.text.replace(['\r', '\n'], " ").trim().to_owned();
        if text == doc.title {
            return;
        }
        if !rules::valid_title(&text) {
            return self.fail(rules::TITLE_INVALID);
        }
        self.save_doc(&DocChange { title: Some(text), ..DocChange::default() });
    }

    fn delete_doc(&mut self) {
        let (Some(path), Some(doc)) = (self.docs_path(), self.initiatives.doc.as_ref()) else { return };
        let path = format!("{path}/{}", doc.id);
        self.client.send(request("DELETE", &path, Body::None), |s, gone, tx| match gone {
            Ok(_) => {
                s.load_docs();
                s.go(Route::Docs, tx);
                s.done(t!("initiatives.doc-deleted"));
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    /// Puts the open project in an initiative, or out.
    pub fn set_project_initiative(&mut self, initiative: Option<String>) {
        self.save_project(&ProjectChange { initiative: Some(initiative), ..ProjectChange::default() });
    }
}

/// Takes the saved text, unless they typed something else since the last one.
fn keep_typed(draft: &mut TextEdit, saved: &str, before: Option<&str>) {
    if draft.text != saved && before.is_none_or(|before| draft.text == before) {
        *draft = TextEdit::new(saved.to_owned());
    }
}

pub(crate) fn header(t: &Theme, title: &str, action: Option<El>) -> El {
    let mut header = row()
        .key("pages-header")
        .h(44.0)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .child(label(title.to_owned(), UI_MEDIUM, t.text).role("heading").level(1))
        .child(spacer());
    if let Some(action) = action {
        header = header.child(action);
    }
    header
}

pub(crate) fn page_frame(s: &State, t: &Theme, key: &str, header: El, body: El) -> El {
    let mut page = col().key(key.to_owned()).h_full().child(header).child(line(t, "pages-line"));
    if let Some(message) = &s.notice {
        page = page.child(col().px(16.0).pt(16.0).child(notice(t, message)));
    }
    page.child(body)
}

pub(crate) fn loading(t: &Theme, words: &'static str) -> El {
    col().grow(1.0).center().child(label(words, UI, t.text_secondary).role("status"))
}

pub(crate) fn list_of(key: &str, name: &str, rows: impl IntoIterator<Item = El>) -> El {
    col()
        .key(key.to_owned())
        .grow(1.0)
        .min_h(0.0)
        .py(4.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .role("list")
        .label(name.to_owned())
        .children(rows)
}

/// A list under the names of its columns. A phone keeps the last one alone.
fn with_columns(t: &Theme, names: &[(&str, f32)], list: El) -> El {
    let names = if crate::ui::compact() { names.last().map(std::slice::from_ref).unwrap_or_default() } else { names };
    col().grow(1.0).min_h(0.0).child(columns(t, names)).child(list)
}

pub(crate) fn row_line(t: &Theme) -> El {
    row().h(40.0).grow(1.0).min_w(0.0).px(16.0).gap(16.0).center_y().radius(radius::CONTROL).hover_fill(t.translucent)
}

/// A row of a list, as a link.
pub(crate) fn linked(line: El, key: String, words: String, to: Option<Route>) -> El {
    let line = row().key(key).h(44.0).px(8.0).center_y().label(words).child(line);
    let line = match to {
        Some(to) => link(line, to),
        None => line,
    };
    col().w_full().role("listitem").child(line)
}

fn percent(t: &Theme, progress: bento_api::Progress) -> El {
    row().w(92.0).gap(8.0).center_y().child(bar(t, progress, 48.0)).child(label(
        format!("{}%", progress.percent()),
        MINI.features("'tnum' 1"),
        t.text_secondary,
    ))
}

/// The list of initiatives, with how far their projects went.
pub fn list(s: &State, t: &Theme) -> El {
    let page = &s.initiatives;
    let create = |key: &str, name: &str| {
        s.may_write()
            .then(|| small_button(t, name, Tone::Primary).key(key.to_owned()).on_press(State::create_initiative))
    };
    let body = match &page.list {
        _ if page.error.is_some() => failed(t, page.error.as_deref().unwrap_or_default(), |s, _| s.load_initiatives()),
        None => loading(t, t!("initiatives.loading-initiatives")),
        Some(list) if list.is_empty() => empty_state(
            t,
            &icons::INITIATIVE,
            t!("initiatives.no-initiatives"),
            t!("initiatives.no-initiatives-help"),
            create("initiatives-empty-new", t!("initiatives.create-initiative")),
        ),
        Some(list) => with_columns(
            t,
            &[
                (t!("common.status"), 72.0),
                (t!("common.owner"), LEAD),
                (t!("initiatives.target-date"), 72.0),
                (t!("initiatives.projects-title"), 72.0),
                (t!("projects.progress"), 92.0),
            ],
            list_of(
                "initiatives-list",
                t!("initiatives.initiatives"),
                list.iter().map(|initiative| {
                    let count = initiative.projects.len();
                    let projects = tn!("initiatives.projects", count);
                    let target = initiative.target_date.as_deref().map(short_day).unwrap_or_default();
                    let mut line = row_line(t)
                        .child(status_mark(t, initiative.status))
                        .child(label(initiative.name.clone(), UI_MEDIUM, t.text).truncate().grow(1.0).min_w(0.0));
                    // A phone shows the name and how far it went; the rest is on its page.
                    if !crate::ui::compact() {
                        line = line
                            .child(label(status_name(initiative.status), MINI, t.text_secondary).w(72.0))
                            .child(row().w(LEAD).child(lead_photo(s, t, initiative.owner.as_deref())))
                            .child(label(target.clone(), MINI, t.text_secondary).w(72.0))
                            .child(label(projects.clone(), MINI, t.text_secondary).w(72.0));
                    }
                    let line = line.child(percent(t, initiative.progress));
                    let mut words = format!("{}, {}", initiative.name, status_name(initiative.status));
                    if !target.is_empty() {
                        words = t!("initiatives.row-target", words = words, target = target);
                    }
                    let words = t!(
                        "initiatives.row",
                        words = words,
                        projects = projects,
                        percent = initiative.progress.percent()
                    );
                    linked(line, format!("initiative-{}", initiative.id), words, s.initiative_route(&initiative.id))
                }),
            ),
        ),
    };
    page_frame(
        s,
        t,
        "initiatives",
        header(t, t!("initiatives.initiatives"), create("initiatives-new", t!("initiatives.new-initiative"))),
        body,
    )
}

/// What a doc belongs to, in words.
fn parent_name(s: &State, doc: &Doc) -> String {
    // The open project counts too: opened by its link, the list of projects may not be read yet.
    let mut known = s.projects.list.iter().flatten().chain(s.projects.open.as_ref());
    let project = doc.project.as_ref().and_then(|id| known.find(|p| p.id == *id));
    let initiative = doc.initiative.as_ref().and_then(|id| s.initiatives.list.iter().flatten().find(|i| i.id == *id));
    match (project, initiative) {
        (Some(project), _) => project.name.clone(),
        (None, Some(initiative)) => initiative.name.clone(),
        _ => String::new(),
    }
}

fn doc_rows<'a>(s: &'a State, t: &'a Theme, docs: impl Iterator<Item = &'a Doc> + 'a) -> impl Iterator<Item = El> + 'a {
    docs.map(move |doc| {
        let parent = parent_name(s, doc);
        let changed = doc.updated_at.get(..10).map(short_day).unwrap_or_default();
        let mut line = row_line(t)
            .child(icon(&icons::DOC, 16.0).color(t.text_secondary).a11y_hidden())
            .child(label(doc.title.clone(), UI_MEDIUM, t.text).truncate().grow(1.0).min_w(0.0));
        if !crate::ui::compact() {
            line = line.child(label(parent.clone(), MINI, t.text_secondary).truncate().w(160.0));
        }
        let line = line.child(label(changed.clone(), MINI, t.text_secondary).w(72.0));
        let mut words = doc.title.clone();
        if !parent.is_empty() {
            words = t!("initiatives.doc-row-parent", words = words, parent = parent);
        }
        linked(
            line,
            format!("doc-{}", doc.id),
            t!("initiatives.doc-row", words = words, changed = changed),
            s.doc_route(&doc.id),
        )
    })
}

/// The docs of the workspace they see, the last changed first.
pub fn docs(s: &State, t: &Theme) -> El {
    let page = &s.initiatives;
    let create = |key: &str, name: &str| {
        s.may_write().then(|| {
            small_button(t, name, Tone::Primary).key(key.to_owned()).on_press(|s: &mut State| s.create_doc(None, None))
        })
    };
    let body = match &page.docs {
        _ if page.docs_error.is_some() => {
            failed(t, page.docs_error.as_deref().unwrap_or_default(), |s, _| s.load_docs())
        }
        None => loading(t, t!("initiatives.loading-docs")),
        Some(list) if list.is_empty() => empty_state(
            t,
            &icons::DOC,
            t!("initiatives.no-docs"),
            t!("initiatives.no-docs-help"),
            create("docs-empty-new", t!("initiatives.create-doc")),
        ),
        Some(list) => with_columns(
            t,
            &[(t!("initiatives.belongs-to"), 160.0), (t!("initiatives.changed"), 72.0)],
            list_of("docs-list", t!("initiatives.docs"), doc_rows(s, t, list.iter())),
        ),
    };
    page_frame(s, t, "docs", header(t, t!("initiatives.docs"), create("docs-new", t!("initiatives.new-doc"))), body)
}

/// The docs of a project or an initiative, under its description, with a button for a new one.
pub fn docs_of(s: &State, t: &Theme, project: Option<&str>, initiative: Option<&str>) -> El {
    let mine = s.initiatives.docs.iter().flatten().filter(|doc| {
        (project.is_some() && doc.project.as_deref() == project)
            || (initiative.is_some() && doc.initiative.as_deref() == initiative)
    });
    let rows: Vec<El> = doc_rows(s, t, mine).collect();
    let mut head = row().w_full().center_y().child(section_title(t, t!("initiatives.docs"))).child(spacer());
    if s.may_write() {
        let (project, initiative) = (project.map(str::to_owned), initiative.map(str::to_owned));
        let new = small_button(t, t!("initiatives.new-doc"), Tone::Secondary).key("docs-of-new");
        head = head.child(new.on_press(move |s: &mut State| s.create_doc(project.clone(), initiative.clone())));
    }
    let body = if rows.is_empty() {
        label(t!("initiatives.no-docs-short"), UI, t.text_tertiary).key("docs-of-none")
    } else {
        col().key("docs-of-list").role("list").label(t!("initiatives.docs")).children(rows)
    };
    col().key("docs-of").w_full().gap(8.0).child(head).child(body)
}

fn name_input(t: &Theme, value: &TextEdit, key: &str, name: &str, save: fn(&mut State)) -> El {
    text_input(value, TITLE)
        .single_line()
        .key(key.to_owned())
        .label(name.to_owned())
        .w_full()
        .py(4.0)
        .max_len(255)
        .autofill(Autofill::Off)
        .color(t.title)
        .caret_color(t.title)
        .on_submit(move |s: &mut State, _: &mut Tx| save(s))
        .on_focus_change(move |s: &mut State, on, _: &mut Tx| {
            if !on {
                save(s);
            }
        })
}

/// Deletes on the second press.
fn delete_button(s: &State, t: &Theme, key: &str, then: fn(&mut State)) -> El {
    if s.initiatives.deleting {
        let sure = small_button(t, t!("initiatives.delete-for-good"), Tone::Danger).key(format!("{key}-sure"));
        let keep = small_button(t, t!("initiatives.keep"), Tone::Ghost).key(format!("{key}-keep"));
        row()
            .gap(6.0)
            .child(keep.on_press(|s: &mut State| s.initiatives.deleting = false))
            .child(sure.on_press(move |s: &mut State| then(s)))
    } else {
        let delete = small_button(t, t!("initiatives.delete"), Tone::Ghost).key(key.to_owned());
        row().child(delete.on_press(|s: &mut State| s.initiatives.deleting = true))
    }
}

fn crumb(t: &Theme, name: &str, to: Route, key: &str) -> El {
    link(label(name.to_owned(), UI_MEDIUM, t.text_secondary).key(key.to_owned()).py(2.5), to)
}

/// The page of an initiative: its name, status, owner and target date, its description, its projects and docs.
pub fn page(s: &State, t: &Theme, window: (f32, f32), layer: &mut Vec<El>) -> El {
    let Some(initiative) = &s.initiatives.open else {
        let body = match &s.initiatives.open_error {
            Some(error) => failed(t, error, |s, _| {
                if let Route::Initiative { id, .. } = s.route.clone() {
                    s.open_initiative(&id);
                }
            }),
            None => loading(t, t!("initiatives.loading-initiative")),
        };
        return col().key("initiative-page").h_full().child(body);
    };
    let editable = s.may_write();
    let mut head = row()
        .key("initiative-header")
        .h(44.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(crumb(t, t!("initiatives.initiatives"), Route::Initiatives, "initiative-crumb"))
        .child(crate::ui::chevron(t))
        .child(label(initiative.name.clone(), UI_MEDIUM, t.text).truncate())
        .child(spacer());
    if editable {
        head = head.child(delete_button(s, t, "initiative-delete", State::delete_initiative));
    }
    let room = crate::ui::main_width(window) - 48.0;
    let mut content = col().key("initiative-text").w(TEXT.min(room)).gap(20.0);
    if let Some(message) = &s.notice {
        content = content.child(notice(t, message).mb(0.0));
    }
    content = content.child(if editable {
        name_input(
            t,
            &s.initiatives.name,
            "initiative-name",
            t!("initiatives.initiative-name"),
            State::save_initiative_name,
        )
        .on_edit(|s: &mut State| &mut s.initiatives.name)
    } else {
        label(initiative.name.clone(), TITLE, t.title).wrap().key("initiative-name").role("heading").level(2)
    });
    content = content.child(properties(s, t, initiative, editable, layer));
    let progress = initiative.progress;
    let summary = t!(
        "initiatives.progress",
        percent = progress.percent(),
        completed = progress.completed,
        issues = progress.issues
    );
    content = content.child(
        row().key("initiative-progress").gap(12.0).center_y().child(bar(t, progress, 160.0)).child(label(
            summary,
            MINI,
            t.text_secondary,
        )),
    );
    let name = format!("{INITIATIVE}{}", initiative.id);
    let text = initiative.description.as_deref().unwrap_or_default();
    content = content
        .child(section_title(t, t!("common.description")))
        .child(blocks::view(s, t, &name, text, editable))
        .child(projects_of(s, t, initiative))
        .child(docs_of(s, t, None, Some(&initiative.id)));
    let body = col()
        .key("initiative-page")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec { stick_bottom: false })
        .focusable(true)
        .role("region")
        .label(initiative.name.clone())
        .child(row().w_full().justify_center().px(24.0).pt(32.0).pb(64.0).child(content));
    col().h_full().child(head).child(line(t, "initiative-header-line")).child(body)
}

fn properties(s: &State, t: &Theme, initiative: &Initiative, editable: bool, layer: &mut Vec<El>) -> El {
    let owner = person_name(s, initiative.owner.as_deref());
    let owner_chip = chip(
        t,
        lead_photo(s, t, initiative.owner.as_deref()),
        owner.clone().unwrap_or(t!("common.owner").into()),
        owner.is_some(),
    );
    let status_chip = chip(
        t,
        icon(&icons::INITIATIVE, 14.0).color(t.text_secondary).a11y_hidden(),
        status_name(initiative.status),
        true,
    );
    let group =
        row().key("initiative-properties").role("group").label(t!("initiatives.properties")).gap(6.0).flex_wrap();
    if !editable {
        let target = initiative
            .target_date
            .as_deref()
            .map_or(t!("initiatives.no-target-date").into(), |d| t!("initiatives.target", day = short_day(d)));
        let date = chip(
            t,
            icon(&icons::CALENDAR, 14.0).color(t.text_secondary).a11y_hidden(),
            target,
            initiative.target_date.is_some(),
        );
        return group.child(status_chip).child(owner_chip).child(date);
    }
    let mut status = crate::ui::menu("initiative-status-menu")
        .label(t!("common.status"))
        .gutter(4.0)
        .min_width(180.0)
        .open_state(&s.initiatives.status_menu, |s: &mut State| &mut s.initiatives.status_menu);
    for choice in InitiativeStatus::ALL {
        let item =
            MenuItem::new(status_name(choice)).key(format!("initiative-status-{}", choice.name().to_lowercase()));
        status = status.item(item.on_select(move |s: &mut State| {
            s.save_initiative(&InitiativeChange { status: Some(choice), ..InitiativeChange::default() });
        }));
    }
    let status = status.trigger(status_chip.key("initiative-status-button")).build(&t.kit, layer);
    let mut owners = crate::ui::menu("initiative-owner-menu")
        .label(t!("common.owner"))
        .gutter(4.0)
        .min_width(200.0)
        .open_state(&s.initiatives.owner_menu, |s: &mut State| &mut s.initiatives.owner_menu)
        .item(MenuItem::new(t!("initiatives.no-owner")).key("initiative-owner-none").on_select(|s: &mut State| {
            s.save_initiative(&InitiativeChange { owner: Some(None), ..InitiativeChange::default() });
        }));
    for person in s.issues.people().into_iter().filter(|person| person.user.is_some()) {
        let id = person.id.clone();
        let item = MenuItem::new(person.name.clone()).key(format!("initiative-owner-{id}"));
        owners = owners.item(item.on_select(move |s: &mut State| {
            s.save_initiative(&InitiativeChange { owner: Some(Some(id.clone())), ..InitiativeChange::default() });
        }));
    }
    let owners = owners.trigger(owner_chip.key("initiative-owner-button")).build(&t.kit, layer);
    let target = crate::projects::typed_chip(
        t,
        "initiative-target",
        t!("initiatives.target-date"),
        &s.initiatives.target,
        |input| {
            input
                .on_edit(|s: &mut State| &mut s.initiatives.target)
                .on_submit(|s: &mut State, _: &mut Tx| s.save_initiative_target())
                .on_focus_change(|s: &mut State, on, _: &mut Tx| {
                    if !on {
                        s.save_initiative_target();
                    }
                })
        },
    );
    group.child(status).child(owners).child(target)
}

/// The projects of an initiative that they see, with their progress.
fn projects_of(s: &State, t: &Theme, initiative: &Initiative) -> El {
    let known = s.projects.list.iter().flatten();
    let mine: Vec<&Project> = known.filter(|p| initiative.projects.contains(&p.id)).collect();
    let rows: Vec<El> = mine
        .iter()
        .map(|project| {
            let line = row_line(t)
                .child(crate::projects::mark(t, &project.color, 16.0))
                .child(label(project.name.clone(), UI_MEDIUM, t.text).truncate().grow(1.0).min_w(0.0))
                .child(percent(t, project.progress));
            let words = t!("initiatives.project-row", name = project.name, percent = project.progress.percent());
            linked(line, format!("initiative-project-{}", project.id), words, s.project_route(&project.id, false))
        })
        .collect();
    let body = if rows.is_empty() {
        label(t!("initiatives.no-projects"), UI, t.text_tertiary).wrap().key("initiative-projects-none")
    } else {
        col().key("initiative-projects-list").role("list").label(t!("initiatives.projects-title")).children(rows)
    };
    col()
        .key("initiative-projects")
        .w_full()
        .gap(8.0)
        .child(section_title(t, t!("initiatives.projects-title")))
        .child(body)
}

/// The page of a doc: its title, what it belongs to, and its text.
pub fn doc(s: &State, t: &Theme, window: (f32, f32), layer: &mut Vec<El>) -> El {
    let Some(doc) = &s.initiatives.doc else {
        let body = match &s.initiatives.doc_error {
            Some(error) => failed(t, error, |s, _| {
                if let Route::Doc { id, .. } = s.route.clone() {
                    s.open_doc(&id);
                }
            }),
            None => loading(t, t!("initiatives.loading-doc")),
        };
        return col().key("doc-page").h_full().child(body);
    };
    let editable = s.may_write();
    let mut head = row()
        .key("doc-header")
        .h(44.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(crumb(t, t!("initiatives.docs"), Route::Docs, "doc-crumb"))
        .child(crate::ui::chevron(t))
        .child(label(doc.title.clone(), UI_MEDIUM, t.text).truncate())
        .child(spacer());
    if editable {
        head = head.child(delete_button(s, t, "doc-delete", State::delete_doc));
    }
    let room = crate::ui::main_width(window) - 48.0;
    let mut content = col().key("doc-text").w(TEXT.min(room)).gap(16.0);
    if let Some(message) = &s.notice {
        content = content.child(notice(t, message).mb(0.0));
    }
    content = content.child(if editable {
        name_input(t, &s.initiatives.title, "doc-title", t!("initiatives.title"), State::save_doc_title)
            .on_edit(|s: &mut State| &mut s.initiatives.title)
    } else {
        label(doc.title.clone(), TITLE, t.title).wrap().key("doc-title").role("heading").level(2)
    });
    content = content.child(parent_chip(s, t, doc, editable, layer));
    let name = format!("{DOC}{}", doc.id);
    let text = doc.content.as_deref().unwrap_or_default();
    content = content.child(blocks::view(s, t, &name, text, editable));
    let body = col()
        .key("doc-page")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec { stick_bottom: false })
        .focusable(true)
        .role("region")
        .label(doc.title.clone())
        .child(row().w_full().justify_center().px(24.0).pt(32.0).pb(64.0).child(content));
    col().h_full().child(head).child(line(t, "doc-header-line")).child(body)
}

/// What the doc belongs to, which a menu changes.
fn parent_chip(s: &State, t: &Theme, doc: &Doc, editable: bool, layer: &mut Vec<El>) -> El {
    let parent = parent_name(s, doc);
    let glyph = match (&doc.project, &doc.initiative) {
        (Some(_), _) => &icons::PROJECTS,
        (None, Some(_)) => &icons::INITIATIVE,
        (None, None) => &icons::WORKSPACE,
    };
    let words = if parent.is_empty() { t!("initiatives.whole-workspace").to_owned() } else { parent };
    let mark = icon(glyph, 14.0).color(t.text_secondary).a11y_hidden();
    let chip = chip(t, mark, words, doc.project.is_some() || doc.initiative.is_some());
    if !editable {
        return row().key("doc-parent").child(chip);
    }
    let mut menu = crate::ui::menu("doc-parent-menu")
        .label(t!("initiatives.belongs-to"))
        .gutter(4.0)
        .min_width(220.0)
        .open_state(&s.initiatives.parent_menu, |s: &mut State| &mut s.initiatives.parent_menu)
        .item(MenuItem::new(t!("initiatives.whole-workspace")).key("doc-parent-none").on_select(|s: &mut State| {
            s.save_doc(&DocChange { project: Some(None), initiative: Some(None), ..DocChange::default() });
        }));
    for initiative in s.initiatives.list.iter().flatten() {
        let id = initiative.id.clone();
        let item = MenuItem::new(initiative.name.clone()).key(format!("doc-parent-initiative-{id}"));
        menu = menu.item(item.on_select(move |s: &mut State| {
            s.save_doc(&DocChange { initiative: Some(Some(id.clone())), ..DocChange::default() });
        }));
    }
    for project in s.projects.list.iter().flatten() {
        let id = project.id.clone();
        let item = MenuItem::new(project.name.clone()).key(format!("doc-parent-project-{id}"));
        menu = menu.item(item.on_select(move |s: &mut State| {
            s.save_doc(&DocChange { project: Some(Some(id.clone())), ..DocChange::default() });
        }));
    }
    row().key("doc-parent").child(menu.trigger(chip.key("doc-parent-button")).build(&t.kit, layer))
}

/// The chip of the project page that puts it in an initiative.
pub fn project_chip(s: &State, t: &Theme, project: &Project, editable: bool, layer: &mut Vec<El>) -> El {
    let current = project.initiative.as_ref().and_then(|id| s.initiatives.list.iter().flatten().find(|i| i.id == *id));
    let words = current.map_or_else(|| t!("initiatives.initiative").to_owned(), |i| i.name.clone());
    let chip = chip(t, icon(&icons::INITIATIVE, 14.0).color(t.text_secondary).a11y_hidden(), words, current.is_some());
    if !editable {
        return chip.key("project-initiative");
    }
    let mut menu = crate::ui::menu("project-initiative-menu")
        .label(t!("initiatives.initiative"))
        .gutter(4.0)
        .min_width(220.0)
        .open_state(&s.initiatives.project_menu, |s: &mut State| &mut s.initiatives.project_menu)
        .item(MenuItem::new(t!("initiatives.no-initiative")).key("project-initiative-none").on_select(
            |s: &mut State| {
                s.set_project_initiative(None);
            },
        ));
    for initiative in s.initiatives.list.iter().flatten() {
        let id = initiative.id.clone();
        let item = MenuItem::new(initiative.name.clone()).key(format!("project-initiative-{id}"));
        menu = menu.item(item.on_select(move |s: &mut State| s.set_project_initiative(Some(id.clone()))));
    }
    menu.trigger(chip.key("project-initiative-button")).build(&t.kit, layer)
}
