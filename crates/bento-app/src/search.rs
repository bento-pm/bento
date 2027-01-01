//! The search page: issues, projects, docs and initiatives by their words, the best first (ADR-0057). Its words are in
//! its URL. The palette shows the first results of the same search.

use bento_api::{SearchKind, SearchPage, SearchResult};
use rune::{Autofill, El, TextEdit, Tx, icon, row, text_input};

use crate::client::Failure;
use crate::icons;
use crate::initiatives::{header, linked, list_of, loading, page_frame, row_line};
use crate::list::state_icon;
use crate::palette::{SEARCH_MAX, encode};
use crate::preference;
use crate::projects::failed;
use crate::route::Route;
use crate::state::State;
use crate::theme::{MINI, PROMPT, Theme, UI_MEDIUM};
use crate::ui::{Tone, empty_state, label, small_button};

const QUERY: &str = "search-query";

#[derive(Default)]
pub struct Search {
    query: TextEdit,
    /// What `found` answers to, trimmed.
    searched: String,
    /// `None` until the server answers.
    found: Option<Vec<SearchResult>>,
    next: Option<String>,
    error: Option<String>,
    asking_more: bool,
}

impl State {
    pub fn open_search(&mut self, words: &str, tx: &mut Tx) {
        if self.search.query.text.trim() != words.trim() {
            self.search.query = TextEdit::new(words.to_owned());
        }
        // The marks of the projects found.
        self.know_projects();
        self.find();
        tx.focus_when_shown(QUERY, false);
    }

    /// Asks for what holds the words typed. What was found stays until the answer.
    // shortcut: one request a key typed, as the palette; wait for a pause in the typing if the server feels it.
    fn find(&mut self) {
        let words = self.search.query.text.trim().to_owned();
        self.search.error = None;
        if words.is_empty() || words.chars().count() > SEARCH_MAX {
            self.search = Search { query: std::mem::take(&mut self.search.query), ..Search::default() };
            return;
        }
        self.ask(words, None);
    }

    fn ask(&mut self, words: String, before: Option<String>) {
        let Some(workspace) = self.workspace_path() else { return };
        let mut path = format!("{workspace}/search/all?q={}", encode(&words));
        if let Some(before) = &before {
            path = format!("{path}&before={before}");
        }
        self.get(&path, move |s, page: Result<SearchPage, Failure>, _| {
            // They typed on, or went to another workspace, or the page that follows is no longer the next one.
            if s.search.query.text.trim() != words
                || s.workspace_path() != Some(workspace)
                || (before.is_some() && (s.search.searched != words || s.search.next != before))
            {
                return;
            }
            let more = before.is_some();
            s.search.asking_more = false;
            match page {
                Ok(SearchPage { mut results, next }) => {
                    if more && let Some(mut shown) = s.search.found.take() {
                        shown.append(&mut results);
                        results = shown;
                    }
                    (s.search.found, s.search.next, s.search.searched) = (Some(results), next, words);
                }
                Err(failure) if more => s.fail(failure.message),
                Err(failure) => s.search.error = Some(failure.message),
            }
        });
    }

    fn find_more(&mut self) {
        if !self.search.asking_more && self.search.next.is_some() {
            self.search.asking_more = true;
            self.ask(self.search.searched.clone(), self.search.next.clone());
        }
    }
}

pub fn kind_name(kind: SearchKind) -> &'static str {
    match kind {
        SearchKind::Issue => t!("route.issue"),
        SearchKind::Project => t!("common.project"),
        SearchKind::Doc => t!("search.doc"),
        SearchKind::Initiative => t!("initiatives.initiative"),
    }
}

/// Unlike that of any other result.
pub fn key(found: &SearchResult) -> String {
    let kind = match found.kind {
        SearchKind::Issue => "issue",
        SearchKind::Project => "project",
        SearchKind::Doc => "doc",
        SearchKind::Initiative => "initiative",
    };
    format!("{kind}-{}", found.id)
}

pub fn name(found: &SearchResult) -> String {
    match &found.identifier {
        Some(identifier) => format!("{identifier} {}", found.title),
        None => found.title.clone(),
    }
}

pub fn mark(s: &State, t: &Theme, found: &SearchResult) -> El {
    let plain = |glyph| icon(glyph, 16.0).color(t.text_secondary).a11y_hidden();
    match found.kind {
        SearchKind::Issue => found
            .state
            .as_ref()
            .map_or_else(|| plain(&icons::ISSUES), |state| state_icon(t, state.category, &state.color)),
        SearchKind::Project => s
            .projects
            .list
            .iter()
            .flatten()
            .find(|project| project.id == found.id)
            .map_or_else(|| plain(&icons::PROJECTS), |project| crate::projects::mark(t, &project.color, 16.0)),
        SearchKind::Doc => plain(&icons::DOC),
        SearchKind::Initiative => plain(&icons::INITIATIVE),
    }
}

/// The page that opens it.
pub fn route(s: &State, found: &SearchResult) -> Option<Route> {
    let workspace = s.account()?.current()?.url_key.clone();
    let id = found.id.clone();
    Some(match found.kind {
        SearchKind::Issue => Route::Issue { workspace, identifier: found.identifier.clone()? },
        SearchKind::Project => Route::Project { workspace, id, issues: false },
        SearchKind::Doc => Route::Doc { workspace, id },
        SearchKind::Initiative => Route::Initiative { workspace, id },
    })
}

pub fn view(s: &State, t: &Theme) -> El {
    let page = &s.search;
    let query = text_input(&page.query, PROMPT)
        .single_line()
        .key(QUERY)
        .label(t!("search.query"))
        .grow(1.0)
        .min_w(0.0)
        .py(2.5)
        .autofill(Autofill::Off)
        .color(t.text)
        .caret_color(t.text)
        .placeholder(t!("search.query"), t.text_tertiary)
        .on_edit(|s: &mut State| &mut s.search.query)
        .on_input_change(|s: &mut State, tx: &mut Tx| {
            s.route = Route::Search(s.search.query.text.trim().to_owned());
            preference::follow(tx.replace_url(&s.route.url()));
            s.find();
        });
    let field = row()
        .h(46.0)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .child(icon(&icons::SEARCH, 16.0).color(t.text_secondary).a11y_hidden())
        .child(query);
    let body = match &page.found {
        _ if page.error.is_some() => failed(t, page.error.as_deref().unwrap_or_default(), |s, _| s.find()),
        None if matches!(&s.route, Route::Search(words) if words.is_empty()) => {
            empty_state(t, &icons::SEARCH, t!("search.start"), t!("search.start-help"), None)
        }
        None if page.query.text.trim().chars().count() > SEARCH_MAX => {
            empty_state(t, &icons::SEARCH, t!("palette.no-results"), t!("search.too-long"), None)
        }
        None => loading(t, t!("search.looking")),
        Some(found) if found.is_empty() => {
            empty_state(t, &icons::SEARCH, t!("palette.no-results"), t!("search.none-help"), None)
        }
        Some(found) => {
            let rows = found.iter().map(|found| {
                let (name, kind) = (name(found), kind_name(found.kind));
                let line = row_line(t)
                    .child(mark(s, t, found))
                    .child(label(name.clone(), UI_MEDIUM, t.text).truncate().grow(1.0).min_w(0.0))
                    .child(label(kind, MINI, t.text_secondary));
                linked(line, format!("found-{}", key(found)), format!("{name}, {kind}"), route(s, found))
            });
            let more = page.next.is_some().then(|| {
                let more = small_button(t, t!("attention.more"), Tone::Secondary).key("search-more");
                row().h(52.0).px(24.0).center_y().child(more.on_press(|s: &mut State| s.find_more()))
            });
            list_of("search-results", t!("search.results"), rows.chain(more))
        }
    };
    let top = rune::col().child(header(t, t!("shell.search"), None)).child(field);
    page_frame(s, t, "search-page", top, body)
}
