//! The inbox: what the signed-in person is told about, in the style of Linear. The list on the left, the one
//! selected on the right. Selecting one marks it read; U marks it unread again, H snoozes it, Backspace archives
//! it, Return opens its issue.

use bento_api::{Notification, NotificationKind, ReadChange, Subscription};
use rune::{El, Key, KeyEvent, Mods, ScrollSpec, Tx, col, el, row, spacer};
use rune_kit::{MenuItem, MenuState};

use crate::client::{Body, Failure};
use crate::icons;
use crate::list::state_icon;
use crate::route::Route;
use crate::snooze::{self, local_day, local_moment};
use crate::state::{State, request};
use crate::theme::{HAIRLINE, MINI, TITLE, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{Tone, button, empty_state, icon_button, label, notice, small_button, small_photo};

pub const LIST: &str = "inbox-list";
const ROW: f32 = 60.0;

#[derive(Default)]
pub struct Inbox {
    /// `None` until the server answers.
    pub list: Option<Vec<Notification>>,
    pub error: Option<String>,
    pub selected: Option<String>,
    /// Read ones are hidden.
    pub unread_only: bool,
    pub menu: MenuState,
    pub snoozes: snooze::Snoozes,
    /// Goes up each time the inbox is asked for: older answers are ignored.
    asked: u64,
}

impl Inbox {
    pub fn unread(&self) -> usize {
        self.list.iter().flatten().filter(|n| n.read_at.is_none()).count()
    }

    /// What the list shows, in order.
    fn shown(&self) -> impl Iterator<Item = &Notification> {
        let selected = self.selected.as_deref();
        // The one being read stays, even once read.
        self.list
            .iter()
            .flatten()
            .filter(move |n| !self.unread_only || n.read_at.is_none() || Some(n.id.as_str()) == selected)
    }

    pub fn current(&self) -> Option<&Notification> {
        let id = self.selected.as_deref()?;
        self.list.iter().flatten().find(|n| n.id == id)
    }

    /// The one after (or before) the selected one.
    fn beside(&self, down: bool) -> Option<String> {
        let shown: Vec<&Notification> = self.shown().collect();
        let at = shown.iter().position(|n| Some(n.id.as_str()) == self.selected.as_deref());
        let to = match (at, down) {
            (None, _) => Some(0),
            (Some(at), true) => at.checked_add(1),
            (Some(at), false) => at.checked_sub(1),
        };
        to.and_then(|to| shown.get(to)).map(|n| n.id.clone())
    }
}

/// What happened, after the name of who did it.
pub fn sentence(n: &Notification) -> String {
    match n.kind {
        NotificationKind::Assigned => t!("inbox.assigned").to_owned(),
        NotificationKind::Commented => t!("inbox.commented").to_owned(),
        NotificationKind::StateChanged => match (&n.from, &n.to) {
            (Some(from), Some(to)) => t!("inbox.state-from-to", from = from, to = to),
            (_, Some(to)) => t!("inbox.state-to", to = to),
            _ => t!("inbox.state-changed").to_owned(),
        },
        NotificationKind::AutoClosed => t!("inbox.auto-closed").to_owned(),
        NotificationKind::AnswerWanted => t!("inbox.answer-wanted").to_owned(),
        NotificationKind::ReviewWanted => t!("inbox.review-wanted").to_owned(),
        NotificationKind::MergeRefused => t!("inbox.merge-refused").to_owned(),
        NotificationKind::SlaNear => t!("inbox.sla-near").to_owned(),
        NotificationKind::BudgetNear => t!("inbox.budget-near").to_owned(),
        NotificationKind::SlaMissed => t!("inbox.sla-missed").to_owned(),
        NotificationKind::Mentioned => t!("inbox.mentioned").to_owned(),
        NotificationKind::Reminder => t!("inbox.reminder").to_owned(),
    }
}

pub fn actor_name(n: &Notification) -> &str {
    n.actor.as_ref().map_or("Bento", |actor| actor.name.as_str())
}

/// One line under the title: the comment itself, or what happened.
pub fn summary(n: &Notification) -> String {
    let first = |comment: &str| -> String {
        comment.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default().to_owned()
    };
    match (&n.kind, &n.comment) {
        (NotificationKind::Commented, Some(comment)) => {
            t!("inbox.comment-summary", actor = actor_name(n), line = first(comment))
        }
        (NotificationKind::Mentioned, Some(comment)) => {
            t!("inbox.mention-summary", actor = actor_name(n), line = first(comment))
        }
        _ => format!("{} {}", actor_name(n), sentence(n)),
    }
}

impl State {
    fn inbox_path(&self) -> Option<String> {
        Some(format!("{}/notifications", self.workspace_path()?))
    }

    /// Asks the server again: on entering, when the workspace changes, and when the server says it moved.
    pub fn load_inbox(&mut self) {
        let Some(path) = self.inbox_path() else { return };
        self.inbox.asked = self.inbox.asked.wrapping_add(1);
        let asked = self.inbox.asked;
        self.get(&path, move |s, list: Result<Vec<Notification>, Failure>, _| {
            if s.inbox.asked == asked {
                s.got_inbox(list);
            }
        });
    }

    fn got_inbox(&mut self, list: Result<Vec<Notification>, Failure>) {
        match list {
            Ok(list) => {
                self.load_images(list.iter().filter_map(|n| n.actor.as_ref()?.avatar.clone()).collect());
                if self.inbox.selected.as_ref().is_some_and(|id| !list.iter().any(|n| n.id == *id)) {
                    self.inbox.selected = None;
                }
                self.inbox.error = None;
                self.inbox.list = Some(list);
                self.tell_inbox();
                if self.inbox.snoozes.shown {
                    self.load_snoozed();
                }
            }
            Err(failure) => self.inbox.error = Some(failure.message),
        }
    }

    /// Sends a change of the inbox, and says `said` once it is done; the server answers with the whole of it.
    fn change_inbox(&mut self, method: &'static str, path: &str, body: Body, said: Option<String>) {
        self.inbox.asked = self.inbox.asked.wrapping_add(1);
        let asked = self.inbox.asked;
        self.client.call(request(method, path, body), move |s, list: Result<Vec<Notification>, Failure>, _| {
            match list {
                Ok(list) => {
                    if let Some(said) = said {
                        s.done(said);
                    }
                    if s.inbox.asked == asked {
                        s.got_inbox(Ok(list));
                    }
                }
                Err(failure) => {
                    s.fail(failure.message);
                    // What was changed here at once did not happen.
                    s.load_inbox();
                }
            }
        });
    }

    /// Shows it on the right, and marks it read, as Linear does.
    pub fn select_notification(&mut self, id: String) {
        let unread = self.inbox.list.iter().flatten().any(|n| n.id == id && n.read_at.is_none());
        self.inbox.selected = Some(id.clone());
        if unread {
            self.set_read(id, true);
        }
    }

    fn set_read(&mut self, id: String, read: bool) {
        let Some(path) = self.inbox_path() else { return };
        // At once here; the answer of the server follows.
        for n in self.inbox.list.iter_mut().flatten().filter(|n| n.id == id) {
            n.read_at = read.then(|| "now".to_owned());
        }
        self.change_inbox("PATCH", &format!("{path}/{id}"), Body::json(&ReadChange { read }), None);
    }

    fn toggle_read(&mut self) {
        let Some(n) = self.inbox.current() else { return };
        let (id, read) = (n.id.clone(), n.read_at.is_none());
        self.set_read(id, read);
    }

    /// Out of the inbox; the next one is selected.
    fn archive_selected(&mut self) {
        let Some(id) = self.inbox.selected.clone() else { return };
        self.take_out(&id, "DELETE", "", Body::None, None);
    }

    /// Takes it out of the list at once, and sends why to its path and `then`. The next one is selected.
    pub fn take_out(&mut self, id: &str, method: &'static str, then: &str, body: Body, said: Option<String>) {
        let Some(path) = self.inbox_path() else { return };
        let selected = self.inbox.selected.as_deref() == Some(id);
        let next = self.inbox.beside(true).or_else(|| self.inbox.beside(false));
        if let Some(list) = &mut self.inbox.list {
            list.retain(|n| n.id != id);
        }
        if selected {
            self.inbox.selected = None;
            if let Some(next) = next {
                self.select_notification(next);
            }
        }
        self.change_inbox(method, &format!("{path}/{id}{then}"), body, said);
    }

    fn read_all(&mut self) {
        let Some(path) = self.inbox_path() else { return };
        for n in self.inbox.list.iter_mut().flatten().filter(|n| n.read_at.is_none()) {
            n.read_at = Some("now".to_owned());
        }
        self.change_inbox("PUT", &format!("{path}/read"), Body::None, None);
    }

    /// The issue of the selected one.
    fn open_notification(&mut self, tx: &mut Tx) {
        let Some(identifier) = self.inbox.current().and_then(|n| Some(n.issue.as_ref()?.identifier.clone())) else {
            return;
        };
        let Some(workspace) = self.account().and_then(|a| a.current()).map(|w| w.url_key.clone()) else { return };
        self.go(Route::Issue { workspace, identifier }, tx);
    }

    fn subscription_path(&self) -> Option<String> {
        Some(format!("{}/issues/{}/subscription", self.workspace_path()?, self.detail.issue()?.id))
    }

    pub fn load_subscription(&mut self) {
        let Some(path) = self.subscription_path() else { return };
        self.get(&path.clone(), move |s, got: Result<Subscription, Failure>, _| {
            if s.subscription_path() == Some(path) {
                s.detail.subscribed = got.ok().map(|got| got.subscribed);
            }
        });
    }

    /// Follows the open issue, or stops.
    pub fn subscribe(&mut self, subscribed: bool) {
        let Some(path) = self.subscription_path() else { return };
        self.detail.subscribed = Some(subscribed);
        let body = Body::json(&Subscription { subscribed });
        self.client.call(request("PUT", &path.clone(), body), move |s, saved: Result<Subscription, Failure>, _| {
            if s.subscription_path() != Some(path) {
                return;
            }
            match saved {
                Ok(saved) => {
                    s.detail.subscribed = Some(saved.subscribed);
                    s.done(if saved.subscribed { t!("inbox.subscribed") } else { t!("inbox.unsubscribed") });
                }
                Err(failure) => {
                    s.detail.subscribed = Some(!subscribed);
                    s.fail(failure.message);
                }
            }
        });
    }

    /// J and K, or the arrows.
    pub fn step_inbox(&mut self, down: bool, tx: &mut Tx) {
        if let Some(next) = self.inbox.beside(down) {
            self.select_notification(next);
        }
        tx.focus(LIST, true);
    }

    fn inbox_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if event.mods != Mods::default() {
            return false;
        }
        match &event.key {
            Key::Down => self.step_inbox(true, tx),
            Key::Up => self.step_inbox(false, tx),
            Key::Enter => self.open_notification(tx),
            Key::Backspace | Key::Delete => self.archive_selected(),
            Key::Text(text) if text == "j" || text == "k" => self.step_inbox(text == "j", tx),
            Key::Text(text) if text == "u" => self.toggle_read(),
            Key::Text(text) if text == "h" => self.snooze_selected(tx),
            _ => return false,
        }
        true
    }
}

pub fn view(s: &State, t: &Theme, narrow: bool, layer: &mut Vec<El>) -> El {
    let inbox = &s.inbox;
    let unread = inbox.unread();
    let mut header = row()
        .key("inbox-header")
        .h(44.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(label(t!("inbox.inbox"), UI_MEDIUM, t.text).role("heading").level(1));
    if unread > 0 {
        header = header.child(label(unread.to_string(), MINI, t.text_secondary).key("inbox-unread"));
    }
    header = header.child(spacer()).child(snooze::toggle(s, t)).child(more_menu(s, t, layer));
    let line = |key| el().key(key).h(HAIRLINE).fill(t.border);
    let mut page = col().key("inbox").child(header).child(line("inbox-line"));
    if let Some(message) = &s.notice {
        page = page.child(col().px(16.0).pt(16.0).child(notice(t, message)));
    }
    if inbox.snoozes.shown {
        return page.child(snooze::list(s, t));
    }
    let body = match &inbox.list {
        _ if inbox.error.is_some() => {
            let words = label(inbox.error.clone().unwrap_or_default(), UI, t.danger_text).wrap().role("alert");
            let again =
                small_button(t, t!("inbox.try-again"), Tone::Secondary).key("inbox-retry").on_press(State::load_inbox);
            col().grow(1.0).center().gap(12.0).px(16.0).child(words).child(again)
        }
        None => col().grow(1.0).center().child(label(t!("inbox.loading"), UI, t.text_secondary).role("status")),
        Some(list) if list.is_empty() => {
            empty_state(t, &icons::INBOX, t!("inbox.caught-up"), t!("inbox.caught-up-help"), None)
        }
        Some(_) if inbox.shown().next().is_none() => {
            let all = small_button(t, t!("inbox.show-all"), Tone::Secondary).key("inbox-show-all");
            let all = all.on_press(|s: &mut State| s.inbox.unread_only = false);
            empty_state(t, &icons::INBOX, t!("inbox.no-unread"), t!("inbox.no-unread-help"), Some(all))
        }
        Some(_) => {
            let list = list(s, t, narrow);
            let split = row().grow(1.0).min_h(0.0).items_stretch();
            if narrow {
                split.child(list.grow(1.0))
            } else {
                let rule = el().w(HAIRLINE).fill(t.border);
                split.child(list.w(400.0)).child(rule).child(preview(s, t))
            }
        }
    };
    page.child(body)
}

fn more_menu(s: &State, t: &Theme, layer: &mut Vec<El>) -> El {
    let menu = crate::ui::menu("inbox-more")
        .label(t!("inbox.actions"))
        .gutter(4.0)
        .min_width(220.0)
        .open_state(&s.inbox.menu, |s: &mut State| &mut s.inbox.menu)
        .item(MenuItem::new(t!("inbox.read-all")).key("inbox-read-all").on_select(State::read_all))
        .item(
            MenuItem::new(t!("inbox.unread-only"))
                .key("inbox-unread-only")
                .checked(s.inbox.unread_only)
                .on_select(|s: &mut State| s.inbox.unread_only = !s.inbox.unread_only),
        );
    // A narrow page has no other button for it.
    let menu = if s.inbox.current().is_some() && !s.inbox.snoozes.shown {
        let snooze = MenuItem::new(t!("inbox.snooze")).key("inbox-more-snooze").shortcut("H");
        menu.item(snooze.on_select_tx(State::snooze_selected))
    } else {
        menu
    };
    let trigger =
        icon_button(t, &icons::MORE, t!("inbox.actions")).key("inbox-more-button").hover_fill(t.tertiary_hover);
    menu.trigger(trigger.help(t!("inbox.actions"))).build(&t.kit, layer)
}

fn list(s: &State, t: &Theme, narrow: bool) -> El {
    let selected = s.inbox.selected.clone();
    let rows = s.inbox.shown().map(|n| line(s, t, n, narrow));
    col()
        .key(LIST)
        .min_h(0.0)
        .py(4.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .focusable(true)
        .role("listbox")
        .label(t!("inbox.notifications"))
        .active_descendant(selected.map(|id| format!("notification-{id}")).unwrap_or_default())
        .on_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| s.inbox_key(event, tx))
        .focus_ring(1.0, -1.0, t.accent)
        .children(rows)
}

fn line(s: &State, t: &Theme, n: &Notification, narrow: bool) -> El {
    let unread = n.read_at.is_none();
    let selected = s.inbox.selected.as_deref() == Some(n.id.as_str());
    let actor = n.actor.as_ref();
    let image = actor.and_then(|a| s.images.get(a.avatar.as_deref()?));
    let dot = el().size(6.0, 6.0).radius(3.0);
    let dot = if unread { dot.fill(t.accent) } else { dot };
    let (identifier, title) =
        n.issue.as_ref().map_or((String::new(), String::new()), |i| (i.identifier.clone(), i.title.clone()));
    let title_ink = if unread { t.title } else { t.text_secondary };
    let top =
        row().gap(6.0).center_y().min_w(0.0).child(
            label(title.clone(), if unread { UI_MEDIUM } else { UI }, title_ink).truncate().grow(1.0).min_w(0.0),
        );
    let when = local_day(n.returned_at.as_ref().unwrap_or(&n.created_at));
    let top = top.child(label(when.clone(), MINI, t.text_tertiary));
    let mut bottom = row().gap(6.0).center_y().min_w(0.0);
    if !narrow && !identifier.is_empty() {
        bottom = bottom.child(label(identifier.clone(), MINI, t.text_tertiary));
    }
    bottom = bottom.child(label(summary(n), MINI, t.text_secondary).truncate().grow(1.0).min_w(0.0));
    if let Some(issue) = &n.issue {
        bottom = bottom.child(state_icon(t, issue.category, &issue.color).help(issue.state.clone()));
    }
    let inner = row()
        .h(ROW - 4.0)
        .grow(1.0)
        .min_w(0.0)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(radius::CONTROL)
        .child(dot)
        .child(small_photo(actor_name(n), image))
        .child(col().grow(1.0).min_w(0.0).gap(4.0).child(top).child(bottom));
    let inner = if selected { inner.fill(t.translucent_strong) } else { inner.hover_fill(t.translucent) };
    let read = if unread { t!("inbox.unread") } else { t!("inbox.read") };
    let id = n.id.clone();
    row()
        .key(format!("notification-{}", n.id))
        .h(ROW)
        .w_full()
        .px(8.0)
        .center_y()
        .role("option")
        .checked(selected)
        .label(format!("{identifier} {title}, {}, {when}, {read}", summary(n)))
        .focusable(false)
        .child(inner)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.select_notification(id.clone());
            tx.focus(LIST, false);
        })
}

/// The selected one, with what to do about it.
fn preview(s: &State, t: &Theme) -> El {
    let pane = col().key("inbox-preview").grow(1.0).min_w(0.0);
    let Some(n) = s.inbox.current() else {
        let words = t!("inbox.preview-help");
        return pane.child(empty_state(t, &icons::INBOX, t!("inbox.none-selected"), words, None));
    };
    let actor = n.actor.as_ref();
    let image = actor.and_then(|a| s.images.get(a.avatar.as_deref()?));
    let mut body = col().w_full().max_w(720.0).gap(16.0);
    if let Some(issue) = &n.issue {
        let crumb = row()
            .gap(8.0)
            .center_y()
            .child(state_icon(t, issue.category, &issue.color))
            .child(label(issue.state.clone(), UI, t.text_secondary))
            .child(label("·", UI, t.text_tertiary))
            .child(label(issue.identifier.clone(), UI, t.text_secondary));
        body = body.child(crumb).child(label(issue.title.clone(), TITLE, t.title).wrap().role("heading").level(2));
    }
    // A reminder arrives once: the day it was asked for says nothing.
    let (at, returned) = match &n.returned_at {
        Some(at) if n.kind == NotificationKind::Reminder => (at, None),
        returned => (&n.created_at, returned.as_ref()),
    };
    let who = row()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(small_photo(actor_name(n), image))
        .child(label(actor_name(n).to_owned(), UI_MEDIUM, t.text))
        .child(label(sentence(n), UI, t.text_secondary))
        .child(label(local_moment(at), MINI, t.text_tertiary));
    body = body.child(who);
    if let Some(at) = returned {
        let back = t!("inbox.returned", when = local_moment(at));
        body = body.child(label(back, MINI, t.text_secondary).key("inbox-returned"));
    }
    if let Some(comment) = &n.comment {
        let card = col()
            .key("inbox-comment")
            .w_full()
            .padding(12.0)
            .radius(radius::FLOATING)
            .fill(t.card)
            .border(HAIRLINE, t.border_solid)
            .child(label(comment.clone(), UI, t.text).wrap());
        body = body.child(card);
    }
    let busy = s.busy;
    let mut actions = row().gap(8.0).mt(8.0);
    if n.issue.is_some() {
        let open =
            button(t, t!("inbox.open-issue"), Tone::Primary, !busy).key("inbox-open").help(t!("inbox.open-issue-help"));
        actions = actions.child(open.on_press(State::open_notification));
    }
    let toggle = if n.read_at.is_none() { t!("inbox.mark-read") } else { t!("inbox.mark-unread") };
    let toggle = button(t, toggle, Tone::Secondary, true)
        .key("inbox-toggle-read")
        .help(t!("inbox.toggle-help", toggle = toggle));
    let snooze = button(t, t!("inbox.snooze"), Tone::Secondary, true).key("inbox-snooze").help(t!("inbox.snooze-help"));
    let archive =
        button(t, t!("common.archive"), Tone::Ghost, true).key("inbox-archive").help(t!("inbox.archive-help"));
    actions = actions
        .child(toggle.on_press(|s: &mut State| s.toggle_read()))
        .child(snooze.on_press(State::snooze_selected))
        .child(archive.on_press(|s: &mut State| s.archive_selected()));
    pane.px(32.0).pt(28.0).pb(24.0).scroll(ScrollSpec { stick_bottom: false }).child(body.child(actions))
}
