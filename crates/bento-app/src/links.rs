//! The parent, sub-issues and relations of the open issue.

use bento_api::{Issue, IssueChange, IssueLinks, NewRelation, RelationKind};
use rune::{Autofill, El, Key, KeyEvent, TextEdit, Tx, col, row, text_input};
use rune_kit::{MenuItem, MenuState};

use crate::client::{Body, Failure};
use crate::drafts::{self, Place};
use crate::icons;
use crate::list::state_icon;
use crate::state::{State, request};
use crate::theme::{MINI, SECTION, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{icon_button, label, link};

/// What the form links the open issue to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Linking {
    Parent,
    Relation(RelationKind),
}

impl Linking {
    const ALL: [Self; 6] = [
        Self::Parent,
        Self::Relation(RelationKind::Blocks),
        Self::Relation(RelationKind::BlockedBy),
        Self::Relation(RelationKind::Relates),
        Self::Relation(RelationKind::Duplicates),
        Self::Relation(RelationKind::DuplicatedBy),
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Parent => t!("links.parent-issue"),
            Self::Relation(kind) => kind_name(kind),
        }
    }
}

pub fn kind_name(kind: RelationKind) -> &'static str {
    match kind {
        RelationKind::Blocks => t!("links.blocks"),
        RelationKind::BlockedBy => t!("links.blocked-by"),
        RelationKind::Relates => t!("links.related-to"),
        RelationKind::Duplicates => t!("links.duplicate-of"),
        RelationKind::DuplicatedBy => t!("links.duplicated-by"),
    }
}

#[derive(Default)]
pub struct Links {
    pub links: IssueLinks,
    pub menu: MenuState,
    /// What the identifier being typed will be.
    pub form: Option<Linking>,
    pub typed: TextEdit,
}

impl Links {
    /// Whether a change to this issue changes what is shown.
    pub fn shows(&self, id: &str) -> bool {
        let links = &self.links;
        let related = links.relations.iter().map(|related| &related.issue);
        links.parent.iter().chain(&links.children).chain(related).any(|issue| issue.id == id)
    }
}

impl State {
    /// Its links, and its attachments and criteria with them.
    pub fn load_links(&mut self) {
        self.load_attachments();
        self.load_code();
        self.load_criteria();
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let (path, id) = (format!("{workspace}/issues/{}/links", issue.id), issue.id.clone());
        self.get(&path, move |s, links: Result<IssueLinks, Failure>, _| s.show_links(&id, links));
    }

    fn show_links(&mut self, id: &str, links: Result<IssueLinks, Failure>) {
        if self.detail.issue().is_none_or(|issue| issue.id != id) {
            return;
        }
        match links {
            Ok(links) => {
                let teams: Vec<String> = links.relations.iter().map(|related| related.issue.team.clone()).collect();
                self.load_states(teams);
                self.detail.links.links = links;
            }
            Err(failure) => self.fail(failure.message),
        }
    }

    fn open_link_form(&mut self, linking: Linking, tx: &mut Tx) {
        self.detail.links.form = Some(linking);
        self.detail.links.typed = TextEdit::default();
        tx.focus_when_shown("link-issue", true);
    }

    /// Sends what was typed, an identifier such as `ENG-12`.
    fn save_link(&mut self) {
        let Some(linking) = self.detail.links.form else { return };
        let other = self.detail.links.typed.text.trim().to_owned();
        if other.is_empty() {
            return;
        }
        match linking {
            Linking::Parent => self.save(&IssueChange { parent: Some(Some(other)), ..IssueChange::default() }),
            Linking::Relation(kind) => self.relate(Some(NewRelation { kind, issue: other }), None),
        }
        self.detail.links.form = None;
    }

    /// Adds `new`, or takes `off` off: `(kind, id of the other issue)`.
    pub(crate) fn relate(&mut self, new: Option<NewRelation>, off: Option<(RelationKind, String)>) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let path = format!("{workspace}/issues/{}/relations", issue.id);
        let id = issue.id.clone();
        let sent = match (new, off) {
            (Some(new), _) => request("POST", &path, Body::json(&new)),
            (None, Some((kind, other))) => request("DELETE", &format!("{path}/{}/{other}", kind.name()), Body::None),
            (None, None) => return,
        };
        self.change(sent, move |s, links: Result<IssueLinks, Failure>, _| {
            if links.is_ok() {
                s.notice = None;
            }
            s.show_links(&id, links);
        });
    }
}

/// An issue it is linked to: its state, identifier and title, a link to it, and maybe a button to unlink it.
fn line(s: &State, t: &Theme, issue: &Issue, key: String, off: Option<El>) -> El {
    let mark = match s.issues.state(issue) {
        Some(state) => state_icon(t, state.category, &state.color),
        None => row().size(14.0, 14.0),
    };
    let words = row()
        .gap(8.0)
        .center_y()
        .grow(1.0)
        .min_w(0.0)
        .h(24.0)
        .label(format!("{} {}", issue.identifier, issue.title))
        .child(mark)
        .child(label(issue.identifier.clone(), UI, t.text_secondary))
        .child(label(issue.title.clone(), UI_MEDIUM, t.text).truncate().grow(1.0).min_w(0.0));
    let words = match s.issue_route(issue) {
        Some(route) => link(words, route),
        None => words,
    };
    let line = row().key(key).h(32.0).px(8.0).gap(8.0).center_y().radius(radius::CONTROL).hover_fill(t.tertiary_hover);
    line.role("listitem").child(words).children(off)
}

fn unlink(t: &Theme, name: String, key: String) -> El {
    icon_button(t, &icons::CLOSE, &name).key(key).hover_fill(t.tertiary_hover)
}

/// Above the title: the issue it is a sub-issue of.
pub fn parent(s: &State, t: &Theme, editable: bool) -> Option<El> {
    let parent = s.detail.links.links.parent.as_ref()?;
    let off = editable.then(|| {
        unlink(t, t!("links.remove-parent", issue = parent.identifier), "unlink-parent".into())
            .on_press(|s: &mut State| s.save(&IssueChange { parent: Some(None), ..IssueChange::default() }))
    });
    let line = line(s, t, parent, "link-parent".into(), off).ml(-8.0);
    Some(col().gap(2.0).child(label(t!("links.sub-issue-of"), MINI, t.text_secondary)).child(line))
}

/// What the activity says of a relation, such as `blocked by`.
pub fn phrase(kind: RelationKind) -> &'static str {
    match kind {
        RelationKind::Blocks => t!("links.phrase-blocking"),
        RelationKind::BlockedBy => t!("links.phrase-blocked-by"),
        RelationKind::Relates => t!("links.phrase-related-to"),
        RelationKind::Duplicates => t!("links.phrase-duplicate-of"),
        RelationKind::DuplicatedBy => t!("links.phrase-duplicated-by"),
    }
}

/// Under the description: the sub-issues and relations, and what links more.
pub fn view(s: &State, t: &Theme, issue: &Issue, editable: bool, layer: &mut Vec<El>) -> El {
    let page = &s.detail.links;
    let links = &page.links;
    let mut lines = col().key("links").gap(2.0).role("list").label(t!("links.links"));
    for related in &links.relations {
        let (kind, other) = (related.kind, related.issue.id.clone());
        let off = editable.then(|| {
            let name =
                t!("links.remove-relation", kind = kind_name(kind).to_lowercase(), issue = related.issue.identifier);
            unlink(t, name, format!("unlink-{}-{other}", kind.name()))
                .on_press(move |s: &mut State| s.relate(None, Some((kind, other.clone()))))
        });
        let key = format!("link-{}-{}", kind.name(), related.issue.id);
        lines = lines.child(label(kind_name(kind), MINI, t.text_secondary).px(8.0).pt(4.0));
        lines = lines.child(line(s, t, &related.issue, key, off));
    }
    let mut children = col().key("sub-issues").gap(2.0).role("list").label(t!("links.sub-issues"));
    for child in &links.children {
        children = children.child(line(s, t, child, format!("sub-issue-{}", child.id), None));
    }
    let count = links.children.len();
    let mut heading =
        row().gap(8.0).center_y().child(label(t!("links.sub-issues"), SECTION, t.title).role("heading").level(2));
    if count > 0 {
        heading = heading.child(label(count.to_string(), MINI, t.text_secondary));
    }
    let mut section = col().w_full().gap(8.0);
    if editable {
        let add =
            icon_button(t, &icons::PLUS, t!("links.add-sub-issue")).key("add-sub-issue").hover_fill(t.tertiary_hover);
        let parent = (issue.id.clone(), issue.team.clone(), issue.identifier.clone());
        heading = heading
            .child(rune::el().grow(1.0))
            .children(drafts::button(s, t, Place::Split))
            .child(add.on_press(move |s: &mut State, tx: &mut Tx| s.compose_sub_issue(parent.clone(), tx)));
        let menu = Linking::ALL.into_iter().fold(
            crate::ui::menu("link-menu")
                .label(t!("links.add-link"))
                .gutter(4.0)
                .min_width(200.0)
                .open_state(&page.menu, |s: &mut State| &mut s.detail.links.menu),
            |menu, linking| {
                let item = MenuItem::new(format!("{}…", linking.name())).key(format!("link-as-{}", key_of(linking)));
                menu.item(item.on_select_tx(move |s: &mut State, tx: &mut Tx| s.open_link_form(linking, tx)))
            },
        );
        let trigger =
            icon_button(t, &icons::LINK, t!("links.add-link")).key("link-button").hover_fill(t.tertiary_hover);
        heading = heading.child(menu.trigger(trigger).build(&t.kit, layer));
    }
    section = section.child(heading).children(drafts::panel(s, t, &Place::Split));
    if count > 0 {
        section = section.child(children);
    }
    section = section.child(lines);
    if let Some(linking) = page.form.filter(|_| editable) {
        let field = text_input(&page.typed, UI)
            .single_line()
            .key("link-issue")
            .label(t!("links.identifier-label", kind = linking.name()))
            .w_full()
            .py(2.5)
            .autofill(Autofill::Off)
            .color(t.text)
            .caret_color(t.accent)
            .placeholder(t!("links.identifier-placeholder", kind = linking.name()), t.text_tertiary)
            .on_edit(|s: &mut State| &mut s.detail.links.typed)
            .on_submit(|s: &mut State, _: &mut Tx| s.save_link())
            .on_input_key(|s: &mut State, event: &KeyEvent, _: &mut Tx| {
                let escape = event.key == Key::Escape;
                if escape {
                    s.detail.links.form = None;
                }
                escape
            });
        let boxed =
            row().h(32.0).px(8.0).radius(radius::CONTROL).border(1.0, t.border).focus_within_ring(1.0, -1.0, t.accent);
        section = section.child(boxed.center_y().child(field));
    }
    section
}

fn key_of(linking: Linking) -> &'static str {
    match linking {
        Linking::Parent => "parent",
        Linking::Relation(kind) => kind.name(),
    }
}
