//! Snoozing a notification, and reminders on an issue: one dialog asks when, and a list beside the inbox shows what is
//! to come back. The server only knows instants: the time zone is the device's (ADR-0058).

use bento_api::{Notification, NotificationKind, Snooze};
use chrono::{
    DateTime, Datelike, Days, Local, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat, TimeDelta, TimeZone, Timelike,
    Utc,
};
use rune::{Autofill, El, ScrollSpec, TextEdit, Tx, col, el, icon, row, spacer};

use crate::client::{Body, Failure};
use crate::icons;
use crate::inbox::{actor_name, summary};
use crate::issue::moment;
use crate::list::{day, short_day, state_icon};
use crate::state::{State, request};
use crate::theme::{HAIRLINE, MINI, SECTION, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{Tone, button, button_box, empty_state, field, icon_small_button, label, link, small_photo};

const MORNING: u32 = 9;

#[derive(Default)]
pub struct Snoozes {
    /// The list takes the place of the inbox.
    pub shown: bool,
    /// The first to come back first; `None` until the server answers.
    pub list: Option<Vec<Notification>>,
    pub form: Option<Form>,
}

/// Asks when.
pub struct Form {
    about: About,
    /// `2026-12-31` and `09:00`, on the clock of this device.
    pub day: TextEdit,
    pub time: TextEdit,
    offers: Vec<(Offer, DateTime<Utc>)>,
    error: Option<&'static str>,
    /// What had the focus before.
    back: String,
}

#[derive(Clone, PartialEq, Eq)]
enum About {
    /// Its id.
    Notification(String),
    /// Its id.
    Issue(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    Today,
    Tomorrow,
    NextWeek,
}

impl Offer {
    fn key(self) -> &'static str {
        match self {
            Self::Today => "snooze-today",
            Self::Tomorrow => "snooze-tomorrow",
            Self::NextWeek => "snooze-next-week",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Today => t!("snooze.today"),
            Self::Tomorrow => t!("snooze.tomorrow"),
            Self::NextWeek => t!("snooze.next-week"),
        }
    }
}

/// The instant a clock of `zone` shows `wall`. Twice a year it is not that simple: an hour shown twice is the first
/// one, and one skipped is the hour after.
pub fn instant<Tz: TimeZone>(zone: &Tz, wall: NaiveDateTime) -> Option<DateTime<Utc>> {
    let shown = |wall: NaiveDateTime| {
        let at = zone.from_local_datetime(&wall).earliest()?.to_utc();
        // A browser answers for a skipped hour too, with another one.
        (at.with_timezone(zone).naive_local() == wall).then_some(at)
    };
    shown(wall).or_else(|| shown(wall.checked_add_signed(TimeDelta::hours(1))?))
}

/// What is offered at `now`: later today, while the day lasts; tomorrow and Monday, in the morning.
pub fn offers<Tz: TimeZone>(now: &DateTime<Tz>) -> Vec<(Offer, DateTime<Utc>)> {
    let wall = now.naive_local();
    let today = wall.date();
    let morning = |days: u32| today.checked_add_days(Days::new(days.into()))?.and_hms_opt(MORNING, 0, 0);
    let to_monday = 7_u32.saturating_sub(wall.weekday().num_days_from_monday());
    // On the hour, at least two hours away.
    let later =
        wall.date().and_hms_opt(wall.hour(), 0, 0).and_then(|hour| hour.checked_add_signed(TimeDelta::hours(3)));
    [
        (Offer::Today, later.filter(|later| later.date() == today)),
        (Offer::Tomorrow, morning(1)),
        (Offer::NextWeek, morning(to_monday)),
    ]
    .into_iter()
    .filter_map(|(offer, wall)| Some((offer, instant(&now.timezone(), wall?)?)))
    .collect()
}

/// An instant the server gave, as the clock of this device shows it.
fn local(at: &str) -> Option<NaiveDateTime> {
    Some(DateTime::parse_from_rfc3339(at).ok()?.with_timezone(&Local).naive_local())
}

/// `Jan 2, 2027, 09:00`, on the clock of this device.
pub fn local_moment(at: &str) -> String {
    local(at).map_or_else(|| moment(at), |at| format!("{}, {}", day(&at.date().to_string()), at.format("%H:%M")))
}

/// `Jan 2`, on the clock of this device.
pub fn local_day(at: &str) -> String {
    short_day(&local(at).map_or_else(|| at.get(..10).unwrap_or_default().to_owned(), |at| at.date().to_string()))
}

fn rfc3339(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// What was typed, once it is a time to come.
fn typed<Tz: TimeZone>(day: &str, time: &str, now: &DateTime<Tz>) -> Result<DateTime<Utc>, &'static str> {
    let wall = NaiveDate::parse_from_str(day.trim(), "%Y-%m-%d")
        .ok()
        .filter(|day| (1..=9999).contains(&day.year()))
        .zip(NaiveTime::parse_from_str(time.trim(), "%H:%M").ok());
    let (day, time) = wall.ok_or(t!("snooze.invalid"))?;
    let at = instant(&now.timezone(), day.and_time(time)).ok_or(t!("snooze.invalid"))?;
    if at > *now { Ok(at) } else { Err(t!("snooze.past")) }
}

impl State {
    fn ask_when(&mut self, about: About, current: Option<&str>, back: &str, tx: &mut Tx) {
        let now = Local::now();
        let offers = offers(&now);
        let Some((first, _)) = offers.first() else { return };
        tx.focus_when_shown(first.key(), true);
        let tomorrow = now.date_naive().succ_opt().and_then(|day| day.and_hms_opt(MORNING, 0, 0));
        let wall = current.and_then(local).or(tomorrow).unwrap_or_default();
        self.inbox.snoozes.form = Some(Form {
            about,
            day: TextEdit::new(wall.format("%Y-%m-%d").to_string()),
            time: TextEdit::new(wall.format("%H:%M").to_string()),
            offers,
            error: None,
            back: back.to_owned(),
        });
    }

    /// H in the inbox.
    pub fn snooze_selected(&mut self, tx: &mut Tx) {
        let Some(id) = self.inbox.current().map(|n| n.id.clone()) else { return };
        self.ask_when(About::Notification(id), None, crate::inbox::LIST, tx);
    }

    /// Shift and H on an issue, which is not in the trash.
    pub fn remind_me(&mut self, tx: &mut Tx) -> bool {
        let Some(id) = self.detail.issue().filter(|issue| issue.trashed_at.is_none()).map(|i| i.id.clone()) else {
            return false;
        };
        self.ask_when(About::Issue(id), None, "issue-more-button", tx);
        true
    }

    fn save_typed(&mut self) {
        let Some(form) = &mut self.inbox.snoozes.form else { return };
        match typed(&form.day.text, &form.time.text, &Local::now()) {
            Ok(at) => self.put_off(at),
            Err(error) => form.error = Some(error),
        }
    }

    fn put_off(&mut self, until: DateTime<Utc>) {
        let Some(form) = self.inbox.snoozes.form.take() else { return };
        let until = rfc3339(until);
        let when = local_moment(&until);
        let body = Body::json(&Snooze { until });
        match form.about {
            About::Notification(id) => {
                self.take_out(&id, "PUT", "/snooze", body, Some(t!("snooze.snoozed-until", when = when)));
            }
            About::Issue(id) => {
                let Some(workspace) = self.workspace_path() else { return };
                let path = format!("{workspace}/issues/{id}/reminders");
                self.client.call(
                    request("POST", &path, body),
                    move |s, list: Result<Vec<Notification>, Failure>, _| match list {
                        Ok(list) => {
                            s.inbox.snoozes.list = Some(list);
                            s.done(t!("snooze.reminder-set", when = when));
                        }
                        Err(failure) => s.fail(failure.message),
                    },
                );
            }
        }
    }

    fn show_snoozed(&mut self, shown: bool) {
        self.inbox.snoozes.shown = shown;
        if shown {
            self.load_snoozed();
        }
    }

    pub fn load_snoozed(&mut self) {
        let Some(workspace) = self.workspace_path() else { return };
        self.get(
            &format!("{workspace}/notifications/snoozed"),
            move |s, list: Result<Vec<Notification>, Failure>, _| {
                if s.workspace_path().as_ref() != Some(&workspace) {
                    return;
                }
                match list {
                    Ok(list) => {
                        s.load_images(list.iter().filter_map(|n| n.actor.as_ref()?.avatar.clone()).collect());
                        s.inbox.snoozes.list = Some(list);
                    }
                    Err(failure) => s.fail(failure.message),
                }
            },
        );
    }

    /// Back in the inbox now; a reminder is cancelled instead.
    fn take_back(&mut self, id: &str, kind: NotificationKind) {
        if let Some(list) = &mut self.inbox.snoozes.list {
            list.retain(|n| n.id != id);
        }
        if kind == NotificationKind::Reminder {
            self.take_out(id, "DELETE", "", Body::None, Some(t!("snooze.cancelled").to_owned()));
        } else {
            self.take_out(id, "DELETE", "/snooze", Body::None, Some(t!("snooze.back").to_owned()));
        }
    }
}

/// Goes to what is snoozed, and back.
pub fn toggle(s: &State, t: &Theme) -> El {
    let shown = s.inbox.snoozes.shown;
    icon_small_button(t, &icons::SNOOZE, t!("snooze.snoozed"), Tone::Ghost)
        .key("inbox-snoozed")
        .role("button")
        .checked(shown)
        .fill(if shown { t.translucent_strong } else { rune::Color::TRANSPARENT })
        .on_press(move |s: &mut State| s.show_snoozed(!shown))
}

pub fn list(s: &State, t: &Theme) -> El {
    let Some(list) = &s.inbox.snoozes.list else {
        return col().grow(1.0).center().child(label(t!("snooze.loading"), UI, t.text_secondary).role("status"));
    };
    if list.is_empty() {
        return empty_state(t, &icons::SNOOZE, t!("snooze.none"), t!("snooze.none-help"), None);
    }
    col()
        .key("snoozed-list")
        .grow(1.0)
        .min_h(0.0)
        .py(4.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .role("list")
        .label(t!("snooze.snoozed"))
        .children(list.iter().map(|n| line(s, t, n)))
}

fn line(s: &State, t: &Theme, n: &Notification) -> El {
    let image = n.actor.as_ref().and_then(|a| s.images.get(a.avatar.as_deref()?));
    let until = n.snoozed_until.clone().unwrap_or_default();
    let when = t!("snooze.back-at", when = local_moment(&until));
    let reminder = n.kind == NotificationKind::Reminder;
    let mut words = col().grow(1.0).min_w(0.0).gap(4.0);
    let mut about = summary(n);
    if let Some(issue) = &n.issue {
        about = format!("{}, {about}", issue.identifier);
        let title = row()
            .key(format!("snoozed-open-{}", n.id))
            .gap(6.0)
            .center_y()
            .min_w(0.0)
            .min_h(24.0)
            .label(format!("{} {}", issue.identifier, issue.title))
            .child(state_icon(t, issue.category, &issue.color))
            .child(label(issue.title.clone(), UI_MEDIUM, t.title).truncate().min_w(0.0));
        let workspace = s.account().and_then(|a| a.current()).map(|w| w.url_key.clone()).unwrap_or_default();
        let to = crate::route::Route::Issue { workspace, identifier: issue.identifier.clone() };
        words = words.child(link(title, to));
    }
    words = words
        .child(label(about, MINI, t.text_secondary).truncate().min_w(0.0))
        .child(label(when, MINI, t.text_tertiary).truncate().min_w(0.0).key(format!("snoozed-until-{}", n.id)));
    let key = format!("snoozed-change-{}", n.id);
    let (id, back) = (n.id.clone(), key.clone());
    let change = crate::ui::icon_button(t, &icons::SNOOZE, t!("snooze.change"))
        .key(key)
        .hover_fill(t.tertiary_hover)
        .help(t!("snooze.change"))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.ask_when(About::Notification(id.clone()), Some(&until), &back, tx);
        });
    let (glyph, name) =
        if reminder { (&icons::CLOSE, t!("snooze.cancel")) } else { (&icons::INBOX, t!("snooze.take-back")) };
    let (id, kind) = (n.id.clone(), n.kind);
    let undo = crate::ui::icon_button(t, glyph, name)
        .key(format!("snoozed-undo-{}", n.id))
        .hover_fill(t.tertiary_hover)
        .help(name)
        .on_press(move |s: &mut State| s.take_back(&id, kind));
    row()
        .key(format!("snoozed-{}", n.id))
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .role("listitem")
        .child(small_photo(actor_name(n), image))
        .child(words)
        .child(change)
        .child(undo)
}

pub fn dialog(s: &State, t: &Theme, window: (f32, f32), layer: &mut Vec<El>) {
    let Some(form) = &s.inbox.snoozes.form else { return };
    let close = |s: &mut State| s.inbox.snoozes.form = None;
    let title = if matches!(form.about, About::Issue(_)) { t!("snooze.remind-title") } else { t!("snooze.title") };
    let offers = form.offers.iter().map(|&(offer, at)| {
        let wall = at.with_timezone(&Local).naive_local();
        let when = format!("{}, {}", short_day(&wall.date().to_string()), wall.format("%H:%M"));
        button_box(t, Tone::Secondary, true)
            .key(offer.key())
            .w_full()
            .h(32.0)
            .px(12.0)
            .gap(8.0)
            .radius(radius::CONTROL)
            .label(format!("{}, {when}", offer.name()))
            .child(icon(&icons::SNOOZE, 16.0).color(t.text_secondary).a11y_hidden())
            .child(label(offer.name(), UI_MEDIUM, t.text))
            .child(spacer())
            .child(label(when, MINI, t.text_secondary))
            .on_press(move |s: &mut State| s.put_off(at))
    });
    let typed = |key: &str, name: &str, value: &TextEdit| {
        field(t, key, name, value)
            .autofill(Autofill::Off)
            .invalid(form.error.is_some())
            .on_submit(|s: &mut State, _: &mut Tx| s.save_typed())
    };
    let day = typed("snooze-day", t!("snooze.day"), &form.day)
        .grow(1.0)
        .min_w(0.0)
        .max_len(10)
        .on_edit_opt(|s: &mut State| s.inbox.snoozes.form.as_mut().map(|form| &mut form.day));
    let time = typed("snooze-time", t!("snooze.time"), &form.time)
        .w(88.0)
        .max_len(5)
        .on_edit_opt(|s: &mut State| s.inbox.snoozes.form.as_mut().map(|form| &mut form.time));
    let save = button(t, t!("snooze.set"), Tone::Primary, true).key("snooze-set");
    let save = save.on_press(|s: &mut State| s.save_typed());
    let mut body = col()
        .gap(8.0)
        .children(offers)
        .child(label(t!("snooze.at"), MINI, t.text_secondary).mt(8.0))
        .child(row().gap(8.0).center_y().child(day).child(time).child(save));
    body = match form.error {
        Some(error) => body.child(label(error, MINI, t.danger_text).wrap().key("snooze-error").role("alert")),
        None => body.child(label(t!("snooze.zone-help"), MINI, t.text_tertiary).wrap()),
    };
    let cancel = button(t, t!("common.cancel"), Tone::Ghost, true).key("snooze-cancel").on_press(close);
    let panel = col()
        .key("snooze-panel")
        .w(380.0_f32.min(window.0 - 32.0))
        .padding(20.0)
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("dialog")
        .label(title)
        .modal(true, close)
        .focus_return(form.back.clone())
        .child(label(title, SECTION, t.title).role("heading").level(2).mb(12.0))
        .child(body.mb(16.0))
        .child(row().child(spacer()).child(cancel));
    layer.push(
        el().key("snooze-dialog")
            .absolute(crate::ui::origin().0, crate::ui::origin().1)
            .size(window.0, window.1)
            .center()
            .fill(t.overlay)
            .child(t.raise_high(panel)),
    );
}

#[cfg(test)]
mod tests {
    use chrono_tz::Tz;

    use super::*;

    /// What a clock of `zone` shows at that instant.
    fn on(zone: Tz, at: DateTime<Utc>) -> String {
        at.with_timezone(&zone).format("%Y-%m-%d %H:%M %:z").to_string()
    }

    fn offered(zone: Tz, now: &str) -> Vec<(Offer, String)> {
        let now = NaiveDateTime::parse_from_str(now, "%Y-%m-%d %H:%M").unwrap();
        let now = instant(&zone, now).unwrap().with_timezone(&zone);
        offers(&now).into_iter().map(|(offer, at)| (offer, on(zone, at))).collect()
    }

    #[test]
    fn what_is_offered_follows_the_clock_of_the_zone() {
        // A Friday.
        let paris = offered(Tz::Europe__Paris, "2027-01-01 10:20");
        let expected = [
            (Offer::Today, "2027-01-01 13:00 +01:00"),
            (Offer::Tomorrow, "2027-01-02 09:00 +01:00"),
            (Offer::NextWeek, "2027-01-04 09:00 +01:00"),
        ];
        assert_eq!(paris, expected.map(|(offer, at)| (offer, at.to_owned())));
        let tokyo = offered(Tz::Asia__Tokyo, "2027-01-01 10:20");
        assert_eq!(tokyo[1].1, "2027-01-02 09:00 +09:00", "another instant, the same hour there");

        // Late, there is no later today. On a Monday, next week is the next one.
        assert_eq!(offered(Tz::UTC, "2027-01-04 20:59")[0].1, "2027-01-04 23:00 +00:00");
        let late = offered(Tz::UTC, "2027-01-04 21:00");
        assert_eq!((late.len(), late[0].0, late[1].1.as_str()), (2, Offer::Tomorrow, "2027-01-11 09:00 +00:00"));
        // The last day of the year, a Friday too.
        assert_eq!(offered(Tz::UTC, "2027-12-31 23:59")[0].1, "2028-01-01 09:00 +00:00");
    }

    #[test]
    fn nine_is_nine_across_a_daylight_saving_change() {
        // The clocks of Paris go forward in the night of March 27 to 28, 2027, and back in that of October 30 to 31.
        let spring = offered(Tz::Europe__Paris, "2027-03-27 18:00");
        assert_eq!(spring[1].1, "2027-03-28 09:00 +02:00", "14 hours later, not 15");
        assert_eq!(spring[2].1, "2027-03-29 09:00 +02:00");
        let autumn = offered(Tz::Europe__Paris, "2027-10-30 18:00");
        assert_eq!(autumn[1].1, "2027-10-31 09:00 +01:00");
        // New York does not change on the same day.
        assert_eq!(offered(Tz::America__New_York, "2027-03-27 18:00")[1].1, "2027-03-28 09:00 -04:00");
    }

    #[test]
    fn an_hour_the_clocks_skip_is_the_next_and_one_shown_twice_is_the_first() {
        let at = |zone: Tz, wall: &str| {
            let wall = NaiveDateTime::parse_from_str(wall, "%Y-%m-%d %H:%M").unwrap();
            on(zone, instant(&zone, wall).unwrap())
        };
        assert_eq!(at(Tz::Europe__Paris, "2027-03-28 02:30"), "2027-03-28 03:30 +02:00");
        assert_eq!(at(Tz::Europe__Paris, "2027-10-31 02:30"), "2027-10-31 02:30 +02:00");
        // Half an hour only, there.
        assert_eq!(at(Tz::Australia__Lord_Howe, "2027-10-03 02:15"), "2027-10-03 03:15 +11:00");
    }

    #[test]
    fn what_is_typed_is_a_time_to_come_on_that_clock() {
        let now = instant(&Tz::Europe__Paris, "2027-01-01T10:00:00".parse().unwrap()).unwrap();
        let now = now.with_timezone(&Tz::Europe__Paris);
        let at = |day: &str, time: &str| typed(day, time, &now).map(rfc3339);
        assert_eq!(at(" 2027-07-14", "08:30 "), Ok("2027-07-14T06:30:00Z".to_owned()));
        assert_eq!(at("2027-01-01", "10:01"), Ok("2027-01-01T09:01:00Z".to_owned()));
        assert_eq!(at("2027-01-01", "10:00"), Err("Choose a time in the future."));
        for (day, time) in [("", "09:00"), ("2027-02-30", "09:00"), ("2027-07-14", "25:00"), ("14/07/2027", "9h")] {
            assert!(at(day, time).unwrap_err().starts_with("Type a day"), "{day} {time}");
        }
    }
}
