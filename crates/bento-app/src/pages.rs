//! The pages linked to an issue or a session (#210), such as those an agent published on Vitrine. Each shows the
//! capture uploaded with its link, read as an attachment: Bento never calls the page's host. A press opens the page
//! in the browser, where its own rights apply.

use bento_api::{ExternalLink, LinkKind, LinkProvider};
use rune::{El, SurfaceFit, Tx, col, el, row};

use crate::state::State;
use crate::theme::{HAIRLINE, MINI, SECTION, Theme, UI_MEDIUM, radius};
use crate::ui::label;

/// The size of a capture, about the shape of a page 1200 px wide.
const CAPTURE: (f32, f32) = (160.0, 100.0);

pub fn pages(s: &State) -> impl Iterator<Item = &ExternalLink> {
    s.detail.code.list.iter().filter(|link| link.kind == LinkKind::Page)
}

fn capture(s: &State, link: &ExternalLink) -> Option<String> {
    Some(format!("{}/attachments/{}/preview", s.workspace_path()?, link.attachment.as_deref()?))
}

impl State {
    // shortcut: every capture of the issue loads with its links, as attachment thumbnails do; load them as they
    // scroll into view if issues come to hold many pages.
    pub fn load_captures(&mut self) {
        let paths = pages(self).filter_map(|link| capture(self, link)).collect();
        self.load_images(paths);
    }
}

fn provider(link: &ExternalLink) -> String {
    match link.provider {
        LinkProvider::Vitrine => "Vitrine".to_owned(),
        LinkProvider::Github => "GitHub".to_owned(),
        LinkProvider::Gitlab => "GitLab".to_owned(),
        LinkProvider::Forgejo => "Forgejo".to_owned(),
        // Its host, such as pages.example.
        LinkProvider::Other => {
            let host = link.url.split_once("://").map_or(link.url.as_str(), |(_, rest)| rest);
            host.split(['/', '?', '#']).next().unwrap_or(host).to_owned()
        }
    }
}

/// One page: its capture, or none when it has none or it cannot be read, then its title, where it is and when the
/// capture was taken. The whole entry is one link, read from its title on.
pub fn card(s: &State, t: &Theme, link: &ExternalLink, key: String) -> El {
    let title = link.title.clone().unwrap_or_else(|| link.url.clone());
    let image = capture(s, link).and_then(|path| s.images.get(&path));
    let mut facts = vec![provider(link)];
    if let Some(at) = link.attachment_at.as_deref().filter(|_| image.is_some()) {
        facts.push(t!("pages.captured", moment = crate::issue::moment(at)));
    }
    let text = col()
        .gap(2.0)
        .grow(1.0)
        .min_w(0.0)
        .child(label(title, UI_MEDIUM, t.text).truncate())
        .child(label(facts.join(" · "), MINI, t.text_secondary).truncate());
    let url = link.url.clone();
    row()
        .key(key)
        .w_full()
        .min_h(40.0)
        .px(4.0)
        .py(4.0)
        .gap(12.0)
        .center_y()
        .radius(radius::SMALL)
        .hover_fill(t.tertiary_hover)
        .role("link")
        .focusable(true)
        .child(shot(t, image))
        .child(text)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if tx.open_url(&url).is_err() {
                s.fail(t!("pages.unopenable"));
            }
        })
}

/// The capture, or an empty frame of its size so that the cards line up.
fn shot(t: &Theme, image: Option<&rune::Image>) -> El {
    let frame = el().size(CAPTURE.0, CAPTURE.1).radius(radius::SMALL).a11y_hidden();
    match image {
        Some(image) => frame.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => frame.fill(t.sub).border(HAIRLINE, t.border),
    }
}

/// The "Pages" section of the issue page, when the issue has some.
pub fn view(s: &State, t: &Theme) -> Option<El> {
    let cards: Vec<El> = pages(s).enumerate().map(|(n, link)| card(s, t, link, format!("page-{n}"))).collect();
    if cards.is_empty() {
        return None;
    }
    let heading = label(t!("pages.pages"), SECTION, t.title).role("heading").level(2);
    let list = col().gap(2.0).role("list").label(t!("pages.pages")).children(cards);
    Some(col().key("pages").w_full().gap(8.0).child(heading).child(list))
}
