//! What needs them (#307): the questions of agents, the merge requests to review and the runs that failed. The inbox says
//! what happened; this is what is so now. J and K go from one to the next, Return opens it.

use bento_api::{AgentSession, AttentionItem, AttentionKind, AttentionPage, SessionAnswer};
use rune::{El, ScrollSpec, Tx, col, el, row, spacer};

use crate::client::{Body, Failure};
use crate::icons;
use crate::issue::moment;
use crate::issues::ci_name;
use crate::route::Route;
use crate::sessions::cost;
use crate::state::{State, request};
use crate::theme::{HAIRLINE, MINI, MINI_MEDIUM, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{Tone, empty_state, label, notice, small_button};

#[derive(Default)]
pub struct Attention {
    /// `None` until the server answers.
    pub page: Option<AttentionPage>,
    pub error: Option<String>,
    /// The one J and K start from.
    at: Option<String>,
    /// Goes up each time it is asked for: older answers are ignored.
    asked: u64,
}

impl Attention {
    pub fn count(&self) -> usize {
        self.page.as_ref().map_or(0, |page| page.count)
    }

    fn items(&self) -> &[AttentionItem] {
        self.page.as_ref().map_or(&[], |page| &page.items)
    }

    /// Whether one of them is about this issue.
    pub fn holds(&self, issue: &str) -> bool {
        self.items().iter().any(|item| item.issue.id == issue)
    }

    /// The one after (or before) that one; the first from nowhere.
    fn beside(&self, id: Option<&str>, down: bool) -> Option<String> {
        let at = self.items().iter().position(|item| Some(item.id.as_str()) == id);
        let to = match (at, down) {
            (None, _) => Some(0),
            (Some(at), true) => at.checked_add(1),
            (Some(at), false) => at.checked_sub(1),
        };
        to.and_then(|to| self.items().get(to)).map(|item| item.id.clone())
    }
}

fn open_key(id: &str) -> String {
    format!("attention-open-{id}")
}

impl State {
    fn attention_path(&self) -> Option<String> {
        Some(format!("{}/attention", self.workspace_path()?))
    }

    /// Asks the server again: when the workspace changes, and when the server says something moved.
    pub fn load_attention(&mut self) {
        self.read_attention(None);
    }

    fn read_attention(&mut self, after: Option<String>) {
        let Some(path) = self.attention_path() else { return };
        self.attention.asked = self.attention.asked.wrapping_add(1);
        let asked = self.attention.asked;
        let url = after.as_ref().map_or(path.clone(), |after| format!("{path}?after={after}"));
        self.get(&url, move |s, got: Result<AttentionPage, Failure>, _| {
            if s.attention.asked != asked {
                return;
            }
            match (got, after) {
                (Ok(mut page), after) => {
                    let known = s.attention.page.take().filter(|_| after.is_some());
                    let mut items = known.map(|known| known.items).unwrap_or_default();
                    items.append(&mut page.items);
                    s.attention.error = None;
                    s.attention.page = Some(AttentionPage { items, ..page });
                }
                (Err(failure), None) => s.attention.error = Some(failure.message),
                (Err(failure), Some(_)) => s.fail(failure.message),
            }
        });
    }

    /// The page opens on the one they left, or the first.
    pub fn enter_attention(&mut self, tx: &mut Tx) {
        let here = self.attention.at.clone().filter(|at| self.attention.items().iter().any(|item| item.id == *at));
        self.attention.at = here.or_else(|| self.attention.beside(None, true));
        if let Some(at) = &self.attention.at {
            tx.focus_when_shown(open_key(at), false);
        }
    }

    /// J and K.
    pub fn step_attention(&mut self, down: bool, tx: &mut Tx) {
        if let Some(next) = self.attention.beside(self.attention.at.as_deref(), down) {
            tx.focus(open_key(&next), true);
            self.attention.at = Some(next);
        }
    }

    /// Someone dealt with it here: the next one takes the focus, the server's list follows.
    fn dealt_with(&mut self, id: &str, tx: &mut Tx) {
        let next = self.attention.beside(Some(id), true).or_else(|| self.attention.beside(Some(id), false));
        if let Some(page) = &mut self.attention.page {
            page.items.retain(|item| item.id != id);
            page.count = page.count.saturating_sub(1);
        }
        tx.focus_when_shown(next.as_deref().map_or("nav-attention".to_owned(), open_key), true);
        self.attention.at = next;
    }

    fn answer_attention(&mut self, item: &AttentionItem, answer: String) {
        let (Some(path), Some(session)) = (self.workspace_path(), &item.session) else { return };
        let url = format!("{path}/issues/{}/agent-sessions/{session}/answer", item.issue.id);
        let (id, body) = (item.id.clone(), Body::json(&SessionAnswer { answer }));
        self.change(request("POST", &url, body), move |s, sent: Result<Vec<AgentSession>, Failure>, tx| {
            match sent {
                Ok(_) => {
                    s.dealt_with(&id, tx);
                    s.done(t!("sessions.answer-sent"));
                }
                Err(failure) => s.fail(failure.message),
            }
            s.load_attention();
        });
    }

    fn dismiss_failure(&mut self, item: &AttentionItem) {
        let (Some(path), Some(session)) = (self.attention_path(), &item.session) else { return };
        let id = item.id.clone();
        let url = format!("{path}/{session}");
        self.change(
            request("DELETE", &url, Body::None),
            move |s, left: Result<AttentionPage, Failure>, tx| match left {
                Ok(left) => {
                    s.dealt_with(&id, tx);
                    s.attention.asked = s.attention.asked.wrapping_add(1);
                    s.attention.page = Some(left);
                }
                Err(failure) => s.fail(failure.message),
            },
        );
    }

    fn open_attention(&mut self, item: &AttentionItem, tx: &mut Tx) {
        self.attention.at = Some(item.id.clone());
        if let Some(to) = self.attention_route(item) {
            self.go(to, tx);
        }
    }

    fn attention_route(&self, item: &AttentionItem) -> Option<Route> {
        let workspace = self.account()?.current()?.url_key.clone();
        let identifier = item.issue.identifier.clone();
        Some(match &item.review {
            Some(review) => Route::Review { workspace, identifier, url: review.url.clone() },
            None => Route::Issue { workspace, identifier },
        })
    }

    /// The merge request was decided on: what comes next takes its place, or the empty list.
    pub fn next_attention(&mut self, url: &str, tx: &mut Tx) {
        let done = |item: &AttentionItem| item.review.as_ref().is_some_and(|review| review.url == url);
        let at = self.attention.items().iter().position(done);
        let next = at.and_then(|at| self.attention.items().get(at.saturating_add(1)));
        let next = next.or_else(|| self.attention.items().iter().find(|item| !done(item))).cloned();
        if let Some(page) = self.attention.page.as_mut().filter(|_| at.is_some()) {
            page.items.retain(|item| !done(item));
            page.count = page.count.saturating_sub(1);
        }
        match next {
            Some(next) => self.open_attention(&next, tx),
            None => self.go(Route::Attention, tx),
        }
    }
}

pub fn view(s: &State, t: &Theme) -> El {
    let count = s.attention.count();
    let mut header = row()
        .key("attention-header")
        .h(44.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(label(t!("route.attention"), UI_MEDIUM, t.text).role("heading").level(1));
    if count > 0 {
        header = header.child(label(count.to_string(), MINI, t.text_secondary));
    }
    let mut page = col().key("attention").child(header).child(el().h(HAIRLINE).fill(t.border));
    if let Some(message) = &s.notice {
        page = page.child(col().px(16.0).pt(16.0).child(notice(t, message)));
    }
    let body = match &s.attention.page {
        _ if s.attention.error.is_some() => {
            let words = label(s.attention.error.clone().unwrap_or_default(), UI, t.danger_text).wrap().role("alert");
            let again = small_button(t, t!("inbox.try-again"), Tone::Secondary).key("attention-retry");
            let again = again.on_press(State::load_attention);
            col().grow(1.0).center().gap(12.0).px(16.0).child(words).child(again)
        }
        None => col().grow(1.0).center().child(label(t!("attention.loading"), UI, t.text_secondary).role("status")),
        Some(list) if list.items.is_empty() => {
            empty_state(t, &icons::ATTENTION, t!("attention.nothing"), t!("attention.nothing-help"), None)
        }
        Some(list) => {
            let cards = list.items.iter().map(|item| card(t, item));
            let items = col()
                .key("attention-list")
                .w_full()
                .max_w(760.0)
                .gap(8.0)
                .role("list")
                .label(t!("route.attention"))
                .children(cards);
            let more = list.next.clone().map(|next| {
                small_button(t, t!("attention.more"), Tone::Secondary)
                    .key("attention-more")
                    .on_press(move |s: &mut State| s.read_attention(Some(next.clone())))
            });
            col()
                .grow(1.0)
                .min_h(0.0)
                .padding(16.0)
                .gap(12.0)
                .items_center()
                .scroll(ScrollSpec { stick_bottom: false })
                .child(items)
                .children(more)
        }
    };
    page.child(body)
}

fn card(t: &Theme, item: &AttentionItem) -> El {
    let agent = item.agent.as_ref().map(|agent| agent.name.clone());
    let who = agent.clone().unwrap_or_else(|| t!("attention.a-person").to_owned());
    let kind = match item.kind {
        AttentionKind::Answer => t!("attention.answer", who = who),
        AttentionKind::Review => t!("attention.review").to_owned(),
        AttentionKind::Failed => t!("attention.failed", who = who),
    };
    let alert = item.kind == AttentionKind::Failed;
    let top = row()
        .gap(8.0)
        .center_y()
        .child(label(kind, MINI_MEDIUM, if alert { t.danger_text } else { t.text_secondary }))
        .child(spacer())
        .child(label(moment(&item.since), MINI, t.text_tertiary));
    let name = format!("{} {}", item.issue.identifier, item.issue.title);
    let opened = item.clone();
    let title = row()
        .key(open_key(&item.id))
        .min_h(28.0)
        .mx(-6.0)
        .px(6.0)
        .gap(8.0)
        .center_y()
        .radius(radius::CONTROL)
        .hover_fill(t.translucent)
        .role("button")
        .label(name)
        .focusable(true)
        .focus_ring(1.0, -1.0, t.accent)
        .child(label(item.issue.identifier.clone(), UI, t.text_tertiary))
        .child(label(item.issue.title.clone(), UI_MEDIUM, t.title).truncate().grow(1.0).min_w(0.0))
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_attention(&opened, tx));
    let mut card = col()
        .key(format!("attention-{}", item.id))
        .w_full()
        .padding(12.0)
        .gap(6.0)
        .radius(radius::CARD)
        .border(HAIRLINE, t.border_solid)
        .role("listitem")
        .child(top)
        .child(title);
    let words = item.question.as_ref().or(item.summary.as_ref()).filter(|words| !words.trim().is_empty());
    card = card.children(words.map(|words| label(words.clone(), UI, t.text).wrap()));
    let facts = facts(item, agent.filter(|_| item.kind == AttentionKind::Review));
    if !facts.is_empty() {
        card = card.child(label(facts.join(" · "), MINI, t.text_secondary).wrap());
    }
    let mut actions = row().gap(8.0).flex_wrap();
    if item.kind == AttentionKind::Answer && !item.choices.is_empty() {
        actions = actions.role("group").label(t!("sessions.answers"));
        for (at, choice) in item.choices.iter().enumerate() {
            let (answered, choice_sent) = (item.clone(), choice.clone());
            let tone = if at == 0 { Tone::Primary } else { Tone::Secondary };
            let pick = small_button(t, choice, tone).min_w(28.0).key(format!("attention-choice-{}-{at}", item.id));
            actions = actions.child(
                pick.on_press(move |s: &mut State, _: &mut Tx| s.answer_attention(&answered, choice_sent.clone())),
            );
        }
        card = card.child(actions);
    } else if item.kind == AttentionKind::Failed {
        let failed = item.clone();
        let dismiss = small_button(t, t!("attention.dismiss"), Tone::Secondary)
            .key(format!("attention-dismiss-{}", item.id))
            .label(t!("attention.dismiss-of", issue = item.issue.identifier));
        card = card.child(actions.child(dismiss.on_press(move |s: &mut State, _: &mut Tx| s.dismiss_failure(&failed))));
    }
    card
}

/// What tells how it went, without opening it.
fn facts(item: &AttentionItem, agent: Option<String>) -> Vec<String> {
    let mut facts: Vec<String> = agent.into_iter().collect();
    if let Some(review) = &item.review {
        facts.push(ci_name(review.ci_status).to_owned());
        if item.criteria > 0 {
            facts.push(t!("attention.proved", proved = item.proved, all = item.criteria));
        }
        if let Some(size) = review.diff_bytes.and_then(|size| u64::try_from(size).ok()) {
            facts.push(t!("attention.diff", size = crate::attachments::size(size)));
        }
    }
    facts.extend(cost(item.cost_micros));
    facts
}
