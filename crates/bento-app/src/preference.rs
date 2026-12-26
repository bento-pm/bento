//! What stays on this device, and the page's URL. A cookie on the web, as the HTML pages had;
//! Rune's preferences file on the desktop.

use crate::route::Route;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => t!("preference.theme-system"),
            Self::Light => t!("preference.theme-light"),
            Self::Dark => t!("preference.theme-dark"),
        }
    }

    pub fn parse(id: &str) -> Self {
        Self::ALL.into_iter().find(|theme| theme.id() == id).unwrap_or_default()
    }

    pub fn dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

/// The URL bar is a copy of the state: when the browser refuses to change it, the app goes on.
pub fn follow(moved: Result<(), rune::OpenUrlError>) {
    if cfg!(target_arch = "wasm32")
        && let Err(e) = moved
    {
        eprintln!("cannot change the URL: {e}");
    }
}

#[cfg(target_arch = "wasm32")]
mod platform {
    use wasm_bindgen::JsCast;
    use web_sys::{HtmlDocument, window};

    use super::{Route, ThemeChoice};

    fn document() -> Option<HtmlDocument> {
        window()?.document()?.dyn_into().ok()
    }

    fn read(name: &str) -> Option<String> {
        let cookies = document().and_then(|d| d.cookie().ok()).unwrap_or_default();
        let prefix = format!("bento_{name}=");
        cookies.split(';').find_map(|c| c.trim().strip_prefix(prefix.as_str()).map(str::to_owned))
    }

    fn write(name: &str, value: &str) {
        let cookie = format!("bento_{name}={value}; path=/; max-age=31536000; samesite=lax");
        // Without cookies nobody is signed in either, so there is nobody to tell.
        document().and_then(|d| d.set_cookie(&cookie).ok());
    }

    pub fn theme() -> ThemeChoice {
        read("theme").map(|id| ThemeChoice::parse(&id)).unwrap_or_default()
    }

    pub fn set_theme(theme: ThemeChoice) {
        write("theme", theme.id());
    }

    pub fn shortcuts() -> bool {
        read("shortcuts").is_none_or(|on| on != "off")
    }

    pub fn set_shortcuts(on: bool) {
        write("shortcuts", if on { "on" } else { "off" });
    }

    /// Where the app is served from, such as `https://bento.example`.
    pub fn origin() -> String {
        window().and_then(|w| w.location().origin().ok()).unwrap_or_default()
    }

    pub fn query() -> String {
        window().and_then(|w| w.location().search().ok()).unwrap_or_default()
    }

    pub fn current_route() -> Route {
        let url = window().and_then(|w| w.location().href().ok()).unwrap_or_default();
        Route::parse(&url)
    }

    /// `location.assign`, as Rune opens only web links and an application may wait at its own scheme.
    pub fn leave(url: &str, _: &mut rune::Tx) -> Result<(), String> {
        let location = window().ok_or("no window")?.location();
        location.assign(url).map_err(|e| format!("{e:?}"))
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod platform {
    use rune::prefs::Prefs;

    use super::{Route, ThemeChoice};

    fn prefs() -> Prefs {
        if rune::is_headless() || cfg!(test) { Prefs::memory() } else { Prefs::open("dev.bento.client") }
    }

    pub fn theme() -> ThemeChoice {
        prefs().get::<String>("theme").map(|id| ThemeChoice::parse(&id)).unwrap_or_default()
    }

    pub fn set_theme(theme: ThemeChoice) {
        if let Err(e) = prefs().set("theme", theme.id()) {
            eprintln!("cannot keep the theme: {e}");
        }
    }

    pub fn shortcuts() -> bool {
        prefs().get::<String>("shortcuts").is_none_or(|on| on != "off")
    }

    pub fn set_shortcuts(on: bool) {
        if let Err(e) = prefs().set("shortcuts", if on { "on" } else { "off" }) {
            eprintln!("cannot keep the shortcuts: {e}");
        }
    }

    pub fn query() -> String {
        String::new()
    }

    pub fn current_route() -> Route {
        Route::Issues
    }

    pub fn leave(url: &str, tx: &mut rune::Tx) -> Result<(), String> {
        tx.open_url(url).map_err(|e| e.to_string())
    }
}

#[cfg(target_arch = "wasm32")]
pub use platform::origin;
/// Why the provider someone chose did not sign them in, from the `problem` its way back left in the URL.
pub fn sign_in_problem() -> Option<String> {
    let query = platform::query();
    let code = query.trim_start_matches('?').split('&').find_map(|part| part.strip_prefix("problem="))?;
    bento_api::rules::sign_in_problem(code).map(str::to_owned)
}

/// The path of this site to open once signed in, as `/oauth/authorize` asks with `/login?next=`.
pub fn next() -> Option<String> {
    crate::route::query_value(&platform::query(), "next").filter(|next| bento_api::rules::safe_next(next))
}

pub use platform::{current_route, leave, set_shortcuts, set_theme, shortcuts, theme};
