//! `/oauth/consent`: an application asks to act as the signed-in person in the workspaces they choose (ADR-0013,
//! ADR-0042).
//! In the browser only: `/oauth/authorize` sends it there.

use bento_api::{KeyScope, OAuthConsent, OAuthRedirect, OAuthRequest};
use rune::{Align, El, LiveRegion, ScrollSpec, Tx, col, row};

use crate::client::{Body, Failure};
use crate::login::{card_of, text_link};
use crate::route::Route;
use crate::state::{Notice, State, request};
use crate::theme::{HAIRLINE, MINI, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{Tone, button, card, label, tick};

fn gone() -> &'static str {
    t!("consent.gone")
}

fn scopes() -> [(KeyScope, &'static str, &'static str); 2] {
    [
        (KeyScope::Read, t!("consent.read-only"), t!("consent.read-only-help")),
        (KeyScope::Write, t!("consent.read-write"), t!("consent.read-write-help")),
    ]
}

pub struct Consent {
    /// `None` until the server answers; `Err` says why there is nothing to answer.
    pub asked: Option<Result<OAuthRequest, String>>,
    /// Ids of the chosen workspaces. Of several, none is chosen for them.
    pub workspaces: Vec<String>,
    pub scope: KeyScope,
    /// They let it approve and merge code: never ticked for them.
    pub review: bool,
    /// Answered: the browser is on its way back to the application.
    pub leaving: bool,
}

impl Default for Consent {
    fn default() -> Self {
        Self { asked: None, workspaces: Vec::new(), scope: KeyScope::Read, review: false, leaving: false }
    }
}

impl State {
    /// The token goes into the path of the API: anything but the server's own letters is no request of it.
    fn consent_path(&self) -> Option<String> {
        let Route::Consent(token) = &self.route else { return None };
        let valid = !token.is_empty() && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        valid.then(|| format!("/api/v1/oauth/requests/{token}"))
    }

    pub fn open_consent(&mut self) {
        self.consent = Consent::default();
        let Some(path) = self.consent_path() else {
            self.consent.asked = Some(Err(gone().to_owned()));
            return;
        };
        self.get(&path, |s, asked: Result<OAuthRequest, Failure>, _| {
            if !matches!(s.route, Route::Consent(_)) {
                return;
            }
            let asked =
                asked.map_err(|failure| if failure.status == 404 { gone().to_owned() } else { failure.message });
            if let Ok(OAuthRequest { workspaces, .. }) = &asked
                && let [only] = workspaces.as_slice()
            {
                s.consent.workspaces = vec![only.id.clone()];
            }
            s.consent.asked = Some(asked);
        });
    }

    pub fn answer_consent(&mut self, allow: bool) {
        let Some(path) = self.consent_path() else { return };
        let sent = if allow {
            let Some(Ok(asked)) = &self.consent.asked else { return };
            let chosen = OAuthConsent {
                workspaces: self.consent.workspaces.clone(),
                scope: asked.access.then_some(self.consent.scope),
                sessions: asked.sessions,
                review: asked.review && self.consent.review,
            };
            request("POST", &format!("{path}/allow"), Body::json(&chosen))
        } else {
            request("DELETE", &path, Body::None)
        };
        self.change(sent, |s, back: Result<OAuthRedirect, Failure>, tx| match back {
            Ok(back) => s.leave_for(&back.redirect_to, tx),
            Err(failure) if failure.status == 404 => s.consent.asked = Some(Err(gone().to_owned())),
            Err(failure) => s.fail(failure.message),
        });
    }

    fn choose_workspace(&mut self, id: &str) {
        let chosen = &mut self.consent.workspaces;
        match chosen.iter().position(|one| one == id) {
            Some(at) => drop(chosen.remove(at)),
            None => chosen.push(id.to_owned()),
        }
    }

    /// All of them, or none when they all are.
    fn choose_every_workspace(&mut self) {
        let Some(Ok(asked)) = &self.consent.asked else { return };
        let all = self.consent.workspaces.len() == asked.workspaces.len();
        self.consent.workspaces =
            if all { Vec::new() } else { asked.workspaces.iter().map(|w| w.id.clone()).collect() };
    }

    fn leave_for(&mut self, to: &str, tx: &mut Tx) {
        // Its buttons stay off while the browser goes: the request is answered.
        self.busy = true;
        self.consent.leaving = true;
        if let Err(e) = crate::preference::leave(to, tx) {
            self.busy = false;
            self.fail(t!("consent.cannot-open", e = e));
        }
    }
}

/// The host of a URL, such as `127.0.0.1` for `http://127.0.0.1:8123/callback`.
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    if host.starts_with('[') {
        host.split_inclusive(']').next().unwrap_or(host)
    } else {
        host.split(':').next().unwrap_or(host)
    }
}

pub fn view(s: &State, t: &Theme) -> El {
    let body = match &s.consent.asked {
        None => vec![words(t, t!("consent.reading")).role("status")],
        Some(Err(why)) => {
            let why = words(t, why.clone()).key("consent-gone").role("status").live_region(LiveRegion::Polite);
            vec![why, text_link(t, "back-to-app", t!("consent.back-to-bento"), Route::Issues)]
        }
        Some(Ok(asked)) => asking(s, t, asked),
    };
    let heading = match &s.consent.asked {
        Some(Ok(asked)) => t!("consent.allow-name", name = asked.client_name),
        Some(Err(_)) => t!("consent.does-not-work").to_owned(),
        None => t!("consent.allow-an-application").to_owned(),
    };
    let card = card_of(s, t, &heading, (400.0, 48.0), body);
    col()
        .w_full()
        .h_full()
        .items_center()
        .px(16.0)
        .pt(48.0)
        .pb(88.0)
        .fill(t.base)
        .role("main")
        .scroll(ScrollSpec { stick_bottom: false })
        .child(card)
}

fn words(t: &Theme, words: impl Into<String>) -> El {
    label(words.into(), UI, t.text_secondary).wrap().align(Align::Center)
}

fn asking(s: &State, t: &Theme, asked: &OAuthRequest) -> Vec<El> {
    let several = asked.workspaces.len() > 1;
    let lead = if several {
        t!("consent.lead-several", name = asked.client_name)
    } else {
        t!("consent.lead", name = asked.client_name)
    };
    let lead = words(t, lead);
    let fact = |name: &str, value: &str| {
        row()
            .w_full()
            .py(10.0)
            .px(16.0)
            .gap(12.0)
            .child(label(name, UI, t.text_secondary).grow(1.0))
            .child(label(value.to_owned(), UI_MEDIUM, t.text).truncate())
    };
    let site = asked.client_site.as_deref().map_or(t!("consent.not-given"), host);
    let facts =
        card(t, [fact(t!("consent.its-site"), site), fact(t!("consent.sends-back-to"), host(&asked.redirect_uri))]);

    let chosen = &s.consent.workspaces;
    let title = if several { t!("consent.workspaces") } else { t!("consent.workspace") };
    let workspaces = if several {
        let all = check(
            t,
            "consent-every-workspace",
            t!("consent.every-workspace"),
            None,
            chosen.len() == asked.workspaces.len(),
        )
        .on_press(State::choose_every_workspace);
        let each = asked.workspaces.iter().map(|w| {
            let id = w.id.clone();
            check(t, &format!("consent-workspace-{}", w.id), &w.name, None, chosen.contains(&w.id))
                .on_press(move |s: &mut State| s.choose_workspace(&id))
        });
        card(t, std::iter::once(all).chain(each)).role("group").label(title)
    } else {
        let only = asked.workspaces.iter().map(|w| {
            choice(t, &format!("consent-workspace-{}", w.id), &w.name, None, true).on_press(|_: &mut State| {})
        });
        col().gap(8.0).role("radiogroup").label(title).focus_group().children(only)
    };
    let scopes = scopes().map(|(scope, name, help)| {
        let id = if scope == KeyScope::Write { "write" } else { "read" };
        choice(t, &format!("consent-scope-{id}"), name, Some(help), s.consent.scope == scope)
            .grow(1.0)
            .flex_basis(0.0)
            .on_press(move |s: &mut State| s.consent.scope = scope)
    });
    let scopes = row().gap(8.0).role("radiogroup").label(t!("consent.access")).focus_group().children(scopes);
    let limits = t!("consent.limits");

    let mut body = vec![
        lead,
        facts,
        label(title, UI_MEDIUM, t.text).mt(8.0),
        workspaces,
        label(t!("consent.access"), UI_MEDIUM, t.text).mt(8.0),
    ];
    if asked.access {
        body.push(scopes);
    }
    if asked.sessions {
        let sessions = col()
            .key("consent-sessions")
            .py(10.0)
            .px(16.0)
            .gap(2.0)
            .child(label(t!("consent.sessions"), UI_MEDIUM, t.text))
            .child(label(t!("consent.sessions-help"), MINI, t.text_secondary).wrap());
        body.push(card(t, [sessions]));
    }
    if asked.review {
        let help = Some(t!("consent.review-help"));
        let line = check(t, "consent-review", t!("consent.review"), help, s.consent.review)
            .on_press(|s: &mut State| s.consent.review = !s.consent.review);
        body.push(card(t, [line]));
    }
    body.push(label(limits, MINI, t.text_secondary).wrap());
    if let Some(Notice::Error(error)) = &s.notice {
        body.push(label(error.clone(), UI, t.danger_text).wrap().key("consent-error").role("alert"));
    }
    if s.consent.leaving {
        let back = words(t, t!("consent.going-back", name = asked.client_name));
        body.push(back.key("consent-leaving").role("status").live_region(LiveRegion::Polite));
    }
    let on = !s.busy && !chosen.is_empty();
    let deny = button(t, t!("consent.deny"), Tone::Secondary, !s.busy).key("consent-deny").grow(1.0);
    let allow = button(t, t!("consent.allow"), Tone::Primary, on).key("consent-allow").grow(1.0);
    let deny = if s.busy { deny } else { deny.on_press(|s: &mut State| s.answer_consent(false)) };
    let allow = if on { allow.on_press(|s: &mut State| s.answer_consent(true)) } else { allow };
    if asked.workspaces.is_empty() {
        body.push(words(t, t!("consent.no-workspace")));
    } else if chosen.is_empty() {
        body.push(words(t, t!("consent.choose-workspace")).key("consent-choose"));
    }
    body.push(row().w_full().gap(8.0).mt(8.0).child(deny).child(allow));
    body
}

/// A box to tick, on a line of a card.
fn check(t: &Theme, key: &str, name: &str, help: Option<&str>, on: bool) -> El {
    let words = col().grow(1.0).min_w(0.0).gap(2.0).child(label(name.to_owned(), UI_MEDIUM, t.text).wrap());
    let words = match help {
        Some(help) => words.child(label(help.to_owned(), MINI, t.text_secondary).wrap()),
        None => words,
    };
    let line = row()
        .key(key.to_owned())
        .w_full()
        .py(10.0)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .role("checkbox")
        .checked(on)
        .label(name.to_owned())
        .hover_fill(t.translucent)
        .focus_ring(1.0, -1.0, t.accent)
        .child(words.a11y_hidden())
        .child(tick(t, on));
    match help {
        Some(help) => line.description(help.to_owned()),
        None => line,
    }
}

/// One of a radio group: a framed card, outlined when chosen.
fn choice(t: &Theme, key: &str, name: &str, help: Option<&str>, chosen: bool) -> El {
    let spoken = help.map_or_else(|| name.to_owned(), |help| format!("{name}: {help}"));
    let card = col()
        .key(key.to_owned())
        .gap(2.0)
        .padding(10.0)
        .radius(radius::FLOATING)
        .border(HAIRLINE, if chosen { t.accent } else { t.border_solid })
        .hover_border(if chosen { t.accent } else { t.border_solid_hover })
        .role("radio")
        .checked(chosen)
        .label(spoken)
        .child(label(name.to_owned(), UI_MEDIUM, t.text));
    match help {
        Some(help) => card.child(label(help.to_owned(), MINI, t.text_secondary).wrap()),
        None => card,
    }
}

#[cfg(test)]
mod tests {
    use super::host;

    #[test]
    fn the_host_is_what_a_person_recognises_of_an_address() {
        assert_eq!(host("http://127.0.0.1:33418/callback?x=1"), "127.0.0.1");
        assert_eq!(host("cursor://anysphere.cursor-retrieval/oauth/callback"), "anysphere.cursor-retrieval");
        assert_eq!(host("https://u:p@claude.ai/api"), "claude.ai");
        assert_eq!(host("http://[::1]:8080/cb"), "[::1]");
    }
}
