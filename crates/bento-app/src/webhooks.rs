//! The webhooks of the current workspace, for its admins (ADR-0020): where its events are sent, and how that went.

use bento_api::{DeliveryStatus, NewWebhook, Webhook, WebhookCreated, WebhookDelivery, rules};
use rune::{Autofill, El, TextEdit, Tx, col, row};

use crate::client::{Body, Failure};
use crate::list::day;
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, Theme, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, field, label, locked_field, section, setting, small_button};

#[derive(Default)]
pub struct Hooks {
    /// `None` until the server answers.
    list: Option<Vec<Webhook>>,
    url: TextEdit,
    events: TextEdit,
    /// The one just made, with its secret: the server gives it only once.
    made: Option<WebhookCreated>,
    /// The webhook whose deliveries are shown, and them once they come.
    open: Option<(String, Option<Vec<WebhookDelivery>>)>,
}

/// What is typed in the events field: names separated by commas or spaces.
fn event_names(text: &str) -> Vec<String> {
    text.split([',', ' ', '\n']).map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect()
}

impl State {
    fn hooks_path(&self) -> Option<String> {
        Some(format!("{}/webhooks", self.workspace_path()?))
    }

    pub fn open_webhooks(&mut self) {
        self.hooks = Hooks::default();
        let Some(path) = self.hooks_path() else { return };
        self.get(&path, |s, list: Result<Vec<Webhook>, Failure>, _| s.got_webhooks(list));
    }

    fn got_webhooks(&mut self, list: Result<Vec<Webhook>, Failure>) {
        // The secret of a webhook just made does not wait on another screen.
        if self.route != Route::Webhooks {
            return;
        }
        match list {
            Ok(list) => self.hooks.list = Some(list),
            Err(failure) => self.fail(failure.message),
        }
    }

    fn create_webhook(&mut self, _: &mut Tx) {
        let Some(path) = self.hooks_path() else { return };
        let new =
            NewWebhook { url: self.hooks.url.text.trim().to_owned(), events: event_names(&self.hooks.events.text) };
        if !rules::valid_webhook_url(&new.url) {
            return self.fail(rules::WEBHOOK_URL_INVALID);
        }
        if new.events.len() > rules::WEBHOOK_EVENTS_MAX || !new.events.iter().all(|name| rules::valid_event_name(name))
        {
            return self.fail(rules::WEBHOOK_EVENTS_INVALID);
        }
        let then = |s: &mut State, made: Result<WebhookCreated, Failure>, tx: &mut Tx| match made {
            Ok(made) if s.route == Route::Webhooks => {
                let mut list = s.hooks.list.take().unwrap_or_default();
                list.insert(0, made.webhook.clone());
                s.hooks = Hooks { list: Some(list), made: Some(made), ..Hooks::default() };
                s.notice = None;
                tx.focus_when_shown("copy-secret", true);
            }
            Ok(_) => {}
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("POST", &path, Body::json(&new)), then);
    }

    fn delete_webhook(&mut self, id: &str) {
        let Some(path) = self.hooks_path() else { return };
        let deleted = id.to_owned();
        let then = move |s: &mut State, left: Result<Vec<Webhook>, Failure>, _: &mut Tx| {
            let ok = left.is_ok();
            s.got_webhooks(left);
            if ok {
                s.hooks.made.take_if(|made| made.webhook.id == deleted);
                s.hooks.open.take_if(|(open, _)| *open == deleted);
                s.done("Webhook deleted. Nothing more is sent there.");
            }
        };
        self.change(request("DELETE", &format!("{path}/{id}"), Body::None), then);
    }

    /// Shows its deliveries, or hides them when they are shown.
    fn toggle_deliveries(&mut self, id: &str) {
        if self.hooks.open.take_if(|(open, _)| open == id).is_some() {
            return;
        }
        let Some(path) = self.hooks_path() else { return };
        self.hooks.open = Some((id.to_owned(), None));
        let asked = id.to_owned();
        self.get(
            &format!("{path}/{id}/deliveries"),
            move |s, list: Result<Vec<WebhookDelivery>, Failure>, _| match list {
                Ok(list) => {
                    if let Some((open, shown)) = &mut s.hooks.open
                        && *open == asked
                    {
                        *shown = Some(list);
                    }
                }
                Err(failure) => s.fail(failure.message),
            },
        );
    }
}

impl Page<'_> {
    pub fn webhooks(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let workspace = self.account.current().map_or("", |w| w.name.as_str());
        let intro = format!(
            "Bento sends what happens in the workspace {workspace} to these addresses, as signed JSON, and tries again \
             for an hour when they do not answer. The API reference says what is sent."
        );
        let mut page = col().child(label(intro, UI, t.text_secondary).wrap().mb(24.0));
        if let Some(made) = &s.hooks.made {
            page = page.child(made_card(t, made));
        }
        page = page.child(self.hook_form(s.hooks.made.is_none()));
        let Some(list) = &s.hooks.list else {
            return page.child(label("Loading the webhooks…", UI, t.text_secondary).mt(24.0).role("status"));
        };
        if list.is_empty() {
            return page;
        }
        let rows = list.iter().flat_map(|hook| {
            let mut rows = vec![self.hook_row(hook)];
            if let Some((open, shown)) = &s.hooks.open
                && *open == hook.id
            {
                rows.push(deliveries(t, shown.as_deref()));
            }
            rows
        });
        page.child(section(t, "Webhooks", false)).child(card(t, rows.collect::<Vec<_>>()))
    }

    fn hook_form(&mut self, first: bool) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let help = "Where to send them, outside of any private network.";
        let url = field(t, "webhook-url", "URL", &s.hooks.url)
            .w(self.control_width())
            .max_len(rules::WEBHOOK_URL_MAX)
            .required(true)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.hooks.url)
            .on_submit(State::create_webhook);
        let url = setting(t, "URL", help, url, narrow);
        let help = "Such as issue.created, issue.updated. Leave empty to send them all.";
        let events = field(t, "webhook-events", "Events", &s.hooks.events)
            .w(self.control_width())
            .max_len(2000)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.hooks.events)
            .on_submit(State::create_webhook);
        let events = setting(t, "Events", help, events, narrow);
        col()
            .child(section(t, "New webhook", first))
            .child(card(t, [url, events]))
            .child(actions().child(self.submit("Create webhook", State::create_webhook)))
    }

    fn hook_row(&self, hook: &Webhook) -> El {
        let t = self.t;
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(hook.url.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(details(hook), MINI, t.text_secondary).wrap());
        let shown = self.s.hooks.open.as_ref().is_some_and(|(open, _)| *open == hook.id);
        let id = hook.id.clone();
        let history = small_button(t, if shown { "Hide deliveries" } else { "Deliveries" }, Tone::Ghost)
            .key(format!("webhook-deliveries-{}", hook.id))
            .label(format!("Deliveries to {}", hook.url))
            .on_press(move |s: &mut State| s.toggle_deliveries(&id));
        let delete = small_button(t, "Delete", Tone::Ghost)
            .key(format!("delete-webhook-{}", hook.id))
            .label(format!("Delete the webhook to {}", hook.url));
        let id = hook.id.clone();
        let delete = if self.s.busy {
            delete.disabled(true)
        } else {
            delete.on_press(move |s: &mut State| s.delete_webhook(&id))
        };
        row()
            .key(format!("webhook-{}", hook.id))
            .w_full()
            .min_h(60.0)
            .py(10.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(words)
            .child(history)
            .child(delete)
    }
}

fn details(hook: &Webhook) -> String {
    let events = if hook.events.is_empty() { "All events".to_owned() } else { hook.events.join(", ") };
    let made = hook.created_at.get(..10).map(day).unwrap_or_default();
    format!("{events} · Created {made}")
}

/// `Dec 23, 2026 at 10:14 UTC`.
pub fn moment(at: &str) -> String {
    let time = at.get(11..16).map(|time| format!(" at {time} UTC")).unwrap_or_default();
    format!("{}{time}", at.get(..10).map(day).unwrap_or_default())
}

/// How it went, in words.
fn outcome(d: &WebhookDelivery) -> String {
    let tries = if d.attempts == 1 { "1 try".to_owned() } else { format!("{} tries", d.attempts) };
    let why = d.error.as_deref().map(|e| format!(": {e}")).unwrap_or_default();
    match d.status {
        DeliveryStatus::Delivered => {
            let status = d.response_status.map(|s| format!(" ({s})")).unwrap_or_default();
            let at = d.last_attempt_at.as_deref().map(moment).unwrap_or_default();
            format!("Delivered{status} {at}")
        }
        DeliveryStatus::Failed => format!("Failed after {tries}{why}"),
        DeliveryStatus::Pending if d.attempts == 0 => "Waiting to be sent".to_owned(),
        DeliveryStatus::Pending => {
            let times = if d.attempts == 1 { "once".to_owned() } else { format!("{} times", d.attempts) };
            let next = d.next_attempt_at.as_deref().map(|at| format!(", next try {}", moment(at))).unwrap_or_default();
            format!("Failed {times}{next}{why}")
        }
    }
}

fn deliveries(t: &Theme, shown: Option<&[WebhookDelivery]>) -> El {
    let list = col().w_full().px(16.0).pb(12.0).gap(8.0).role("list");
    let Some(shown) = shown else {
        return list.child(label("Loading the deliveries…", MINI, t.text_secondary).role("status"));
    };
    if shown.is_empty() {
        return list.child(label("Nothing was sent yet.", MINI, t.text_secondary));
    }
    shown.iter().fold(list, |list, d| {
        let color = match d.status {
            DeliveryStatus::Delivered => t.text_secondary,
            DeliveryStatus::Failed => t.danger,
            DeliveryStatus::Pending => t.text,
        };
        let line = col()
            .key(format!("delivery-{}", d.id))
            .gap(2.0)
            .role("listitem")
            .child(label(d.event_name.clone(), UI, t.text))
            .child(label(outcome(d), MINI, color).wrap());
        list.child(line)
    })
}

fn made_card(t: &Theme, made: &WebhookCreated) -> El {
    let secret = made.secret.clone();
    let copy =
        button(t, "Copy secret", Tone::Primary, true).key("copy-secret").on_press(move |s: &mut State, tx: &mut Tx| {
            tx.copy(secret.clone());
            s.done("Secret copied.");
        });
    let done = button(t, "Done", Tone::Ghost, true).key("webhook-done").on_press(|s: &mut State| s.hooks.made = None);
    let words = "Copy it now: it is not shown again. Check Bento-Signature with it, to know that a delivery comes from \
                 Bento.";
    let body = col()
        .w_full()
        .py(16.0)
        .px(16.0)
        .gap(12.0)
        .child(label(words, UI, t.text_secondary).wrap())
        .child(locked_field(t, "new-secret", "Signing secret", &made.secret).w_full())
        .child(actions().mt(0.0).child(done).child(copy));
    col().mb(24.0).child(section(t, "The webhook is ready", true)).child(card(t, [body]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delivery(status: DeliveryStatus, attempts: u16) -> WebhookDelivery {
        WebhookDelivery {
            id: "d1".into(),
            event: "e1".into(),
            event_name: "issue.created".into(),
            status,
            attempts,
            created_at: "2026-12-23T10:14:00Z".into(),
            last_attempt_at: Some("2026-12-23T10:14:05Z".into()),
            next_attempt_at: None,
            response_status: Some(204),
            error: None,
        }
    }

    #[test]
    fn a_delivery_says_how_it_went() {
        assert_eq!(outcome(&delivery(DeliveryStatus::Delivered, 1)), "Delivered (204) Dec 23, 2026 at 10:14 UTC");
        assert_eq!(outcome(&delivery(DeliveryStatus::Pending, 0)), "Waiting to be sent");
        let mut failing = delivery(DeliveryStatus::Pending, 2);
        failing.next_attempt_at = Some("2026-12-23T10:16:00Z".into());
        failing.error = Some("The server answered 500 Internal Server Error.".into());
        assert_eq!(
            outcome(&failing),
            "Failed 2 times, next try Dec 23, 2026 at 10:16 UTC: The server answered 500 Internal Server Error."
        );
        failing.status = DeliveryStatus::Failed;
        assert!(outcome(&failing).starts_with("Failed after 2 tries:"));
    }

    #[test]
    fn events_are_typed_with_commas_or_spaces() {
        assert_eq!(
            event_names(" issue.created, issue.updated  comment.created,"),
            ["issue.created", "issue.updated", "comment.created"]
        );
        assert!(event_names(" , ").is_empty());
    }

    #[test]
    fn a_line_says_what_is_sent() {
        let mut hook = Webhook {
            id: "w1".into(),
            url: "https://example.com".into(),
            events: vec![],
            created_at: "2026-12-23T10:00:00Z".into(),
        };
        assert_eq!(details(&hook), "All events · Created Dec 23, 2026");
        hook.events = vec!["issue.created".into(), "issue.updated".into()];
        assert_eq!(details(&hook), "issue.created, issue.updated · Created Dec 23, 2026");
    }
}
